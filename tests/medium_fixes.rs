use chrono::DateTime;
use x_alpha::{
    scheduler::ScheduleDefinition,
    storage::{
        repository::{self, Command},
        sqlite::{self, Store},
    },
};

fn now() -> i64 {
    DateTime::parse_from_rfc3339("2026-12-07T01:59:00Z")
        .unwrap()
        .timestamp_millis()
}

fn schedule(format: &str) -> ScheduleDefinition {
    ScheduleDefinition {
        id: "regression".into(),
        kind: "legacy".into(),
        format: format.into(),
        lane: "market".into(),
        opportunity: None,
        hour: 9,
        minute: 0,
        weekdays: 127,
        offset_minutes: 420,
    }
}

fn command(store: &mut Store, id: &str, command: Command, at: i64) {
    repository::enqueue(store.directory(), id, &command, at).unwrap();
    store.process_commands(at, 100, 20).unwrap();
}

fn deferred(store: &mut Store) {
    command(
        store,
        "set",
        Command::ScheduleSet {
            definition: schedule("short"),
        },
        now(),
    );
    store.tick_schedules(now() + 60_000, 0, 20, 8).unwrap();
    let disposition: String = store
        .read()
        .query_row("SELECT disposition FROM schedule_slots", [], |r| r.get(0))
        .unwrap();
    assert_eq!(disposition, "deferred_capacity");
}

#[cfg(unix)]
#[test]
fn d12_database_file_aliases_cannot_acquire_another_controller() {
    let root = tempfile::tempdir().unwrap();
    let primary = root.path().join("primary");
    let _first = Store::open(&primary, now()).unwrap();
    for hard_link in [false, true] {
        let alias = root
            .path()
            .join(if hard_link { "hard" } else { "symbolic" });
        sqlite::private_directory(&alias).unwrap();
        if hard_link {
            std::fs::hard_link(primary.join(sqlite::DATABASE), alias.join(sqlite::DATABASE))
                .unwrap();
        } else {
            std::os::unix::fs::symlink(
                primary.join(sqlite::DATABASE),
                alias.join(sqlite::DATABASE),
            )
            .unwrap();
        }
        assert!(
            Store::open(&alias, now()).is_err(),
            "database aliases must not create another owner"
        );
    }
}

#[test]
fn d13_disabled_deferred_schedule_never_admits_work() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(&root.path().join("state"), now()).unwrap();
    deferred(&mut store);
    command(
        &mut store,
        "disable",
        Command::ScheduleDisable {
            id: "regression".into(),
        },
        now() + 61_000,
    );
    store.tick_schedules(now() + 62_000, 100, 20, 8).unwrap();
    let jobs: i64 = store
        .read()
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(jobs, 0);
    let reason: String = store
        .read()
        .query_row("SELECT reason FROM schedule_slots", [], |r| r.get(0))
        .unwrap();
    assert_eq!(reason, "schedule_changed");
}

#[test]
fn d13_edited_deferred_schedule_never_admits_its_old_definition() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(&root.path().join("state"), now()).unwrap();
    deferred(&mut store);
    command(
        &mut store,
        "replace",
        Command::ScheduleSet {
            definition: schedule("article"),
        },
        now() + 61_000,
    );
    store.tick_schedules(now() + 62_000, 100, 20, 8).unwrap();
    let jobs: i64 = store
        .read()
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(jobs, 0);
}

#[test]
fn d16_idle_schedule_ticks_leave_audit_and_cursors_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(&root.path().join("state"), now()).unwrap();
    command(
        &mut store,
        "set",
        Command::ScheduleSet {
            definition: schedule("short"),
        },
        now(),
    );
    let before: i64 = store
        .read()
        .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
        .unwrap();
    for second in 1..60 {
        store
            .tick_schedules(now() + second * 1000, 100, 20, 8)
            .unwrap();
    }
    let after: i64 = store
        .read()
        .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before);
    let cursor: i64 = store
        .read()
        .query_row("SELECT cursor FROM schedules", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cursor, now());
    store.tick_schedules(now() + 60_000, 100, 20, 8).unwrap();
    store.tick_schedules(now() + 60_001, 100, 20, 8).unwrap();
    let jobs: i64 = store
        .read()
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(jobs, 1);
}

#[test]
fn d26_retry_atomically_cancels_the_blocked_original() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(&root.path().join("state"), now()).unwrap();
    command(
        &mut store,
        "draft",
        Command::Draft {
            format: "short".into(),
            lane: "market".into(),
            opportunity: None,
        },
        now(),
    );
    store.read().execute("UPDATE jobs SET stage='blocked',resume_stage='evidence_ready',attempts_used=1,candidates_used=1 WHERE id=1",[]).unwrap();
    command(&mut store, "retry", Command::Retry { job: 1 }, now() + 1000);
    let original = store.job(1).unwrap();
    assert_eq!(original.stage, "canceled");
    assert_eq!(original.attempts, 1);
    assert_eq!(original.candidates, 1);
    let runnable:i64=store.read().query_row("SELECT count(*) FROM jobs WHERE stage NOT IN('complete','quality_failed','input_failed','expired','canceled','deduplicated')",[],|r|r.get(0)).unwrap();
    assert_eq!(runnable, 1);
    command(&mut store, "retry", Command::Retry { job: 1 }, now() + 2000);
    let total: i64 = store
        .read()
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 2);
}

// ---- D14 controller-level coverage (mirrors tests/failure_sim.rs patterns) ----
use chrono::Utc;
use rust_decimal::Decimal;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use x_alpha::{
    app::controller::Controller,
    clock::{Clock, TestClock},
    config::{Settings, DEFAULT_SETTINGS},
    providers::{
        CompletionRequest, CompletionResponse, DeliveryCertainty, FreeEligibility, FreeProof,
        ModelProvider, ProviderCapabilities, ProviderCategory, ProviderCode, ProviderError,
        ProviderIdentity, QuotaStatus, Support,
    },
    sources::market::{MarketError, MarketReply, MarketSource, Pair},
};

struct UnusedMarket;
impl MarketSource for UnusedMarket {
    fn fetch(&mut self, _: &[Pair]) -> Result<MarketReply, MarketError> {
        panic!("opportunity tests must not acquire market evidence")
    }
}

fn healthy_capabilities(model: &str) -> ProviderCapabilities {
    ProviderCapabilities {
        model: model.to_owned(),
        available: Some(true),
        context_tokens: Some(64000),
        max_output_tokens: Some(8192),
        structured_output: Support::Supported,
    }
}

fn healthy_quota() -> QuotaStatus {
    let mut q = QuotaStatus::unknown();
    q.fresh = true;
    q.support = Support::Supported;
    q.free_eligibility = FreeEligibility::Eligible;
    q.credit_balance = Some(Decimal::ZERO);
    q.free_proof = FreeProof::ZeroCreditBalance;
    q.requests_per_minute = Some(30);
    q.concurrent_requests = Some(1);
    q.daily_requests = Some(100);
    q.requests_used_today = Some(0);
    q.max_output_tokens = Some(8192);
    q
}

/// A provider whose completion blocks on a gate, then refuses without starting
/// transport once the request deadline has passed — the adapter's deadline
/// behavior, with the transport start observable.
struct DeadlineRefusingProvider {
    clock: Arc<TestClock>,
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
    deadline: Arc<Mutex<Option<DateTime<Utc>>>>,
    transport_starts: Arc<AtomicUsize>,
}

impl ModelProvider for DeadlineRefusingProvider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "deadline-refusing",
            adapter_version: "1",
        }
    }
    fn capabilities(&mut self, model: &str) -> Result<ProviderCapabilities, ProviderError> {
        Ok(healthy_capabilities(model))
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        Ok(healthy_quota())
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        *self.deadline.lock().unwrap() = Some(request.deadline);
        self.entered.send(()).unwrap();
        self.release.recv_timeout(Duration::from_secs(30)).unwrap();
        if self.clock.now_utc() > request.deadline {
            return Err(ProviderError::new(
                ProviderCategory::Timeout,
                ProviderCode::DeadlineExceeded,
                DeliveryCertainty::NotDispatched,
            ));
        }
        // The test releases the gate only after midnight, so reaching here
        // means transport started inside the charged day: count it and fail
        // loudly through the transport_starts assertion.
        self.transport_starts.fetch_add(1, Ordering::SeqCst);
        Err(ProviderError::new(
            ProviderCategory::Timeout,
            ProviderCode::Timeout,
            DeliveryCertainty::OutcomeUnknown,
        ))
    }
}

fn drive_until(controller: &mut Controller, clock: &Arc<TestClock>, done: impl Fn(&Store) -> bool) {
    // Mirrors tests/failure_sim.rs Driver::until: when a turn makes no
    // progress and nothing is in flight, the reservation spacing gates
    // (metadata 10 s) can only elapse by moving the injected clock.
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        let turn = controller.turn(true).unwrap();
        if done(&controller.store) {
            return;
        }
        assert!(
            Instant::now() < limit,
            "controller did not reach the expected state"
        );
        if !turn.in_flight && !turn.progress {
            clock.advance(Duration::from_secs(10));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn d14_reservation_delayed_across_midnight_never_starts_transport() {
    // Start 59 s before midnight: enough runway for the 10 s metadata
    // spacing gates to elapse while the reservation is still charged to
    // 2026-12-07.
    let before: DateTime<Utc> = "2026-12-07T23:59:00Z".parse().unwrap();
    let midnight: DateTime<Utc> = "2026-12-08T00:00:00Z".parse().unwrap();
    let clock = Arc::new(TestClock::new(before));
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(&root.path().join("state"), before.timestamp_millis()).unwrap();
    // Same opportunity catalog as the lib fixtures (fixtures.rs is cfg(test)).
    let catalog = serde_json::json!({"schema_version":1,"opportunities":[{
        "id":"sample","project":"Layer2","kind":"free_mint","what_is_free":"biaya mint","deadline":null,"supply":null,
        "costs":"gas_only","official_url":"https://example.org/","verification_url":"https://example.org/source",
        "verified_at":"2026-12-07T09:30:00Z","verified_by":"private-label-sentinel",
        "verified_notes":["Klaim memerlukan pemeriksaan kelayakan dari proyek."]}]});
    command(
        &mut store,
        "catalog",
        Command::Import {
            raw: catalog.to_string(),
        },
        before.timestamp_millis(),
    );
    command(
        &mut store,
        "draft",
        Command::Draft {
            format: "short".into(),
            lane: "opportunity".into(),
            opportunity: Some("sample".into()),
        },
        before.timestamp_millis(),
    );
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, gate) = mpsc::sync_channel(1);
    let deadline = Arc::new(Mutex::new(None));
    let transport_starts = Arc::new(AtomicUsize::new(0));
    let provider = DeadlineRefusingProvider {
        clock: clock.clone(),
        entered,
        release: gate,
        deadline: deadline.clone(),
        transport_starts: transport_starts.clone(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let mut controller = Controller::new(
        store,
        Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap(),
        clock.clone(),
        Box::new(UnusedMarket),
        Some(Box::new(provider)),
        stop.clone(),
    )
    .unwrap();
    // Drive until the reservation is dispatched to the worker, still before
    // midnight; the provider blocks inside complete().
    drive_until(&mut controller, &clock, |s| {
        s.job(1).unwrap().stage == "generating"
    });
    wait.recv_timeout(Duration::from_secs(30)).unwrap();
    // The controller caps the reservation to the charged UTC day: the
    // dispatched request must end at midnight, not at the job expiry.
    assert_eq!(*deadline.lock().unwrap(), Some(midnight));
    // Delay the worker across midnight, then release it.
    while clock.now_utc() <= midnight {
        clock.advance(Duration::from_secs(1));
    }
    clock.advance(Duration::from_secs(1));
    release.send(()).unwrap();
    drive_until(&mut controller, &clock, |s| {
        s.job(1).unwrap().stage != "generating"
    });
    // No transport ever started, and nothing was charged to yesterday: the
    // refused reservation's utc_day is cleared (released, not spent).
    assert_eq!(transport_starts.load(Ordering::SeqCst), 0);
    let charged_yesterday: i64 = controller
        .store
        .read()
        .query_row(
            "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day='2026-12-07'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(charged_yesterday, 0);
    let first_day: Option<String> = controller
        .store
        .read()
        .query_row(
            "SELECT utc_day FROM attempts WHERE operation='model' ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(first_day, None);
    assert_ne!(controller.store.job(1).unwrap().stage, "complete");
    stop.store(true, Ordering::SeqCst);
    controller.run(true).unwrap();
}
