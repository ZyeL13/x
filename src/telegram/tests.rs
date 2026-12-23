use super::{
    client::{Identity, TelegramClient, UpdateBatch},
    deliver::{self, SendEvent},
    review::{self, Action, ReviewRequest},
    runtime::TelegramRoles,
};
use crate::{
    app::{phase5_tests as p5, recovery},
    clock::TestClock,
    config::{Settings, TelegramSecrets, DEFAULT_SETTINGS},
    editorial::fixtures,
    storage::sqlite::{CommitFault, Store},
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

fn now() -> i64 {
    fixtures::now().timestamp_millis()
}
fn settings() -> Settings {
    Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap()
}
fn secrets() -> TelegramSecrets {
    TelegramSecrets::load_with(
        std::path::Path::new("/home/hatch/workspace/x-build/tmp/missing-telegram-secrets.fixture"),
        |name| {
            Some(
                if name == "TELEGRAM_CHAT_ID" {
                    "12345"
                } else {
                    "TEST_TOKEN"
                }
                .into(),
            )
        },
    )
    .unwrap()
}
enum Response {
    Message,
    Json(u16, Value, Option<&'static str>),
    Dropped,
    Truncated,
    Bot(Arc<AtomicBool>),
}
struct Server {
    base: String,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    handle: std::thread::JoinHandle<()>,
}
impl Server {
    fn new(script: Vec<Response>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let handle = std::thread::spawn(move || {
            for (index, response) in script.into_iter().enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap().to_owned();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if line.to_ascii_lowercase().starts_with("content-length:") {
                        length = line
                            .split_once(':')
                            .unwrap()
                            .1
                            .trim()
                            .parse::<usize>()
                            .unwrap();
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                captured.lock().unwrap().push((path.clone(), body.clone()));
                let stop = path == "/stop";
                match response {
                    Response::Dropped => {}
                    Response::Truncated => {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{\"ok\":true,").unwrap();
                    }
                    other => {
                        let (status, value, header) = match other {
                            Response::Message => (
                                200,
                                json!({"ok":true,"result":{"message_id":index+100,"date":1796637600_i64,"chat":{"id":12345},"text":body["text"]}}),
                                None,
                            ),
                            Response::Json(status, value, header) => (status, value, header),
                            Response::Bot(shutdown) => {
                                let result = if path.ends_with("getMe") {
                                    json!({"id":99,"is_bot":true})
                                } else if path.ends_with("getChat") {
                                    json!({"id":12345,"type":"private"})
                                } else if path.ends_with("getWebhookInfo") {
                                    json!({"url":""})
                                } else if path.ends_with("setMyCommands")
                                    || path.ends_with("deleteMyCommands")
                                {
                                    json!(true)
                                } else if path.ends_with("getUpdates") {
                                    if body["offset"] == 101 {
                                        shutdown.store(true, Ordering::SeqCst);
                                        json!([])
                                    } else {
                                        let requests = captured.lock().unwrap();
                                        let controls = requests.iter().enumerate().rev().find(
                                            |(_, (path, body))| {
                                                path.ends_with("sendMessage")
                                                    && body["text"].as_str().is_some_and(|text| {
                                                        text.contains("Human review checklist:")
                                                    })
                                            },
                                        );
                                        controls.map_or(json!([]),|(index,(_,sent))|json!([{"update_id":100,"message":{"from":{"id":12345,"is_bot":false},"chat":{"id":12345,"type":"private"},"text":"approve","reply_to_message":{"from":{"id":99,"is_bot":true},"message_id":index+100,"text":sent["text"]}}}]))
                                    }
                                } else {
                                    json!({"message_id":body["message_id"].as_i64().unwrap_or(index as i64+100),"date":1796637600_i64,"chat":{"id":12345},"text":body["text"]})
                                };
                                (200, json!({"ok":true,"result":result}), None)
                            }
                            _ => unreachable!(),
                        };
                        let raw = value.to_string();
                        let header =
                            header.map_or(String::new(), |h| format!("Retry-After: {h}\r\n"));
                        write!(socket,"HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{header}Connection: close\r\n\r\n{raw}",raw.len()).unwrap();
                    }
                }
                if stop {
                    break;
                }
            }
        });
        Self {
            base,
            requests,
            handle,
        }
    }
    fn client(&self, clock: Arc<TestClock>) -> TelegramClient {
        TelegramClient::loopback(&settings(), secrets(), clock, self.base.clone())
    }
}
fn ready_store(format: &'static str) -> (tempfile::TempDir, Store, Arc<TestClock>) {
    let dir = tempfile::tempdir().unwrap();
    let (store, clock) = ready_at(&dir.path().join("state"), format);
    (dir, store, clock)
}
fn ready_at(path: &std::path::Path, format: &'static str) -> (Store, Arc<TestClock>) {
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let store = p5::prepared_store(path, format, true);
    let mut c = p5::controller(
        store,
        format,
        true,
        clock.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    p5::healthy(&mut c);
    for _ in 0..8 {
        p5::step(&mut c);
        if c.store.job(1).unwrap().stage == "complete" {
            break;
        }
    }
    assert_eq!(c.store.job(1).unwrap().stage, "complete");
    (p5::into_store(c), clock)
}
fn configure(store: &mut Store, client: &TelegramClient) {
    store
        .telegram_setup(
            &Identity {
                bot_id: 99,
                destination: client.destination(),
            },
            now(),
        )
        .unwrap();
}
fn run_send(store: &mut Store, client: &TelegramClient, at: i64) -> i64 {
    let task = store
        .reserve_send(&client.destination(), at)
        .unwrap()
        .unwrap();
    let id = task.part;
    let result = client.send(&task.payload);
    store
        .finish_send(
            &SendEvent {
                task,
                result,
                panicked: false,
            },
            at,
        )
        .unwrap();
    id
}
/// Simulate completed package delivery: review actions in apply
/// require awaiting_review inside the review window (W5), so tests
/// of edit/reject/regenerate mechanics start from that lifecycle.
fn awaiting_review(store: &Store) {
    store
        .read()
        .execute("UPDATE drafts SET lifecycle='awaiting_review'", [])
        .unwrap();
}
fn scalar(c: &Store, query: &str) -> i64 {
    c.read().query_row(query, [], |r| r.get(0)).unwrap()
}
fn action(store: &mut Store, action: &Action, revision: u32, request_id: &str) -> Value {
    let ns: String = store
        .read()
        .query_row("SELECT review_namespace FROM service_state", [], |r| {
            r.get(0)
        })
        .unwrap();
    store
        .write(now(), "test_review", None, json!({}), |tx| {
            review::apply(
                tx,
                &ReviewRequest {
                    namespace: &ns,
                    draft: 1,
                    revision,
                    action,
                    request_id,
                    actor: "cli",
                    job_cap: 100,
                    draft_cap: 20,
                    now: now(),
                },
            )
        })
        .unwrap()
}

#[test]
fn sender_confirms_parts_in_order_and_resumes_confirmed_parts_after_restart() {
    let (_dir, mut store, clock) = ready_store("article");
    let count = scalar(&store, "SELECT count(*) FROM outbox_parts") as usize;
    let server = Server::new((0..count).map(|_| Response::Message).collect());
    let client = server.client(clock);
    configure(&mut store, &client);
    let path = store.directory().to_path_buf();
    run_send(&mut store, &client, now());
    assert!(store
        .reserve_send(&client.destination(), now())
        .unwrap()
        .is_none());
    drop(store);
    let mut store = Store::open(&path, now() + 1000).unwrap();
    recovery::reconcile(&mut store, now() + 1000).unwrap();
    for index in 1..count {
        run_send(&mut store, &client, now() + index as i64 * 1000);
    }
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE state='sent'"
        ),
        count as i64
    );
    assert_eq!(
        store
            .read()
            .query_row("SELECT lifecycle FROM drafts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "awaiting_review"
    );
    assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 0);
    server.handle.join().unwrap();
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), count);
    for (index, (path, body)) in requests.iter().enumerate() {
        assert!(path.ends_with("/sendMessage"));
        assert!(body["text"]
            .as_str()
            .unwrap()
            .contains(&format!("part {}/{}", index + 1, count)));
        assert!(body.get("parse_mode").is_none());
    }
}
#[test]
fn copy_part_sends_code_entity_over_exact_copy_and_other_parts_stay_plain() {
    let (_dir, mut store, clock) = ready_store("short");
    let stored: Vec<(String, String)> = store
        .read()
        .prepare("SELECT purpose,payload FROM outbox_parts ORDER BY sequence")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        stored
            .iter()
            .map(|(purpose, _)| purpose.as_str())
            .collect::<Vec<_>>(),
        ["review_card", "copy", "controls"]
    );
    let copy: String = store
        .read()
        .query_row("SELECT copy FROM short_revisions", [], |r| r.get(0))
        .unwrap();
    let server = Server::new((0..stored.len()).map(|_| Response::Message).collect());
    let client = server.client(clock);
    configure(&mut store, &client);
    // Drive each part exactly as the sender worker does.
    for index in 0..stored.len() {
        let task = store
            .reserve_send(&client.destination(), now() + index as i64 * 1000)
            .unwrap()
            .unwrap();
        let result = client.send_before(
            &task.payload,
            task.edit,
            task.expires_at,
            task.markup.as_ref(),
            task.entities.as_ref(),
        );
        store
            .finish_send(
                &SendEvent {
                    task,
                    result,
                    panicked: false,
                },
                now() + index as i64 * 1000,
            )
            .unwrap();
    }
    server.handle.join().unwrap();
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), stored.len());
    for ((path, body), (purpose, payload)) in requests.iter().zip(&stored) {
        assert!(path.ends_with("/sendMessage"));
        // Text is the stored payload byte for byte: no backticks or
        // other characters were added for the entity.
        assert_eq!(body["text"].as_str().unwrap(), payload);
        assert!(body.get("parse_mode").is_none());
        if purpose == "copy" {
            let entities = body["entities"].as_array().unwrap();
            assert_eq!(entities.len(), 1);
            assert_eq!(entities[0]["type"], "code");
            let offset = entities[0]["offset"].as_u64().unwrap() as usize;
            let length = entities[0]["length"].as_u64().unwrap() as usize;
            let units: Vec<u16> = payload.encode_utf16().collect();
            // Tap-to-copy yields the stored copy exactly, header excluded.
            assert_eq!(
                String::from_utf16(&units[offset..offset + length]).unwrap(),
                copy
            );
            assert_eq!(length, copy.encode_utf16().count());
        } else {
            assert!(body.get("entities").is_none(), "{purpose} must stay plain");
        }
    }
}
#[test]
fn client_send_and_edit_carry_entities_without_touching_text() {
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let text = "Review 0123456789abcdef draft 7 revision 2 part 2/3\nCafé 🙂 日本語";
    let body = "Café 🙂 日本語";
    let entities = json!([{
        "type": "code",
        "offset": text.encode_utf16().count() - body.encode_utf16().count(),
        "length": body.encode_utf16().count(),
    }]);
    let message = |id: i64| {
        Response::Json(
            200,
            json!({"ok":true,"result":{"message_id":id,"date":1796637600_i64,"chat":{"id":12345},"text":text}}),
            None,
        )
    };
    let server = Server::new(vec![message(100), message(777)]);
    let client = server.client(clock);
    client
        .send_before(text, None, now() + 60_000, None, Some(&entities))
        .unwrap();
    client
        .send_before(text, Some(777), now() + 60_000, None, Some(&entities))
        .unwrap();
    server.handle.join().unwrap();
    let requests = server.requests.lock().unwrap();
    assert!(requests[0].0.ends_with("/sendMessage"));
    assert!(requests[1].0.ends_with("/editMessageText"));
    for (_, sent) in requests.iter() {
        assert_eq!(sent["text"].as_str().unwrap(), text);
        assert_eq!(sent["entities"], entities);
        assert!(sent.get("parse_mode").is_none());
    }
    // An entity span outside the text is rejected before dispatch.
    let server = Server::new(vec![]);
    let client = server.client(Arc::new(TestClock::new(fixtures::now())));
    let invalid = json!([{"type":"code","offset":0,"length":10_000}]);
    let error = client
        .send_before(text, None, now() + 60_000, None, Some(&invalid))
        .unwrap_err();
    assert_eq!(error.code, "PAYLOAD_INVALID");
    server.handle.join().unwrap();
    assert!(server.requests.lock().unwrap().is_empty());
}
#[test]
fn ambiguous_send_and_restart_never_replay_confirmed_or_uncertain_parts() {
    for response in [
        Response::Dropped,
        Response::Truncated,
        Response::Json(503, json!({"ok":false,"error_code":503}), None),
        Response::Json(200, json!({"ok":true,"result":{}}), None),
    ] {
        let (_dir, mut store, clock) = ready_store("short");
        let server = Server::new(vec![response]);
        let client = server.client(clock);
        configure(&mut store, &client);
        run_send(&mut store, &client, now());
        assert_eq!(
            scalar(
                &store,
                "SELECT count(*) FROM outbox_parts WHERE state='uncertain'"
            ),
            1
        );
        let path = store.directory().to_path_buf();
        drop(store);
        let mut store = Store::open(&path, now() + 10000).unwrap();
        recovery::reconcile(&mut store, now() + 10000).unwrap();
        assert!(store
            .reserve_send(&client.destination(), now() + 10000)
            .unwrap()
            .is_none());
        server.handle.join().unwrap();
    }
}
#[test]
fn flood_control_uses_larger_server_minimum_plus_one_second_without_sleeping() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Json(
            429,
            json!({"ok":false,"error_code":429,"parameters":{"retry_after":5}}),
            Some("120"),
        ),
        Response::Message,
    ]);
    let client = server.client(clock);
    configure(&mut store, &client);
    run_send(&mut store, &client, now());
    let due = deliver::state(store.read()).unwrap().send_due;
    assert_eq!(due, now() + 121000);
    for _ in 0..10 {
        assert!(store
            .reserve_send(&client.destination(), due - 1)
            .unwrap()
            .is_none());
    }
    run_send(&mut store, &client, due);
    server.handle.join().unwrap();
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE state='sent'"
        ),
        1
    );
}
#[test]
fn human_short_edits_use_existing_validator_preserve_failures_and_reset_review() {
    let (_dir, mut store, _clock) = ready_store("short");
    awaiting_review(&store);
    let copy: String = store
        .read()
        .query_row("SELECT copy FROM short_revisions", [], |r| r.get(0))
        .unwrap();
    let invalid = action(
        &mut store,
        &Action::Edit {
            text: copy.replace("Gue nyimak catatan ini pelan-pelan.", "Gue beli sekarang."),
        },
        1,
        "invalid",
    );
    assert_eq!(invalid["reason"], "VALIDATION_FAILED");
    assert!(invalid["report"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["rule_id"] == "SP-VOICE"));
    assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 1);
    let valid = Action::Edit {
        text: copy.replace("pelan-pelan", "dengan tenang"),
    };
    let applied = action(&mut store, &valid, 1, "edit");
    assert_eq!(applied["status"], "applied");
    assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 3);
    let duplicate = action(&mut store, &valid, 1, "edit");
    assert_eq!(duplicate["status"], "already_applied");
    assert_eq!(scalar(&store, "SELECT count(*) FROM human_submissions"), 2);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM validation_reports WHERE passed=0"
        ),
        1
    );
    assert_eq!(
        action(&mut store, &Action::Approve, 1, "stale")["status"],
        "conflict"
    );
}
#[test]
fn inbox_offset_dedup_authorization_and_approval_are_transactional() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Message,
        Response::Message,
        Response::Message,
    ]);
    let client = server.client(clock);
    configure(&mut store, &client);
    for i in 0..3 {
        run_send(&mut store, &client, now() + i * 1000);
    }
    server.handle.join().unwrap();
    let payload: String = store
        .read()
        .query_row(
            "SELECT payload FROM outbox_parts WHERE purpose='controls'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let update = |id, user| json!({"update_id":id,"message":{"from":{"id":user,"is_bot":false},"chat":{"id":12345,"type":"private"},"text":"approve","reply_to_message":{"from":{"id":99,"is_bot":true},"message_id":102,"text":payload}}});
    let batch = UpdateBatch {
        updates: vec![update(10, 7), update(12, 12345)],
    };
    store.fault = CommitFault::Before;
    assert!(store.telegram_batch(99, &batch, now()).is_err());
    assert_eq!(scalar(&store, "SELECT count(*) FROM telegram_inbox"), 0);
    store.fault = CommitFault::None;
    store.telegram_batch(99, &batch, now()).unwrap();
    store.telegram_batch(99, &batch, now()).unwrap();
    assert_eq!(
        scalar(&store, "SELECT telegram_offset FROM service_state"),
        13
    );
    store
        .process_telegram(Some(12345), Some(12345), now(), 100, 20)
        .unwrap();
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM telegram_inbox WHERE outcome='ignored'"
        ),
        1
    );
    assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 1);
    assert_eq!(
        store
            .read()
            .query_row("SELECT lifecycle FROM drafts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "ready"
    );
    assert_eq!(
        store
            .process_telegram(Some(12345), Some(12345), now(), 100, 20)
            .unwrap(),
        0
    );
}

#[test]
fn raw_poll_contract_long_poll_and_offset_survive_malformed_and_truncated_reads() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Json(
            200,
            json!({"ok":true,"result":[{"update_id":40,"message":{"text":"irrelevant"}}]}),
            None,
        ),
        Response::Json(200, json!({"ok":true,"result":[{"update_id":"bad"}]}), None),
        Response::Truncated,
        Response::Json(200, json!({"ok":true,"result":[]}), None),
    ]);
    let client = server.client(clock);
    configure(&mut store, &client);
    let batch = client.poll(None, false).unwrap();
    store.telegram_batch(99, &batch, now()).unwrap();
    assert_eq!(store.telegram_cursor(now()).unwrap(), Some(41));
    for _ in 0..2 {
        let error = client.poll(Some(41), false).unwrap_err();
        store.telegram_read_failed(&error, false, now()).unwrap();
        assert_eq!(store.telegram_cursor(now()).unwrap(), Some(41));
    }
    let batch = client.poll(Some(41), true).unwrap();
    store.telegram_batch(99, &batch, now()).unwrap();
    assert_eq!(store.telegram_cursor(now()).unwrap(), Some(41));
    server.handle.join().unwrap();
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests[0].1["timeout"], 50);
    assert!(requests[0].1.get("offset").is_none());
    assert_eq!(requests[1].1["offset"], 41);
    assert_eq!(requests[3].1["timeout"], 0);
    assert_eq!(requests[0].1["limit"], 20);
}

#[test]
fn polling_worker_waits_for_durable_acknowledgment_and_recovers_after_poll_outage() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Json(503, json!({"ok":false,"error_code":503}), None),
        Response::Json(200, json!({"ok":true,"result":[{"update_id":7}]}), None),
    ]);
    let client = server.client(clock);
    configure(&mut store, &client);
    let receiver = super::receive::Receiver::start(client).unwrap();
    receiver
        .dispatch(super::receive::ReceiveTask::Poll {
            offset: None,
            once: false,
        })
        .unwrap();
    let result = receiver
        .events
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    let super::receive::ReceiveResult::Poll(Err(error)) = result else {
        panic!("expected safe read failure")
    };
    store.telegram_read_failed(&error, false, now()).unwrap();
    let due = deliver::state(store.read()).unwrap().poll_due;
    assert!((now() + 5000..=now() + 6000).contains(&due));
    receiver
        .dispatch(super::receive::ReceiveTask::Poll {
            offset: None,
            once: false,
        })
        .unwrap();
    assert!(receiver.events.try_recv().is_err());
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    receiver.acknowledge().unwrap();
    let super::receive::ReceiveResult::Poll(Ok(batch)) = receiver
        .events
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
    else {
        panic!("expected recovered poll")
    };
    store.telegram_batch(99, &batch, due).unwrap();
    receiver.acknowledge().unwrap();
    receiver.join().unwrap();
    server.handle.join().unwrap();
    assert_eq!(
        scalar(&store, "SELECT telegram_offset FROM service_state"),
        8
    );
}

#[test]
fn idle_cursor_accepts_lower_random_update_ids_without_replaying_old_actions() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![]);
    let client = server.client(clock);
    configure(&mut store, &client);
    store
        .telegram_batch(
            99,
            &UpdateBatch {
                updates: vec![json!({"update_id":900})],
            },
            now(),
        )
        .unwrap();
    assert_eq!(store.telegram_cursor(now()).unwrap(), Some(901));
    let later = now() + 8 * 86400000;
    assert_eq!(store.telegram_cursor(later).unwrap(), None);
    assert_eq!(store.telegram_cursor(later).unwrap(), None);
    store
        .telegram_batch(
            99,
            &UpdateBatch {
                updates: vec![json!({"update_id":5})],
            },
            later,
        )
        .unwrap();
    assert_eq!(store.telegram_cursor(later).unwrap(), Some(6));
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM audit_events WHERE event_type='telegram_idle_cursor'"
        ),
        1
    );
    assert_eq!(scalar(&store, "SELECT count(*) FROM telegram_inbox"), 2);
    server.handle.join().unwrap();
}

#[test]
fn article_editable_roundtrip_and_invalid_facts_retain_original_current_revision() {
    let (_dir, mut store, _clock) = ready_store("article");
    awaiting_review(&store);
    let raw = crate::storage::export::editable(store.directory(), 1, 1).unwrap();
    assert!(raw.starts_with("# "));
    assert!(raw.contains("## Penutup"));
    let invalid = action(
        &mut store,
        &Action::Edit {
            text: raw.replace("biaya mint", "biaya mint 999"),
        },
        1,
        "invalid-facts",
    );
    assert_eq!(invalid["reason"], "VALIDATION_FAILED");
    assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 1);
    let replacement = raw.replace("Nada santai tetap perlu", "Nada personal tetap perlu");
    let result = action(
        &mut store,
        &Action::Edit { text: replacement },
        1,
        "valid-article",
    );
    assert_eq!(result["status"], "applied");
    assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 3);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM article_revisions WHERE author_kind='human'"
        ),
        2
    );
    assert_eq!(scalar(&store, "SELECT count(*) FROM short_revisions"), 0);
}

#[test]
fn regeneration_retains_original_and_reservations_obey_existing_model_limits() {
    let (_dir, mut store, _clock) = ready_store("short");
    awaiting_review(&store);
    let original = scalar(
        &store,
        "SELECT count(*) FROM attempts WHERE operation='model'",
    );
    let request = Action::Regenerate;
    let result = action(&mut store, &request, 1, "regenerate");
    let job = result["job_id"].as_i64().unwrap();
    assert_eq!(job, 2);
    assert_eq!(
        action(&mut store, &request, 1, "regenerate")["status"],
        "already_applied"
    );
    assert_eq!(scalar(&store, "SELECT count(*) FROM jobs"), 2);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='model'"
        ),
        original
    );
    assert_eq!(
        store.job(job).unwrap().snapshot,
        store.job(1).unwrap().snapshot
    );
    for index in 0..3 {
        let current = store.job(job).unwrap();
        let attempt = store
            .reserve_operation(
                Some(&current),
                crate::retry::Operation::ModelPost,
                json!({}),
                now() + 6000 * (index + 1),
                8,
                6000,
            )
            .unwrap();
        store
            .read()
            .execute(
                "UPDATE attempts SET outcome='failed' WHERE id=?1",
                [attempt],
            )
            .unwrap();
    }
    assert!(store
        .reserve_operation(
            Some(&store.job(job).unwrap()),
            crate::retry::Operation::ModelPost,
            json!({}),
            now() + 24000,
            8,
            6000
        )
        .is_err());
}

#[test]
fn missing_credentials_do_not_block_local_commands_and_errors_redact_secrets() {
    let path =
        std::path::Path::new("/home/hatch/workspace/x-build/tmp/missing-telegram-secrets.fixture");
    for missing in ["TELEGRAM_BOT_TOKEN", "TELEGRAM_CHAT_ID"] {
        let result = TelegramSecrets::load_with(path, |name| {
            if name == missing {
                None
            } else {
                Some(
                    if name == "TELEGRAM_CHAT_ID" {
                        "12345"
                    } else {
                        "TEST_TOKEN"
                    }
                    .into(),
                )
            }
        });
        assert!(result.is_err());
        assert!(!format!("{result:?}").contains("TEST_TOKEN"));
    }
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let server = Server::new(vec![Response::Json(
        401,
        json!({"ok":false,"error_code":401,"description":"https://api.telegram.org/botTEST_TOKEN/sendMessage chat 12345"}),
        None,
    )]);
    let client = server.client(clock);
    let error = client.send("private-body-sentinel").unwrap_err();
    let display = format!("{client:?} {error:?} {error}");
    for value in ["TEST_TOKEN", "12345", "private-body-sentinel"] {
        assert!(!display.contains(value));
    }
    assert!(!String::from_utf8_lossy(&error.raw).contains("TEST_TOKEN"));
    server.handle.join().unwrap();
    let (_dir, mut store, _clock) = ready_store("short");
    // Local command processing is not blocked by missing Telegram
    // credentials: the command is decided and recorded. The draft
    // never reached awaiting_review (no delivery without Telegram),
    // so the W5 gate in apply rejects the disposition itself.
    let result = action(
        &mut store,
        &Action::Reject {
            reason: "Human declines the wording.".into(),
        },
        1,
        "reject",
    );
    assert_eq!(result["status"], "rejected");
    assert_eq!(result["reason"], "NOT_AWAITING_REVIEW");
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='send'"
        ),
        0
    );
}

#[test]
fn authorized_reply_edit_reject_and_regenerate_use_scripted_get_updates() {
    for command in ["edit", "reject", "regenerate"] {
        let (_dir, mut store, clock) = ready_store("short");
        let payload: String = store
            .read()
            .query_row(
                "SELECT payload FROM outbox_parts WHERE purpose='controls'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let copy: String = store
            .read()
            .query_row("SELECT copy FROM short_revisions", [], |r| r.get(0))
            .unwrap();
        let text = match command {
            "edit" => format!("edit {}", copy.replace("pelan-pelan", "dengan tenang")),
            "reject" => "reject The wording needs work.".into(),
            _ => "regenerate".into(),
        };
        let update = json!({"update_id":17,"message":{"from":{"id":12345,"is_bot":false},"chat":{"id":12345,"type":"private"},"text":text,"reply_to_message":{"from":{"id":99,"is_bot":true},"message_id":102,"text":payload}}});
        let server = Server::new(vec![
            Response::Message,
            Response::Message,
            Response::Message,
            Response::Json(200, json!({"ok":true,"result":[update]}), None),
        ]);
        let client = server.client(clock);
        configure(&mut store, &client);
        for i in 0..3 {
            run_send(&mut store, &client, now() + i * 1000);
        }
        store
            .telegram_batch(99, &client.poll(None, false).unwrap(), now() + 3000)
            .unwrap();
        store
            .process_telegram(Some(12345), Some(12345), now() + 3000, 100, 20)
            .unwrap();
        assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 1);
        match command {
            "edit" => assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 2),
            "reject" => assert_eq!(
                store
                    .read()
                    .query_row("SELECT lifecycle FROM drafts", [], |r| r
                        .get::<_, String>(0))
                    .unwrap(),
                "rejected"
            ),
            _ => assert_eq!(
                scalar(&store, "SELECT count(*) FROM jobs WHERE parent_job=1"),
                1
            ),
        }
        server.handle.join().unwrap();
    }
}

#[test]
fn unknown_namespace_revision_chat_and_user_never_apply_review() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Message,
        Response::Message,
        Response::Message,
    ]);
    let client = server.client(clock);
    configure(&mut store, &client);
    for i in 0..3 {
        run_send(&mut store, &client, now() + i * 1000);
    }
    server.handle.join().unwrap();
    let payload: String = store
        .read()
        .query_row(
            "SELECT payload FROM outbox_parts WHERE purpose='controls'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let ns: String = store
        .read()
        .query_row("SELECT review_namespace FROM service_state", [], |r| {
            r.get(0)
        })
        .unwrap();
    let updates=vec![(7,12345,payload.clone(),"approve"),(12345,7,payload.clone(),"approve"),(12345,12345,payload.replace(&ns,"0000000000000000"),"approve"),(12345,12345,payload.clone(),"/approve 1 999")].into_iter().enumerate().map(|(index,(user,chat,payload,text))|json!({"update_id":index+1,"message":{"from":{"id":user,"is_bot":false},"chat":{"id":chat,"type":"private"},"text":text,"reply_to_message":{"from":{"id":99,"is_bot":true},"message_id":102,"text":payload}}})).collect();
    store
        .telegram_batch(99, &UpdateBatch { updates }, now())
        .unwrap();
    store
        .process_telegram(Some(12345), Some(12345), now(), 100, 20)
        .unwrap();
    assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 0);
    assert_eq!(
        store
            .read()
            .query_row("SELECT lifecycle FROM drafts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "awaiting_review"
    );
    assert_eq!(
        store
            .write(now(), "test_unknown_ns", None, json!({}), |tx| {
                review::apply(
                    tx,
                    &ReviewRequest {
                        namespace: "0000000000000000",
                        draft: 1,
                        revision: 1,
                        action: &Action::Approve,
                        request_id: "unknown",
                        actor: "cli",
                        job_cap: 100,
                        draft_cap: 20,
                        now: now(),
                    },
                )
            })
            .unwrap()["reason"],
        "UNKNOWN_NAMESPACE"
    );
}

#[test]
fn human_found_and_explicit_resend_resolve_only_the_selected_uncertain_part() {
    for found in [true, false] {
        let (_dir, mut store, clock) = ready_store("short");
        let server = Server::new(vec![Response::Dropped]);
        let client = server.client(clock);
        configure(&mut store, &client);
        let part = run_send(&mut store, &client, now());
        server.handle.join().unwrap();
        if found {
            let payload: String = store
                .read()
                .query_row(
                    "SELECT payload FROM outbox_parts WHERE id=?1",
                    [part],
                    |r| r.get(0),
                )
                .unwrap();
            let update = json!({"update_id":1,"message":{"from":{"id":12345,"is_bot":false},"chat":{"id":12345,"type":"private"},"text":format!("/found {part}"),"reply_to_message":{"from":{"id":99,"is_bot":true},"message_id":700,"text":payload}}});
            store
                .telegram_batch(
                    99,
                    &UpdateBatch {
                        updates: vec![update],
                    },
                    now() + 1000,
                )
                .unwrap();
            store
                .process_telegram(Some(12345), Some(12345), now() + 1000, 100, 20)
                .unwrap();
            assert_eq!(
                scalar(
                    &store,
                    "SELECT count(*) FROM outbox_parts WHERE acknowledgment_source='human_found'"
                ),
                1
            );
        } else {
            let result = store
                .write(now(), "test_resend", None, json!({}), |tx| {
                    review::resend(tx, part, "cli", now() + 1000)
                })
                .unwrap();
            assert!(result["warning"].as_str().unwrap().contains("duplicate"));
            assert_eq!(
                scalar(
                    &store,
                    "SELECT resend_generation FROM outbox_parts WHERE sequence=0"
                ),
                1
            );
        }
        assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 0);
        assert_eq!(
            scalar(
                &store,
                "SELECT count(*) FROM attempts WHERE operation='model'"
            ),
            1
        );
        assert_eq!(
            store
                .read()
                .query_row("SELECT lifecycle FROM drafts", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "awaiting_delivery"
        );
    }
}

#[test]
fn status_edit_not_modified_is_success_and_missing_card_gets_one_replacement() {
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let server = Server::new(vec![Response::Json(
        400,
        json!({"ok":false,"error_code":400,"description":"Bad Request: message is not modified"}),
        None,
    )]);
    let client = server.client(clock);
    assert_eq!(client.edit("same status", 777).unwrap().message_id, 777);
    server.handle.join().unwrap();
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Message,
        Response::Message,
        Response::Message,
        Response::Json(
            400,
            json!({"ok":false,"error_code":400,"description":"Bad Request: message to edit not found"}),
            None,
        ),
        Response::Message,
    ]);
    let client = server.client(clock);
    configure(&mut store, &client);
    for i in 0..3 {
        run_send(&mut store, &client, now() + i * 1000);
    }
    action(&mut store, &Action::Approve, 1, "ready");
    let task = store
        .reserve_send(&client.destination(), now() + 3000)
        .unwrap()
        .unwrap();
    assert!(task.edit.is_some());
    let result = client.edit(&task.payload, task.edit.unwrap());
    store
        .finish_send(
            &SendEvent {
                task,
                result,
                panicked: false,
            },
            now() + 3000,
        )
        .unwrap();
    let task = store
        .reserve_send(&client.destination(), now() + 4000)
        .unwrap()
        .unwrap();
    assert!(task.edit.is_none());
    let result = client.send(&task.payload);
    store
        .finish_send(
            &SendEvent {
                task,
                result,
                panicked: false,
            },
            now() + 4000,
        )
        .unwrap();
    server.handle.join().unwrap();
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE purpose='status'"
        ),
        1
    );
}

#[test]
fn startup_setup_verifies_private_chat_and_blocks_webhook_without_mutating_it() {
    for (kind, webhook, ok) in [
        ("private", "", true),
        ("group", "", false),
        ("private", "https://example.org/webhook", false),
    ] {
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let mut script = vec![
            Response::Json(
                200,
                json!({"ok":true,"result":{"id":99,"is_bot":true}}),
                None,
            ),
            Response::Json(
                200,
                json!({"ok":true,"result":{"id":12345,"type":kind}}),
                None,
            ),
        ];
        if kind == "private" {
            script.push(Response::Json(
                200,
                json!({"ok":true,"result":{"url":webhook}}),
                None,
            ));
        }
        if ok {
            // One setMyCommands per scope/language combination
            // (default + all_private_chats, each in none/id/en),
            // then deleteMyCommands for the group/administrator/
            // authorized-chat scopes in the same languages (W7).
            for _ in 0..15 {
                script.push(Response::Json(200, json!({"ok":true,"result":true}), None));
            }
        }
        let server = Server::new(script);
        assert_eq!(server.client(clock).setup().is_ok(), ok);
        server.handle.join().unwrap();
        let requests = server.requests.lock().unwrap();
        assert!(requests
            .iter()
            .all(|(path, _)| !path.ends_with("deleteWebhook")));
        // The menu is asserted once per scope/language combination
        // (default + all_private_chats — the private-chat scope
        // BotFather writes and clients resolve first — each in
        // none/id/en), only after every safety check passes, with
        // exactly the implemented commands in every combination.
        let menu: Vec<&Value> = requests
            .iter()
            .filter(|(path, _)| path.ends_with("setMyCommands"))
            .map(|(_, body)| body)
            .collect();
        if ok {
            assert_eq!(menu.len(), 6);
            let commands = json!([
                {"command":"status","description":"Controller, provider, budget, queue and next cycle"},
                {"command":"queue","description":"Drafts awaiting review"},
                {"command":"cycle","description":"Queue a research cycle now"},
                {"command":"cancel","description":"Cancel a pending edit or reject prompt"},
            ]);
            assert_eq!(menu[0], &json!({"commands": commands}));
            assert_eq!(
                menu[1],
                &json!({"commands": commands, "language_code": "id"})
            );
            assert_eq!(
                menu[2],
                &json!({"commands": commands, "language_code": "en"})
            );
            let private = json!({"type": "all_private_chats"});
            assert_eq!(menu[3], &json!({"commands": commands, "scope": private}));
            assert_eq!(
                menu[4],
                &json!({"commands": commands, "scope": private, "language_code": "id"})
            );
            assert_eq!(
                menu[5],
                &json!({"commands": commands, "scope": private, "language_code": "en"})
            );
            for command in menu[0]["commands"].as_array().unwrap() {
                let name = command["command"].as_str().unwrap();
                assert!(
                    super::interactive::parse_command(&format!("/{name}")).is_some(),
                    "menu command /{name} must be implemented"
                );
                let description = command["description"].as_str().unwrap();
                assert!(!description.is_empty() && description.chars().count() <= 256);
            }
            // W7: stale group/administrator/chat-specific lists are
            // deleted in the same languages, after the assertion.
            let deletes: Vec<&Value> = requests
                .iter()
                .filter(|(path, _)| path.ends_with("deleteMyCommands"))
                .map(|(_, body)| body)
                .collect();
            assert_eq!(deletes.len(), 9);
            assert_eq!(deletes[0], &json!({"scope": {"type": "all_group_chats"}}));
            assert_eq!(
                deletes[1],
                &json!({"scope": {"type": "all_group_chats"}, "language_code": "id"})
            );
            assert_eq!(
                deletes[3],
                &json!({"scope": {"type": "all_chat_administrators"}})
            );
            assert_eq!(
                deletes[6],
                &json!({"scope": {"type": "chat", "chat_id": 12345}})
            );
            assert_eq!(
                deletes[8],
                &json!({"scope": {"type": "chat", "chat_id": 12345}, "language_code": "en"})
            );
        } else {
            assert!(menu.is_empty());
            assert!(requests
                .iter()
                .all(|(path, _)| !path.ends_with("deleteMyCommands")));
        }
    }
}

#[test]
fn strict_setup_fails_when_bot_menu_is_not_confirmed() {
    for (result, code) in [
        (json!({"ok":true,"result":false}), "COMMANDS_UNCONFIRMED"),
        (
            json!({"ok":false,"error_code":400,"description":"Bad Request"}),
            "REJECTED",
        ),
    ] {
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let server = Server::new(vec![
            Response::Json(
                200,
                json!({"ok":true,"result":{"id":99,"is_bot":true}}),
                None,
            ),
            Response::Json(
                200,
                json!({"ok":true,"result":{"id":12345,"type":"private"}}),
                None,
            ),
            Response::Json(200, json!({"ok":true,"result":{"url":""}}), None),
            Response::Json(200, result, None),
        ]);
        let error = server.client(clock).setup().unwrap_err();
        assert_eq!(error.code, code);
        server.handle.join().unwrap();
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests[3].0.ends_with("setMyCommands"));
    }
}

#[test]
fn strict_setup_fails_when_a_language_scoped_bot_menu_is_not_confirmed() {
    // Default scope confirms, the id scope does not: strict setup() must fail
    // rather than leave that client's menu stale.
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let server = Server::new(vec![
        Response::Json(
            200,
            json!({"ok":true,"result":{"id":99,"is_bot":true}}),
            None,
        ),
        Response::Json(
            200,
            json!({"ok":true,"result":{"id":12345,"type":"private"}}),
            None,
        ),
        Response::Json(200, json!({"ok":true,"result":{"url":""}}), None),
        Response::Json(200, json!({"ok":true,"result":true}), None),
        Response::Json(200, json!({"ok":true,"result":false}), None),
    ]);
    let error = server.client(clock).setup().unwrap_err();
    assert_eq!(error.code, "COMMANDS_UNCONFIRMED");
    server.handle.join().unwrap();
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[4].1["language_code"], "id");
}

#[test]
fn menu_failure_at_setup_still_polls_and_menu_retries_on_its_own_schedule() {
    // W4: getMe/getChat/getWebhookInfo succeed, setMyCommands
    // 400s. Polling must proceed (verified), the stale menu is
    // recorded, and at its due time the menu leg retries alone
    // (6 set + 9 delete) and clears.
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let mut script = vec![
        Response::Json(
            200,
            json!({"ok":true,"result":{"id":99,"is_bot":true}}),
            None,
        ),
        Response::Json(
            200,
            json!({"ok":true,"result":{"id":12345,"type":"private"}}),
            None,
        ),
        Response::Json(200, json!({"ok":true,"result":{"url":""}}), None),
        Response::Json(
            400,
            json!({"ok":false,"error_code":400,"description":"Bad Request"}),
            None,
        ),
        // Poll proceeds despite the stale menu.
        Response::Json(200, json!({"ok":true,"result":[]}), None),
        // B1: at menu due time a due poll still goes first; the
        // menu retry takes the following dispatch slot.
        Response::Json(200, json!({"ok":true,"result":[]}), None),
    ];
    for _ in 0..15 {
        script.push(Response::Json(200, json!({"ok":true,"result":true}), None));
    }
    let server = Server::new(script);
    let client = server.client(clock);
    let mut store = Store::open(&dir.path().join("state"), now()).unwrap();
    let mut roles = TelegramRoles::start(client, 12345, &mut store, now()).unwrap();
    // Setup dispatch + completion.
    assert!(roles.dispatch(&mut store, now(), false).unwrap());
    roles.wait_for_test(&mut store, now()).unwrap();
    let tg = deliver::state(store.read()).unwrap();
    assert!(tg.identity.is_some(), "identity verified despite menu 400");
    assert!(!tg.setup_blocked);
    assert!(tg.menu_stale);
    assert_eq!(tg.menu_due, now() + 60_000);
    // Poll dispatch (menu not yet due) + completion.
    assert!(roles.dispatch(&mut store, now(), false).unwrap());
    roles.wait_for_test(&mut store, now()).unwrap();
    let tg = deliver::state(store.read()).unwrap();
    assert_eq!(tg.last_poll.as_deref(), Some("success"));
    assert!(tg.menu_stale, "menu still stale until its retry");
    // B1: at menu due time the due poll preempts the menu leg
    // (15 sequential menu calls must not delay polling); the menu
    // retry then runs on the next dispatch and clears.
    assert!(roles.dispatch(&mut store, now() + 60_000, false).unwrap());
    roles.wait_for_test(&mut store, now() + 60_000).unwrap();
    let tg = deliver::state(store.read()).unwrap();
    assert!(tg.menu_stale, "poll went first, menu not yet retried");
    assert!(roles.dispatch(&mut store, now() + 60_000, false).unwrap());
    roles.wait_for_test(&mut store, now() + 60_000).unwrap();
    let tg = deliver::state(store.read()).unwrap();
    assert!(!tg.menu_stale);
    assert_eq!(tg.menu_attempts, 0);
    roles.join().unwrap();
    server.handle.join().unwrap();
    let requests = server.requests.lock().unwrap();
    let paths: Vec<&str> = requests.iter().map(|(path, _)| path.as_str()).collect();
    assert!(paths[4].ends_with("getUpdates"), "{paths:?}");
    assert!(paths[5].ends_with("getUpdates"), "{paths:?}");
    assert_eq!(
        paths[6..12]
            .iter()
            .filter(|path| path.ends_with("setMyCommands"))
            .count(),
        6
    );
    assert_eq!(
        paths[12..]
            .iter()
            .filter(|path| path.ends_with("deleteMyCommands"))
            .count(),
        9
    );
}

#[test]
fn controller_workers_complete_all_four_content_paths_and_receive_human_approval() {
    for format in ["short", "article"] {
        for opportunity in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let clock = Arc::new(TestClock::new(fixtures::now()));
            let store = p5::prepared_store(&dir.path().join("state"), format, opportunity);
            let shutdown = Arc::new(AtomicBool::new(false));
            let server = Server::new((0..100).map(|_| Response::Bot(shutdown.clone())).collect());
            let client = server.client(clock.clone());
            let mut controller = p5::controller(
                store,
                format,
                opportunity,
                clock.clone(),
                Arc::new(AtomicUsize::new(0)),
            )
            .with_telegram(client, 12345)
            .unwrap();
            p5::healthy(&mut controller);
            for _ in 0..40 {
                controller.phase6_step(false).unwrap();
                clock.advance(Duration::from_secs(1));
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
            }
            assert!(shutdown.load(Ordering::SeqCst));
            let store = controller.into_store_for_test().unwrap();
            assert_eq!(
                store
                    .read()
                    .query_row("SELECT lifecycle FROM drafts", [], |r| r
                        .get::<_, String>(0))
                    .unwrap(),
                "ready"
            );
            assert_eq!(scalar(&store,"SELECT count(*) FROM review_actions WHERE actor='telegram:12345' AND action='approve'"),1);
            assert_eq!(
                scalar(
                    &store,
                    "SELECT count(*) FROM attempts WHERE operation='model'"
                ),
                1
            );
            assert_eq!(scalar(&store,"SELECT count(*) FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.package_purpose='review' AND p.state!='sent'"),0);
            reqwest::blocking::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .post(format!("{}/stop", server.base))
                .json(&json!({}))
                .send()
                .unwrap();
            server.handle.join().unwrap();
        }
    }
}

fn approval_update(store: &Store) -> Value {
    let (payload, message): (String, i64) = store
        .read()
        .query_row(
            "SELECT payload,telegram_message_id FROM outbox_parts WHERE purpose='controls'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    json!({"update_id":55,"message":{"from":{"id":12345,"is_bot":false},"chat":{"id":12345,"type":"private"},"text":"approve","reply_to_message":{"from":{"id":99,"is_bot":true},"message_id":message,"text":payload}}})
}

#[test]
fn telegram_crash_child_checkpoint() {
    let Ok(case) = std::env::var("SQ_ALPHA_PHASE6_CRASH") else {
        return;
    };
    let path = std::path::PathBuf::from(std::env::var("SQ_ALPHA_PHASE6_STATE").unwrap());
    let (mut store, clock) = ready_at(&path, "short");
    let client = TelegramClient::loopback(
        &settings(),
        secrets(),
        clock,
        std::env::var("SQ_ALPHA_PHASE6_LOOPBACK").unwrap(),
    );
    configure(&mut store, &client);
    run_send(&mut store, &client, now());
    if case.starts_with("send_") {
        store.pause = Some((
            if case == "send_intent" {
                "send_started"
            } else {
                "send_result"
            },
            case != "send_before_result",
        ));
        let task = store
            .reserve_send(&client.destination(), now() + 1000)
            .unwrap()
            .unwrap();
        let result = client.send(&task.payload);
        store
            .finish_send(
                &SendEvent {
                    task,
                    result,
                    panicked: false,
                },
                now() + 1000,
            )
            .unwrap();
    } else {
        run_send(&mut store, &client, now() + 1000);
        run_send(&mut store, &client, now() + 2000);
        let batch = UpdateBatch {
            updates: vec![approval_update(&store)],
        };
        let inbox = case.starts_with("inbox_");
        store.pause = Some((
            if inbox {
                "telegram_batch_stored"
            } else {
                "telegram_inbox_handled"
            },
            case.ends_with("after"),
        ));
        store.telegram_batch(99, &batch, now() + 3000).unwrap();
        store
            .process_telegram(Some(12345), Some(12345), now() + 3000, 100, 20)
            .unwrap();
    }
    panic!("crash checkpoint was not reached");
}

#[test]
fn real_process_kills_preserve_send_certainty_and_inbox_effect_boundaries() {
    use std::process::{Command as Process, Stdio};
    for case in [
        "send_intent",
        "send_before_result",
        "send_after_result",
        "inbox_before",
        "inbox_after",
        "review_before",
        "review_after",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let requests = if case == "send_intent" {
            1
        } else if case.starts_with("send_") {
            2
        } else {
            3
        };
        let server = Server::new((0..requests).map(|_| Response::Message).collect());
        let mut child = Process::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "telegram::tests::telegram_crash_child_checkpoint",
                "--nocapture",
            ])
            .env("SQ_ALPHA_PHASE6_CRASH", case)
            .env("SQ_ALPHA_PHASE6_STATE", &path)
            .env("SQ_ALPHA_PHASE6_LOOPBACK", &server.base)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (ready, wait) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if line.unwrap() == "checkpoint" {
                    let _ = ready.send(());
                    return;
                }
            }
        });
        let checkpoint = wait.recv_timeout(Duration::from_secs(15));
        child.kill().unwrap();
        child.wait().unwrap();
        reader.join().unwrap();
        assert!(checkpoint.is_ok(), "checkpoint missing: {case}");
        server.handle.join().unwrap();
        let mut store = Store::open(&path, now() + 4000).unwrap();
        recovery::reconcile(&mut store, now() + 4000).unwrap();
        assert_eq!(
            store
                .read()
                .query_row("SELECT state FROM outbox_parts WHERE sequence=0", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "sent"
        );
        if case.starts_with("send_") {
            let state: String = store
                .read()
                .query_row("SELECT state FROM outbox_parts WHERE sequence=1", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(
                state,
                if case == "send_after_result" {
                    "sent"
                } else {
                    "uncertain"
                }
            );
            if state == "uncertain" {
                assert!(store
                    .reserve_send(&secrets().fingerprint(), now() + 4000)
                    .unwrap()
                    .is_none());
            }
            assert_eq!(
                scalar(
                    &store,
                    "SELECT count(*) FROM attempts WHERE operation='send'"
                ),
                2
            );
        } else {
            if case == "inbox_before" {
                assert_eq!(scalar(&store, "SELECT count(*) FROM telegram_inbox"), 0);
            }
            if case == "review_after" {
                assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 1);
            }
            store
                .telegram_batch(
                    99,
                    &UpdateBatch {
                        updates: vec![approval_update(&store)],
                    },
                    now() + 4000,
                )
                .unwrap();
            store
                .process_telegram(Some(12345), Some(12345), now() + 4000, 100, 20)
                .unwrap();
            assert_eq!(scalar(&store, "SELECT count(*) FROM telegram_inbox"), 1);
            assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 1);
            assert_eq!(
                store
                    .read()
                    .query_row("SELECT lifecycle FROM drafts", [], |r| r
                        .get::<_, String>(0))
                    .unwrap(),
                "ready"
            );
        }
    }
}

#[test]
fn late_send_result_stays_with_superseded_revision_and_cannot_approve_new_copy() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![Response::Message, Response::Message]);
    let client = server.client(clock);
    configure(&mut store, &client);
    run_send(&mut store, &client, now());
    let task = store
        .reserve_send(&client.destination(), now() + 1000)
        .unwrap()
        .unwrap();
    let result = client.send(&task.payload);
    let copy: String = store
        .read()
        .query_row(
            "SELECT copy FROM short_revisions WHERE revision=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // W5: an edit racing an in-flight send is gate-rejected in
    // apply (draft is awaiting_delivery, not awaiting_review), so
    // the late send result lands on the still-current revision
    // instead of a superseded one.
    let edit = action(
        &mut store,
        &Action::Edit {
            text: copy.replace("pelan-pelan", "dengan tenang"),
        },
        1,
        "edit-racing-send",
    );
    assert_eq!(edit["status"], "rejected");
    assert_eq!(edit["reason"], "NOT_AWAITING_REVIEW");
    store
        .finish_send(
            &SendEvent {
                task,
                result,
                panicked: false,
            },
            now() + 1000,
        )
        .unwrap();
    assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 1);
    assert_eq!(scalar(&store,"SELECT count(*) FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.revision=1 AND p.purpose='controls' AND p.state='canceled'"),0);
    assert_eq!(
        action(&mut store, &Action::Approve, 1, "old-approval")["status"],
        "rejected"
    );
    assert_eq!(scalar(&store,"SELECT count(*) FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.revision=1 AND p.state='sent'"),2);
    server.handle.join().unwrap();
}

#[test]
fn expiry_after_partial_delivery_cancels_final_controls_and_records_status_correction() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![Response::Message, Response::Message]);
    let client = server.client(clock);
    configure(&mut store, &client);
    run_send(&mut store, &client, now());
    run_send(&mut store, &client, now() + 1000);
    let expires = scalar(
        &store,
        "SELECT expires_at FROM outbox_deliveries WHERE package_purpose='review'",
    );
    store.expire_telegram_deliveries(expires + 1).unwrap();
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE purpose='controls' AND state='canceled'"
        ),
        1
    );
    assert_eq!(scalar(&store,"SELECT count(*) FROM outbox_deliveries WHERE package_purpose='review' AND state='expired'"),1);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_deliveries WHERE package_purpose='status'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE state='sent'"
        ),
        2
    );
    assert_eq!(
        action(&mut store, &Action::Approve, 1, "incomplete")["status"],
        "rejected"
    );
    server.handle.join().unwrap();
}

#[test]
fn human_edit_revision_report_outbox_and_audit_commit_together() {
    for fault in [CommitFault::Before, CommitFault::After] {
        let (_dir, mut store, _clock) = ready_store("short");
        awaiting_review(&store);
        let copy: String = store
            .read()
            .query_row("SELECT copy FROM short_revisions", [], |r| r.get(0))
            .unwrap();
        let action = Action::Edit {
            text: copy.replace("pelan-pelan", "dengan tenang"),
        };
        let ns: String = store
            .read()
            .query_row("SELECT review_namespace FROM service_state", [], |r| {
                r.get(0)
            })
            .unwrap();
        store.fault = fault;
        let result = store.write(now(), "test_edit_atomicity", None, json!({}), |tx| {
            review::apply(
                tx,
                &ReviewRequest {
                    namespace: &ns,
                    draft: 1,
                    revision: 1,
                    action: &action,
                    request_id: "atomic-edit",
                    actor: "cli",
                    job_cap: 100,
                    draft_cap: 20,
                    now: now(),
                },
            )
        });
        assert!(result.is_err());
        store.fault = CommitFault::None;
        let committed = i64::from(matches!(fault, CommitFault::After));
        for query in [
            "SELECT count(*) FROM human_submissions",
            "SELECT count(*) FROM review_actions",
            "SELECT count(*) FROM short_revisions WHERE author_kind='human'",
            "SELECT count(*) FROM validation_reports WHERE submission_id IS NOT NULL",
            "SELECT count(*) FROM outbox_deliveries WHERE revision=2",
            "SELECT count(*) FROM audit_events WHERE event_type='human_review'",
        ] {
            assert_eq!(scalar(&store, query), committed);
        }
        assert_eq!(
            scalar(&store, "SELECT current_revision FROM drafts"),
            1 + committed
        );
    }
}

#[test]
fn changing_destination_requires_explicit_new_delivery_and_preserves_sent_parts() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![Response::Message]);
    let client = server.client(clock);
    configure(&mut store, &client);
    run_send(&mut store, &client, now());
    server.handle.join().unwrap();
    store
        .telegram_setup(
            &Identity {
                bot_id: 99,
                destination: "new-synthetic-destination".into(),
            },
            now() + 1000,
        )
        .unwrap();
    assert!(store
        .reserve_send("new-synthetic-destination", now() + 1000)
        .unwrap()
        .is_none());
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_deliveries WHERE state='blocked_destination'"
        ),
        1
    );
    let result = store
        .write(now() + 1000, "test_retarget", None, json!({}), |tx| {
            review::resend(tx, 2, "cli", now() + 1000)
        })
        .unwrap();
    assert_eq!(result["status"], "applied");
    assert_eq!(scalar(&store, "SELECT count(*) FROM outbox_deliveries"), 2);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE id=1 AND state='sent'"
        ),
        1
    );
    assert_eq!(scalar(&store,"SELECT count(*) FROM outbox_deliveries WHERE destination_fingerprint='new-synthetic-destination'"),1);
}

#[test]
fn identical_regeneration_is_deduplicated_without_replaying_delivered_copy() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![
        Response::Message,
        Response::Message,
        Response::Message,
    ]);
    let client = server.client(clock.clone());
    configure(&mut store, &client);
    for i in 0..3 {
        run_send(&mut store, &client, now() + i * 1000);
    }
    server.handle.join().unwrap();
    assert_eq!(
        action(&mut store, &Action::Regenerate, 1, "regenerate-identical")["status"],
        "applied"
    );
    clock.advance(Duration::from_secs(6));
    let mut c = p5::controller(store, "short", true, clock, Arc::new(AtomicUsize::new(0)));
    p5::healthy(&mut c);
    for _ in 0..8 {
        p5::step(&mut c);
        if c.store.job(2).unwrap().stage == "deduplicated" {
            break;
        }
    }
    assert_eq!(c.store.job(2).unwrap().stage, "deduplicated");
    let store = p5::into_store(c);
    assert_eq!(scalar(&store, "SELECT count(*) FROM drafts"), 1);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_deliveries WHERE package_purpose='review'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM review_actions WHERE action='approve'"
        ),
        0
    );
}

#[test]
fn clock_uncertainty_blocks_freshness_assertions_without_losing_human_dispositions() {
    let (_dir, mut store, _clock) = ready_store("short");
    awaiting_review(&store);
    let copy: String = store
        .read()
        .query_row("SELECT copy FROM short_revisions", [], |r| r.get(0))
        .unwrap();
    store
        .read()
        .execute("UPDATE service_state SET clock_blocked=1", [])
        .unwrap();
    let edit = action(&mut store, &Action::Edit { text: copy }, 1, "clock-edit");
    assert_eq!(edit["reason"], "VALIDATION_FAILED");
    assert!(edit["report"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["rule_id"] == "SP-CURRENT"));
    assert_eq!(scalar(&store, "SELECT current_revision FROM drafts"), 1);
    assert_eq!(
        action(&mut store, &Action::Regenerate, 1, "clock-regenerate")["reason"],
        "CLOCK_BLOCKED"
    );
    let expires = scalar(&store, "SELECT expires_at FROM outbox_deliveries");
    store
        .expire_telegram_deliveries(expires + 86400000)
        .unwrap();
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE state='pending'"
        ),
        3
    );
    assert_eq!(
        action(
            &mut store,
            &Action::Reject {
                reason: "Human rejects the wording.".into()
            },
            1,
            "clock-reject"
        )["state"],
        "rejected"
    );
}

#[test]
fn replayed_older_batch_keeps_active_offset_but_idle_reset_can_adopt_lower_ids() {
    let (_dir, mut store, clock) = ready_store("short");
    let server = Server::new(vec![]);
    let client = server.client(clock);
    configure(&mut store, &client);
    store
        .telegram_batch(
            99,
            &UpdateBatch {
                updates: vec![json!({"update_id":10}), json!({"update_id":30})],
            },
            now(),
        )
        .unwrap();
    store
        .telegram_batch(
            99,
            &UpdateBatch {
                updates: vec![json!({"update_id":10})],
            },
            now() + 1000,
        )
        .unwrap();
    assert_eq!(store.telegram_cursor(now() + 1000).unwrap(), Some(31));
    assert_eq!(scalar(&store, "SELECT count(*) FROM telegram_inbox"), 2);
    server.handle.join().unwrap();
}
