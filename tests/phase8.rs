//! Phase 8 integration proofs use on-disk stores, loopback HTTP, and a fake clock.
//!
//! Phase 5/6 already exercise generation commits and send/inbox/review crash
//! checkpoints. This target adds comparisons of approved bytes and persisted
//! evidence, and follows failures through restart instead of repeating those kills.

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use x_alpha::{
    app::{controller::Controller, recovery},
    clock::{Clock, TestClock},
    config::{Settings, DEFAULT_SETTINGS},
    domain::{
        draft::{CurrentnessStage, ValidationContext},
        evidence::{EvidenceData, EvidenceSnapshot},
        ids::content_hash,
    },
    editorial::{article, short},
    providers::*,
    sources::{facts, market, opportunities},
    storage::{
        repository::{self, Command},
        sqlite::{self, Store},
    },
    telegram::{client as telegram_client, deliver::SendEvent, package},
};

// These private helpers are included only in this test target. Their original
// contract tests remain discoverable; no production visibility changes are needed.
use x_alpha::{clock, domain, providers, retry, sources};
// The HTTP client also needs its crate-private token carrier. Substitute only
// that carrier with fixed synthetic values; retain the real client implementation
// and obtain its destination fingerprint from the public configuration contract.
mod config {
    pub use x_alpha::config::Settings;

    #[derive(Clone)]
    pub struct TestToken;
    impl TestToken {
        pub fn expose(&self) -> &str {
            "TEST_TOKEN"
        }
    }

    #[derive(Clone)]
    pub struct TelegramSecrets {
        pub token: TestToken,
        pub chat: i64,
        fingerprint: String,
    }
    impl TelegramSecrets {
        pub fn synthetic() -> Self {
            // Absent on purpose: this fixture path must not exist, so
            // `load_with` always takes the synthetic fallback below.
            // Resolve it under the portable test tmp base instead of the
            // old dev-VM-only `/home/hatch/workspace/x-build/tmp-b` path.
            let secrets = x_alpha::config::TelegramSecrets::load_with(
                &super::test_tmp_base().join("absent-phase8.fixture"),
                |name| {
                    Some(if name == "TELEGRAM_CHAT_ID" {
                        super::CHAT.to_string().into()
                    } else {
                        "TEST_TOKEN".into()
                    })
                },
            )
            .unwrap();
            Self {
                token: TestToken,
                chat: super::CHAT,
                fingerprint: secrets.fingerprint(),
            }
        }
        pub fn fingerprint(&self) -> String {
            self.fingerprint.clone()
        }
    }
}
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../src/editorial/fixtures.rs"]
pub(crate) mod fixtures;
mod editorial {
    pub(crate) use crate::fixtures;
}
#[rustfmt::skip]
#[path = "../src/providers/tests.rs"]
mod provider_fakes;
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../src/sources/binance.rs"]
mod loopback_binance;
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../src/telegram/client.rs"]
mod loopback_telegram;

const CHAT: i64 = 12345;
const BOT: i64 = 99;

fn now() -> i64 {
    fixtures::now().timestamp_millis()
}

fn settings() -> Settings {
    let mut value = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
    value.market.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    value
}

fn test_tmp_base() -> std::path::PathBuf {
    let base = std::env::var("X_ALPHA_TEST_TMP")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
    let dir = base.join("tmp-phase8");
    if std::fs::create_dir_all(&dir).is_ok() {
        return dir;
    }
    std::env::temp_dir()
}

fn temporary_store() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("phase8-")
        .tempdir_in(test_tmp_base())
        .unwrap()
}

fn scalar(store: &Store, sql: &str) -> i64 {
    store.read().query_row(sql, [], |r| r.get(0)).unwrap()
}

fn text(store: &Store, sql: &str) -> String {
    store.read().query_row(sql, [], |r| r.get(0)).unwrap()
}

fn ticker_body() -> Value {
    let tickers: Vec<_> = [("BTCUSDT", "97000.1200"), ("ETHUSDT", "3000.0100")]
        .into_iter()
        .map(|(symbol, price)| {
            json!({"symbol":symbol,"lastPrice":price,"priceChangePercent":"-1.2500",
                "volume":"200.000","quoteVolume":"12000000.0000","openTime":now()-86400000,
                "closeTime":now(),"highPrice":"100000","lowPrice":"1000","openPrice":"5000","count":200})
        })
        .collect();
    json!(tickers)
}

#[derive(Clone, Debug)]
struct Request {
    target: String,
    body: Value,
}

enum Reply {
    Json(u16, Value),
    Raw(u16, String),
    Message,
    Truncated,
    Drop,
}

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<Request>>>,
    handle: JoinHandle<()>,
}

impl Server {
    fn new(script: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let handle = thread::spawn(move || {
            for (index, reply) in script.into_iter().enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let target = line.split_whitespace().nth(1).unwrap().to_owned();
                let mut length = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse::<usize>().unwrap();
                        }
                    }
                }
                assert!(length <= 2097152);
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let body = if bytes.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&bytes).unwrap()
                };
                captured.lock().unwrap().push(Request {
                    target,
                    body: body.clone(),
                });
                let (status, raw) = match reply {
                    Reply::Json(status, body) => (status, body.to_string()),
                    Reply::Raw(status, body) => (status, body),
                    Reply::Message => (
                        200,
                        json!({"ok":true,"result":{
                            "message_id":body["message_id"].as_i64().unwrap_or(100+index as i64),"date":fixtures::now().timestamp(),
                            "chat":{"id":CHAT},"text":body["text"]}}).to_string(),
                    ),
                    Reply::Truncated => {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{\"ok\":true,").unwrap();
                        continue;
                    }
                    Reply::Drop => continue,
                };
                write!(socket, "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{raw}", raw.len()).unwrap();
            }
        });
        Self {
            base,
            requests,
            handle,
        }
    }

    fn market(&self, clock: Arc<TestClock>) -> Box<dyn market::MarketSource> {
        Box::new(loopback_binance::Binance::loopback(
            clock,
            &format!("{}/api/v3/ticker/24hr", self.base),
        ))
    }

    fn telegram(&self, clock: Arc<TestClock>) -> loopback_telegram::TelegramClient {
        let secrets = config::TelegramSecrets::synthetic();
        loopback_telegram::TelegramClient::loopback(&settings(), secrets, clock, self.base.clone())
    }

    fn finish(self) -> Vec<Request> {
        self.handle.join().unwrap();
        Arc::try_unwrap(self.requests)
            .unwrap()
            .into_inner()
            .unwrap()
    }
}

fn telegram_error(error: loopback_telegram::TelegramError) -> telegram_client::TelegramError {
    telegram_client::TelegramError {
        code: error.code,
        failure: error.failure,
        http_status: error.http_status,
        retry_after_invalid: error.retry_after_invalid,
        body_complete: error.body_complete,
        bytes_observed: error.bytes_observed,
        raw: error.raw,
    }
}

fn send_one(store: &mut Store, client: &loopback_telegram::TelegramClient, at: i64) -> i64 {
    let task = store
        .reserve_send(&client.destination(), at)
        .unwrap()
        .unwrap();
    let part = task.part;
    let result = task
        .edit
        .map_or_else(
            || client.send(&task.payload),
            |message| client.edit(&task.payload, message),
        )
        .map(|sent| telegram_client::SentMessage {
            message_id: sent.message_id,
            date: sent.date,
            payload_hash: sent.payload_hash,
        })
        .map_err(telegram_error);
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
    part
}

// The original fakes deliberately report unknown quota. Give the controller an
// explicit synthetic free-account contract while delegating completions unchanged.
struct ReadyProvider {
    inner: Box<dyn ModelProvider>,
    calls: Arc<AtomicUsize>,
}

impl ModelProvider for ReadyProvider {
    fn identity(&self) -> ProviderIdentity {
        self.inner.identity()
    }
    fn capabilities(&mut self, model: &str) -> Result<ProviderCapabilities, ProviderError> {
        self.inner.capabilities(model)
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        let mut quota = QuotaStatus::unknown();
        quota.fresh = true;
        quota.support = Support::Supported;
        quota.free_eligibility = FreeEligibility::Eligible;
        quota.credit_balance = Some(rust_decimal::Decimal::ZERO);
        quota.free_proof = FreeProof::ZeroCreditBalance;
        quota.requests_per_minute = Some(30);
        quota.concurrent_requests = Some(1);
        quota.daily_requests = Some(100);
        quota.requests_used_today = Some(0);
        quota.max_output_tokens = Some(8192);
        Ok(quota)
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.complete(request).map_err(|mut error| {
            // ScriptedProvider's generic fallback classifies every transport code
            // as timeout. Pin each injected failure's neutral transport contract.
            match error.code {
                ProviderCode::Transport => {
                    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                    let address = listener.local_addr().unwrap();
                    drop(listener);
                    let refused = reqwest::blocking::Client::builder()
                        .no_proxy()
                        .retry(reqwest::retry::never())
                        .timeout(Duration::from_secs(1))
                        .build()
                        .unwrap()
                        .post(format!("http://{address}/chat/completions"))
                        .send()
                        .unwrap_err();
                    assert!(refused.is_connect());
                    error.category = ProviderCategory::Transport;
                    error.diagnostic =
                        PrivateBytes::new(b"Connection refused at loopback fixture.".to_vec());
                }
                ProviderCode::TransientService => {
                    let server = Server::new(vec![Reply::Json(
                        503,
                        json!({"error":{"code":"synthetic_service_unavailable"}}),
                    )]);
                    let response = reqwest::blocking::Client::builder()
                        .no_proxy()
                        .retry(reqwest::retry::never())
                        .timeout(Duration::from_secs(1))
                        .build()
                        .unwrap()
                        .post(format!("{}/chat/completions", server.base))
                        .json(&json!({"model":request.selected_model}))
                        .send()
                        .unwrap();
                    assert_eq!(response.status().as_u16(), 503);
                    assert_eq!(server.finish().len(), 1);
                    error.category = ProviderCategory::TransientService;
                    error.http_status = Some(503);
                    error.certainty = DeliveryCertainty::ResponseReceived;
                }
                _ => {}
            }
            error
        })
    }
}

fn plan(format: &str, opportunity: bool) -> String {
    if format == "short" {
        serde_json::to_string(&fixtures::short_plan(&fixtures::short_brief(opportunity))).unwrap()
    } else {
        serde_json::to_string(&fixtures::article_plan(&fixtures::article_brief(
            opportunity,
        )))
        .unwrap()
    }
}

fn provider(
    format: &str,
    opportunity: bool,
    scripted: bool,
    calls: Arc<AtomicUsize>,
) -> Box<dyn ModelProvider> {
    let content = plan(format, opportunity);
    let inner: Box<dyn ModelProvider> = if scripted {
        Box::new(provider_fakes::ScriptedProvider {
            outcomes: [Ok(content)].into(),
        })
    } else {
        Box::new(provider_fakes::InMemoryProvider {
            replies: BTreeMap::from([(
                if format == "short" {
                    "ShortPlan"
                } else {
                    "ArticlePlan"
                }
                .into(),
                content,
            )]),
        })
    };
    Box::new(ReadyProvider { inner, calls })
}

fn prepared(path: &Path, format: &str, opportunity: bool) -> Store {
    let mut store = Store::open(path, now()).unwrap();
    if opportunity {
        let mut catalog = fixtures::opportunity_json();
        catalog["opportunities"][0]["supply"] = json!("1500");
        catalog["opportunities"][0]["deadline"] = json!("2026-12-07T18:00:00Z");
        repository::enqueue(
            path,
            "import",
            &Command::Import {
                raw: catalog.to_string(),
            },
            now(),
        )
        .unwrap();
    }
    repository::enqueue(
        path,
        "draft",
        &Command::Draft {
            format: format.into(),
            lane: if opportunity { "opportunity" } else { "market" }.into(),
            opportunity: opportunity.then(|| "sample".into()),
        },
        now(),
    )
    .unwrap();
    store.process_commands(now(), 100, 20).unwrap();
    store
}

struct Driver {
    controller: Controller,
    clock: Arc<TestClock>,
    shutdown: Arc<AtomicBool>,
}

impl Driver {
    fn new(
        store: Store,
        clock: Arc<TestClock>,
        source: Box<dyn market::MarketSource>,
        provider: Option<Box<dyn ModelProvider>>,
    ) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let controller = Controller::new(
            store,
            settings(),
            clock.clone(),
            source,
            provider,
            shutdown.clone(),
        )
        .unwrap();
        Self {
            controller,
            clock,
            shutdown,
        }
    }

    fn until(&mut self, condition: impl Fn(&Store) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let turn = self.controller.turn(true).unwrap();
            if condition(&self.controller.store) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Controller did not reach the expected durable state."
            );
            if !turn.in_flight && !turn.progress {
                self.clock.advance(Duration::from_secs(10));
            }
            thread::yield_now();
        }
    }

    fn close(self) -> Store {
        let path = self.controller.store.directory().to_path_buf();
        self.shutdown.store(true, Ordering::SeqCst);
        self.controller.run(true).unwrap();
        Store::open(&path, self.clock.now_utc().timestamp_millis()).unwrap()
    }
}

fn revision_copy(store: &Store, format: &str) -> String {
    text(
        store,
        &format!("SELECT copy FROM {format}_revisions WHERE draft_id=1 AND revision=1"),
    )
}

fn setup(store: &mut Store, client: &loopback_telegram::TelegramClient, at: i64) {
    let identity = client.setup().unwrap();
    store
        .telegram_setup(
            &telegram_client::Identity {
                bot_id: identity.bot_id,
                destination: identity.destination,
            },
            at,
        )
        .unwrap();
}

fn setup_script() -> Vec<Reply> {
    vec![
        Reply::Json(200, json!({"ok":true,"result":{"id":BOT,"is_bot":true}})),
        Reply::Json(
            200,
            json!({"ok":true,"result":{"id":CHAT,"type":"private"}}),
        ),
        Reply::Json(200, json!({"ok":true,"result":{"url":""}})),
        // setMyCommands x6 + deleteMyCommands x9: setup asserts
        // the bot menu after the checks, in default +
        // all_private_chats scopes, each in none/id/en languages,
        // then deletes stale group/administrator/chat lists (W7).
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
        Reply::Json(200, json!({"ok":true,"result":true})),
    ]
}

fn approval(store: &Store, update: i64) -> Value {
    let (payload, message): (String, i64) = store.read().query_row(
        "SELECT p.payload,p.telegram_message_id FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.package_purpose='review' AND p.purpose='controls'",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();
    json!({"update_id":update,"message":{"from":{"id":CHAT,"is_bot":false},
        "chat":{"id":CHAT,"type":"private"},"text":"approve",
        "reply_to_message":{"from":{"id":BOT,"is_bot":true},"message_id":message,"text":payload}}})
}

fn receive(store: &mut Store, client: &loopback_telegram::TelegramClient, at: i64) {
    let offset = store.telegram_cursor(at).unwrap();
    let batch = client.poll(offset, true).unwrap();
    store
        .telegram_batch(
            BOT,
            &telegram_client::UpdateBatch {
                updates: batch.updates,
            },
            at,
        )
        .unwrap();
    store
        .process_telegram(Some(CHAT), Some(CHAT), at, 100, 20)
        .unwrap();
}

fn end_to_end(format: &str, opportunity: bool) {
    let mut equivalent = Vec::new();
    for scripted in [false, true] {
        let directory = temporary_store();
        let path = directory.path().join("state");
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let market = Server::new(if opportunity {
            vec![]
        } else {
            vec![Reply::Json(200, ticker_body())]
        });
        let calls = Arc::new(AtomicUsize::new(0));
        let mut driver = Driver::new(
            prepared(&path, format, opportunity),
            clock.clone(),
            market.market(clock.clone()),
            Some(provider(format, opportunity, scripted, calls.clone())),
        );
        driver.until(|s| s.job(1).unwrap().stage == "complete");
        let mut store = driver.close();
        let copy = revision_copy(&store, format);
        verify_revision(&store, format, &clock, CurrentnessStage::Generation);
        let hash = content_hash(copy.as_bytes());
        let count = scalar(&store, "SELECT count(*) FROM outbox_parts") as usize;
        let mut script = setup_script();
        script.extend((0..count).map(|_| Reply::Message));
        let telegram = Server::new(script);
        let client = telegram.telegram(clock.clone());
        let at = clock.now_utc().timestamp_millis();
        setup(&mut store, &client, at);
        assert_eq!(
            text(&store, "SELECT lifecycle FROM drafts"),
            "awaiting_delivery"
        );
        for i in 0..count {
            if i > 0 {
                clock.advance(Duration::from_secs(1));
            }
            send_one(&mut store, &client, clock.now_utc().timestamp_millis());
        }
        assert_eq!(
            text(&store, "SELECT lifecycle FROM drafts"),
            "awaiting_review"
        );
        assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions"), 0);
        let requests = telegram.finish();
        let sent: Vec<_> = requests
            .iter()
            .filter(|r| r.target.ends_with("/sendMessage"))
            .collect();
        assert_eq!(sent.len(), count);
        let ranges: Vec<(String, usize, usize, String)> = store.read().prepare(
            "SELECT payload,body_start,body_end,payload_hash FROM outbox_parts WHERE purpose='copy' ORDER BY sequence",
        ).unwrap().query_map([], |r| Ok((r.get(0)?,r.get::<_,u32>(1)? as usize,r.get::<_,u32>(2)? as usize,r.get(3)?))).unwrap().collect::<Result<_,_>>().unwrap();
        let mut received_copy = String::new();
        let mut next = 0;
        for (payload, start, end, payload_hash) in ranges {
            assert_eq!(start, next);
            assert_eq!(content_hash(payload.as_bytes()), payload_hash);
            let wire = sent
                .iter()
                .find(|r| r.body["text"].as_str() == Some(payload.as_str()))
                .unwrap();
            assert!(wire.body.get("parse_mode").is_none());
            assert!(package::bounded(&payload));
            let (_, body) = wire.body["text"]
                .as_str()
                .unwrap()
                .split_once('\n')
                .unwrap();
            assert_eq!(body.as_bytes(), &copy.as_bytes()[start..end]);
            received_copy.push_str(body);
            next = end;
        }
        assert_eq!(next, copy.len());
        assert_eq!(received_copy.as_bytes(), copy.as_bytes());
        let controls = sent.last().unwrap().body["text"].as_str().unwrap();
        assert!(controls.contains(&hash));
        for check in domain::draft::ReviewChecklist::default().checks {
            assert!(controls.contains(check.assertion));
        }
        let poll = Server::new(vec![Reply::Json(
            200,
            json!({"ok":true,"result":[approval(&store,70)]}),
        )]);
        clock.advance(Duration::from_secs(1));
        receive(
            &mut store,
            &poll.telegram(clock.clone()),
            clock.now_utc().timestamp_millis(),
        );
        poll.finish();
        assert_eq!(text(&store, "SELECT lifecycle FROM drafts"), "ready");
        verify_revision(&store, format, &clock, CurrentnessStage::Ready);
        assert_eq!(
            revision_copy(&store, format).as_bytes(),
            received_copy.as_bytes()
        );
        assert_eq!(scalar(&store, "SELECT count(*) FROM review_actions WHERE action='approve' AND actor='telegram:12345'"), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            scalar(
                &store,
                "SELECT count(*) FROM attempts WHERE operation='model'"
            ),
            1
        );
        sqlite::integrity(store.read()).unwrap();
        let market_requests = market.finish();
        assert_eq!(market_requests.len(), usize::from(!opportunity));
        equivalent.push(copy);
    }
    assert_eq!(equivalent[0], equivalent[1]);
}

#[test]
fn market_short_approval_preserves_validated_bytes_with_both_providers() {
    end_to_end("short", false);
}

#[test]
fn market_article_approval_preserves_validated_bytes_with_both_providers() {
    end_to_end("article", false);
}

#[test]
fn opportunity_short_approval_preserves_validated_bytes_with_both_providers() {
    end_to_end("short", true);
}

#[test]
fn opportunity_article_approval_preserves_validated_bytes_with_both_providers() {
    end_to_end("article", true);
}

fn scripted_provider(
    outcomes: Vec<Result<String, ProviderCode>>,
    calls: Arc<AtomicUsize>,
) -> Box<dyn ModelProvider> {
    Box::new(ReadyProvider {
        inner: Box::new(provider_fakes::ScriptedProvider {
            outcomes: outcomes.into(),
        }),
        calls,
    })
}

fn generated(
    format: &str,
    opportunity: bool,
) -> (tempfile::TempDir, Store, Arc<TestClock>, Arc<AtomicUsize>) {
    let directory = temporary_store();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let server = Server::new(if opportunity {
        vec![]
    } else {
        vec![Reply::Json(200, ticker_body())]
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let mut driver = Driver::new(
        prepared(&directory.path().join("state"), format, opportunity),
        clock.clone(),
        server.market(clock.clone()),
        Some(provider(format, opportunity, true, calls.clone())),
    );
    driver.until(|s| s.job(1).unwrap().stage == "complete");
    let store = driver.close();
    server.finish();
    (directory, store, clock, calls)
}

fn unapproved(store: &Store) {
    assert_eq!(
        scalar(
            store,
            "SELECT count(*) FROM review_actions WHERE action='approve'"
        ),
        0
    );
    assert_eq!(
        scalar(
            store,
            "SELECT count(*) FROM drafts WHERE lifecycle IN('ready','shared_reported')"
        ),
        0
    );
}

fn no_draft(store: &Store) {
    for table in [
        "drafts",
        "short_revisions",
        "article_revisions",
        "outbox_deliveries",
        "outbox_parts",
    ] {
        assert_eq!(
            scalar(store, &format!("SELECT count(*) FROM {table}")),
            0,
            "{table}"
        );
    }
    unapproved(store);
}

fn restart(store: Store, at: i64) -> Store {
    let path = store.directory().to_path_buf();
    drop(store);
    let mut store = Store::open(&path, at).unwrap();
    recovery::reconcile(&mut store, at).unwrap();
    sqlite::integrity(store.read()).unwrap();
    store
}

fn deliver_pending(store: &mut Store, clock: &Arc<TestClock>, initial_setup: bool) -> Vec<Request> {
    let count = scalar(
        store,
        "SELECT count(*) FROM outbox_parts WHERE state='pending'",
    ) as usize;
    let mut script = if initial_setup {
        setup_script()
    } else {
        vec![]
    };
    script.extend((0..count).map(|_| Reply::Message));
    let server = Server::new(script);
    let client = server.telegram(clock.clone());
    if initial_setup {
        setup(store, &client, clock.now_utc().timestamp_millis());
    }
    for _ in 0..count {
        clock.advance(Duration::from_secs(1));
        send_one(store, &client, clock.now_utc().timestamp_millis());
    }
    let requests = server.finish();
    assert_eq!(
        text(store, "SELECT lifecycle FROM drafts WHERE id=1"),
        "awaiting_review"
    );
    unapproved(store);
    requests
}

fn approve_delivered(store: &mut Store, clock: &Arc<TestClock>) {
    let server = Server::new(vec![Reply::Json(
        200,
        json!({"ok":true,"result":[approval(store,900)]}),
    )]);
    receive(
        store,
        &server.telegram(clock.clone()),
        clock.now_utc().timestamp_millis(),
    );
    server.finish();
    assert_eq!(
        text(store, "SELECT lifecycle FROM drafts WHERE id=1"),
        "ready"
    );
    assert_eq!(
        scalar(
            store,
            "SELECT count(*) FROM review_actions WHERE action='approve'"
        ),
        1
    );
}

fn provider_outage(code: ProviderCode) {
    let directory = temporary_store();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let server = Server::new(vec![]);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut driver = Driver::new(
        prepared(&directory.path().join("state"), "article", true),
        clock.clone(),
        server.market(clock.clone()),
        Some(scripted_provider(vec![Err(code)], calls.clone())),
    );
    driver.until(|s| s.job(1).unwrap().stage == "retry_wait");
    let job = driver.controller.store.job(1).unwrap();
    assert_eq!((job.attempts, job.candidates, job.repairs), (1, 0, 0));
    let snapshot = job.snapshot;
    let due = job.not_before;
    let at = clock.now_utc().timestamp_millis();
    assert!((at + 15000..=at + 18000).contains(&due));
    no_draft(&driver.controller.store);
    let mut poll_script = setup_script();
    poll_script.push(Reply::Json(200, json!({"ok":true,"result":[{"update_id":42,
        "message":{"from":{"id":CHAT,"is_bot":false},"chat":{"id":CHAT,"type":"private"},"text":"approve"}}]})));
    let receiving = Server::new(poll_script);
    let receiver = receiving.telegram(clock.clone());
    setup(&mut driver.controller.store, &receiver, at);
    receive(&mut driver.controller.store, &receiver, at);
    // Setup (getMe/getChat/getWebhookInfo/setMyCommands x6
    // scope/language combinations + deleteMyCommands x9) + one poll.
    assert_eq!(receiving.finish().len(), 19);
    assert_eq!(driver.controller.store.job(1).unwrap().stage, "retry_wait");
    assert_eq!(
        scalar(
            &driver.controller.store,
            "SELECT count(*) FROM telegram_inbox WHERE handled_at IS NOT NULL"
        ),
        1
    );
    no_draft(&driver.controller.store);
    let store = restart(driver.close(), at);
    assert_eq!(store.job(1).unwrap().snapshot, snapshot);
    assert_eq!(store.job(1).unwrap().not_before, due);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='model'"
        ),
        1
    );
    assert!(store
        .received(job.attempt.unwrap())
        .unwrap()
        .content()
        .is_none());
    let mut driver = Driver::new(
        store,
        clock.clone(),
        server.market(clock.clone()),
        Some(provider("article", true, false, calls.clone())),
    );
    clock.advance(Duration::from_millis((due - at - 1) as u64));
    for _ in 0..8 {
        driver.controller.turn(true).unwrap();
        thread::yield_now();
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "No POST may start before the saved retry time."
    );
    clock.advance(Duration::from_millis(1));
    driver.until(|s| s.job(1).unwrap().stage == "complete");
    let mut store = driver.close();
    assert_eq!(store.job(1).unwrap().snapshot, snapshot);
    assert_eq!(store.job(1).unwrap().attempts, 2);
    assert_eq!(scalar(&store, "SELECT count(*) FROM article_revisions"), 1);
    unapproved(&store);
    deliver_pending(&mut store, &clock, true);
    approve_delivered(&mut store, &clock);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='model'"
        ),
        2
    );
    server.finish();
}

#[test]
fn provider_connection_refused_recovers_after_restart_without_refunding_the_attempt() {
    provider_outage(ProviderCode::Transport);
}

#[test]
fn provider_503_recovers_after_restart_without_losing_bound_evidence() {
    provider_outage(ProviderCode::TransientService);
}

#[test]
fn provider_timeout_recovers_after_restart_without_creating_an_empty_draft() {
    provider_outage(ProviderCode::Timeout);
}

fn bad_market(reply: Reply, raw: Vec<u8>) {
    let directory = temporary_store();
    let path = directory.path().join("state");
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let calls = Arc::new(AtomicUsize::new(0));
    let bad = Server::new(vec![reply]);
    let mut driver = Driver::new(
        prepared(&path, "short", false),
        clock.clone(),
        bad.market(clock.clone()),
        Some(provider("short", false, true, calls.clone())),
    );
    driver.until(|s| s.job(1).unwrap().stage == "input_failed");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.controller.store.job(1).unwrap().market_attempts, 1);
    assert!(driver.controller.store.job(1).unwrap().snapshot.is_none());
    let captured: Vec<u8> = driver
        .controller
        .store
        .read()
        .query_row(
            "SELECT raw FROM attempts WHERE operation='market'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(captured, raw);
    no_draft(&driver.controller.store);
    assert_eq!(bad.finish().len(), 1);
    let mut store = restart(driver.close(), clock.now_utc().timestamp_millis());
    assert_eq!(store.job(1).unwrap().stage, "input_failed");
    no_draft(&store);
    // Invalid source data is permanent. Only a deliberate retry after the source
    // has been corrected admits a new job; the rejected acquisition stays intact.
    clock.advance(Duration::from_secs(60));
    repository::enqueue(
        &path,
        "retry-fixed-source",
        &Command::Retry { job: 1 },
        clock.now_utc().timestamp_millis(),
    )
    .unwrap();
    store
        .process_commands(clock.now_utc().timestamp_millis(), 100, 20)
        .unwrap();
    let good = Server::new(vec![Reply::Json(200, ticker_body())]);
    let mut driver = Driver::new(
        store,
        clock.clone(),
        good.market(clock.clone()),
        Some(provider("short", false, false, calls.clone())),
    );
    driver.until(|s| s.job(2).unwrap().stage == "complete");
    let store = driver.close();
    assert_eq!(store.job(1).unwrap().stage, "input_failed");
    assert_eq!(scalar(&store, "SELECT parent_job FROM jobs WHERE id=2"), 1);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='market'"
        ),
        2
    );
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='model'"
        ),
        1
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    unapproved(&store);
    let requests = good.finish();
    let target = reqwest::Url::parse(&format!("http://localhost{}", requests[0].target)).unwrap();
    let query: BTreeMap<_, _> = target.query_pairs().into_owned().collect();
    assert_eq!(query["symbols"], "[\"BTCUSDT\",\"ETHUSDT\"]");
    assert_eq!(query["type"], "FULL");
}

#[test]
fn malformed_binance_payload_requires_a_corrected_source_after_restart() {
    let raw = "[{\"symbol\":";
    bad_market(Reply::Raw(200, raw.into()), raw.as_bytes().to_vec());
}

#[test]
fn missing_binance_pair_cannot_become_zero_valued_evidence_on_restart() {
    let body = json!([ticker_body()[0]]);
    bad_market(
        Reply::Json(200, body.clone()),
        body.to_string().into_bytes(),
    );
}

#[test]
fn stale_binance_close_time_never_reaches_the_provider_or_outbox() {
    let mut body = ticker_body();
    for ticker in body.as_array_mut().unwrap() {
        ticker["openTime"] = json!(now() - 86400000 - 16 * 60000);
        ticker["closeTime"] = json!(now() - 16 * 60000);
    }
    bad_market(
        Reply::Json(200, body.clone()),
        body.to_string().into_bytes(),
    );
}

#[test]
fn malformed_opportunities_file_preserves_the_catalog_and_valid_copy_across_restart() {
    for raw in [
        "{\"schema_version\":1,\"opportunities\":[",
        "{\"schema_version\":1,\"schema_version\":1,\"opportunities\":[]}",
        "{\"schema_version\":999,\"opportunities\":[]}",
        "{\"schema_version\":1,\"opportunities\":null}",
    ] {
        let (directory, mut store, clock, calls) = generated("article", true);
        let file = directory.path().join("opportunities.json");
        std::fs::write(&file, raw).unwrap();
        let bytes = std::fs::read(file).unwrap();
        assert!(opportunities::parse_file(&bytes, clock.now_utc()).is_err());
        let catalog = scalar(&store, "SELECT active_catalog_snapshot FROM service_state");
        let version = text(
            &store,
            "SELECT version_hash FROM opportunities WHERE active=1",
        );
        let copy = revision_copy(&store, "article");
        repository::enqueue(
            store.directory(),
            "broken-import",
            &Command::Import {
                raw: String::from_utf8(bytes).unwrap(),
            },
            clock.now_utc().timestamp_millis(),
        )
        .unwrap();
        store
            .process_commands(clock.now_utc().timestamp_millis(), 100, 20)
            .unwrap();
        assert_eq!(
            text(
                &store,
                "SELECT status FROM command_inbox WHERE request_id='broken-import'"
            ),
            "rejected"
        );
        let mut store = restart(store, clock.now_utc().timestamp_millis());
        assert_eq!(
            scalar(&store, "SELECT active_catalog_snapshot FROM service_state"),
            catalog
        );
        assert_eq!(
            text(
                &store,
                "SELECT version_hash FROM opportunities WHERE active=1"
            ),
            version
        );
        assert_eq!(revision_copy(&store, "article"), copy);
        unapproved(&store);
        deliver_pending(&mut store, &clock, true);
        approve_delivered(&mut store, &clock);
        assert_eq!(revision_copy(&store, "article"), copy);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

fn malformed_plan(format: &str) {
    let directory = temporary_store();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let calls = Arc::new(AtomicUsize::new(0));
    let server = Server::new(vec![]);
    let invalid = "{\"schema_version\":1,\"unfinished\":";
    let mut driver = Driver::new(
        prepared(&directory.path().join("state"), format, true),
        clock.clone(),
        server.market(clock.clone()),
        Some(scripted_provider(vec![Ok(invalid.into())], calls.clone())),
    );
    driver.until(|s| s.job(1).unwrap().stage == "repair_queued");
    let snapshot = driver.controller.store.job(1).unwrap().snapshot;
    no_draft(&driver.controller.store);
    let store = restart(driver.close(), clock.now_utc().timestamp_millis());
    assert_eq!(
        text(
            &store,
            "SELECT candidate FROM attempts WHERE operation='model'"
        ),
        invalid
    );
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM validation_reports WHERE passed=0"
        ),
        1
    );
    let report: Value =
        serde_json::from_str(&text(&store, "SELECT report_json FROM validation_reports")).unwrap();
    let rule = if format == "short" {
        "SP-SCHEMA"
    } else {
        "AR-SCHEMA"
    };
    assert!(report["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["rule_id"] == rule));
    let mut driver = Driver::new(
        store,
        clock.clone(),
        server.market(clock.clone()),
        Some(provider(format, true, true, calls.clone())),
    );
    driver.until(|s| s.job(1).unwrap().stage == "complete");
    let mut store = driver.close();
    let job = store.job(1).unwrap();
    assert_eq!((job.attempts, job.candidates, job.repairs), (2, 2, 1));
    assert_eq!(job.snapshot, snapshot);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM validation_reports WHERE passed=0"
        ),
        1
    );
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM validation_reports WHERE passed=1"
        ),
        1
    );
    assert_eq!(
        text(
            &store,
            "SELECT candidate FROM attempts WHERE operation='model' ORDER BY id LIMIT 1"
        ),
        invalid
    );
    deliver_pending(&mut store, &clock, true);
    approve_delivered(&mut store, &clock);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    server.finish();
}

#[test]
fn unparseable_short_plan_is_retained_and_repaired_once_after_restart() {
    malformed_plan("short");
}

#[test]
fn unparseable_article_plan_is_retained_and_repaired_once_after_restart() {
    malformed_plan("article");
}

fn found_update(store: &Store, part: i64, update: i64) -> Value {
    let payload: String = store
        .read()
        .query_row(
            "SELECT payload FROM outbox_parts WHERE id=?1",
            [part],
            |r| r.get(0),
        )
        .unwrap();
    json!({"update_id":update,"message":{"from":{"id":CHAT,"is_bot":false},
        "chat":{"id":CHAT,"type":"private"},"text":format!("/found {part}"),
        "reply_to_message":{"from":{"id":BOT,"is_bot":true},"message_id":777,"text":payload}}})
}

fn telegram_send_outage(reply: Reply) {
    let (_directory, mut store, clock, calls) = generated("article", true);
    let copy = revision_copy(&store, "article");
    let mut script = setup_script();
    script.extend([Reply::Message, reply]);
    let failed = Server::new(script);
    let client = failed.telegram(clock.clone());
    let at = clock.now_utc().timestamp_millis();
    setup(&mut store, &client, at);
    let confirmed = send_one(&mut store, &client, at);
    clock.advance(Duration::from_secs(1));
    let uncertain = send_one(&mut store, &client, clock.now_utc().timestamp_millis());
    let requests = failed.finish();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.target.ends_with("/sendMessage"))
            .count(),
        2
    );
    assert_eq!(
        text(
            &store,
            &format!("SELECT state FROM outbox_parts WHERE id={uncertain}")
        ),
        "uncertain"
    );
    assert_eq!(
        text(&store, "SELECT lifecycle FROM drafts"),
        "delivery_uncertain"
    );
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM outbox_parts WHERE purpose='controls' AND state='sent'"
        ),
        0
    );
    let message = scalar(
        &store,
        &format!("SELECT telegram_message_id FROM outbox_parts WHERE id={confirmed}"),
    );
    let mut store = restart(store, clock.now_utc().timestamp_millis());
    clock.advance(Duration::from_secs(2));
    assert!(store
        .reserve_send(&client.destination(), clock.now_utc().timestamp_millis())
        .unwrap()
        .is_none());
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='send'"
        ),
        2
    );
    assert_eq!(
        scalar(
            &store,
            &format!("SELECT telegram_message_id FROM outbox_parts WHERE id={confirmed}")
        ),
        message
    );
    assert_eq!(revision_copy(&store, "article"), copy);
    unapproved(&store);
    // A positive human acknowledgment closes the ambiguity. Replaying that same
    // update after a second restart must not create another acknowledgment/effect.
    let update = found_update(&store, uncertain, 100);
    let found = Server::new(vec![Reply::Json(
        200,
        json!({"ok":true,"result":[update.clone()]}),
    )]);
    receive(
        &mut store,
        &found.telegram(clock.clone()),
        clock.now_utc().timestamp_millis(),
    );
    found.finish();
    let mut store = restart(store, clock.now_utc().timestamp_millis());
    let duplicate = Server::new(vec![Reply::Json(200, json!({"ok":true,"result":[update]}))]);
    receive(
        &mut store,
        &duplicate.telegram(clock.clone()),
        clock.now_utc().timestamp_millis(),
    );
    duplicate.finish();
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM audit_events WHERE event_type='human_found'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &store,
            &format!("SELECT telegram_message_id FROM outbox_parts WHERE id={uncertain}")
        ),
        777
    );
    unapproved(&store);
    let resumed = deliver_pending(&mut store, &clock, false);
    for old in requests
        .iter()
        .filter(|r| r.target.ends_with("/sendMessage"))
    {
        assert!(!resumed
            .iter()
            .any(|r| r.target.ends_with("/sendMessage") && r.body["text"] == old.body["text"]));
    }
    assert_eq!(
        scalar(
            &store,
            &format!("SELECT count(*) FROM attempts WHERE part_id={uncertain}")
        ),
        1
    );
    assert_eq!(revision_copy(&store, "article"), copy);
    approve_delivered(&mut store, &clock);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='model'"
        ),
        1
    );
}

#[test]
fn telegram_503_during_article_send_requires_reconciliation_after_restart() {
    telegram_send_outage(Reply::Json(503, json!({"ok":false,"error_code":503})));
}

#[test]
fn lost_telegram_acknowledgment_resumes_after_restart_and_found_without_copy_replay() {
    telegram_send_outage(Reply::Drop);
}

#[test]
fn truncated_telegram_send_response_preserves_the_article_until_human_reconciliation() {
    telegram_send_outage(Reply::Truncated);
}

#[test]
fn explicit_telegram_rejection_can_be_retried_after_restart_without_regeneration() {
    let (_directory, mut store, clock, calls) = generated("short", true);
    let copy = revision_copy(&store, "short");
    let mut script = setup_script();
    script.push(Reply::Json(
        400,
        json!({"ok":false,"error_code":400,"description":"Synthetic rejection"}),
    ));
    let rejected = Server::new(script);
    let client = rejected.telegram(clock.clone());
    setup(&mut store, &client, clock.now_utc().timestamp_millis());
    let part = send_one(&mut store, &client, clock.now_utc().timestamp_millis());
    rejected.finish();
    assert_eq!(
        text(&store, "SELECT state FROM outbox_parts WHERE sequence=0"),
        "failed"
    );
    let mut store = restart(store, clock.now_utc().timestamp_millis());
    clock.advance(Duration::from_secs(2));
    assert!(store
        .reserve_send(&client.destination(), clock.now_utc().timestamp_millis())
        .unwrap()
        .is_none());
    unapproved(&store);
    repository::enqueue(
        store.directory(),
        "explicit-resend",
        &Command::Resend { part },
        clock.now_utc().timestamp_millis(),
    )
    .unwrap();
    store
        .process_commands(clock.now_utc().timestamp_millis(), 100, 20)
        .unwrap();
    let result: Value = serde_json::from_str(&text(
        &store,
        "SELECT result FROM command_inbox WHERE request_id='explicit-resend'",
    ))
    .unwrap();
    assert!(result["warning"].as_str().unwrap().contains("duplicate"));
    deliver_pending(&mut store, &clock, false);
    approve_delivered(&mut store, &clock);
    assert_eq!(
        scalar(
            &store,
            &format!("SELECT count(*) FROM attempts WHERE part_id={part}")
        ),
        2
    );
    assert_eq!(revision_copy(&store, "short"), copy);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

fn telegram_poll_outage(reply: Reply) {
    let (_directory, mut store, clock, calls) = generated("short", true);
    let copy = revision_copy(&store, "short");
    deliver_pending(&mut store, &clock, true);
    let first = Server::new(vec![
        Reply::Json(200, json!({"ok":true,"result":[{"update_id":40}]})),
        reply,
    ]);
    let client = first.telegram(clock.clone());
    receive(&mut store, &client, clock.now_utc().timestamp_millis());
    let offset = store
        .telegram_cursor(clock.now_utc().timestamp_millis())
        .unwrap();
    assert_eq!(offset, Some(41));
    let error = telegram_error(client.poll(offset, true).unwrap_err());
    store
        .telegram_read_failed(&error, false, clock.now_utc().timestamp_millis())
        .unwrap();
    let due = x_alpha::telegram::deliver::state(store.read())
        .unwrap()
        .poll_due;
    let at = clock.now_utc().timestamp_millis();
    assert!((at + 5000..=at + 6000).contains(&due));
    assert_eq!(first.finish().len(), 2);
    let mut store = restart(store, at);
    assert_eq!(store.telegram_cursor(at).unwrap(), Some(41));
    assert_eq!(
        x_alpha::telegram::deliver::state(store.read())
            .unwrap()
            .poll_due,
        due
    );
    assert_eq!(
        scalar(&store, "SELECT count(*) FROM telegram_read_failures"),
        1
    );
    assert_eq!(
        text(&store, "SELECT lifecycle FROM drafts"),
        "awaiting_review"
    );
    unapproved(&store);
    let sends = scalar(
        &store,
        "SELECT count(*) FROM attempts WHERE operation='send'",
    );
    clock.advance(Duration::from_millis((due - at) as u64));
    let update = approval(&store, 80);
    let recovered = Server::new(vec![
        Reply::Json(200, json!({"ok":true,"result":[update.clone()]})),
        Reply::Json(200, json!({"ok":true,"result":[update]})),
    ]);
    let client = recovered.telegram(clock.clone());
    receive(&mut store, &client, due);
    let mut store = restart(store, due);
    receive(&mut store, &client, due);
    let requests = recovered.finish();
    assert_eq!(requests[0].body["offset"], 41);
    assert_eq!(requests[1].body["offset"], 81);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM review_actions WHERE action='approve'"
        ),
        1
    );
    assert_eq!(text(&store, "SELECT lifecycle FROM drafts"), "ready");
    assert_eq!(revision_copy(&store, "short"), copy);
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM attempts WHERE operation='send'"
        ),
        sends
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn telegram_poll_503_preserves_cursor_and_accepts_one_approval_after_restart() {
    telegram_poll_outage(Reply::Json(503, json!({"ok":false,"error_code":503})));
}

#[test]
fn telegram_poll_disconnect_preserves_cursor_and_never_infers_approval() {
    telegram_poll_outage(Reply::Drop);
}

#[test]
fn truncated_telegram_poll_response_is_recoverable_without_replaying_delivery() {
    telegram_poll_outage(Reply::Truncated);
}

fn numeric_tokens(value: &str) -> Vec<String> {
    value
        .split_ascii_whitespace()
        .filter(|token| token.bytes().any(|b| b.is_ascii_digit()))
        .map(|token| {
            token
                .trim_matches([',', ';', '.', ':', '(', ')'])
                .to_owned()
        })
        .collect()
}

// Independently check the ledger against persisted wire/file values. Decimal
// comparisons use rust_decimal directly, not the application's fact formatter.
// Timestamp and duration expectations are derived from those same raw records.
fn raw_fact_tokens(snapshot: &EvidenceSnapshot) -> BTreeMap<String, Vec<String>> {
    use facts::FactValue;
    let raw: Value = serde_json::from_slice(snapshot.raw().as_bytes()).unwrap();
    let mut expected_tokens = BTreeMap::new();
    for (id, fact) in &snapshot.ledger().facts {
        let expected = match snapshot.data() {
            EvidenceData::Market(_) => {
                let (symbol, _) = id.split_once('.').unwrap();
                let ticker = raw
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["symbol"] == symbol)
                    .unwrap();
                match fact.kind.as_str() {
                    "lastPrice" | "priceChangePercent" | "quoteVolume" => {
                        let source = ticker[&fact.kind].as_str().unwrap();
                        let decimal = rust_decimal::Decimal::from_str_exact(source).unwrap();
                        let FactValue::Decimal(stored) = &fact.value else {
                            panic!("Expected decimal fact {id}")
                        };
                        assert_eq!(stored.source(), source);
                        assert_eq!(stored.value(), decimal);
                        let value = decimal.normalize().to_string();
                        assert_eq!(stored.exact(), value);
                        value
                    }
                    "openTime" | "closeTime" => {
                        let millis = ticker[&fact.kind].as_i64().unwrap();
                        let FactValue::Timestamp(stored) = &fact.value else {
                            panic!("Expected timestamp fact {id}")
                        };
                        assert_eq!(stored.timestamp_millis(), millis);
                        chrono::DateTime::from_timestamp_millis(millis)
                            .unwrap()
                            .format("%Y-%m-%d %H:%M UTC")
                            .to_string()
                    }
                    "window" => {
                        let duration = ticker["closeTime"].as_i64().unwrap()
                            - ticker["openTime"].as_i64().unwrap();
                        assert_eq!(duration % 3600000, 0);
                        let hours = (duration / 3600000) as u64;
                        assert_eq!(fact.value, FactValue::Integer(hours));
                        hours.to_string()
                    }
                    "label" | "quote" | "venue" => {
                        let expected = match fact.kind.as_str() {
                            "label" => ticker["symbol"].as_str().unwrap(),
                            "quote" => "USDT",
                            _ => "Binance",
                        };
                        assert_eq!(fact.value, FactValue::Text(expected.into()));
                        expected.into()
                    }
                    kind => panic!("Unexpected publishable market fact: {kind}"),
                }
            }
            EvidenceData::Opportunity(opportunity) => {
                let entry = raw["opportunities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|o| o["id"] == opportunity.id())
                    .unwrap();
                match fact.kind.as_str() {
                    "deadline" | "verified_at" => {
                        let value = &entry[&fact.kind];
                        if value.is_null() {
                            assert_eq!(fact.value, FactValue::Unknown);
                            String::new()
                        } else {
                            let time =
                                chrono::DateTime::parse_from_rfc3339(value.as_str().unwrap())
                                    .unwrap()
                                    .with_timezone(&chrono::Utc);
                            assert_eq!(fact.value, FactValue::Timestamp(time));
                            time.format("%Y-%m-%d %H:%M UTC").to_string()
                        }
                    }
                    "supply" => {
                        if entry["supply"].is_null() {
                            assert_eq!(fact.value, FactValue::Unknown);
                            String::new()
                        } else {
                            let value = entry["supply"].as_str().unwrap().parse::<u64>().unwrap();
                            assert_eq!(fact.value, FactValue::Integer(value));
                            value.to_string()
                        }
                    }
                    kind => {
                        let value = match kind {
                            "project" => entry["display_name_ascii"]
                                .as_str()
                                .unwrap_or_else(|| entry["project"].as_str().unwrap()),
                            "free" => entry["what_is_free"].as_str().unwrap(),
                            "costs" => match entry["costs"].as_str().unwrap() {
                                "gas_only" => "gas tetap dibayar pengguna",
                                "fully_free" => "tanpa biaya",
                                _ => panic!("Unverified costs"),
                            },
                            "official_url" | "verification_url" => entry[kind].as_str().unwrap(),
                            _ => {
                                let index =
                                    kind.strip_prefix("note").unwrap().parse::<usize>().unwrap();
                                entry["verified_notes"][index].as_str().unwrap()
                            }
                        };
                        assert_eq!(fact.value, FactValue::Text(value.into()));
                        value.into()
                    }
                }
            }
        };
        let mut tokens = numeric_tokens(&expected);
        if fact.unit == "%" {
            tokens.extend(numeric_tokens(&format!("{expected}%")));
        }
        if let Some(url) = &fact.evidence_url {
            tokens.extend(numeric_tokens(url));
        }
        expected_tokens.insert(id.clone(), tokens);
    }
    expected_tokens
}

fn verify_revision(store: &Store, format: &str, clock: &Arc<TestClock>, stage: CurrentnessStage) {
    let (snapshot_id, plan, copy, source_map, hash): (i64,String,String,String,String) = store.read().query_row(
        &format!("SELECT snapshot_id,plan_json,copy,source_map,content_hash FROM {format}_revisions WHERE draft_id=1 AND revision=1"),
        [], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).unwrap();
    let snapshot = Arc::new(repository::load_snapshot(store.read(), snapshot_id).unwrap());
    let active = match snapshot.data() {
        EvidenceData::Opportunity(o) => Some(
            store
                .read()
                .query_row(
                    "SELECT version_hash FROM opportunities WHERE external_id=?1 AND active=1",
                    [o.id()],
                    |r| r.get(0),
                )
                .unwrap(),
        ),
        _ => None,
    };
    let context = ValidationContext {
        now: clock.now_utc(),
        stage,
        active_opportunity_version: active,
        delivered: Vec::new(),
    };
    let (rendered, segments, report) = if format == "short" {
        let plan = short::plan::ShortPlan::parse(plan.as_bytes()).unwrap();
        let brief = match snapshot.data() {
            EvidenceData::Market(_) => {
                short::brief::ShortBrief::market(snapshot.clone(), &BTreeMap::new())
            }
            _ => short::brief::ShortBrief::opportunity(snapshot.clone()),
        }
        .unwrap();
        let rendered = short::render::render(&plan, &brief).unwrap();
        let report =
            short::validate::ShortPostValidator::validate(&plan, &rendered, &brief, &context);
        (rendered.text, rendered.segments, report)
    } else {
        let plan = article::plan::ArticlePlan::parse(plan.as_bytes()).unwrap();
        let brief = match snapshot.data() {
            EvidenceData::Market(_) => article::brief::ArticleBrief::market(snapshot.clone()),
            _ => article::brief::ArticleBrief::opportunity(snapshot.clone()),
        }
        .unwrap();
        let rendered = article::render::render(&plan, &brief).unwrap();
        let report =
            article::validate::ArticleValidator::validate(&plan, &rendered, &brief, &context);
        (rendered.text, rendered.segments, report)
    };
    assert!(report.passed, "{:?}", report.violations);
    assert!(report.violations.is_empty());
    assert_eq!(rendered.as_bytes(), copy.as_bytes());
    assert_eq!(report.candidate_hash, hash);
    assert_eq!(content_hash(copy.as_bytes()), hash);
    let saved: Value = serde_json::from_str(&text(
        store,
        "SELECT report_json FROM validation_reports WHERE passed=1 AND draft_id=1 AND revision=1",
    ))
    .unwrap();
    assert_eq!(saved["passed"], true);
    assert_eq!(saved["violations"], json!([]));
    assert_eq!(saved["candidate_hash"], hash);
    assert_eq!(saved["snapshot_hash"], snapshot.hash());
    assert_eq!(saved["validator_name"], report.validator_name);
    assert_eq!(
        serde_json::from_str::<Value>(&source_map).unwrap(),
        json!({"schema_version":1,"segments":segments})
    );
    let persisted_ledger: String = store
        .read()
        .query_row(
            "SELECT ledger_json FROM source_snapshots WHERE id=?1",
            [snapshot_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&persisted_ledger).unwrap()["ledger"],
        serde_json::to_value(snapshot.ledger()).unwrap()
    );
    let fact_tokens = raw_fact_tokens(&snapshot);
    let mut digits = 0;
    for (offset, byte) in copy.bytes().enumerate().filter(|(_, b)| b.is_ascii_digit()) {
        assert!(
            segments.iter().any(|s| s.bytes.contains(&offset)),
            "Unattributed digit {} at byte {offset}",
            byte as char
        );
        digits += 1;
    }
    assert!(
        digits > 0,
        "Each content fixture exercises numeric provenance."
    );
    for segment in &segments {
        let tokens = numeric_tokens(&copy[segment.bytes.clone()]);
        for token in tokens {
            assert!(
                segment
                    .fact_ids
                    .iter()
                    .any(|id| fact_tokens.get(id).unwrap().contains(&token)),
                "Rendered number {token:?} must come from this segment's raw evidence facts: {:?}",
                segment.fact_ids
            );
        }
    }
}

// Phase 6 kills around ordinary approval, but not around the transaction that
// resolves an uncertain part with /found and unlocks the rest of its package.
#[test]
fn found_reconciliation_child_checkpoint() {
    let Ok(case) = std::env::var("SQ_ALPHA_PHASE8_FOUND_FAULT") else {
        return;
    };
    let path = std::path::PathBuf::from(std::env::var("SQ_ALPHA_PHASE8_STATE").unwrap());
    // The state dir must live inside this suite's temp area (never the
    // real project state). Check against the portable base, not the old
    // dev-VM-only `/home/hatch/workspace/x-build/tmp-b` path.
    assert!(path.starts_with(test_tmp_base()));
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let source = Server::new(vec![]);
    let mut driver = Driver::new(
        prepared(&path, "short", true),
        clock.clone(),
        source.market(clock.clone()),
        Some(provider("short", true, true, Arc::new(AtomicUsize::new(0)))),
    );
    driver.until(|s| s.job(1).unwrap().stage == "complete");
    let mut store = driver.close();
    source.finish();
    let client = loopback_telegram::TelegramClient::loopback(
        &settings(),
        config::TelegramSecrets::synthetic(),
        clock.clone(),
        std::env::var("SQ_ALPHA_PHASE8_LOOPBACK").unwrap(),
    );
    setup(&mut store, &client, clock.now_utc().timestamp_millis());
    send_one(&mut store, &client, clock.now_utc().timestamp_millis());
    clock.advance(Duration::from_secs(1));
    let part = send_one(&mut store, &client, clock.now_utc().timestamp_millis());
    assert_eq!(
        text(
            &store,
            &format!("SELECT state FROM outbox_parts WHERE id={part}")
        ),
        "uncertain"
    );
    let update = found_update(&store, part, 501);
    store
        .telegram_batch(
            BOT,
            &telegram_client::UpdateBatch {
                updates: vec![update],
            },
            clock.now_utc().timestamp_millis(),
        )
        .unwrap();
    store.fault = match case.as_str() {
        "before" => sqlite::CommitFault::Before,
        "after" => sqlite::CommitFault::After,
        _ => panic!("Unknown commit checkpoint"),
    };
    assert!(store
        .process_telegram(
            Some(CHAT),
            Some(CHAT),
            clock.now_utc().timestamp_millis(),
            100,
            20
        )
        .is_err());
    println!("phase8_found_checkpoint");
    std::io::stdout().flush().unwrap();
    loop {
        thread::park();
    }
}

#[test]
fn process_kill_around_found_commit_preserves_acknowledgment_and_unblocks_only_remaining_parts() {
    use std::process::{Command as Process, Stdio};
    for case in ["before", "after"] {
        let directory = temporary_store();
        let path = directory.path().join("state");
        let mut script = setup_script();
        script.extend([Reply::Message, Reply::Drop]);
        let server = Server::new(script);
        let mut child = Process::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "found_reconciliation_child_checkpoint",
                "--nocapture",
            ])
            .env("SQ_ALPHA_PHASE8_FOUND_FAULT", case)
            .env("SQ_ALPHA_PHASE8_STATE", &path)
            .env("SQ_ALPHA_PHASE8_LOOPBACK", &server.base)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (ready, wait) = std::sync::mpsc::sync_channel(1);
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if line.unwrap() == "phase8_found_checkpoint" {
                    let _ = ready.send(());
                    return;
                }
            }
        });
        let checkpoint = wait.recv_timeout(Duration::from_secs(15));
        let _ = child.kill();
        assert!(!child.wait().unwrap().success());
        reader.join().unwrap();
        assert!(
            checkpoint.is_ok(),
            "Missing /found commit checkpoint: {case}"
        );
        let original = server.finish();
        assert_eq!(
            original
                .iter()
                .filter(|r| r.target.ends_with("/sendMessage"))
                .count(),
            2
        );
        let at = now() + 60000;
        let mut store = Store::open(&path, at).unwrap();
        recovery::reconcile(&mut store, at).unwrap();
        let copy = revision_copy(&store, "short");
        assert_eq!(
            text(&store, "SELECT state FROM outbox_parts WHERE sequence=0"),
            "sent"
        );
        assert_eq!(
            text(
                &store,
                "SELECT state FROM outbox_parts WHERE purpose='copy'"
            ),
            if case == "before" {
                "uncertain"
            } else {
                "sent"
            }
        );
        assert_eq!(
            scalar(
                &store,
                "SELECT count(*) FROM audit_events WHERE event_type='human_found'"
            ),
            i64::from(case == "after")
        );
        assert_eq!(
            scalar(
                &store,
                "SELECT count(*) FROM telegram_inbox WHERE handled_at IS NOT NULL"
            ),
            i64::from(case == "after")
        );
        unapproved(&store);
        let raw: Vec<u8> = store
            .read()
            .query_row("SELECT raw FROM telegram_inbox", [], |r| r.get(0))
            .unwrap();
        store
            .process_telegram(Some(CHAT), Some(CHAT), at, 100, 20)
            .unwrap();
        store
            .telegram_batch(
                BOT,
                &telegram_client::UpdateBatch {
                    updates: vec![serde_json::from_slice(&raw).unwrap()],
                },
                at,
            )
            .unwrap();
        assert_eq!(
            store
                .process_telegram(Some(CHAT), Some(CHAT), at, 100, 20)
                .unwrap(),
            0
        );
        assert_eq!(
            scalar(
                &store,
                "SELECT count(*) FROM audit_events WHERE event_type='human_found'"
            ),
            1
        );
        assert_eq!(
            scalar(
                &store,
                "SELECT telegram_message_id FROM outbox_parts WHERE purpose='copy'"
            ),
            777
        );
        let clock = Arc::new(TestClock::new(
            chrono::DateTime::from_timestamp_millis(at).unwrap(),
        ));
        let resumed = deliver_pending(&mut store, &clock, false);
        for sent in original
            .iter()
            .filter(|r| r.target.ends_with("/sendMessage"))
        {
            assert!(
                !resumed
                    .iter()
                    .any(|r| r.target.ends_with("/sendMessage")
                        && r.body["text"] == sent.body["text"])
            );
        }
        assert_eq!(scalar(&store, "SELECT count(*) FROM attempts WHERE operation='send' AND part_id IN(SELECT id FROM outbox_parts WHERE purpose IN('copy','review_card'))"), 2);
        assert_eq!(revision_copy(&store, "short"), copy);
        unapproved(&store);
        sqlite::integrity(store.read()).unwrap();
    }
}
