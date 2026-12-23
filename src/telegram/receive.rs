//! Bounded polling worker; the next request requires a durable controller acknowledgment.
use super::{
    client::{Identity, SetupOutcome, TelegramClient, TelegramError, UpdateBatch},
    deliver::{save_state, state},
};
use crate::{
    app::workers::{acknowledgment_channel, dispatch_channel, event_channel},
    retry::{self, Operation, RetryContext, RetryDecision},
    storage::{
        repository::utc,
        sqlite::{counter, event, Store, StoreError},
    },
};
use rusqlite::params;
use serde_json::json;
use std::{
    sync::mpsc::{Receiver as ChannelReceiver, SyncSender, TryRecvError},
    thread::JoinHandle,
};

pub enum ReceiveTask {
    Setup,
    Poll {
        offset: Option<i64>,
        once: bool,
    },
    /// Re-assert the bot menu only (W4 retry leg).
    Menu,
}
pub enum ReceiveResult {
    Setup(Result<SetupOutcome, TelegramError>),
    Poll(Result<UpdateBatch, TelegramError>),
    Menu(Result<(), TelegramError>),
    Panic,
}
pub struct Receiver {
    dispatch: Option<SyncSender<ReceiveTask>>,
    acknowledgment: Option<SyncSender<()>>,
    pub events: ChannelReceiver<ReceiveResult>,
    handle: Option<JoinHandle<()>>,
}
impl Receiver {
    pub fn start(client: TelegramClient) -> Result<Self, StoreError> {
        let (dispatch, tasks) = dispatch_channel();
        let (results, events) = event_channel();
        let (acknowledgment, acks) = acknowledgment_channel();
        let handle = std::thread::Builder::new()
            .name("telegram-receiver".into())
            .spawn(move || {
                while let Ok(task) = tasks.recv() {
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match task {
                            ReceiveTask::Setup => ReceiveResult::Setup(client.setup_with_menu()),
                            ReceiveTask::Poll { offset, once } => {
                                ReceiveResult::Poll(client.poll(offset, once))
                            }
                            ReceiveTask::Menu => ReceiveResult::Menu(client.assert_bot_menu()),
                        }))
                        .unwrap_or(ReceiveResult::Panic);
                    let panicked = matches!(result, ReceiveResult::Panic);
                    if results.send(result).is_err() || panicked || acks.recv().is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            dispatch: Some(dispatch),
            acknowledgment: Some(acknowledgment),
            events,
            handle: Some(handle),
        })
    }
    pub fn dispatch(&self, task: ReceiveTask) -> Result<(), StoreError> {
        self.dispatch
            .as_ref()
            .unwrap()
            .try_send(task)
            .map_err(|_| StoreError::Blocked)
    }
    pub fn acknowledge(&self) -> Result<(), StoreError> {
        self.acknowledgment
            .as_ref()
            .unwrap()
            .try_send(())
            .map_err(|_| StoreError::Blocked)
    }
    pub fn try_event(&self) -> Result<Option<ReceiveResult>, StoreError> {
        match self.events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(_) => Err(StoreError::Blocked),
        }
    }
    pub fn join(mut self) -> Result<(), StoreError> {
        self.dispatch.take();
        self.acknowledgment.take();
        if self.handle.take().is_some_and(|h| h.join().is_err()) {
            return Err(StoreError::Blocked);
        }
        Ok(())
    }
}
impl Store {
    pub(crate) fn configure_telegram_ingress(
        &mut self,
        user: i64,
        chat: i64,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(
            now,
            "telegram_ingress_configured",
            None,
            json!({"configured":true}),
            |tx| {
                let mut tg = state(tx)?;
                tg.authorized_user = Some(user);
                tg.authorized_chat = Some(chat);
                save_state(tx, &tg)
            },
        )
    }
    pub fn telegram_setup(&mut self, identity: &Identity, now: i64) -> Result<(), StoreError> {
        self.telegram_setup_with_menu(identity, None, now)
    }
    /// Record a verified identity. A menu error (W4) is recorded as
    /// stale-menu state with its own retry due time in the same
    /// transaction; it never sets `setup_blocked` and never gates
    /// poll/send, which the identity checks already proved safe.
    pub fn telegram_setup_with_menu(
        &mut self,
        identity: &Identity,
        menu_error: Option<&TelegramError>,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(now,"telegram_setup",None,json!({"verified":true,"destination":identity.destination,"menu_stale":menu_error.is_some()}),|tx|{
            let old:Option<i64>=tx.query_row("SELECT bot_id FROM service_state",[],|r|r.get(0))?;
            let mut tg=state(tx)?;
            if old.is_some_and(|id|id!=identity.bot_id){
                tx.execute("UPDATE service_state SET telegram_offset=NULL,last_nonempty_batch=NULL,review_namespace=?1",[crate::storage::sqlite::random_hex(8)?])?;
                tx.execute("UPDATE outbox_deliveries SET state='blocked_destination',state_version=state_version+1 WHERE state NOT IN('delivered','canceled','expired')",[])?;
            }
            tx.execute("UPDATE service_state SET bot_id=?1",[identity.bot_id])?;
            tg.identity=Some(identity.clone());tg.setup_attempts=0;tg.setup_blocked=false;tg.poll_blocked=false;
            apply_menu_result(tx,&mut tg,menu_error,now)?;
            save_state(tx,&tg)?;
            tx.execute("UPDATE outbox_deliveries SET destination_fingerprint=?1,state='pending' WHERE state='blocked_package' AND destination_fingerprint='unconfigured' AND EXISTS(SELECT 1 FROM outbox_parts WHERE delivery_id=outbox_deliveries.id)",[&identity.destination])?;
            Ok(())
        })
    }
    /// Record one menu-retry outcome (W4): success clears the
    /// stale-menu state; failure reschedules on the menu leg's own
    /// backoff. Neither outcome touches setup/poll/send blocking.
    pub fn telegram_menu_result(
        &mut self,
        result: &Result<(), TelegramError>,
        now: i64,
    ) -> Result<(), StoreError> {
        let menu_error = result.as_ref().err();
        self.write(
            now,
            "telegram_menu",
            None,
            json!({"menu_stale":menu_error.is_some(),"code":menu_error.map(|error|error.code)}),
            |tx| {
                let mut tg = state(tx)?;
                apply_menu_result(tx, &mut tg, menu_error, now)?;
                save_state(tx, &tg)
            },
        )
    }
    /// Inbox rows and the replacement cursor commit atomically; IDs need not be contiguous.
    pub fn telegram_batch(
        &mut self,
        bot: i64,
        batch: &UpdateBatch,
        now: i64,
    ) -> Result<(), StoreError> {
        if batch.updates.len() > 20 || serde_json::to_vec(&batch.updates)?.len() > 2097152 {
            return Err(StoreError::Input);
        }
        let policy = state(self.read())?;
        let configured = policy.authorized_user.is_some() && policy.authorized_chat.is_some();
        let authorized = batch
            .updates
            .iter()
            .filter(|update| {
                !configured
                    || authorized_update(update, policy.authorized_user, policy.authorized_chat)
            })
            .count();
        self.write(now,"telegram_batch_stored",None,json!({"updates":batch.updates.len(),"ingress_policy":configured,"authorized_updates":authorized}),|tx|{
            let expected:Option<i64>=tx.query_row("SELECT bot_id FROM service_state",[],|r|r.get(0))?;
            if expected!=Some(bot){return Err(StoreError::Conflict);}
            let mut highest=None;
            for update in &batch.updates{
                let id=update["update_id"].as_i64().filter(|id|*id>=0&&*id<i64::MAX).ok_or(StoreError::Input)?;
                let ignored=configured && !authorized_update(update,policy.authorized_user,policy.authorized_chat);
                let raw=if ignored { serde_json::to_vec(&json!({"update_id":id,"ignored":true,"callback_id":callback_id(update)}))? } else { serde_json::to_vec(update)? };
                // An ignored callback stays unhandled until processing
                // answers it silently; ignored messages are done here.
                let answer_pending=ignored && callback_id(update).is_some();
                tx.execute("INSERT OR IGNORE INTO telegram_inbox(bot_id,update_id,raw,received_at,handled_at,outcome) VALUES(?1,?2,?3,?4,?5,?6)",params![bot,id,raw,now,if ignored && !answer_pending { Some(now) } else { None },if ignored && !answer_pending { Some("ignored") } else { None }])?;
                if tx.changes()==0{counter(tx,"x_alpha_telegram_inbox_duplicates_total","",1)?;}
                else if ignored {counter(tx,"x_alpha_telegram_ignored_total","",1)?;}
                highest=Some(highest.map_or(id,|old:i64|old.max(id)));
            }
            // A successful poll is recovery: clear any stale blocked
            // flag (e.g. persisted by an older binary after a 409) so
            // polling cannot stay stopped after it demonstrably works.
            let mut tg=state(tx)?;tg.last_poll=Some("success".into());tg.last_poll_at=Some(now);tg.poll_attempts=0;tg.poll_blocked=false;tg.poll_due=now+1000;
            if let Some(highest)=highest{
                let previous:Option<i64>=tx.query_row("SELECT telegram_offset FROM service_state",[],|r|r.get(0))?;
                let next=if tg.idle_cursor{highest+1}else{previous.unwrap_or(0).max(highest+1)};
                tx.execute("UPDATE service_state SET telegram_offset=?1,last_nonempty_batch=?2",params![next,now])?;
                tg.idle_cursor=false;
            }
            counter(tx,"x_alpha_telegram_poll_total","outcome=\"success\"",1)?;
            trim_ignored(tx)?;
            save_state(tx,&tg)
        })
    }
    pub fn telegram_cursor(&mut self, now: i64) -> Result<Option<i64>, StoreError> {
        let (offset, last): (Option<i64>, Option<i64>) = self.read().query_row(
            "SELECT telegram_offset,last_nonempty_batch FROM service_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut tg = state(self.read())?;
        if last.is_none_or(|at| now.saturating_sub(at) >= 86400000) {
            if !tg.idle_cursor {
                tg.idle_cursor = true;
                self.write(
                    now,
                    "telegram_idle_cursor",
                    None,
                    json!({"retention_exposure":true}),
                    |tx| save_state(tx, &tg),
                )?;
            }
            Ok(None)
        } else {
            Ok(offset)
        }
    }
    pub fn telegram_read_failed(
        &mut self,
        error: &TelegramError,
        setup: bool,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(now,"telegram_read_failed",None,json!({"setup":setup,"code":error.code,"body_complete":error.body_complete,"bytes_observed":error.bytes_observed}),|tx|{
            tx.execute("INSERT INTO telegram_read_failures(at_utc,operation,code,http_status,raw,body_complete,bytes_observed) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![now,if setup{"setup"}else{"getUpdates"},error.code,error.http_status,error.raw,error.body_complete,error.bytes_observed as i64])?;
            let mut tg=state(tx)?;
            let attempts=if setup{tg.setup_attempts.saturating_add(1)}else{tg.poll_attempts.saturating_add(1)};
            let mut failure=error.failure;
            if failure.kind==retry::FailureKind::MalformedResponse{failure.kind=retry::FailureKind::Transport;}
            let decision=retry::decide(if setup{Operation::TelegramSetup}else{Operation::TelegramReceive},failure,&RetryContext{operation_id:if setup{"telegram-setup"}else{"telegram-poll"},now:utc(now)?,expires_at:chrono::DateTime::<chrono::Utc>::MAX_UTC,dispatched_attempts:attempts,candidate_responses:0,repairs_used:0,request_spacing_until:None,breaker_until:None});
            let (blocked,due)=match decision{RetryDecision::RetryAt(at)=>(false,at.timestamp_millis()),_=>(true,now)};
            if setup{tg.setup_attempts=attempts;tg.setup_due=due;tg.setup_blocked=blocked;}else{tg.poll_attempts=attempts;tg.poll_due=due;tg.poll_blocked=blocked;}
            tg.last_poll=Some(error.code.into());tg.last_poll_at=Some(now);
            event(tx,now,"telegram_read_retry",None,&json!({"setup":setup,"blocked":blocked,"not_before":due}))?;
            counter(tx,"x_alpha_telegram_poll_total","outcome=\"failed\"",1)?;
            save_state(tx,&tg)
        })
    }
}

/// Fold one bot-menu assertion outcome into the persisted state
/// (W4). Failure: stale flag + error code recorded, a bounded
/// failure row kept, retry due on the menu leg's own backoff
/// (60s, 5m, 15m, then hourly; a server `retry_after` wins when
/// later) — unbounded attempts, never a block. Success clears it.
fn apply_menu_result(
    tx: &rusqlite::Transaction<'_>,
    tg: &mut super::deliver::TelegramState,
    menu_error: Option<&TelegramError>,
    now: i64,
) -> Result<(), StoreError> {
    match menu_error {
        None => {
            tg.menu_stale = false;
            tg.menu_attempts = 0;
            tg.menu_due = 0;
            tg.menu_error = None;
            counter(tx, "x_alpha_telegram_menu_total", "outcome=\"success\"", 1)?;
        }
        Some(error) => {
            tx.execute("INSERT INTO telegram_read_failures(at_utc,operation,code,http_status,raw,body_complete,bytes_observed) VALUES(?1,'setMyCommands',?2,?3,?4,?5,?6)",params![now,error.code,error.http_status,error.raw,error.body_complete,error.bytes_observed as i64])?;
            tg.menu_attempts = tg.menu_attempts.saturating_add(1);
            let backoff = match tg.menu_attempts {
                1 => 60_000,
                2 => 300_000,
                3 => 900_000,
                _ => 3_600_000,
            };
            let retry_after = error
                .failure
                .retry_after
                .map(|at| at.timestamp_millis())
                .unwrap_or(0);
            tg.menu_stale = true;
            tg.menu_error = Some(error.code.into());
            tg.menu_due = now.saturating_add(backoff).max(retry_after);
            event(
                tx,
                now,
                "telegram_menu_retry",
                None,
                &json!({"attempts":tg.menu_attempts,"not_before":tg.menu_due,"code":error.code}),
            )?;
            counter(tx, "x_alpha_telegram_menu_total", "outcome=\"failed\"", 1)?;
        }
    }
    Ok(())
}

pub(crate) fn authorized_update(
    update: &serde_json::Value,
    user: Option<i64>,
    chat: Option<i64>,
) -> bool {
    if user.is_none() || chat.is_none() {
        return false;
    }
    // A callback query carries the tapper in `from` and the card in
    // `message`; both must be the authorized private user/chat.
    let callback = &update["callback_query"];
    if callback.is_object() {
        let message = &callback["message"];
        return callback["from"]["id"].as_i64() == user
            && callback["from"]["is_bot"] != true
            && message["chat"]["id"].as_i64() == chat
            && message["chat"]["type"] == "private";
    }
    let message = &update["message"];
    message["from"]["id"].as_i64() == user
        && message["chat"]["id"].as_i64() == chat
        && message["chat"]["type"] == "private"
        && message["from"]["is_bot"] != true
}

/// The callback-query id of an update, bounded. Retained even for
/// unauthorized taps so the callback can still be answered silently
/// (spinner stops, nothing is leaked); the rest of an unauthorized
/// update is tombstoned as before.
pub(crate) fn callback_id(update: &serde_json::Value) -> Option<String> {
    update["callback_query"]["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 128)
        .map(str::to_string)
}

pub(crate) fn trim_ignored(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute("DELETE FROM telegram_inbox WHERE outcome='ignored' AND id NOT IN(SELECT id FROM telegram_inbox WHERE outcome='ignored' ORDER BY id DESC LIMIT 128)",[])?;
    Ok(())
}

#[cfg(test)]
mod medium_tests {
    use super::*;
    use crate::{editorial::fixtures, providers::DeliveryCertainty, retry::FailureKind};
    use serde_json::Value;
    #[test]
    fn d30_unauthorized_flood_has_bounded_tombstones_and_no_per_batch_audit() {
        let root = tempfile::tempdir().unwrap();
        let now = crate::editorial::fixtures::now().timestamp_millis();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        store
            .telegram_setup(
                &Identity {
                    bot_id: 99,
                    destination: "synthetic-destination".into(),
                },
                now,
            )
            .unwrap();
        store.read().execute("UPDATE service_state SET telegram_json=json_set(telegram_json,'$.authorized_user',12345,'$.authorized_chat',12345)",[]).unwrap();
        let before: i64 = store
            .read()
            .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
            .unwrap();
        for batch in 0..20 {
            let updates:Vec<Value>=(0..20).map(|index|json!({"update_id":batch*20+index,"message":{"from":{"id":777,"is_bot":false},"chat":{"id":777,"type":"private"},"text":"untrusted-content-sentinel ".repeat(500)}})).collect();
            store
                .telegram_batch(99, &UpdateBatch { updates }, now + batch * 1000)
                .unwrap();
            store
                .process_telegram(Some(12345), Some(12345), now + batch * 1000, 100, 20)
                .unwrap();
        }
        let (count, bytes): (i64, i64) = store
            .read()
            .query_row(
                "SELECT count(*),coalesce(sum(length(raw)),0) FROM telegram_inbox",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(count <= 128, "{count} ignored rows retained");
        assert!(bytes < 16_384, "{bytes} ignored bytes retained");
        let after: i64 = store
            .read()
            .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
        assert_eq!(store.telegram_cursor(now + 30_000).unwrap(), Some(400));
        let raws: Vec<Vec<u8>> = store
            .read()
            .prepare("SELECT raw FROM telegram_inbox")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(raws
            .iter()
            .all(|raw| !String::from_utf8_lossy(raw).contains("untrusted-content-sentinel")));
        let authorized = json!({"update_id":400,"message":{"from":{"id":12345,"is_bot":false},"chat":{"id":12345,"type":"private"},"text":"authorized-review-sentinel"}});
        store
            .telegram_batch(
                99,
                &UpdateBatch {
                    updates: vec![authorized.clone()],
                },
                now + 31_000,
            )
            .unwrap();
        let retained: Vec<u8> = store
            .read()
            .query_row(
                "SELECT raw FROM telegram_inbox WHERE update_id=400",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&retained).unwrap(),
            authorized
        );
    }

    #[test]
    fn poll_409_backs_off_bounded_and_success_clears_poll_blocked() {
        // M3: repeated getUpdates 409s schedule bounded retries and
        // never set poll_blocked; a later successful batch clears a
        // stale blocked flag and resets the attempt count.
        let root = tempfile::tempdir().unwrap();
        let now = fixtures::now().timestamp_millis();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        store
            .telegram_setup(
                &Identity {
                    bot_id: 99,
                    destination: "synthetic-destination".into(),
                },
                now,
            )
            .unwrap();
        let mut error = TelegramError::new(
            "REJECTED",
            FailureKind::WebhookConflict,
            DeliveryCertainty::ResponseReceived,
        );
        error.http_status = Some(409);
        for attempt in 1..=4 {
            store.telegram_read_failed(&error, false, now).unwrap();
            let tg = state(store.read()).unwrap();
            assert!(!tg.poll_blocked, "409 must not block polling");
            assert_eq!(tg.poll_attempts, attempt);
            assert!(
                (now + 5_000..=now + 72_000).contains(&tg.poll_due),
                "bounded backoff, due={}",
                tg.poll_due
            );
        }
        // Stale blocked flag persisted by an older binary: the next
        // successful poll clears it.
        store
            .read()
            .execute(
                "UPDATE service_state SET telegram_json=json_set(telegram_json,'$.poll_blocked',json('true'))",
                [],
            )
            .unwrap();
        assert!(state(store.read()).unwrap().poll_blocked);
        store
            .telegram_batch(99, &UpdateBatch { updates: vec![] }, now + 1000)
            .unwrap();
        let tg = state(store.read()).unwrap();
        assert!(!tg.poll_blocked);
        assert_eq!(tg.poll_attempts, 0);
    }

    #[test]
    fn d19_escaped_credentials_never_reach_persisted_error_diagnostics() {
        // Moved from client.rs: tests/phase8.rs path-includes client.rs, where
        // `crate::storage` does not exist, so this test cannot live there (E0433).
        let token = "diagnostic\"token\\sentinel";
        let chat = 123456789_i64;
        let escaped: String = token
            .encode_utf16()
            .map(|unit| format!("\\u{unit:04x}"))
            .collect();
        let raw = format!(r#"{{"ok":false,"description":"{escaped} \u0031\u0032\u0033\u0034\u0035\u0036\u0037\u0038\u0039","error_code":400}}"#).into_bytes();
        let safe = crate::telegram::client::safe_error_body(&raw);
        let decoded: Value = serde_json::from_slice(&safe).unwrap();
        assert!(!decoded.to_string().contains(
            &serde_json::to_string(token)
                .unwrap()
                .trim_matches('"')
                .to_string()
        ));
        assert!(!decoded.to_string().contains(&chat.to_string()));
        let root = tempfile::tempdir().unwrap();
        let now = fixtures::now().timestamp_millis();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        let mut error = TelegramError::new(
            "REJECTED",
            FailureKind::Http(400),
            DeliveryCertainty::ResponseReceived,
        );
        error.raw = safe;
        store.telegram_read_failed(&error, false, now).unwrap();
        let retained: Vec<u8> = store
            .read()
            .query_row("SELECT raw FROM telegram_read_failures", [], |r| r.get(0))
            .unwrap();
        let decoded: Value = serde_json::from_slice(&retained).unwrap();
        assert!(!decoded.to_string().contains(&chat.to_string()));
        assert!(!String::from_utf8_lossy(&retained).contains(&escaped));
    }

    #[test]
    fn menu_failure_records_stale_state_and_retries_without_blocking_setup() {
        // W4: identity verified + menu failure must not set
        // setup_blocked; the stale menu is recorded with its own
        // backoff, a server retry_after wins when later, and a
        // later success clears it. Repeated failures never block.
        let root = tempfile::tempdir().unwrap();
        let now = fixtures::now().timestamp_millis();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        let error = TelegramError::new(
            "REJECTED",
            FailureKind::Http(400),
            DeliveryCertainty::ResponseReceived,
        );
        store
            .telegram_setup_with_menu(
                &Identity {
                    bot_id: 99,
                    destination: "synthetic-destination".into(),
                },
                Some(&error),
                now,
            )
            .unwrap();
        let tg = state(store.read()).unwrap();
        assert!(tg.identity.is_some());
        assert!(!tg.setup_blocked, "menu failure must not block setup");
        assert!(!tg.poll_blocked);
        assert!(tg.menu_stale);
        assert_eq!(tg.menu_attempts, 1);
        assert_eq!(tg.menu_due, now + 60_000);
        assert_eq!(tg.menu_error.as_deref(), Some("REJECTED"));
        // 429 with a later retry_after: due honors the server.
        let mut flood = TelegramError::new(
            "REJECTED",
            FailureKind::FloodControl,
            DeliveryCertainty::ResponseReceived,
        );
        flood.failure.retry_after = chrono::DateTime::from_timestamp_millis(now + 900_000);
        store.telegram_menu_result(&Err(flood), now).unwrap();
        let tg = state(store.read()).unwrap();
        assert_eq!(tg.menu_attempts, 2);
        assert_eq!(tg.menu_due, now + 900_000);
        assert!(!tg.setup_blocked);
        // Success clears the stale state.
        store.telegram_menu_result(&Ok(()), now + 900_000).unwrap();
        let tg = state(store.read()).unwrap();
        assert!(!tg.menu_stale);
        assert_eq!(tg.menu_attempts, 0);
        assert_eq!(tg.menu_error, None);
    }
}
