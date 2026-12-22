use super::{controller::Controller, recovery, workers};
use crate::{
    clock::{Clock, TestClock},
    config::{Settings, DEFAULT_SETTINGS},
    domain::{evidence::EvidenceSnapshot, ids::content_hash},
    editorial::fixtures,
    providers::*,
    retry::{self, Operation},
    scheduler::{ClockWatch, ScheduleDefinition},
    sources::{
        binance,
        market::{MarketError, MarketReply, MarketSource, Pair},
    },
    storage::{
        backup, migrations,
        repository::{self, Command},
        sqlite::{self, CommitFault, Store, StoreError},
    },
};
use chrono::TimeDelta;
use rusqlite::params;
use serde_json::json;
use std::{
    io::{BufRead, BufReader},
    process::{Command as Process, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

fn settings() -> Settings {
    Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap()
}
fn now() -> i64 {
    fixtures::now().timestamp_millis()
}
pub(crate) fn market_snapshot() -> EvidenceSnapshot {
    let pairs = vec![
        Pair {
            symbol: "BTCUSDT".into(),
            label: "BTCUSDT".into(),
            quote: "USDT".into(),
        },
        Pair {
            symbol: "ETHUSDT".into(),
            label: "ETHUSDT".into(),
            quote: "USDT".into(),
        },
        Pair {
            symbol: "SOLUSDT".into(),
            label: "SOLUSDT".into(),
            quote: "USDT".into(),
        },
    ];
    let body:Vec<_>=pairs.iter().map(|p|json!({"symbol":p.symbol,"lastPrice":"3000.0100","priceChangePercent":"-1.2500","volume":"200.000","quoteVolume":"12000000.0000","openTime":now()-86400000,"closeTime":now(),"highPrice":"100000","lowPrice":"1000","openPrice":"5000","count":200})).collect();
    let raw = serde_json::to_vec(&body).unwrap();
    EvidenceSnapshot::market(
        "live-fixture",
        fixtures::now(),
        raw.clone(),
        binance::decode(&raw, &pairs).unwrap(),
    )
    .unwrap()
}
struct Source {
    hang: bool,
    calls: Arc<AtomicUsize>,
}
impl MarketSource for Source {
    fn fetch(&mut self, _: &[Pair]) -> Result<MarketReply, MarketError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.hang {
            sqlite::test_checkpoint();
        }
        Ok(MarketReply {
            snapshot: market_snapshot(),
            cache_hit: false,
        })
    }
}
struct Provider {
    format: &'static str,
    opportunity: bool,
    hang: bool,
    fail: bool,
    calls: Arc<AtomicUsize>,
}
fn quota() -> QuotaStatus {
    let mut q = QuotaStatus::unknown();
    q.fresh = true;
    q.support = Support::Supported;
    q.free_eligibility = FreeEligibility::Eligible;
    q.credit_balance = Some(rust_decimal::Decimal::ZERO);
    q.free_proof = FreeProof::ZeroCreditBalance;
    q.requests_per_minute = Some(30);
    q.concurrent_requests = Some(1);
    q.daily_requests = Some(100);
    q.requests_used_today = Some(0);
    q.max_output_tokens = Some(8192);
    q
}
fn capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        model: "gpt-6-luna".into(),
        available: Some(true),
        context_tokens: Some(64000),
        max_output_tokens: Some(8192),
        structured_output: Support::Supported,
    }
}
impl ModelProvider for Provider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "phase5-fixture",
            adapter_version: "1",
        }
    }
    fn capabilities(&mut self, _: &str) -> Result<ProviderCapabilities, ProviderError> {
        Ok(capabilities())
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        Ok(quota())
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.hang {
            sqlite::test_checkpoint();
        }
        if self.fail {
            let mut error = ProviderError::new(
                ProviderCategory::TransientService,
                ProviderCode::TransientService,
                DeliveryCertainty::ResponseReceived,
            );
            error.retry_after = Some(fixtures::now() + TimeDelta::minutes(10));
            return Err(error);
        }
        let content = if self.format == "short" {
            serde_json::to_string(&fixtures::short_plan(&fixtures::short_brief(
                self.opportunity,
            )))
            .unwrap()
        } else {
            serde_json::to_string(&fixtures::article_plan(&fixtures::article_brief(
                self.opportunity,
            )))
            .unwrap()
        };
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
pub(crate) fn prepared_store(
    directory: &std::path::Path,
    format: &str,
    opportunity: bool,
) -> Store {
    let mut store = Store::open(directory, now()).unwrap();
    if opportunity {
        repository::enqueue(
            directory,
            "import",
            &Command::Import {
                raw: fixtures::opportunity_json().to_string(),
            },
            now(),
        )
        .unwrap();
    }
    repository::enqueue(
        directory,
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
pub(crate) fn controller(
    store: Store,
    format: &'static str,
    opportunity: bool,
    clock: Arc<TestClock>,
    calls: Arc<AtomicUsize>,
) -> Controller {
    Controller::new(
        store,
        settings(),
        clock,
        Box::new(Source {
            hang: false,
            calls: Arc::new(AtomicUsize::new(0)),
        }),
        Some(Box::new(Provider {
            format,
            opportunity,
            hang: false,
            fail: false,
            calls,
        })),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap()
}
pub(crate) fn step(controller: &mut Controller) {
    let turn = controller.turn(true).unwrap();
    if turn.in_flight {
        let event = controller
            .worker
            .as_ref()
            .unwrap()
            .events
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        controller
            .handle(event, controller.clock.now_utc().timestamp_millis())
            .unwrap();
    }
}
pub(crate) fn healthy(controller: &mut Controller) {
    controller.metadata = super::controller::Metadata {
        capabilities: Some(capabilities()),
        quota: Some(quota()),
        checked_at: Some(controller.clock.now_utc().timestamp_millis()),
        quota_reads: 1,
    };
}
pub(crate) fn into_store(mut controller: Controller) -> Store {
    controller.worker.take().unwrap().join().unwrap();
    controller.store
}
#[test]
fn four_content_paths_commit_their_own_revision_report_and_outbox() {
    for format in ["short", "article"] {
        for opportunity in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let clock = Arc::new(TestClock::new(fixtures::now()));
            let store = prepared_store(&dir.path().join("state"), format, opportunity);
            let calls = Arc::new(AtomicUsize::new(0));
            let mut c = controller(store, format, opportunity, clock, calls.clone());
            healthy(&mut c);
            for _ in 0..8 {
                step(&mut c);
                if c.store.job(1).unwrap().stage == "complete" {
                    break;
                }
            }
            assert_eq!(
                c.store.job(1).unwrap().stage,
                "complete",
                "{format}/{opportunity}"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let table = if format == "short" {
                "short_revisions"
            } else {
                "article_revisions"
            };
            for (query, expected) in [
                (format!("SELECT count(*) FROM {table}"), 1),
                (
                    "SELECT count(*) FROM validation_reports WHERE passed=1".into(),
                    1,
                ),
                (
                    "SELECT count(*) FROM outbox_deliveries WHERE state='blocked_package'".into(),
                    1,
                ),
            ] {
                assert_eq!(
                    c.store
                        .read()
                        .query_row(&query, [], |r| r.get::<_, i64>(0))
                        .unwrap(),
                    expected
                );
            }
            sqlite::integrity(c.store.read()).unwrap();
            c.worker.take().unwrap().join().unwrap();
        }
    }
}
#[test]
fn passing_revision_transaction_has_all_effects_or_none_at_commit_faults() {
    for fault in [CommitFault::Before, CommitFault::After] {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let store = prepared_store(&dir.path().join("state"), "short", true);
        let mut c = controller(store, "short", true, clock, Arc::new(AtomicUsize::new(0)));
        healthy(&mut c);
        step(&mut c);
        step(&mut c);
        assert_eq!(c.store.job(1).unwrap().stage, "candidate_saved");
        let job = c.store.job(1).unwrap();
        let snapshot =
            Arc::new(repository::load_snapshot(c.store.read(), job.snapshot.unwrap()).unwrap());
        let (_, record, _) = c.evaluate_report(&job, snapshot, now()).unwrap();
        let before: i64 = c
            .store
            .read()
            .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
            .unwrap();
        c.store.fault = fault;
        assert!(c
            .store
            .commit_revision(&job, &record.unwrap(), now())
            .is_err());
        c.store.fault = CommitFault::None;
        let expected = i64::from(matches!(fault, CommitFault::After));
        for table in [
            "drafts",
            "short_revisions",
            "validation_reports",
            "outbox_deliveries",
        ] {
            assert_eq!(
                c.store
                    .read()
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                expected
            );
        }
        assert_eq!(
            c.store
                .read()
                .query_row("SELECT count(*) FROM audit_events", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            before + 3 * expected
        );
        c.worker.take().unwrap().join().unwrap();
    }
}
#[test]
fn provider_preflight_runs_as_separate_persisted_operations_without_waiting_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let store = prepared_store(&dir.path().join("state"), "short", true);
    let mut c = controller(
        store,
        "short",
        true,
        clock.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    step(&mut c);
    assert_eq!(c.store.job(1).unwrap().attempts, 0);
    assert!(!c.turn(true).unwrap().in_flight);
    clock.advance(Duration::from_secs(10));
    step(&mut c);
    for _ in 0..6 {
        step(&mut c);
        if c.store.job(1).unwrap().stage == "complete" {
            break;
        }
    }
    assert_eq!(c.store.job(1).unwrap().stage, "complete");
    assert_eq!(
        c.store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='metadata'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    c.worker.take().unwrap().join().unwrap();
}
#[test]
fn daily_model_reservations_survive_restart_and_enforce_day_job_and_concurrency_caps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = prepared_store(&path, "article", false);
    for i in 1..8 {
        repository::enqueue(
            &path,
            &format!("draft-{i}"),
            &Command::Draft {
                format: "article".into(),
                lane: "market".into(),
                opportunity: None,
            },
            now(),
        )
        .unwrap();
    }
    store.process_commands(now(), 100, 20).unwrap();
    for i in 0..8 {
        let time = now() + i * 10000;
        let job = store.job(i + 1).unwrap();
        let attempt = store
            .reserve_operation(Some(&job), Operation::ModelPost, json!({}), time, 8, 6000)
            .unwrap();
        assert!(matches!(
            store.reserve_operation(
                Some(&store.job(i + 1).unwrap()),
                Operation::ModelPost,
                json!({}),
                time + 6000,
                8,
                6000
            ),
            Err(StoreError::Blocked)
        ));
        drop(store);
        store = Store::open(&path, time).unwrap();
        recovery::reconcile(&mut store, time).unwrap();
        assert_eq!(
            store
                .read()
                .query_row("SELECT outcome FROM attempts WHERE id=?1", [attempt], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "outcome_unknown"
        );
        // Another job is allowed after the persisted breaker cooldown; this test isolates reservations.
        store
            .service_outcome(Operation::ModelPost, None, time)
            .unwrap();
    }
    let job = store.job(1).unwrap();
    assert!(matches!(
        store.reserve_operation(
            Some(&job),
            Operation::ModelPost,
            json!({}),
            now() + 80000,
            8,
            6000
        ),
        Err(StoreError::Blocked)
    ));
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='model'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        8
    );
    // UTC midnight is a new reservation day; unknown responses did not refund yesterday.
    let tomorrow = "2026-12-08T00:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap()
        .timestamp_millis();
    store
        .read()
        .execute(
            "UPDATE jobs SET expires_at=?1 WHERE id=1",
            [tomorrow + 21600000],
        )
        .unwrap();
    store
        .reserve_operation(
            Some(&store.job(1).unwrap()),
            Operation::ModelPost,
            json!({}),
            tomorrow,
            8,
            6000,
        )
        .unwrap();
}
#[test]
fn schedule_catchup_capacity_edit_versions_and_midnight_are_durable() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state"), now()).unwrap();
    let definition = ScheduleDefinition {
        id: "daily".into(),
        kind: "legacy".into(),
        format: "short".into(),
        lane: "market".into(),
        opportunity: None,
        hour: 17,
        minute: 0,
        weekdays: 127,
        offset_minutes: 420,
    };
    store
        .write(
            now() - 3 * 86400000,
            "test_schedule",
            None,
            json!({}),
            |tx| crate::scheduler::set(tx, &definition, now() - 3 * 86400000),
        )
        .unwrap();
    store.tick_schedules(now() + 1800000, 100, 20, 8).unwrap();
    store.tick_schedules(now() + 1800000, 100, 20, 8).unwrap();
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM schedule_slots WHERE disposition='skipped_missed'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    store
        .write(now() + 2000000, "test_schedule", None, json!({}), |tx| {
            crate::scheduler::set(tx, &definition, now() + 2000000)
        })
        .unwrap();
    let tomorrow = now() + 86400000;
    store.tick_schedules(tomorrow, 1, 20, 8).unwrap();
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM schedule_slots WHERE disposition='deferred_capacity'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    store.tick_schedules(tomorrow + 1800001, 1, 20, 8).unwrap();
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM schedule_slots WHERE reason='capacity_cutoff'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .read()
            .query_row("SELECT version FROM schedules", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    let midnight = ScheduleDefinition {
        id: "midnight".into(),
        hour: 0,
        minute: 0,
        ..definition
    };
    let utc_midnight = fixtures::now()
        .date_naive()
        .and_hms_opt(17, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    store
        .write(now(), "test_schedule", None, json!({}), |tx| {
            crate::scheduler::set(tx, &midnight, now())
        })
        .unwrap();
    store.tick_schedules(utc_midnight, 100, 20, 8).unwrap();
    assert_eq!(store.read().query_row("SELECT count(*) FROM schedule_slots s JOIN schedules d ON d.id=s.schedule_id WHERE d.external_id='midnight' AND scheduled_at_utc=?1",[utc_midnight],|r|r.get::<_,i64>(0)).unwrap(),1);
}
#[test]
fn clock_forward_and_reversal_block_admission_and_saved_candidate_freshness() {
    for jump in [TimeDelta::minutes(6), TimeDelta::minutes(-6)] {
        let clock = TestClock::new(fixtures::now());
        let mut watch = ClockWatch::default();
        assert!(watch.observe(&clock));
        clock.advance(Duration::from_secs(1));
        clock.shift_utc(jump);
        assert!(!watch.observe(&clock));
    }
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let store = prepared_store(&dir.path().join("state"), "short", true);
    let mut c = controller(
        store,
        "short",
        true,
        clock.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    healthy(&mut c);
    step(&mut c);
    step(&mut c);
    clock.shift_utc(TimeDelta::minutes(6));
    c.turn(true).unwrap();
    assert_eq!(c.store.job(1).unwrap().stage, "candidate_saved");
    assert!(c
        .store
        .read()
        .query_row("SELECT clock_blocked FROM service_state", [], |r| r
            .get::<_, bool>(0))
        .unwrap());
    c.worker.take().unwrap().join().unwrap();
}
#[test]
fn backoff_and_breaker_state_survive_restart_and_do_not_busy_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let store = prepared_store(&path, "article", true);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut c = controller(store, "article", true, clock.clone(), calls.clone());
    healthy(&mut c);
    c.worker.take().unwrap().join().unwrap();
    c.worker = Some(
        workers::ContentWorker::start(
            Box::new(Source {
                hang: false,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
            Some(Box::new(Provider {
                format: "article",
                opportunity: true,
                hang: false,
                fail: true,
                calls: calls.clone(),
            })),
        )
        .unwrap(),
    );
    step(&mut c);
    step(&mut c);
    step(&mut c);
    assert_eq!(c.store.job(1).unwrap().stage, "retry_wait");
    let due = c.store.job(1).unwrap().not_before;
    assert!(due >= now() + 600000);
    for _ in 0..25 {
        assert!(!c.turn(true).unwrap().in_flight);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for _ in 0..2 {
        c.store
            .service_outcome(
                Operation::ModelPost,
                Some(retry::Failure {
                    kind: retry::FailureKind::Http(503),
                    certainty: DeliveryCertainty::ResponseReceived,
                    retry_after: None,
                    reset_at: None,
                }),
                now(),
            )
            .unwrap();
    }
    c.worker.take().unwrap().join().unwrap();
    drop(c);
    let reopened = Store::open(&path, now()).unwrap();
    assert!(matches!(
        reopened.services().unwrap().provider.breaker.state,
        retry::BreakerState::Open { .. }
    ));
    assert_eq!(reopened.job(1).unwrap().not_before, due);
}
#[test]
fn bounded_role_channels_apply_backpressure_without_dropping_results() {
    let (dispatch, rx) = workers::dispatch_channel();
    dispatch.try_send(1).unwrap();
    assert!(dispatch.try_send(2).is_err());
    assert_eq!(rx.recv().unwrap(), 1);
    let (events, rx) = workers::event_channel();
    for value in 0..8 {
        events.try_send(value).unwrap();
    }
    assert!(events.try_send(8).is_err());
    for value in 0..8 {
        assert_eq!(rx.recv().unwrap(), value);
    }
    let (ack, rx) = workers::acknowledgment_channel();
    ack.try_send(true).unwrap();
    assert!(ack.try_send(false).is_err());
    assert!(rx.recv().unwrap());
}

enum Planned {
    Good,
    Bad,
    Transient(u16),
    Authentication,
    Panic,
}
struct SequenceProvider {
    inner: Provider,
    steps: std::collections::VecDeque<Planned>,
}
impl ModelProvider for SequenceProvider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "sequence-fixture",
            adapter_version: "2",
        }
    }
    fn capabilities(&mut self, model: &str) -> Result<ProviderCapabilities, ProviderError> {
        self.inner.capabilities(model)
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        self.inner.quota_status()
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        match self
            .steps
            .pop_front()
            .expect("no extra model POST is allowed")
        {
            Planned::Good => self.inner.complete(request),
            Planned::Bad => {
                let mut response = self.inner.complete(request)?;
                response.assistant_content = "{}".into();
                response.raw_response = PrivateBytes::new(b"{}".to_vec());
                Ok(response)
            }
            Planned::Transient(status) => {
                self.inner.calls.fetch_add(1, Ordering::SeqCst);
                let mut error = ProviderError::new(
                    if status == 429 {
                        ProviderCategory::RateLimit
                    } else {
                        ProviderCategory::TransientService
                    },
                    if status == 429 {
                        ProviderCode::RateLimited
                    } else {
                        ProviderCode::TransientService
                    },
                    DeliveryCertainty::ResponseReceived,
                );
                error.http_status = Some(status);
                Err(error)
            }
            Planned::Authentication => {
                self.inner.calls.fetch_add(1, Ordering::SeqCst);
                Err(ProviderError::new(
                    ProviderCategory::Authentication,
                    ProviderCode::Authentication,
                    DeliveryCertainty::ResponseReceived,
                ))
            }
            Planned::Panic => panic!("fixture provider panic"),
        }
    }
}
fn scripted_controller(
    steps: Vec<Planned>,
) -> (
    tempfile::TempDir,
    Controller,
    Arc<TestClock>,
    Arc<AtomicUsize>,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = prepared_store(&dir.path().join("state"), "short", true);
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = SequenceProvider {
        inner: Provider {
            format: "short",
            opportunity: true,
            hang: false,
            fail: false,
            calls: calls.clone(),
        },
        steps: steps.into(),
    };
    let mut c = Controller::new(
        store,
        settings(),
        clock.clone(),
        Box::new(Source {
            hang: false,
            calls: Arc::new(AtomicUsize::new(0)),
        }),
        Some(Box::new(provider)),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    healthy(&mut c);
    (dir, c, clock, calls)
}
#[test]
fn transport_retries_and_one_repair_share_three_posts_and_two_candidates() {
    for steps in [
        vec![Planned::Transient(503), Planned::Bad, Planned::Good],
        vec![
            Planned::Bad,
            Planned::Transient(429),
            Planned::Transient(503),
        ],
    ] {
        let (_dir, mut c, clock, calls) = scripted_controller(steps);
        for _ in 0..24 {
            let job = c.store.job(1).unwrap();
            if matches!(
                job.stage.as_str(),
                "complete" | "input_failed" | "quality_failed"
            ) {
                break;
            }
            if job.not_before > clock.now_utc().timestamp_millis() {
                clock.advance(Duration::from_millis(
                    (job.not_before - clock.now_utc().timestamp_millis()) as u64,
                ));
            }
            step(&mut c);
        }
        let job = c.store.job(1).unwrap();
        assert_eq!(job.attempts, 3);
        assert_eq!(job.repairs, 1);
        assert!(job.candidates <= 2);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(matches!(job.stage.as_str(), "complete" | "input_failed"));
        assert_eq!(
            c.store
                .read()
                .query_row(
                    "SELECT count(*) FROM validation_reports WHERE passed=0",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        c.worker.take().unwrap().join().unwrap();
    }
}
#[test]
fn authentication_is_a_persistent_blocker_without_opening_the_breaker() {
    let (_dir, mut c, _clock, calls) = scripted_controller(vec![Planned::Authentication]);
    for _ in 0..3 {
        step(&mut c);
    }
    assert_eq!(c.store.job(1).unwrap().stage, "blocked");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let state = c.store.services().unwrap().provider;
    assert!(state.blocker.is_some());
    assert_eq!(state.breaker.state, retry::BreakerState::Closed);
    let path = c.store.directory().to_path_buf();
    c.worker.take().unwrap().join().unwrap();
    drop(c);
    let store = Store::open(&path, now()).unwrap();
    assert!(store.services().unwrap().provider.blocker.is_some());
}
#[test]
fn provider_panic_and_storage_busy_stop_new_external_dispatch() {
    let (_dir, mut c, _clock, calls) = scripted_controller(vec![Planned::Panic]);
    step(&mut c);
    let turn = c.turn(true).unwrap();
    assert!(turn.in_flight);
    let event = c
        .worker
        .as_ref()
        .unwrap()
        .events
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert!(c.handle(event, now()).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    c.worker.take().unwrap().join().unwrap();
    let (_dir, mut c, _clock, calls) = scripted_controller(vec![Planned::Good]);
    let other = sqlite::writer(&c.store.directory().join(sqlite::DATABASE)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    c.store.connection.busy_timeout(Duration::ZERO).unwrap();
    assert!(c.turn(true).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(c.store.retry_waits, vec![100, 300]);
    other.execute_batch("ROLLBACK").unwrap();
    c.worker.take().unwrap().join().unwrap();
}
#[test]
fn authoritative_catalog_reuses_unchanged_versions_and_blocks_revoked_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let store = prepared_store(&path, "short", true);
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let mut c = controller(store, "short", true, clock, Arc::new(AtomicUsize::new(0)));
    healthy(&mut c);
    for _ in 0..4 {
        step(&mut c);
    }
    assert_eq!(c.store.job(1).unwrap().stage, "complete");
    let before: i64 = c
        .store
        .read()
        .query_row("SELECT snapshot_id FROM opportunities", [], |r| r.get(0))
        .unwrap();
    repository::enqueue(
        &path,
        "same-import",
        &Command::Import {
            raw: fixtures::opportunity_json().to_string(),
        },
        now() + 1,
    )
    .unwrap();
    c.store.process_commands(now() + 1, 100, 20).unwrap();
    assert_eq!(
        c.store
            .read()
            .query_row("SELECT snapshot_id FROM opportunities", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        before
    );
    repository::enqueue(
        &path,
        "revoke",
        &Command::Import {
            raw: json!({"schema_version":1,"opportunities":[]}).to_string(),
        },
        now() + 2,
    )
    .unwrap();
    c.store.process_commands(now() + 2, 100, 20).unwrap();
    recovery::reevaluate(&mut c.store, now() + 2).unwrap();
    assert_eq!(
        c.store
            .read()
            .query_row("SELECT lifecycle FROM drafts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "expired"
    );
    c.worker.take().unwrap().join().unwrap();
}
#[test]
fn restore_records_entities_created_after_backup_as_unresolved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = prepared_store(&path, "short", true);
    let receipt = store.backup(now()).unwrap();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let mut c = controller(store, "short", true, clock, Arc::new(AtomicUsize::new(0)));
    healthy(&mut c);
    for _ in 0..4 {
        step(&mut c);
    }
    assert_eq!(c.store.job(1).unwrap().stage, "complete");
    c.worker.take().unwrap().join().unwrap();
    drop(c);
    backup::restore(&path, &receipt.file, now() + 1000).unwrap();
    let mut restored = Store::open(&path, now() + 1000).unwrap();
    // The new draft, delivery, and all three prepared review/copy/control parts
    // were created after the backup and each require reconciliation.
    assert_eq!(restored.read().query_row("SELECT count(*) FROM restore_reconciliation WHERE reason='post_backup_entity' AND resolved_at IS NULL",[],|r|r.get::<_,i64>(0)).unwrap(),5);
    repository::enqueue(&path, "resume", &Command::Resume, now() + 1000).unwrap();
    restored.process_commands(now() + 1000, 100, 20).unwrap();
    assert!(restored
        .read()
        .query_row("SELECT generation_paused FROM service_state", [], |r| r
            .get::<_, bool>(0))
        .unwrap());
}

#[test]
fn daily_backup_catches_up_once_and_has_priority_over_content_dispatch() {
    let (_dir, mut c, clock, calls) = scripted_controller(vec![Planned::Good]);
    repository::enqueue(c.store.directory(), "pause", &Command::Pause, now()).unwrap();
    let first = c.turn(false).unwrap();
    assert!(first.in_flight);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let event = c
        .worker
        .as_ref()
        .unwrap()
        .events
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert!(matches!(event.outcome, workers::Outcome::Backup(_)));
    c.handle(event, now()).unwrap();
    assert!(!c.turn(false).unwrap().in_flight);
    assert_eq!(
        c.store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='backup'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    clock.advance(Duration::from_secs(86400));
    let next = c.turn(false).unwrap();
    assert!(next.in_flight);
    let event = c
        .worker
        .as_ref()
        .unwrap()
        .events
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    c.handle(event, clock.now_utc().timestamp_millis()).unwrap();
    assert_eq!(
        c.store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='backup'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    c.worker.take().unwrap().join().unwrap();
}

#[test]
fn late_model_result_is_retained_without_current_revision_or_outbox_effects() {
    let (_dir, mut c, _clock, _calls) = scripted_controller(vec![Planned::Good]);
    step(&mut c);
    let turn = c.turn(true).unwrap();
    assert!(turn.in_flight);
    let event = c
        .worker
        .as_ref()
        .unwrap()
        .events
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    let job = c.store.job(1).unwrap();
    c.store
        .transition(&job, "canceled", "operator", now(), now())
        .unwrap();
    c.handle(event, now()).unwrap();
    assert_eq!(c.store.job(1).unwrap().stage, "canceled");
    assert_eq!(c.store.job(1).unwrap().candidates, 0);
    assert_eq!(c.store.read().query_row("SELECT count(*) FROM attempts WHERE response_json IS NOT NULL AND outcome='received'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(
        c.store
            .read()
            .query_row("SELECT count(*) FROM outbox_deliveries", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    c.worker.take().unwrap().join().unwrap();
}

#[test]
fn crash_child_checkpoint() {
    let Ok(case) = std::env::var("SQ_ALPHA_TEST_CRASH_CASE") else {
        return;
    };
    let path = std::path::PathBuf::from(std::env::var("SQ_ALPHA_TEST_STATE").unwrap());
    if case == "backup" {
        let mut store = Store::open(&path, now()).unwrap();
        std::env::set_var("SQ_ALPHA_TEST_BACKUP_STOP", "1");
        let _ = store.backup(now() + 1000);
        return;
    }
    if case == "migration" {
        std::env::set_var("SQ_ALPHA_TEST_MIGRATION_STOP", "1");
        let _ = Store::open(&path, now());
        return;
    }
    let store = prepared_store(&path, "short", case != "fetching");
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let provider = Provider {
        format: "short",
        opportunity: true,
        hang: case == "provider",
        fail: false,
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let mut c = Controller::new(
        store,
        settings(),
        clock,
        Box::new(Source {
            hang: case == "fetching",
            calls: Arc::new(AtomicUsize::new(0)),
        }),
        Some(Box::new(provider)),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    healthy(&mut c);
    c.store.pause = match case.as_str() {
        "saving_candidate" => Some(("candidate_saved", false)),
        "validating" => Some(("validation_started", true)),
        "committing" => Some(("revision_current", false)),
        "committed" => Some(("revision_current", true)),
        _ => None,
    };
    if case == "send" {
        for _ in 0..6 {
            step(&mut c);
            if c.store.job(1).unwrap().stage == "complete" {
                break;
            }
        }
        c.store.write(now(),"send_started",None,json!({}),|tx|{tx.execute("UPDATE outbox_parts SET state='sending' WHERE id=(SELECT min(id) FROM outbox_parts)",[])?;Ok(())}).unwrap();
        sqlite::test_checkpoint();
    }
    c.run(true).unwrap();
    panic!("requested crash checkpoint was not reached");
}
fn kill_child(path: &std::path::Path, case: &str) {
    let mut child = Process::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "app::phase5_tests::crash_child_checkpoint",
            "--nocapture",
        ])
        .env("SQ_ALPHA_TEST_CRASH_CASE", case)
        .env("SQ_ALPHA_TEST_STATE", path)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert!(
            reader.read_line(&mut line).unwrap() > 0,
            "child exited before checkpoint: {case}"
        );
        if line.trim() == "checkpoint" {
            break;
        }
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
}
#[test]
fn actual_process_kills_recover_network_candidate_validation_and_commit_boundaries() {
    for case in [
        "fetching",
        "provider",
        "saving_candidate",
        "validating",
        "committing",
        "committed",
        "send",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        kill_child(&path, case);
        let mut store = Store::open(&path, now()).unwrap();
        recovery::reconcile(&mut store, now()).unwrap();
        match case {
            "fetching" | "provider" | "saving_candidate" => {
                assert_eq!(store.job(1).unwrap().stage, "retry_wait");
                assert_eq!(
                    store
                        .read()
                        .query_row(
                            "SELECT count(*) FROM attempts WHERE outcome='outcome_unknown'",
                            [],
                            |r| r.get::<_, i64>(0)
                        )
                        .unwrap(),
                    1
                );
                if case != "fetching" {
                    assert_eq!(store.job(1).unwrap().attempts, 1);
                }
            }
            "send" => {
                assert_eq!(
                    store
                        .read()
                        .query_row("SELECT state FROM outbox_parts WHERE id=(SELECT min(id) FROM outbox_parts)", [], |r| r
                            .get::<_, String>(0))
                        .unwrap(),
                    "uncertain"
                );
            }
            _ => {
                let clock = Arc::new(TestClock::new(fixtures::now()));
                let mut c = Controller::new(
                    store,
                    settings(),
                    clock,
                    Box::new(Source {
                        hang: false,
                        calls: Arc::new(AtomicUsize::new(0)),
                    }),
                    None,
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap();
                for _ in 0..3 {
                    step(&mut c);
                }
                assert_eq!(c.store.job(1).unwrap().stage, "complete");
                assert_eq!(
                    c.store
                        .read()
                        .query_row("SELECT count(*) FROM short_revisions", [], |r| r
                            .get::<_, i64>(0))
                        .unwrap(),
                    1
                );
                c.worker.take().unwrap().join().unwrap();
                continue;
            }
        }
        sqlite::integrity(store.read()).unwrap();
    }
}
#[test]
fn killing_backup_or_migration_preserves_previous_verified_snapshot_and_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = prepared_store(&path, "short", true);
    let receipt = store.backup(now()).unwrap();
    drop(store);
    kill_child(&path, "backup");
    backup::verify(&receipt.file).unwrap();
    let store = Store::open(&path, now()).unwrap();
    sqlite::integrity(store.read()).unwrap();
    drop(store);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    sqlite::private_directory(&path).unwrap();
    let mut c = sqlite::writer(&path.join(sqlite::DATABASE)).unwrap();
    let tx = c.transaction().unwrap();
    tx.execute_batch(migrations::MIGRATIONS[0].1).unwrap();
    tx.execute(
        "INSERT INTO schema_migrations(version,checksum,applied_at) VALUES(1,?1,?2)",
        params![content_hash(migrations::MIGRATIONS[0].1.as_bytes()), now()],
    )
    .unwrap();
    tx.execute("INSERT INTO service_state(id,schema_version,installation_id,review_namespace,last_healthy_tick) VALUES(1,2,'installation','0123456789abcdef',?1)",[now()]).unwrap();
    tx.pragma_update(None, "user_version", 1).unwrap();
    tx.commit().unwrap();
    drop(c);
    kill_child(&path, "migration");
    let store = Store::open(&path, now()).unwrap();
    assert_eq!(
        migrations::verify(store.read()).unwrap(),
        migrations::VERSION
    );
    assert_eq!(
        store
            .read()
            .query_row("SELECT installation_id FROM service_state", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "installation"
    );
}

#[test]
fn advance_evidence_failure_fails_the_job_not_the_controller() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let store = prepared_store(&dir.path().join("state"), "short", false);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut c = controller(store, "short", false, clock, calls.clone());
    healthy(&mut c);
    step(&mut c);
    let job = c.store.job(1).unwrap();
    assert_eq!(job.stage, "evidence_ready");
    // Simulate a pre-canonicalization snapshot row whose recorded hash can
    // never match a reload: advancing must fail this job, not the process.
    // Snapshots are immutable, so clone the row with a poisoned hash and
    // rebind the job to the clone.
    c.store
        .read()
        .execute(
            "INSERT INTO source_snapshots(snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash) SELECT 'poisoned-key',schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,'poisoned',normalized_hash FROM source_snapshots WHERE id=?1",
            [job.snapshot.unwrap()],
        )
        .unwrap();
    let poisoned = c.store.read().last_insert_rowid();
    c.store
        .read()
        .execute("UPDATE jobs SET snapshot_id=?1 WHERE id=1", [poisoned])
        .unwrap();
    step(&mut c);
    let job = c.store.job(1).unwrap();
    assert_eq!(job.stage, "input_failed");
    let reason: String = c
        .store
        .read()
        .query_row("SELECT terminal_reason FROM jobs WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(reason, "advance_input_invalid");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // The controller keeps serving later turns.
    step(&mut c);
    c.worker.take().unwrap().join().unwrap();
}

/// Clone a snapshot row with a poisoned recorded hash (the
/// pre-canonicalization row class) and return the clone's id.
fn poison_snapshot(c: &Controller, snapshot: i64) -> i64 {
    c.store
        .read()
        .execute(
            "INSERT INTO source_snapshots(snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash) SELECT 'poisoned-key-' || ?1,schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,'poisoned',normalized_hash FROM source_snapshots WHERE id=?1",
            [snapshot],
        )
        .unwrap();
    c.store.read().last_insert_rowid()
}

#[test]
fn stored_input_containment_never_swallows_systemic_errors() {
    // H3 guardrail: only per-job/draft stored-content errors are
    // contained; systemic storage errors still propagate.
    assert!(StoreError::Schema.is_stored_input());
    assert!(StoreError::Input.is_stored_input());
    assert!(
        StoreError::Payload(serde_json::from_str::<serde_json::Value>("{").unwrap_err())
            .is_stored_input()
    );
    for error in [
        StoreError::Sql(rusqlite::Error::QueryReturnedNoRows),
        StoreError::Io(std::io::Error::other("io")),
        StoreError::Conflict,
        StoreError::Blocked,
        StoreError::QueueFull,
        StoreError::Permissions,
        StoreError::AlreadyRunning,
        StoreError::Injected,
    ] {
        assert!(!error.is_stored_input(), "{error:?}");
    }
}

#[test]
fn evaluate_poisoned_snapshot_fails_job_not_controller_candidate_saved_and_validating() {
    // H3: the advance() containment must also cover evaluate() in
    // candidate_saved and validating (the restart re-queue state).
    for validating in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let store = prepared_store(&dir.path().join("state"), "short", false);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut c = controller(store, "short", false, clock.clone(), calls.clone());
        healthy(&mut c);
        step(&mut c);
        step(&mut c);
        let job = c.store.job(1).unwrap();
        assert_eq!(job.stage, "candidate_saved", "validating={validating}");
        let poisoned = poison_snapshot(&c, job.snapshot.unwrap());
        c.store
            .read()
            .execute("UPDATE jobs SET snapshot_id=?1 WHERE id=1", [poisoned])
            .unwrap();
        if validating {
            // Simulate a restart: validating is re-queued to
            // candidate_saved by reconcile, then evaluated again. The
            // poisoned snapshot must fail the job, not crash-loop.
            c.store
                .read()
                .execute("UPDATE jobs SET stage='validating' WHERE id=1", [])
                .unwrap();
            let store = into_store(c);
            c = controller(store, "short", false, clock.clone(), calls.clone());
            healthy(&mut c);
            assert_eq!(c.store.job(1).unwrap().stage, "candidate_saved");
        }
        step(&mut c);
        let job = c.store.job(1).unwrap();
        assert_eq!(job.stage, "input_failed", "validating={validating}");
        let reason: String = c
            .store
            .read()
            .query_row("SELECT terminal_reason FROM jobs WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(reason, "evaluate_input_invalid");
        // Subsequent turns and a restart proceed.
        step(&mut c);
        let store = into_store(c);
        let mut c = controller(store, "short", false, clock, calls);
        healthy(&mut c);
        step(&mut c);
        assert_eq!(c.store.job(1).unwrap().stage, "input_failed");
        c.worker.take().unwrap().join().unwrap();
    }
}
