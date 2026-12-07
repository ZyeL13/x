//! Controller-owned coordination. This module dispatches work and performs no HTTP.
use super::{
    client::TelegramClient,
    deliver::{self, SendEvent, Sender},
    receive::{ReceiveResult, ReceiveTask, Receiver},
};
use crate::storage::sqlite::{Store, StoreError};
use serde_json::json;

pub struct TelegramRoles {
    sender: Option<Sender>,
    receiver: Option<Receiver>,
    send_flight: Option<i64>,
    receive_flight: bool,
    verified: bool,
    polled_once: bool,
    destination: String,
    chat: i64,
    authorized: i64,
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
            send_flight: None,
            receive_flight: false,
            verified: false,
            polled_once: false,
            destination,
            chat,
            authorized,
        })
    }
    pub fn drain(
        &mut self,
        store: &mut Store,
        now: i64,
        job_cap: u32,
        draft_cap: u32,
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
        progress |= store.process_telegram(
            Some(self.authorized),
            Some(self.chat),
            now,
            job_cap,
            draft_cap,
        )? > 0;
        Ok(progress)
    }
    fn sent(&mut self, store: &mut Store, event: SendEvent, now: i64) -> Result<(), StoreError> {
        if self.send_flight != Some(event.task.attempt) {
            return Err(StoreError::Conflict);
        }
        store.finish_send(&event, now)?;
        self.send_flight = None;
        if event.panicked {
            return Err(StoreError::Blocked);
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
            ReceiveResult::Setup(Ok(identity)) => {
                store.telegram_setup(&identity, now)?;
                self.verified = true;
            }
            ReceiveResult::Setup(Err(error)) => store.telegram_read_failed(&error, true, now)?,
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
        if self.send_flight.is_some() {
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
                let offset = store.telegram_cursor(now)?;
                self.receiver
                    .as_ref()
                    .unwrap()
                    .dispatch(ReceiveTask::Poll { offset, once })?;
                self.receive_flight = true;
                self.polled_once = true;
                progress = true;
            }
        }
        if self.verified && self.send_flight.is_none() {
            if let Some(task) = store.reserve_send(&self.destination, now)? {
                self.send_flight = Some(task.attempt);
                self.sender.as_ref().unwrap().dispatch(task)?;
                progress = true;
            }
        }
        Ok(progress)
    }
    pub fn in_flight(&self) -> bool {
        self.send_flight.is_some() || self.receive_flight
    }
    pub fn join(mut self) -> Result<(), StoreError> {
        let receive = self.receiver.take().unwrap().join();
        let send = self.sender.take().unwrap().join();
        receive.and(send)
    }
}
