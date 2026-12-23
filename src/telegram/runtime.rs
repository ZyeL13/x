//! Controller-owned coordination. This module dispatches work and performs no HTTP.
use super::{
    client::TelegramClient,
    deliver::{self, Sender, SenderEvent},
    interactive::{self, BotContext, Outbound},
    receive::{ReceiveResult, ReceiveTask, Receiver},
};
use crate::storage::sqlite::{Store, StoreError};
use serde_json::json;
use std::collections::{HashSet, VecDeque};

/// One queued interactive feedback call with its retry budget. Feedback
/// is in-memory by design (see `interactive::Outbound`): state commits
/// first, feedback retries a few times, then drops — never replaying a
/// review transition to recover a toast.
struct QueuedOutbound {
    task: Outbound,
    attempts: u32,
    not_before: i64,
}

enum Flight {
    Part(i64),
    Interactive(QueuedOutbound),
}

pub struct TelegramRoles {
    sender: Option<Sender>,
    receiver: Option<Receiver>,
    flight: Option<Flight>,
    receive_flight: bool,
    verified: bool,
    polled_once: bool,
    destination: String,
    chat: i64,
    authorized: i64,
    outbound: VecDeque<QueuedOutbound>,
    /// Controls messages already stripped of buttons by the stale sweep
    /// in this process; edits are idempotent across restarts.
    cleaned_controls: HashSet<i64>,
    /// Shared one-per-second chat budget for interactive feedback.
    interactive_due: i64,
}
impl TelegramRoles {
    pub fn start(
        client: TelegramClient,
        authorized: i64,
        store: &mut Store,
        now: i64,
    ) -> Result<Self, StoreError> {
        if authorized <= 0 || authorized != client.chat() {
            return Err(StoreError::Blocked);
        }
        let destination = client.destination();
        let chat = client.chat();
        store.write(
            now,
            "telegram_startup",
            None,
            json!({"configured":true,"destination":destination}),
            |tx| {
                let mut state = deliver::state(tx)?;
                state.setup_blocked = false;
                state.setup_attempts = 0;
                state.setup_due = now;
                // Menu backoff survives restarts: resetting attempts/
                // due per process let a crash-looping controller
                // hammer setMyCommands past its own backoff. The
                // startup setup leg still asserts the menu once; a
                // failure there escalates the persisted backoff (W4).
                if !state.menu_stale {
                    state.menu_attempts = 0;
                    state.menu_due = 0;
                }
                state.poll_blocked = false;
                state.send_blocked = false;
                deliver::save_state(tx, &state)
            },
        )?;
        let sender = Sender::start(client.clone())?;
        let receiver = Receiver::start(client)?;
        Ok(Self {
            sender: Some(sender),
            receiver: Some(receiver),
            flight: None,
            receive_flight: false,
            verified: false,
            polled_once: false,
            destination,
            chat,
            authorized,
            outbound: VecDeque::new(),
            cleaned_controls: HashSet::new(),
            interactive_due: 0,
        })
    }
    pub fn drain(
        &mut self,
        store: &mut Store,
        now: i64,
        ctx: &BotContext,
    ) -> Result<bool, StoreError> {
        let mut progress = false;
        while let Some(event) = self.sender.as_ref().unwrap().try_event()? {
            self.sent(store, event, now)?;
            progress = true;
        }
        while let Some(event) = self.receiver.as_ref().unwrap().try_event()? {
            self.received(store, event, now)?;
            progress = true;
        }
        let outcome =
            store.process_telegram_ctx(Some(self.authorized), Some(self.chat), now, ctx)?;
        progress |= outcome.handled > 0;
        // Callback answers jump the queue: the spinner is waiting.
        for task in outcome.outbound {
            let queued = QueuedOutbound {
                task,
                attempts: 0,
                not_before: now,
            };
            if queued.task.is_answer() {
                self.outbound.push_front(queued);
            } else {
                self.outbound.push_back(queued);
            }
        }
        // Proactively strip buttons from cards whose draft left
        // awaiting_review through any path (CLI review, expiry, edit).
        // Bounded per drain; stale taps fail closed in the meantime.
        if self.verified {
            let mut queued = 0;
            for (_draft, _revision, message_id) in interactive::stale_controls(store.read(), 50)? {
                if queued >= 5 {
                    break;
                }
                if self.cleaned_controls.insert(message_id) {
                    self.outbound.push_back(QueuedOutbound {
                        task: Outbound::EditMarkup {
                            message_id,
                            markup: interactive::empty_keyboard(),
                        },
                        attempts: 0,
                        not_before: now,
                    });
                    queued += 1;
                }
            }
        }
        Ok(progress)
    }
    fn sent(&mut self, store: &mut Store, event: SenderEvent, now: i64) -> Result<(), StoreError> {
        match event {
            SenderEvent::Part(event) => {
                if !matches!(self.flight, Some(Flight::Part(attempt)) if attempt == event.task.attempt)
                {
                    return Err(StoreError::Conflict);
                }
                store.finish_send(&event, now)?;
                self.flight = None;
                if event.panicked {
                    return Err(StoreError::Blocked);
                }
            }
            SenderEvent::Interactive {
                result, panicked, ..
            } => {
                let Some(Flight::Interactive(mut queued)) = self.flight.take() else {
                    return Err(StoreError::Conflict);
                };
                if panicked {
                    return Err(StoreError::Blocked);
                }
                if result.is_err() {
                    queued.attempts += 1;
                    // Answers expire quickly on Telegram's side; one
                    // retry. Other feedback gets three attempts total.
                    let limit = if queued.task.is_answer() { 2 } else { 3 };
                    if queued.attempts < limit {
                        queued.not_before = now + if queued.attempts == 1 { 1000 } else { 5000 };
                        self.outbound.push_back(queued);
                    }
                }
            }
        }
        Ok(())
    }
    fn received(
        &mut self,
        store: &mut Store,
        event: ReceiveResult,
        now: i64,
    ) -> Result<(), StoreError> {
        if !self.receive_flight {
            return Err(StoreError::Conflict);
        }
        match event {
            ReceiveResult::Setup(Ok(outcome)) => {
                // Identity/webhook checks passed: verified for
                // poll/send even when the cosmetic menu leg failed
                // (W4); the menu error is recorded for retry.
                store.telegram_setup_with_menu(
                    &outcome.identity,
                    outcome.menu_error.as_ref(),
                    now,
                )?;
                self.verified = true;
            }
            ReceiveResult::Setup(Err(error)) => store.telegram_read_failed(&error, true, now)?,
            ReceiveResult::Menu(result) => store.telegram_menu_result(&result, now)?,
            ReceiveResult::Poll(Ok(batch)) => {
                let identity = deliver::state(store.read())?
                    .identity
                    .ok_or(StoreError::Blocked)?;
                store.telegram_batch(identity.bot_id, &batch, now)?;
            }
            ReceiveResult::Poll(Err(error)) => store.telegram_read_failed(&error, false, now)?,
            ReceiveResult::Panic => return Err(StoreError::Blocked),
        }
        self.receiver.as_ref().unwrap().acknowledge()?;
        self.receive_flight = false;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn wait_for_test(&mut self, store: &mut Store, now: i64) -> Result<(), StoreError> {
        // Wait for bounded I/O, never for a retry/backoff deadline.
        if self.flight.is_some() {
            let event = self
                .sender
                .as_ref()
                .unwrap()
                .events
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| StoreError::Blocked)?;
            self.sent(store, event, now)?;
        }
        if self.receive_flight {
            let event = self
                .receiver
                .as_ref()
                .unwrap()
                .events
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| StoreError::Blocked)?;
            self.received(store, event, now)?;
        }
        Ok(())
    }
    pub fn dispatch(
        &mut self,
        store: &mut Store,
        now: i64,
        once: bool,
    ) -> Result<bool, StoreError> {
        let mut progress = false;
        let state = deliver::state(store.read())?;
        if !self.receive_flight {
            if !self.verified && !state.setup_blocked && now >= state.setup_due {
                self.receiver
                    .as_ref()
                    .unwrap()
                    .dispatch(ReceiveTask::Setup)?;
                self.receive_flight = true;
                progress = true;
            } else if self.verified
                && !state.poll_blocked
                && now >= state.poll_due
                && (!once || !self.polled_once)
            {
                // B1: poll first. The menu retry leg is 15 sequential
                // calls at the setup timeout; dispatching it ahead of
                // a due poll delayed polling by up to ~225s on a
                // slow-success tail. A completed poll sets poll_due
                // 1s out, so the menu retry takes the next dispatch
                // slot and is not starved.
                let offset = store.telegram_cursor(now)?;
                self.receiver
                    .as_ref()
                    .unwrap()
                    .dispatch(ReceiveTask::Poll { offset, once })?;
                self.receive_flight = true;
                self.polled_once = true;
                progress = true;
            } else if self.verified && state.menu_stale && now >= state.menu_due {
                self.receiver
                    .as_ref()
                    .unwrap()
                    .dispatch(ReceiveTask::Menu)?;
                self.receive_flight = true;
                progress = true;
            }
        }
        if self.verified && self.flight.is_none() {
            // Interactive feedback first (callback answers are waiting on
            // a spinner), then the durable outbox. Both share the
            // one-per-second chat budget.
            let due_index = self
                .outbound
                .iter()
                .position(|queued| queued.not_before <= now);
            if now >= self.interactive_due {
                if let Some(index) = due_index {
                    let queued = self.outbound.remove(index).unwrap();
                    self.sender
                        .as_ref()
                        .unwrap()
                        .dispatch_outbound(queued.task.clone())?;
                    self.flight = Some(Flight::Interactive(queued));
                    self.interactive_due = now + 1000;
                    progress = true;
                }
            }
            if self.flight.is_none() {
                if let Some(task) = store.reserve_send(&self.destination, now)? {
                    let attempt = task.attempt;
                    self.sender.as_ref().unwrap().dispatch(task)?;
                    self.flight = Some(Flight::Part(attempt));
                    progress = true;
                }
            }
        }
        Ok(progress)
    }
    pub fn in_flight(&self) -> bool {
        self.flight.is_some() || self.receive_flight || !self.outbound.is_empty()
    }
    pub fn join(mut self) -> Result<(), StoreError> {
        let receive = self.receiver.take().unwrap().join();
        let send = self.sender.take().unwrap().join();
        receive.and(send)
    }
}
