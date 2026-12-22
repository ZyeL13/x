//! Two-engines Phase B integration tests: scripted provider, loopback
//! RSS, fixture market source, temp intake files. No live model, no
//! live network.
use super::{analytics, controller::Controller, phase5_tests, two_engines};
use crate::{
    clock::{Clock, TestClock},
    config::{Settings, DEFAULT_SETTINGS},
    editorial::fixtures,
    providers::*,
    research::{cycle::default_adapters, run_cycle, sources::ResearchConfig},
    sources::market::{MarketError, MarketReply, MarketSource, Pair},
    storage::{
        repository::{self, Command},
        sqlite::Store,
    },
    telegram::review::Action,
};
use chrono::TimeDelta;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

fn now_ms() -> i64 {
    fixtures::now().timestamp_millis()
}

fn server(responses: Vec<(u16, String)>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for (status, body) in responses {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                let n = socket.read(&mut buffer).unwrap();
                bytes.extend_from_slice(&buffer[..n]);
                if n == 0 || bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            write!(
                socket,
                "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (address, handle)
}

fn rss_body(title: &str) -> String {
    let pub_date = (fixtures::now() - TimeDelta::hours(5)).format("%a, %d %b %Y %H:%M:%S GMT");
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Fixture News</title>\
         <item><title>{title}</title><link>https://example.org/story</link>\
         <pubDate>{pub_date}</pubDate><description><![CDATA[A release happened. It reportedly doubles speed.]]></description></item>\
         </channel></rss>"
    )
}

struct Market {
    fail: bool,
}
impl MarketSource for Market {
    fn fetch(&mut self, _: &[Pair]) -> Result<MarketReply, MarketError> {
        if self.fail {
            return Err(MarketError {
                failure: crate::retry::Failure {
                    kind: crate::retry::FailureKind::Http(503),
                    certainty: DeliveryCertainty::ResponseReceived,
                    retry_after: None,
                    reset_at: None,
                },
                code: "FIXTURE_MARKET_DOWN",
                raw: PrivateBytes::new(Vec::new()),
                body_complete: true,
                bytes_observed: 0,
                retry_after_invalid: false,
            });
        }
        Ok(MarketReply {
            snapshot: phase5_tests::market_snapshot(),
            cache_hit: false,
        })
    }
}

/// Scripted Persona provider: builds a PersonaPlan from the briefs in
/// the prompt evidence. c1 is the market-frame candidate, c5 scores
/// context 3 so promotion of c5 must fail validation.
struct PersonaProvider {
    calls: Arc<AtomicUsize>,
}
impl ModelProvider for PersonaProvider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "persona-fixture",
            adapter_version: "1",
        }
    }
    fn capabilities(&mut self, _: &str) -> Result<ProviderCapabilities, ProviderError> {
        Ok(ProviderCapabilities {
            model: "gpt-6-luna".into(),
            available: Some(true),
            context_tokens: Some(64000),
            max_output_tokens: Some(8192),
            structured_output: Support::Supported,
        })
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
        let evidence: Value = serde_json::from_str(&request.user_evidence).unwrap();
        let briefs = evidence["briefs"].as_array().unwrap();
        let market = briefs
            .iter()
            .find(|brief| !brief["frames"].as_array().unwrap().is_empty());
        let context_for = |brief: &Value| {
            if brief["verification_method"] == "human_attested" {
                7
            } else {
                8
            }
        };
        let pick = |index: usize| &briefs[index % briefs.len()];
        // Category B (Trending Commentary) cannot sit on an observation
        // brief (PE-CATEGORY); prefer a trending brief for c2.
        let trending = briefs
            .iter()
            .find(|brief| brief["source_kind"] != "observation" && brief["source_kind"] != "market")
            .unwrap_or_else(|| pick(1));
        let candidate = |id: &str,
                         brief: &Value,
                         category: &str,
                         frame: Option<&str>,
                         commentary: &str,
                         context: i64,
                         metaphor: Option<&str>,
                         pattern: &str| {
            json!({
                "candidate_id": id,
                "brief_id": brief["brief_id"],
                "category": category,
                "factual_frame_id": frame,
                "commentary": [commentary],
                "emoji": null,
                "angle_explanation": "A dry observation from the mountain.",
                "scores": {"relevance": 8, "originality": 8, "personality": 9, "entertainment": 8, "context": context},
                "metaphor": metaphor,
                "writing_pattern": pattern,
            })
        };
        let (c1_brief, c1_frame) = match market {
            Some(brief) => (
                brief,
                Some(brief["frames"][0]["frame_id"].as_str().unwrap()),
            ),
            None => (pick(0), None),
        };
        let plan = json!({
            "schema_version": 1,
            "cycle_id": evidence["cycle_id"],
            "candidates": [
                candidate("c1", c1_brief, "C", c1_frame,
                    "The mortals argue about the mountain while the mountain quietly leaves.",
                    9, Some("the mountain"), "FactThenPunchline"),
                candidate("c2", trending, "B", None,
                    "A disciple asked for certainty, so I handed him a chair.",
                    context_for(trending), None, "DeadpanObservation"),
                candidate("c3", pick(2), "A", None,
                    "The Dao does not hurry, and neither do I.",
                    7, None, "Aphorism"),
                candidate("c4", pick(3), "D", None,
                    "Immortality is a long road, and the toll is mostly patience.",
                    7, None, "Aphorism"),
                candidate("c5", pick(0), "A", None,
                    "The sect calls it strategy because panic sounds undignified.",
                    3, None, "DeadpanObservation"),
            ],
            "verdict": {
                "best_candidate_id": "c1",
                "reason": "The frame lands and the punchline is dry.",
                "rejected": [
                    {"candidate_id": "c2", "reason": "Weaker than the best."},
                    {"candidate_id": "c3", "reason": "Weaker than the best."},
                    {"candidate_id": "c4", "reason": "Weaker than the best."},
                    {"candidate_id": "c5", "reason": "Context too thin."}
                ]
            }
        });
        let content = plan.to_string();
        Ok(CompletionResponse {
            raw_response: PrivateBytes::new(content.as_bytes().to_vec()),
            assistant_content: content,
            returned_model: request.selected_model.clone(),
            provider_request_id: Some("fixture-request".into()),
            finish: FinishCategory::Complete,
            usage: TokenUsage::default(),
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed: Duration::from_millis(1),
            effective_output_tokens: request.max_output_tokens,
            allowance_reduced: false,
            metadata: ResponseMetadata::default(),
        })
    }
}

fn settings(dir: &std::path::Path, feeds: Vec<String>) -> Settings {
    let mut settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
    settings.research.reddit_subs = Vec::new();
    settings.research.news_feeds = feeds;
    settings.research.trends_file = dir.join("trends.json");
    settings.research.observations_file = dir.join("observations.json");
    settings
}

fn write_intake(dir: &std::path::Path) {
    std::fs::write(
        dir.join("trends.json"),
        json!({"schema_version": 1, "trends": [{
            "url": "https://x.com/example/status/1",
            "topic": "Agent deletes staging",
            "what_happened": "An agent deleted a staging database.",
            "why_it_matters": "Autonomy without a leash.",
            "published_at": (fixtures::now() - TimeDelta::hours(4)).to_rfc3339(),
            "attested_by": "zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("observations.json"),
        json!({"schema_version": 1, "observations": [{
            "text": "The warehouse scanner beeped at nobody again",
            "observed_at": (fixtures::now() - TimeDelta::hours(3)).to_rfc3339(),
            "attested_by": "zyel"
        }]})
        .to_string(),
    )
    .unwrap();
}

/// Seed an older shared copy whose punchline matches the scripted c1, so
/// the memory window must produce an advisory warning on the new draft.
fn seed_shared(store: &Store) {
    let c = &store.connection;
    let base = now_ms() - 86_400_000;
    c.execute(
        "INSERT INTO source_snapshots(id,snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash) VALUES(900,'seed',1,'normalization-v1','market','Binance','symbols=BTCUSDT',?1,'{}','{}',x'00','raw','content','normalized')",
        [base],
    )
    .unwrap();
    c.execute(
        "INSERT INTO jobs(id,format,lane,stage,not_before,expires_at,created_at) VALUES(900,'short','market','complete',?1,?1,?1)",
        [base],
    )
    .unwrap();
    c.execute(
        "INSERT INTO attempts(id,operation,job_id,expected_version,request_hash,request_json,started_at) VALUES(900,'model',900,1,'hash','{}',?1)",
        [base],
    )
    .unwrap();
    c.execute(
        "INSERT INTO drafts(id,format,lane,job_id,lifecycle,created_at,expires_at) VALUES(900,'short','market',900,'shared_reported',?1,?1)",
        [base],
    )
    .unwrap();
    let copy = "An older post entirely. The mortals argue about the mountain while the mountain quietly leaves.";
    c.execute(
        "INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(900,1,900,900,'{}','{}',?1,'{}','p','r','1','policy','seed-hash','model',1,?2)",
        rusqlite::params![copy, base],
    )
    .unwrap();
    c.execute(
        "INSERT INTO validation_reports(job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(900,900,'short',900,1,1,'policy',1,'{}',?1)",
        [base],
    )
    .unwrap();
    c.execute("UPDATE drafts SET current_revision=1 WHERE id=900", [])
        .unwrap();
}

struct CycleRun {
    store: Store,
    job: i64,
    calls: Arc<AtomicUsize>,
}

/// Enqueue one research cycle and drive the controller to a terminal
/// job stage. Returns the store for assertions.
fn run_one_cycle(
    directory: &std::path::Path,
    settings: Settings,
    clock: Arc<TestClock>,
    market_fail: bool,
    cycle_id: &str,
    request_id: &str,
) -> CycleRun {
    let mut store = Store::open(directory, clock.now_utc().timestamp_millis()).unwrap();
    repository::enqueue(
        directory,
        request_id,
        &Command::ResearchCycle {
            cycle_id: cycle_id.into(),
        },
        clock.now_utc().timestamp_millis(),
    )
    .unwrap();
    store
        .process_commands(clock.now_utc().timestamp_millis(), 100, 20)
        .unwrap();
    let job: i64 = store
        .connection
        .query_row("SELECT max(id) FROM jobs", [], |row| row.get(0))
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut controller = Controller::new(
        store,
        settings,
        clock,
        Box::new(Market { fail: market_fail }),
        Some(Box::new(PersonaProvider {
            calls: calls.clone(),
        })),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    phase5_tests::healthy(&mut controller);
    for _ in 0..16 {
        phase5_tests::step(&mut controller);
        let stage = controller.store.job(job).unwrap().stage;
        if matches!(
            stage.as_str(),
            "complete" | "input_failed" | "quality_failed" | "expired"
        ) {
            break;
        }
    }
    CycleRun {
        store: phase5_tests::into_store(controller),
        job,
        calls,
    }
}

fn audit_data(store: &Store, kind: &str) -> Vec<Value> {
    let mut statement = store
        .connection
        .prepare("SELECT details FROM audit_events WHERE event_type=?1 ORDER BY id")
        .unwrap();
    statement
        .query_map([kind], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|raw| {
            let value: Value = serde_json::from_str(&raw.unwrap()).unwrap();
            value["data"].clone()
        })
        .collect()
}

fn terminal_reason(store: &Store, job: i64) -> Option<String> {
    store
        .connection
        .query_row(
            "SELECT terminal_reason FROM jobs WHERE id=?1",
            [job],
            |row| row.get(0),
        )
        .unwrap()
}

fn review(
    store: &mut Store,
    directory: &std::path::Path,
    draft: i64,
    revision: u32,
    action: Action,
    request_id: &str,
) {
    let namespace: String = store
        .connection
        .query_row("SELECT review_namespace FROM service_state", [], |row| {
            row.get(0)
        })
        .unwrap();
    repository::enqueue(
        directory,
        request_id,
        &Command::Review {
            namespace,
            draft,
            revision,
            action,
        },
        now_ms(),
    )
    .unwrap();
    store.process_commands(now_ms(), 100, 20).unwrap();
}

#[test]
fn full_cycle_briefs_draft_package_approve_shared_url() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    write_intake(dir.path());
    let (base, handle) = server(vec![(200, rss_body("Model agent release"))]);
    // Seed memory before the cycle so the warning path is exercised.
    {
        let store = Store::open(&state, now_ms()).unwrap();
        seed_shared(&store);
    }
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let run = run_one_cycle(
        &state,
        settings(dir.path(), vec![format!("{base}/feed.xml")]),
        clock,
        false,
        "cycle-test-1",
        "cycle-1",
    );
    handle.join().unwrap();
    let mut store = run.store;
    assert_eq!(store.job(run.job).unwrap().stage, "complete");
    assert_eq!(
        run.calls.load(Ordering::SeqCst),
        1,
        "one Persona model call"
    );

    let briefs = audit_data(&store, "research.brief_emitted");
    assert!(briefs.len() >= 3, "briefs emitted: {}", briefs.len());
    assert!(
        briefs
            .iter()
            .all(|entry| entry["cycle_id"] == "cycle-test-1"
                && entry["brief"]["brief_id"].is_string())
    );
    let completed = audit_data(&store, "research.cycle_completed");
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0]["status"], "briefs_emitted");
    assert!(!completed[0]["radar"].as_array().unwrap().is_empty());

    let (draft, revision, lifecycle): (i64, u32, String) = store
        .connection
        .query_row(
            "SELECT id,current_revision,lifecycle FROM drafts WHERE job_id=?1",
            [run.job],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(revision, 1);
    // Package enqueued with radar + verdict + warning lines.
    let payload: String = store
        .connection
        .query_row(
            "SELECT p.payload FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id \
             WHERE d.draft_id=?1 AND p.purpose='review_card'",
            [draft],
            |row| row.get(0),
        )
        .unwrap();
    assert!(payload.contains("Radar:"), "{payload}");
    assert!(payload.contains("Verdict: The frame lands"), "{payload}");
    // Winning candidate c1 sits on the market brief, so the card header
    // names the persona category/source kind and the Binance source
    // block is correct here (and only here).
    assert!(payload.contains("persona/category-C-market"), "{payload}");
    assert!(payload.contains("Sumber: Binance"), "{payload}");
    assert!(!payload.contains("short/market"), "{payload}");
    assert!(
        payload.contains("Warning:"),
        "memory warning line: {payload}"
    );
    assert!(payload.contains("alternates: c2, c3, c4, c5"), "{payload}");

    // Simulate delivery, then approve and report shared with a URL.
    store
        .connection
        .execute(
            "UPDATE drafts SET lifecycle='awaiting_review' WHERE id=?1",
            [draft],
        )
        .unwrap();
    let _ = lifecycle;
    review(&mut store, &state, draft, 1, Action::Approve, "approve-1");
    let lifecycle: String = store
        .connection
        .query_row("SELECT lifecycle FROM drafts WHERE id=?1", [draft], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(lifecycle, "ready");
    review(
        &mut store,
        &state,
        draft,
        1,
        Action::Shared {
            at: None,
            url: Some("https://x.com/example/status/42".into()),
        },
        "shared-1",
    );
    let result: String = store
        .connection
        .query_row(
            "SELECT result FROM review_actions WHERE draft_id=?1 AND action='shared'",
            [draft],
            |row| row.get(0),
        )
        .unwrap();
    let result: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(result["url"], "https://x.com/example/status/42");
    let copies = store.recent_shared_copies(10).unwrap();
    assert_eq!(copies[0].draft_id, draft, "newest shared copy first");
    assert!(copies[0].copy.contains("mountain quietly leaves"));

    // Analytics over the same fixture database (M5).
    let report = analytics::report(&store.connection).unwrap();
    assert!(report["drafts_generated"].as_i64().unwrap() >= 2);
    assert_eq!(report["published_by_category"]["C"], 1);
    assert!(report["briefs_emitted"].as_i64().unwrap() >= 3);
    assert!(!report["shared_topics"].as_array().unwrap().is_empty());
    assert!(report["repetition_warnings"].as_u64().unwrap() >= 1);
    assert!(report["engagement"].is_null());
    assert!(analytics::render(&store.connection)
        .unwrap()
        .contains("never estimated"));
}

#[test]
fn cycle_empty_never_invokes_persona() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    // No intake files, news 500, market down: zero briefs.
    let (base, handle) = server(vec![(500, "boom".into())]);
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let run = run_one_cycle(
        &state,
        settings(dir.path(), vec![format!("{base}/feed.xml")]),
        clock,
        true,
        "cycle-empty-1",
        "cycle-empty",
    );
    handle.join().unwrap();
    let job = run.store.job(run.job).unwrap();
    assert_eq!(job.stage, "input_failed");
    assert_eq!(
        terminal_reason(&run.store, run.job).as_deref(),
        Some("cycle_empty")
    );
    assert_eq!(run.calls.load(Ordering::SeqCst), 0, "Persona never invoked");
    let completed = audit_data(&run.store, "research.cycle_completed");
    assert_eq!(completed[0]["status"], "cycle_empty");
    assert!(audit_data(&run.store, "research.brief_emitted").is_empty());
}

#[test]
fn saturation_across_cycles_via_audit_prior_briefs() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    write_intake(dir.path());
    let (base, handle) = server(vec![
        (200, rss_body("Model agent release")),
        (200, rss_body("Model agent release")),
    ]);
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let first = run_one_cycle(
        &state,
        settings(dir.path(), vec![format!("{base}/feed.xml")]),
        clock.clone(),
        false,
        "cycle-sat-1",
        "sat-1",
    );
    assert_eq!(first.store.job(first.job).unwrap().stage, "complete");
    drop(first.store);
    // Second cycle two minutes later, identical sources: every topic is
    // inside the saturation window from the first cycle's audit briefs.
    clock.shift_utc(TimeDelta::minutes(2));
    let second = run_one_cycle(
        &state,
        settings(dir.path(), vec![format!("{base}/feed.xml")]),
        clock,
        false,
        "cycle-sat-2",
        "sat-2",
    );
    handle.join().unwrap();
    let job = second.store.job(second.job).unwrap();
    assert_eq!(job.stage, "input_failed");
    assert_eq!(
        terminal_reason(&second.store, second.job).as_deref(),
        Some("cycle_empty")
    );
    let completed = audit_data(&second.store, "research.cycle_completed");
    let last = completed.last().unwrap();
    assert_eq!(last["cycle_id"], "cycle-sat-2");
    assert!(
        last["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rejection| rejection["reason_code"] == "saturated"),
        "saturation rejections recorded: {last}"
    );
}

#[test]
fn promote_alternate_success_and_failure_leaves_current() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    write_intake(dir.path());
    let (base, handle) = server(vec![(200, rss_body("Model agent release"))]);
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let run = run_one_cycle(
        &state,
        settings(dir.path(), vec![format!("{base}/feed.xml")]),
        clock,
        false,
        "cycle-promote-1",
        "promote-cycle",
    );
    handle.join().unwrap();
    let mut store = run.store;
    let draft: i64 = store
        .connection
        .query_row("SELECT id FROM drafts WHERE job_id=?1", [run.job], |row| {
            row.get(0)
        })
        .unwrap();
    // Promote c2: becomes revision 2 with a fresh package.
    review(
        &mut store,
        &state,
        draft,
        1,
        Action::Promote {
            candidate_id: "c2".into(),
        },
        "promote-c2",
    );
    let (current, copy): (u32, String) = store
        .connection
        .query_row(
            "SELECT d.current_revision, r.copy FROM drafts d \
             JOIN short_revisions r ON r.draft_id=d.id AND r.revision=d.current_revision \
             WHERE d.id=?1",
            [draft],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let promote_result: Option<String> = store
        .connection
        .query_row(
            "SELECT result FROM review_actions WHERE draft_id=?1 AND action='promote' ORDER BY id DESC LIMIT 1",
            [draft],
            |row| row.get(0),
        )
        .ok();
    assert_eq!(current, 2, "promote result: {promote_result:?}");
    assert!(copy.contains("handed him a chair"), "{copy}");
    let packages: i64 = store
        .connection
        .query_row(
            "SELECT count(*) FROM outbox_deliveries WHERE draft_id=?1 AND revision=2",
            [draft],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(packages, 1);
    // Regression (live Draft 2, 2026-12-22): the promoted c2 sits on a
    // commentary brief, so its card must show only that brief's source
    // and a persona category header, never the cycle anchor snapshot's
    // Binance block or the stored short/market lane.
    let card = |store: &Store, revision: u32| -> String {
        store
            .connection
            .query_row(
                "SELECT p.payload FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id \
                 WHERE d.draft_id=?1 AND d.revision=?2 AND p.purpose='review_card'",
                rusqlite::params![draft, revision],
                |row| row.get(0),
            )
            .unwrap()
    };
    let promoted_card = card(&store, 2);
    assert!(
        promoted_card.contains("persona/category-B-"),
        "{promoted_card}"
    );
    assert!(promoted_card.contains("Source: "), "{promoted_card}");
    assert!(!promoted_card.contains("Binance"), "{promoted_card}");
    assert!(!promoted_card.contains("Sumber:"), "{promoted_card}");
    assert!(!promoted_card.contains("short/market"), "{promoted_card}");
    // Promote c5 (context 3, below the gate): rejected, current intact.
    review(
        &mut store,
        &state,
        draft,
        2,
        Action::Promote {
            candidate_id: "c5".into(),
        },
        "promote-c5",
    );
    let current: u32 = store
        .connection
        .query_row(
            "SELECT current_revision FROM drafts WHERE id=?1",
            [draft],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(current, 2, "failed promotion leaves current intact");
    let result: String = store
        .connection
        .query_row(
            "SELECT result FROM review_actions WHERE draft_id=?1 AND action='promote' ORDER BY id DESC LIMIT 1",
            [draft],
            |row| row.get(0),
        )
        .unwrap();
    let result: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(result["status"], "rejected");
    assert_eq!(result["reason"], "VALIDATION_FAILED");
    // Human edit of the promoted commentary draft: same card rules.
    review(
        &mut store,
        &state,
        draft,
        2,
        Action::Edit {
            text: "A disciple asked for certainty, so I handed him a chair and left.".into(),
        },
        "edit-c2",
    );
    let current: u32 = store
        .connection
        .query_row(
            "SELECT current_revision FROM drafts WHERE id=?1",
            [draft],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        current, 4,
        "human edit becomes revision 4 (failed promote took 3)"
    );
    let edit_card = card(&store, 4);
    assert!(edit_card.contains("persona/category-B-"), "{edit_card}");
    assert!(
        edit_card.contains("Human edit of a persona draft"),
        "{edit_card}"
    );
    assert!(!edit_card.contains("Binance"), "{edit_card}");
    assert!(!edit_card.contains("short/market"), "{edit_card}");
}

#[test]
fn schedule_tick_admits_research_cycle_and_fresh_db_seeds_no_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
    // 2026-12-07T01:00Z = 08:00 WIB; cycle slot 09:00 WIB = 02:00Z.
    let init_at = "2026-12-07T01:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap()
        .timestamp_millis();
    let mut store = Store::open(&state, init_at).unwrap();
    store.initialize_schedules(&settings, init_at).unwrap();
    let ids: Vec<String> = store
        .connection
        .prepare("SELECT external_id FROM schedules ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, vec!["research-cycle".to_string()]);
    let tick_at = init_at + 65 * 60_000; // 09:05 WIB, inside the window
    store.tick_schedules(tick_at, 100, 20, 100).unwrap();
    let (context, expires, created): (String, i64, i64) = store
        .connection
        .query_row(
            "SELECT context_json,expires_at,created_at FROM jobs ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let context: Value = serde_json::from_str(&context).unwrap();
    assert_eq!(context["kind"], "research_cycle");
    assert_eq!(
        context["cycle_id"],
        format!("cycle-{}", init_at + 60 * 60_000)
    );
    assert_eq!(expires - created, 86_400_000, "24h cycle expiry");
}

#[test]
fn settings_old_format_parses_and_bounds_rejected() {
    // Old VPS shape: market_short/market_article, no research/persona.
    let mut value: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    value["schedule"] = json!({
        "market_short": [{"hour": 9, "minute": 0}, {"hour": 17, "minute": 0}],
        "market_article": {"weekday": "saturday", "time": {"hour": 10, "minute": 0}}
    });
    value.as_object_mut().unwrap().remove("research");
    value.as_object_mut().unwrap().remove("persona");
    let parsed = Settings::parse(value.to_string().as_bytes()).unwrap();
    assert_eq!(parsed.schedule.research_cycle.len(), 1);
    assert_eq!(parsed.persona.context_gate, 7);
    assert_eq!(parsed.research.briefs_min, 3);

    let reject = |mutate: &dyn Fn(&mut Value)| {
        let mut value: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
        mutate(&mut value);
        assert!(Settings::parse(value.to_string().as_bytes()).is_err());
    };
    reject(&|value| value["persona"]["context_gate"] = json!(0));
    reject(&|value| value["persona"]["context_gate"] = json!(11));
    reject(&|value| value["persona"]["candidates_min"] = json!(4));
    reject(&|value| value["persona"]["candidates_max"] = json!(9));
    reject(&|value| value["persona"]["similarity_threshold"] = json!(1.5));
    reject(&|value| {
        value["research"]["briefs_min"] = json!(6);
        value["research"]["briefs_max"] = json!(3);
    });
    reject(&|value| value["research"]["news_feeds"] = json!(["http://example.org/feed"]));
    reject(&|value| value["schedule"]["research_cycle"] = json!([]));
}

#[test]
fn research_import_observe_and_draft_retirement_via_cli() {
    use clap::Parser;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    std::fs::create_dir_all(project.join("config")).unwrap();
    std::fs::write(project.join("config/settings.json"), DEFAULT_SETTINGS).unwrap();
    let run_cli = |args: &[&str]| {
        let mut argv = vec!["x-alpha", "--project-dir", project.to_str().unwrap()];
        argv.extend_from_slice(args);
        super::commands::execute(super::commands::Cli::try_parse_from(argv).unwrap())
    };
    // Malformed import fails closed and installs nothing.
    let bad = project.join("bad-trends.json");
    std::fs::write(&bad, "{not json").unwrap();
    assert!(run_cli(&["research", "import", "--file", bad.to_str().unwrap()]).is_err());
    assert!(!project.join("inputs/trends.json").exists());
    // Valid import installs atomically.
    let good = project.join("good-trends.json");
    std::fs::write(
        &good,
        json!({"schema_version": 1, "trends": [{
            "url": "https://x.com/example/status/9",
            "topic": "Agent drama",
            "what_happened": "An agent did a thing.",
            "published_at": fixtures::now().to_rfc3339(),
            "attested_by": "zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    run_cli(&["research", "import", "--file", good.to_str().unwrap()]).unwrap();
    assert!(project.join("inputs/trends.json").exists());
    // Observe appends with attested_by zyel-cli.
    run_cli(&["research", "observe", "--text", "The scanner beeped again"]).unwrap();
    run_cli(&[
        "research",
        "observe",
        "--text",
        "Rain on the warehouse roof",
    ])
    .unwrap();
    let observations: Value =
        serde_json::from_slice(&std::fs::read(project.join("inputs/observations.json")).unwrap())
            .unwrap();
    assert_eq!(observations["observations"].as_array().unwrap().len(), 2);
    assert_eq!(observations["observations"][0]["attested_by"], "zyel-cli");
    // Article drafts are parked; short drafts point at research cycle.
    let article = run_cli(&["draft", "--format", "article", "--lane", "market"]).unwrap_err();
    assert!(article.to_string().contains("parked"), "{article}");
    let short = run_cli(&["draft", "--format", "short", "--lane", "market"]).unwrap_err();
    assert!(short.to_string().contains("research cycle"), "{short}");
}

#[test]
fn failure_sim_sources_degrade_and_malformed_trends_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    // Reddit 500 + news timeout (server accepts, then stalls past the
    // 15s adapter timeout): the market brief still emits.
    let (reddit_base, reddit_handle) = server(vec![(500, "boom".into())]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let news_base = format!("http://{}", listener.local_addr().unwrap());
    let news_handle = thread::spawn(move || {
        if let Ok((_socket, _)) = listener.accept() {
            thread::sleep(Duration::from_secs(17));
        }
    });
    let config = ResearchConfig {
        reddit_subs: vec!["technology".into()],
        reddit_base_url: reddit_base,
        news_feeds: vec![format!("{news_base}/feed.xml")],
        trends_path: dir.path().join("missing-trends.json"),
        observations_path: dir.path().join("missing-observations.json"),
        ..Default::default()
    };
    let outcome = run_cycle(
        &config,
        "cycle-failure-sim",
        default_adapters(
            &config,
            Some(Arc::new(phase5_tests::market_snapshot())),
            Vec::new(),
        ),
        &[],
        fixtures::now(),
    );
    reddit_handle.join().unwrap();
    let _ = news_handle.join();
    assert_eq!(outcome.briefs.len(), 1, "market brief survives degradation");
    assert_eq!(
        outcome.briefs[0].source_kind,
        crate::research::brief::SourceKind::Market
    );
    assert!(
        outcome.source_errors.len() >= 2,
        "{:?}",
        outcome.source_errors
    );

    // Malformed trends.json: source error recorded, other briefs proceed.
    std::fs::write(dir.path().join("trends.json"), "{malformed").unwrap();
    let config = ResearchConfig {
        reddit_subs: Vec::new(),
        news_feeds: Vec::new(),
        trends_path: dir.path().join("trends.json"),
        observations_path: dir.path().join("missing-observations.json"),
        ..Default::default()
    };
    let outcome = run_cycle(
        &config,
        "cycle-malformed-trends",
        default_adapters(
            &config,
            Some(Arc::new(phase5_tests::market_snapshot())),
            Vec::new(),
        ),
        &[],
        fixtures::now(),
    );
    assert_eq!(outcome.briefs.len(), 1);
    assert!(outcome
        .source_errors
        .iter()
        .any(|error| error.source == "x_manual" && error.message.contains("fail closed")));
}

#[test]
fn two_engines_helpers_are_wired() {
    // Guard against the helper module drifting from the review paths:
    // shared URL validation is the M4 gate used by CLI and Telegram.
    assert!(two_engines::valid_shared_url(
        "https://x.com/example/status/1"
    ));
    assert!(!two_engines::valid_shared_url(
        "http://x.com/example/status/1"
    ));
    assert!(!two_engines::valid_shared_url("https://x.com/a b"));
}
