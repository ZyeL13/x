//! Seeded properties, malformed inputs, clock movement, and actual process kills.
//! Fixtures use isolated disk stores, synthetic HTTP peers, and an injected clock.
use chrono::{DateTime, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use x_alpha::{
    app::{controller::Controller, recovery},
    clock::{self, Clock, TestClock},
    config::{Settings, DEFAULT_SETTINGS},
    domain::{self, evidence::EvidenceSnapshot, ids::content_hash},
    editorial::{article, short},
    providers::*,
    retry::{self, Operation},
    scheduler::ScheduleDefinition,
    sources::{binance, facts, market, opportunities},
    storage::{
        repository::{self, Command},
        sqlite::{self, Store, StoreError},
    },
};
use x_alpha::{providers, sources};

#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../src/editorial/fixtures.rs"]
mod fixtures;
#[rustfmt::skip]
#[path = "../src/providers/tests.rs"]
mod provider_fakes;
mod editorial {
    pub(crate) use crate::fixtures;
}
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../src/sources/binance.rs"]
mod loopback_binance;

const PROPERTY_SEED: u64 = 0x5a17_fa11_2026_1207;
const DESTINATION: &str = "synthetic-failure-sim-destination";

struct Seed(u64);
impl Seed {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        x ^ (x >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}
fn now() -> i64 {
    fixtures::now().timestamp_millis()
}
/// Base directory for temporary test state, portable across machines.
///
/// Resolution order:
/// 1. `$X_ALPHA_TEST_TMP` when set (lane isolation / custom tmp dir).
/// 2. `<CARGO_MANIFEST_DIR>/target/tmp-failure-sim` (created on demand;
///    same filesystem as the build, gitignored via `/target/`).
/// 3. `std::env::temp_dir()` when neither of the above can be created.
///
/// The old hardcoded `/home/hatch/workspace/x-build/tmp-f` path only
/// existed on the dev VM, so every `failure_sim` test panicked with
/// NotFound on any other machine (VPS: 37 failures, one root cause).
fn test_tmp_base() -> std::path::PathBuf {
    let base = std::env::var("X_ALPHA_TEST_TMP")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
    let dir = base.join("tmp-failure-sim");
    if std::fs::create_dir_all(&dir).is_ok() {
        return dir;
    }
    std::env::temp_dir()
}
fn temporary() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("failure-sim-")
        .tempdir_in(test_tmp_base())
        .unwrap()
}
fn scalar(s: &Store, sql: &str) -> i64 {
    s.read().query_row(sql, [], |r| r.get(0)).unwrap()
}
fn text(s: &Store, sql: &str) -> String {
    s.read().query_row(sql, [], |r| r.get(0)).unwrap()
}
fn command(s: &mut Store, id: &str, c: Command, at: i64) {
    repository::enqueue(s.directory(), id, &c, at).unwrap();
    s.process_commands(at, 100, 20).unwrap();
}
fn no_approval(s: &Store) {
    assert_eq!(scalar(s, "SELECT count(*) FROM review_actions"), 0);
    assert_eq!(
        scalar(
            s,
            "SELECT count(*) FROM drafts WHERE lifecycle IN('ready','shared_reported')"
        ),
        0
    );
}
fn definition(hour: u8, minute: u8) -> ScheduleDefinition {
    // Research-cycle kind: a legacy-kind schedule set before the
    // controller starts is retired by the upgrade seeding
    // (initialize_schedules), which would silently disable the
    // schedule under test. Clock/slot semantics are kind-agnostic.
    ScheduleDefinition {
        id: "chaos-schedule".into(),
        kind: "research_cycle".into(),
        format: "short".into(),
        lane: "market".into(),
        opportunity: None,
        hour,
        minute,
        weekdays: 127,
        offset_minutes: 420,
    }
}
fn set_schedule(s: &mut Store, id: &str, d: ScheduleDefinition, at: i64) {
    command(s, id, Command::ScheduleSet { definition: d }, at);
}
fn opportunity_store(path: &Path, count: usize) -> Store {
    let mut s = Store::open(path, now()).unwrap();
    command(
        &mut s,
        "catalog",
        Command::Import {
            raw: fixtures::opportunity_json().to_string(),
        },
        now(),
    );
    for index in 0..count {
        command(
            &mut s,
            &format!("draft-{index}"),
            Command::Draft {
                format: "article".into(),
                lane: "opportunity".into(),
                opportunity: Some("sample".into()),
            },
            now(),
        );
    }
    s
}
fn article_response() -> String {
    serde_json::to_string(&fixtures::article_plan(&fixtures::article_brief(true))).unwrap()
}
fn multipart_article_response() -> String {
    let brief = fixtures::article_brief(true);
    let mut plan = fixtures::article_plan(&brief);
    plan.sections[0].paragraphs.push("Membaca keterangan proyek juga membutuhkan perhatian pada pilihan istilah yang digunakan. Deskripsi tentang biaya tidak otomatis menjelaskan kelayakan peserta, sedangkan catatan verifikasi hanya menunjukkan batas bahan yang telah diperiksa. Gue merasa pemisahan ini membantu tulisan tetap terbuka terhadap koreksi. Saat rincian belum tersedia, pertanyaan yang belum terjawab sebaiknya tetap terlihat dalam pembacaan. Pembaca kemudian bisa memahami sumber sebagai catatan terbatas yang perlu dibandingkan dengan penjelasan resmi ketika ingin meninjau konteksnya kembali.".into());
    plan.sections[1].paragraphs.push("Kejelasan susunan tulisan membantu pembaca menemukan kembali hubungan antara komentar dan kutipan faktual. Bagian refleksi memberi tempat bagi pandangan pribadi, sementara keterangan sumber menjaga asal informasi tetap dapat ditelusuri. Gue ingin alur ini terasa wajar tanpa menyamarkan ketidakpastian sebagai kepastian. Menjaga jarak antara keduanya berarti memberi perhatian pada makna kalimat, bukan sekadar panjang tulisan. Kesempatan untuk memeriksa ulang sumber membuat pembacaan lebih teliti dan membantu menahan kesimpulan ketika bahan yang tersedia masih terbatas.".into());
    let copy = article::render::render(&plan, &brief).unwrap();
    let report = article::validate::ArticleValidator::validate(
        &plan,
        &copy,
        &brief,
        &fixtures::context(brief.snapshot()),
    );
    assert!(report.passed, "{:?}", report.violations);
    assert!(copy.text.chars().count() > 3500);
    serde_json::to_string(&plan).unwrap()
}
struct UnusedMarket;
impl market::MarketSource for UnusedMarket {
    fn fetch(&mut self, _: &[market::Pair]) -> Result<market::MarketReply, market::MarketError> {
        panic!("Opportunity tests must not acquire market evidence")
    }
}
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
        Ok(q)
    }
    fn complete(&mut self, r: &CompletionRequest) -> Result<CompletionResponse, ProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.complete(r)
    }
}
struct Driver {
    controller: Controller,
    clock: Arc<TestClock>,
    stop: Arc<AtomicBool>,
}
impl Driver {
    fn new(s: Store, clock: Arc<TestClock>, provider: Option<Box<dyn ModelProvider>>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let controller = Controller::new(
            s,
            Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap(),
            clock.clone(),
            Box::new(UnusedMarket),
            provider,
            stop.clone(),
        )
        .unwrap();
        Self {
            controller,
            clock,
            stop,
        }
    }
    fn until(&mut self, done: impl Fn(&Store) -> bool) {
        let limit = Instant::now() + Duration::from_secs(30);
        loop {
            let turn = self.controller.turn(true).unwrap();
            if done(&self.controller.store) {
                break;
            }
            assert!(Instant::now() < limit, "Durable checkpoint was not reached");
            if !turn.in_flight && !turn.progress {
                self.clock.advance(Duration::from_secs(10));
            }
            thread::yield_now();
        }
    }
    fn close(self) -> Store {
        let path = self.controller.store.directory().to_owned();
        self.stop.store(true, Ordering::SeqCst);
        self.controller.run(true).unwrap();
        Store::open(&path, self.clock.now_utc().timestamp_millis()).unwrap()
    }
}
fn generated(path: &Path) -> (Store, Arc<TestClock>) {
    generated_with_response(path, article_response())
}
fn generated_with_response(path: &Path, response: String) -> (Store, Arc<TestClock>) {
    let s = opportunity_store(path, 1);
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let p = ReadyProvider {
        inner: Box::new(provider_fakes::InMemoryProvider {
            replies: BTreeMap::from([("ArticlePlan".into(), response)]),
        }),
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let mut d = Driver::new(s, clock.clone(), Some(Box::new(p)));
    d.until(|s| s.job(1).unwrap().stage == "complete");
    (d.close(), clock)
}

#[test]
fn property_short_validator_is_identical_for_fifty_seeded_plans_and_evidence() {
    for seed in 0..50 {
        let mut rng = Seed(PROPERTY_SEED ^ seed);
        let mut catalog = fixtures::opportunity_json();
        catalog["opportunities"][0]["project"] = json!(format!("Project{}", rng.below(10000)));
        catalog["opportunities"][0]["costs"] = json!(if rng.below(2) == 0 {
            "gas_only"
        } else {
            "fully_free"
        });
        let snapshot = if seed % 2 == 0 {
            fixtures::opportunity_from(catalog)
        } else {
            fixtures::market()
        };
        let brief = if seed % 2 == 0 {
            short::brief::ShortBrief::opportunity(snapshot.clone()).unwrap()
        } else {
            short::brief::ShortBrief::market(snapshot.clone(), &BTreeMap::new()).unwrap()
        };
        let mut plan = fixtures::short_plan(&brief);
        plan.commentary = vec![[
            "Gue membaca catatan ini dengan tenang.",
            "Gue nyimak sumber ini sambil menjaga konteks.",
            "Gue bakal naik bersama harga ini!",
            "Gue melihat 999 angka baru.",
            "Gue membaca sumber.example dengan tenang.",
        ][rng.below(5) as usize]
            .into()];
        plan.emoji = [
            None,
            Some(short::plan::ShortEmoji::Eyes),
            Some(short::plan::ShortEmoji::Seedling),
        ][rng.below(3) as usize];
        let context = fixtures::context(&snapshot);
        let copy = short::render::render(&plan, &brief).unwrap();
        let expected =
            short::validate::ShortPostValidator::validate(&plan, &copy, &brief, &context);
        let decoded = short::plan::ShortPlan::parse(&serde_json::to_vec(&plan).unwrap()).unwrap();
        for _ in 0..3 {
            let copy = short::render::render(&decoded, &brief).unwrap();
            let actual =
                short::validate::ShortPostValidator::validate(&decoded, &copy, &brief, &context);
            assert_eq!(actual, expected, "seed={seed:#x}");
            assert_eq!(
                serde_json::to_vec(&actual).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
        }
    }
}
#[test]
fn property_article_validator_is_identical_for_fifty_seeded_plans_and_evidence() {
    for seed in 0..50 {
        let mut rng = Seed(PROPERTY_SEED.wrapping_add(seed));
        let brief = fixtures::article_brief(seed % 2 == 0);
        let mut p = fixtures::article_plan(&brief);
        match rng.below(5) {
            0 => p.title = "Gue membaca data dengan pandangan tenang".into(),
            1 => p.lead.push_str(" Gue tidak mengubah batas sumber."),
            2 => p.closing.push_str(" Gue melihat profit dijamin."),
            3 => p.sections[0].paragraphs[0].push_str(" Gue menghitung 123 peluang."),
            _ => p.sections.swap(0, 1),
        }
        let c = fixtures::context(brief.snapshot());
        let copy = article::render::render(&p, &brief).unwrap();
        let expected = article::validate::ArticleValidator::validate(&p, &copy, &brief, &c);
        let decoded = article::plan::ArticlePlan::parse(&serde_json::to_vec(&p).unwrap()).unwrap();
        for _ in 0..3 {
            let copy = article::render::render(&decoded, &brief).unwrap();
            let actual = article::validate::ArticleValidator::validate(&decoded, &copy, &brief, &c);
            assert_eq!(actual, expected, "seed={seed:#x}");
            assert_eq!(
                serde_json::to_vec(&actual).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
        }
    }
}
fn decimal_snapshot(raw: &str) -> EvidenceSnapshot {
    let one = facts::ExactDecimal::parse("1").unwrap();
    let o = market::MarketObservation::new(
        market::Pair {
            symbol: "BTCUSDT".into(),
            label: "BTC/USDT".into(),
            quote: "USDT".into(),
        },
        market::MarketFields {
            last_price: one.clone(),
            price_change_percent: facts::ExactDecimal::parse(raw).unwrap(),
            volume: one.clone(),
            quote_volume: one.clone(),
            high_price: one.clone(),
            low_price: one.clone(),
            open_price: one,
            count: 1,
        },
        fixtures::now() - TimeDelta::hours(24),
        fixtures::now(),
    )
    .unwrap();
    EvidenceSnapshot::market("decimal-property", fixtures::now(), vec![], vec![o]).unwrap()
}
#[test]
fn property_one_hundred_decimals_round_trip_through_factual_text_without_rounding() {
    let mut inputs: Vec<String> = [
        "0",
        "+0.000",
        "-0.000",
        "0.0000000000000000000000000001",
        "-0.0000000000000000000000000001",
        "79228162514264337593543950335",
        "-79228162514264337593543950335",
        "+18446744073709551616.000",
        "9223372036854775808.0000",
        "-99999999999999.99999999999999",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut rng = Seed(0xd3c1_a1f0_0000_0064);
    while inputs.len() < 100 {
        inputs.push(
            Decimal::from_parts(
                rng.next() as u32,
                rng.next() as u32,
                (rng.next() as u32) & 0x0fff_ffff,
                rng.below(2) == 0,
                rng.below(29) as u32,
            )
            .to_string(),
        );
    }
    for (index, raw) in inputs.into_iter().enumerate() {
        let original = facts::ExactDecimal::parse(&raw).unwrap();
        let sentence = facts::render_frame(&decimal_snapshot(&raw), "BTCUSDT.change").unwrap();
        let rendered = sentence
            .strip_prefix("Perubahan BTC/USDT di Binance ")
            .unwrap()
            .split_once('%')
            .unwrap()
            .0;
        let parsed = facts::ExactDecimal::parse(rendered).unwrap();
        assert_eq!(original.value(), parsed.value(), "decimal={index}: {raw}");
        assert_eq!(original.exact(), parsed.exact(), "decimal={index}: {raw}");
        assert!(!rendered.contains(['e', 'E']));
    }
}
#[test]
fn property_fifty_copy_packages_preserve_every_byte_number_and_url() {
    use x_alpha::telegram::package::{self, PackageInput};
    for seed in 0..50 {
        let mut rng = Seed(0xc0f1_5a17_0000_0050 ^ seed);
        let mut copy = String::new();
        let mut tokens = Vec::new();
        for p in 0..(15 + rng.below(50)) {
            let number = format!("{}.{:028}", rng.next(), rng.next());
            let url = format!(
                "https://example.org/{p}/{}",
                "a".repeat(1 + rng.below(480) as usize)
            );
            copy.push_str(&format!("Catatan sumber {number} tetap utuh. {url} "));
            copy.push_str(&"Gue membaca konteks dengan tenang. ".repeat(1 + rng.below(8) as usize));
            copy.push_str(if p % 2 == 0 { "🙂\n\n" } else { "\n" });
            tokens.extend([number, url]);
        }
        let parts = package::build(&PackageInput {
            namespace: "0123456789abcdef",
            draft: i64::MAX,
            revision: u32::MAX,
            format: "article",
            lane: "market",
            copy: &copy,
            hash: &content_hash(copy.as_bytes()),
            provenance: "Synthetic source scope.",
            current_until: now(),
            extra_lines: &[],
        })
        .unwrap();
        let mut result = String::new();
        let mut cursor = 0;
        for p in &parts {
            assert!(package::bounded(&p.payload));
            assert!(p.payload.chars().count() <= 4096);
            if let Some(r) = &p.body {
                assert_eq!(r.start, cursor);
                assert!(copy.is_char_boundary(r.start) && copy.is_char_boundary(r.end));
                let body = p.payload.split_once('\n').unwrap().1;
                assert_eq!(body.as_bytes(), &copy.as_bytes()[r.clone()]);
                result.push_str(body);
                cursor = r.end;
            }
        }
        assert_eq!(cursor, copy.len());
        assert_eq!(result.as_bytes(), copy.as_bytes(), "seed={seed}");
        for token in tokens {
            let actual: usize = parts
                .iter()
                .filter(|p| p.body.is_some())
                .map(|p| p.payload.matches(&token).count())
                .sum();
            assert_eq!(
                actual,
                copy.matches(&token).count(),
                "seed={seed}, token={token}"
            );
        }
    }
}
#[test]
fn property_slots_remain_monotonic_across_two_hundred_seeded_edits_and_jumps() {
    let dir = temporary();
    let mut s = Store::open(&dir.path().join("state"), now()).unwrap();
    let mut rng = Seed(0x5107_ed17_0000_0200);
    let mut at = now();
    let mut cursor = now();
    let mut last = i64::MIN;
    for edit in 0..200 {
        at += [86400000, 172800000, -7200000, 7200000][rng.below(4) as usize];
        set_schedule(
            &mut s,
            &format!("edit-{edit}"),
            definition(rng.below(24) as u8, rng.below(60) as u8),
            at,
        );
        for _ in 0..2 {
            s.tick_schedules(at + 86400000, 100, 20, 8).unwrap();
        }
        let next = scalar(&s, "SELECT cursor FROM schedules");
        assert!(next >= cursor, "edit={edit}");
        cursor = next;
        let slots: Vec<i64> = s
            .read()
            .prepare("SELECT scheduled_at_utc FROM schedule_slots ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(slots.windows(2).all(|p| p[0] < p[1]), "edit={edit}");
        if let Some(&next) = slots.last() {
            assert!(next >= last);
            last = next;
        }
        assert_eq!(
            scalar(&s, "SELECT count(*) FROM jobs WHERE slot_id IS NOT NULL"),
            scalar(
                &s,
                "SELECT count(*) FROM schedule_slots WHERE disposition='admitted'"
            )
        );
        assert_eq!(scalar(&s, "SELECT count(*) FROM (SELECT slot_id FROM jobs WHERE slot_id IS NOT NULL GROUP BY slot_id HAVING count(*)>1)"), 0);
    }
    assert!(last > i64::MIN);
    sqlite::integrity(s.read()).unwrap();
}
#[test]
fn property_seeded_model_failures_obey_daily_job_candidate_and_repair_caps() {
    let mut kinds = BTreeSet::new();
    for seed in 0..12 {
        let dir = temporary();
        let s = opportunity_store(&dir.path().join("state"), 1);
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut rng = Seed(0xb0d6_e700_0000_0024 ^ seed);
        let outcomes = (0..64)
            .map(|_| match rng.below(6) {
                0 => {
                    kinds.insert("timeout");
                    Err(ProviderCode::Timeout)
                }
                1 => {
                    kinds.insert("transport");
                    Err(ProviderCode::Transport)
                }
                2 => {
                    kinds.insert("length");
                    Err(ProviderCode::LengthFinish)
                }
                3 => {
                    kinds.insert("null");
                    Err(ProviderCode::NullContent)
                }
                4 => {
                    kinds.insert("schema");
                    Ok("{}".into())
                }
                _ => Ok(article_response()),
            })
            .collect();
        let p = ReadyProvider {
            inner: Box::new(provider_fakes::ScriptedProvider { outcomes }),
            calls: calls.clone(),
        };
        let mut d = Driver::new(s, clock.clone(), Some(Box::new(p)));
        d.until(|s| {
            matches!(
                s.job(1).unwrap().stage.as_str(),
                "complete" | "input_failed" | "quality_failed" | "expired" | "blocked"
            )
        });
        let terminal_posts = calls.load(Ordering::SeqCst);
        for _ in 0..4 {
            clock.advance(Duration::from_secs(60));
            d.controller.turn(true).unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), terminal_posts, "seed={seed}");
        let s = d.close();
        let count = scalar(&s, "SELECT count(*) FROM attempts WHERE operation='model'");
        assert!((1..=3).contains(&count), "seed={seed}");
        assert_eq!(calls.load(Ordering::SeqCst), count as usize);
        assert_eq!(scalar(&s, "SELECT count(*) FROM jobs WHERE attempts_used>3 OR candidates_used>2 OR repairs_used>1"), 0, "seed={seed}");
        assert_eq!(scalar(&s, "SELECT count(*) FROM (SELECT job_id FROM attempts WHERE operation='model' GROUP BY job_id HAVING count(*)>3)"), 0);
        let path = s.directory().to_owned();
        drop(s);
        let mut s = Store::open(&path, clock.now_utc().timestamp_millis()).unwrap();
        recovery::reconcile(&mut s, clock.now_utc().timestamp_millis()).unwrap();
        assert_eq!(
            scalar(&s, "SELECT count(*) FROM attempts WHERE operation='model'"),
            count
        );
        no_approval(&s);
    }
    assert_eq!(kinds.len(), 5);
}

#[test]
fn property_daily_post_caps_survive_seeded_failures_and_unknown_outcome_restarts() {
    use x_alpha::editorial::journal::ReceivedAttempt;
    for seed in 0..8 {
        let dir = temporary();
        let path = dir.path().join("state");
        let mut s = opportunity_store(&path, 9);
        let mut rng = Seed(0xda11_ca90_0000_0008 ^ seed);
        let cap = 1 + rng.below(8) as u32;
        let clock = TestClock::new(fixtures::now());
        let mut p = provider_fakes::ScriptedProvider {
            outcomes: (0..cap)
                .map(|_| {
                    Err(if rng.below(2) == 0 {
                        ProviderCode::Transport
                    } else {
                        ProviderCode::Timeout
                    })
                })
                .collect(),
        };
        let mut dispatched = 0;
        for job_id in 1..=9 {
            let at = clock.now_utc().timestamp_millis();
            let job = s.job(job_id).unwrap();
            let request = article::prompt::build(
                &fixtures::article_brief(true),
                "budget-test".into(),
                "gpt-6-luna",
                fixtures::now() + TimeDelta::hours(6),
                None,
            )
            .unwrap();
            match s.reserve_operation(
                Some(&job),
                Operation::ModelPost,
                serde_json::to_value(&request).unwrap(),
                at,
                cap,
                6000,
            ) {
                Ok(attempt) => {
                    dispatched += 1;
                    assert!(dispatched <= cap);
                    let received = ReceivedAttempt::Error(p.complete(&request).unwrap_err());
                    if rng.below(2) == 0 {
                        // Losing the response on restart consumes the reserved POST.
                        drop(s);
                        s = Store::open(&path, at).unwrap();
                        recovery::reconcile(&mut s, at).unwrap();
                        assert_eq!(
                            text(
                                &s,
                                &format!("SELECT outcome FROM attempts WHERE id={attempt}")
                            ),
                            "outcome_unknown"
                        );
                    } else {
                        s.save_candidate(&s.job(job_id).unwrap(), attempt, &received, at)
                            .unwrap();
                    }
                    s.service_outcome(Operation::ModelPost, None, at).unwrap();
                }
                Err(StoreError::Blocked) => assert_eq!(dispatched, cap),
                Err(e) => panic!("Unexpected reservation error: {e}"),
            }
            assert_eq!(
                scalar(&s, "SELECT count(*) FROM attempts WHERE operation='model'"),
                i64::from(dispatched)
            );
            clock.advance(Duration::from_secs(6));
        }
        assert_eq!(dispatched, cap);
        assert!(p.outcomes.is_empty());
        no_approval(&s);
    }
}

fn fingerprint(s: &Store) -> (i64, String, i64, i64) {
    (
        scalar(s, "SELECT active_catalog_snapshot FROM service_state"),
        text(
            s,
            "SELECT version_hash FROM opportunities WHERE external_id='sample'",
        ),
        scalar(s, "SELECT count(*) FROM source_snapshots"),
        scalar(s, "SELECT count(*) FROM opportunities WHERE active=1"),
    )
}
fn reject_catalogs(cases: Vec<Vec<u8>>) {
    let dir = temporary();
    let mut s = opportunity_store(&dir.path().join("state"), 0);
    let before = fingerprint(&s);
    for (index, bytes) in cases.into_iter().enumerate() {
        let file = dir.path().join(format!("opportunities-{index}.json"));
        std::fs::write(&file, bytes).unwrap();
        let raw = std::fs::read(file).unwrap();
        let error: opportunities::InputError =
            std::panic::catch_unwind(|| opportunities::parse_file(&raw, fixtures::now()))
                .expect("Parser must not panic")
                .unwrap_err();
        assert!(!error.field.is_empty() && !error.explanation.is_empty());
        if let Ok(raw) = String::from_utf8(raw) {
            let id = format!("bad-import-{index}");
            command(&mut s, &id, Command::Import { raw }, now());
            let status: String = s
                .read()
                .query_row(
                    "SELECT status FROM command_inbox WHERE request_id=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "rejected");
        }
        assert_eq!(fingerprint(&s), before, "case={index}");
        assert_eq!(scalar(&s, "SELECT count(*) FROM jobs"), 0);
        assert_eq!(scalar(&s, "SELECT count(*) FROM outbox_parts"), 0);
    }
    sqlite::integrity(s.read()).unwrap();
}
fn reject_settings(cases: Vec<Vec<u8>>) {
    let dir = temporary();
    let s = Store::open(&dir.path().join("state"), now()).unwrap();
    let before = scalar(&s, "SELECT count(*) FROM audit_events");
    for (index, raw) in cases.into_iter().enumerate() {
        let file = dir.path().join(format!("settings-{index}.json"));
        std::fs::write(&file, raw).unwrap();
        let error = std::panic::catch_unwind(|| Settings::load(&file))
            .expect("Settings must not panic")
            .unwrap_err();
        assert_eq!(
            error.code,
            domain::errors::ErrorCode::ConfigInvalid,
            "case={index}"
        );
        assert_eq!(scalar(&s, "SELECT count(*) FROM audit_events"), before);
        assert_eq!(scalar(&s, "SELECT count(*) FROM command_inbox"), 0);
        assert_eq!(scalar(&s, "SELECT count(*) FROM jobs"), 0);
    }
}
fn ticker() -> Value {
    json!([{"symbol":"BTCUSDT","lastPrice":"97000.1200","priceChangePercent":"-1.2500","volume":"200.000","quoteVolume":"12000000.0000","openTime":now()-86400000,"closeTime":now(),"highPrice":"100000","lowPrice":"1000","openPrice":"5000","count":200}])
}
fn pairs() -> Vec<market::Pair> {
    vec![market::Pair {
        symbol: "BTCUSDT".into(),
        label: "BTC/USDT".into(),
        quote: "USDT".into(),
    }]
}
fn reject_market(cases: Vec<Vec<u8>>) {
    let dir = temporary();
    let s = Store::open(&dir.path().join("state"), now()).unwrap();
    let before = scalar(&s, "SELECT count(*) FROM audit_events");
    for raw in cases {
        let error: opportunities::InputError =
            std::panic::catch_unwind(|| binance::decode(&raw, &pairs()))
                .expect("Market parser must not panic")
                .unwrap_err();
        assert!(!error.field.is_empty());
        assert_eq!(scalar(&s, "SELECT count(*) FROM audit_events"), before);
        assert_eq!(scalar(&s, "SELECT count(*) FROM source_snapshots"), 0);
        assert_eq!(scalar(&s, "SELECT count(*) FROM outbox_parts"), 0);
    }
}
fn cuts(raw: Vec<u8>) -> Vec<Vec<u8>> {
    let end = raw
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .unwrap()
        + 1;
    (0..10).map(|i| raw[..i * (end - 1) / 9].to_vec()).collect()
}
fn raw_number(template: &Value, pointer: &str, number: &str) -> Vec<u8> {
    let mut v = template.clone();
    *v.pointer_mut(pointer).unwrap() = json!("RAW_NUMBER_PLACEHOLDER");
    v.to_string()
        .replace("\"RAW_NUMBER_PLACEHOLDER\"", number)
        .into_bytes()
}
fn duplicate_key(object: &Value, key: &str) -> String {
    format!("{{\"{key}\":{},{}", object[key], &object.to_string()[1..])
}
fn encodings(raw: &[u8]) -> Vec<Vec<u8>> {
    let mut cases = Vec::new();
    for at in [0, raw.len() / 2, raw.len()] {
        for invalid in [
            &[0_u8][..],
            &[0xff][..],
            &[0xc0, 0xaf][..],
            &[0xed, 0xa0, 0x80][..],
            &[0xf4, 0x90, 0x80, 0x80][..],
        ] {
            let mut v = raw.to_vec();
            v.splice(at..at, invalid.iter().copied());
            cases.push(v);
        }
    }
    cases
}
const OP_FIELDS: &[&str] = &[
    "id",
    "project",
    "kind",
    "what_is_free",
    "deadline",
    "supply",
    "costs",
    "official_url",
    "verification_url",
    "verified_at",
    "verified_by",
    "verified_notes",
];
const TICKER_FIELDS: &[&str] = &[
    "symbol",
    "lastPrice",
    "priceChangePercent",
    "volume",
    "quoteVolume",
    "openTime",
    "closeTime",
    "highPrice",
    "lowPrice",
    "openPrice",
    "count",
];
#[test]
fn fuzz_ten_truncated_catalog_offsets_preserve_the_active_catalog() {
    reject_catalogs(cuts(fixtures::opportunity_json().to_string().into_bytes()));
}
#[test]
fn fuzz_ten_truncated_settings_offsets_are_typed_errors() {
    reject_settings(cuts(DEFAULT_SETTINGS.as_bytes().to_vec()));
}
#[test]
fn fuzz_ten_truncated_market_offsets_never_commit_partial_evidence() {
    reject_market(cuts(ticker().to_string().into_bytes()));
}
#[test]
fn fuzz_wrong_typed_catalog_fields_are_rejected_atomically() {
    let mut cases = Vec::new();
    for field in OP_FIELDS {
        for wrong in [json!(false), json!(42), json!({"wrong":"type"})] {
            let mut v = fixtures::opportunity_json();
            v["opportunities"][0][field] = wrong;
            cases.push(v.to_string().into_bytes());
        }
    }
    reject_catalogs(cases);
}
#[test]
fn fuzz_wrong_typed_settings_fields_cannot_admit_work() {
    let template: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    let mut cases = Vec::new();
    for p in [
        "/provider/model",
        "/market/symbols",
        "/generation/daily_attempt_cap",
        "/http/completion_timeout_seconds",
        "/storage/soft_max_bytes",
        "/telegram/authorized_user_id",
    ] {
        for wrong in [json!(false), json!({"wrong":"type"}), json!([])] {
            let mut v = template.clone();
            *v.pointer_mut(p).unwrap() = wrong;
            cases.push(v.to_string().into_bytes());
        }
    }
    reject_settings(cases);
}
#[test]
fn fuzz_wrong_typed_ticker_fields_never_default_to_zero() {
    let mut cases = Vec::new();
    for field in TICKER_FIELDS {
        for wrong in [json!(false), json!(null), json!([])] {
            let mut v = ticker();
            v[0][field] = wrong;
            cases.push(v.to_string().into_bytes());
        }
    }
    reject_market(cases);
}
#[test]
fn fuzz_json_numeric_overflow_and_nonfinite_exponents_are_typed_errors() {
    let mut cases = Vec::new();
    for (p, values) in [
        (
            "/0/openTime",
            ["-9223372036854775809", "9223372036854775808", "1e400"],
        ),
        (
            "/0/closeTime",
            ["-9223372036854775809", "18446744073709551616", "1e400"],
        ),
        ("/0/count", ["-1", "18446744073709551616", "1e400"]),
    ] {
        for value in values {
            cases.push(raw_number(&ticker(), p, value));
        }
    }
    reject_market(cases);
}
#[test]
fn fuzz_huge_supply_and_decimal_strings_never_round_or_partially_import() {
    let mut cases = Vec::new();
    for value in [
        "18446744073709551616".into(),
        "9".repeat(1000),
        "1e400".into(),
    ] {
        let mut v = fixtures::opportunity_json();
        v["opportunities"][0]["supply"] = json!(value);
        cases.push(v.to_string().into_bytes());
    }
    reject_catalogs(cases);
    reject_market(
        [
            "79228162514264337593543950336".into(),
            "-79228162514264337593543950336".into(),
            "9".repeat(1000),
            "1e400".into(),
            "0.00000000000000000000000000001".into(),
        ]
        .into_iter()
        .map(|n: String| {
            let mut v = ticker();
            v[0]["lastPrice"] = json!(n);
            v.to_string().into_bytes()
        })
        .collect(),
    );
}
#[test]
fn fuzz_duplicate_nested_catalog_fields_are_never_last_value_wins() {
    let v = fixtures::opportunity_json();
    reject_catalogs(
        OP_FIELDS
            .iter()
            .map(|key| {
                format!(
                    "{{\"schema_version\":1,\"opportunities\":[{}]}}",
                    duplicate_key(&v["opportunities"][0], key)
                )
                .into_bytes()
            })
            .collect(),
    );
}
#[test]
fn fuzz_duplicate_nested_settings_fields_fail_at_each_boundary() {
    let v: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    reject_settings(
        [
            ("provider", "model"),
            ("market", "symbols"),
            ("timezone", "offset_minutes"),
            ("schedule", "research_cycle"),
            ("research", "briefs_max"),
            ("persona", "context_gate"),
            ("generation", "daily_attempt_cap"),
            ("http", "completion_timeout_seconds"),
            ("opportunities", "max_entries"),
            ("storage", "soft_max_bytes"),
            ("telegram", "authorized_user_id"),
        ]
        .into_iter()
        .map(|(o, k)| {
            v.to_string()
                .replacen(&v[o].to_string(), &duplicate_key(&v[o], k), 1)
                .into_bytes()
        })
        .collect(),
    );
}
#[test]
fn fuzz_duplicate_ticker_fields_fail_even_when_values_match() {
    reject_market(
        TICKER_FIELDS
            .iter()
            .map(|k| format!("[{}]", duplicate_key(&ticker()[0], k)).into_bytes())
            .collect(),
    );
}
#[test]
fn fuzz_nul_and_invalid_utf8_catalog_files_preserve_valid_entries() {
    let mut cases = encodings(fixtures::opportunity_json().to_string().as_bytes());
    for field in ["project", "what_is_free", "official_url", "verified_notes"] {
        let mut v = fixtures::opportunity_json();
        v["opportunities"][0][field] = if field == "verified_notes" {
            json!(["bad\u{0000}note"])
        } else {
            json!("bad\u{0000}value")
        };
        cases.push(v.to_string().into_bytes());
    }
    reject_catalogs(cases);
}
#[test]
fn fuzz_nul_and_invalid_utf8_settings_files_are_typed_errors() {
    reject_settings(encodings(DEFAULT_SETTINGS.as_bytes()));
}
// Regression guard (was a production bug): loading JSON with
// storage.directory="state\u0000invalid" previously returned Ok(Settings)
// with an embedded NUL path. It must instead return a typed ConfigInvalid
// error before command admission or storage use.
#[test]
fn fuzz_json_escaped_nul_storage_path_is_rejected_before_admission() {
    let mut v: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    v["storage"]["directory"] = json!("state\u{0000}invalid");
    reject_settings(vec![v.to_string().into_bytes()]);
}
#[test]
fn fuzz_negative_timeouts_are_rejected_for_every_service() {
    let v: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    reject_settings(
        [
            "connect_timeout_seconds",
            "metadata_timeout_seconds",
            "completion_timeout_seconds",
            "market_timeout_seconds",
            "telegram_send_timeout_seconds",
            "telegram_setup_timeout_seconds",
            "telegram_poll_timeout_seconds",
        ]
        .into_iter()
        .map(|k| raw_number(&v, &format!("/http/{k}"), "-1"))
        .collect(),
    );
}
#[test]
fn fuzz_zero_pairs_and_overflowing_settings_cannot_admit_work() {
    let v: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    let mut empty = v.clone();
    empty["market"]["symbols"] = json!([]);
    let mut cases = vec![empty.to_string().into_bytes()];
    for (p, n) in [
        ("/http/completion_timeout_seconds", "18446744073709551616"),
        ("/generation/daily_attempt_cap", "1e400"),
        ("/telegram/authorized_user_id", "9223372036854775808"),
    ] {
        cases.push(raw_number(&v, p, n));
    }
    reject_settings(cases);
}
#[test]
fn fuzz_ten_megabyte_settings_string_is_rejected_by_bounded_loading() {
    let mut v: Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
    v["provider"]["model"] = json!("x".repeat(10 * 1024 * 1024));
    reject_settings(vec![v.to_string().into_bytes()]);
}
fn market_peer(bodies: Vec<Vec<u8>>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!(
        "http://{}/api/v3/ticker/24hr",
        listener.local_addr().unwrap()
    );
    let handle = thread::spawn(move || {
        let limit = Instant::now() + Duration::from_secs(30);
        for body in bodies {
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < limit, "Missing loopback market request");
                        thread::yield_now();
                    }
                    Err(e) => panic!("Loopback accept failed: {e}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /api/v3/ticker/24hr?"));
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            socket.write_all(&body).unwrap();
        }
    });
    (endpoint, handle)
}
#[test]
fn fuzz_seeded_http_numeric_errors_cannot_poison_a_later_valid_market_snapshot() {
    use market::MarketSource;
    let dir = temporary();
    let s = Store::open(&dir.path().join("state"), now()).unwrap();
    let audit = scalar(&s, "SELECT count(*) FROM audit_events");
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let mut rng = Seed(0xb1aa_cef0_0000_0016);
    let mut script = Vec::new();
    for case in 0..16 {
        let mut valid = ticker();
        valid[0]["openTime"] = json!(now() + case * 120000 - 86400000);
        valid[0]["closeTime"] = json!(now() + case * 120000);
        let mut invalid = valid.clone();
        let field = ["lastPrice", "priceChangePercent", "quoteVolume"][rng.below(3) as usize];
        invalid[0][field] = json!(
            [
                "79228162514264337593543950336",
                "1e400",
                "0.00000000000000000000000000001",
            ][rng.below(3) as usize]
        );
        script.extend([
            invalid.to_string().into_bytes(),
            valid.to_string().into_bytes(),
        ]);
    }
    let expected = script.clone();
    let (endpoint, peer) = market_peer(script);
    let mut source = loopback_binance::Binance::loopback(clock.clone(), &endpoint);
    for case in 0..16 {
        let error: market::MarketError =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.fetch(&pairs())))
                .expect("Malformed numeric response must not panic")
                .unwrap_err();
        assert_eq!(error.failure.kind, retry::FailureKind::InvalidInput);
        assert_eq!(error.raw.as_bytes(), expected[case * 2]);
        assert!(error.body_complete);
        assert_eq!(source.fetch(&pairs()).unwrap_err().code, "MARKET_SPACING");
        clock.advance(Duration::from_secs(60));
        let valid = source.fetch(&pairs()).unwrap();
        assert!(!valid.cache_hit, "case={case}");
        assert_eq!(valid.snapshot.raw().as_bytes(), expected[case * 2 + 1]);
        assert!(source.fetch(&pairs()).unwrap().cache_hit);
        assert_eq!(scalar(&s, "SELECT count(*) FROM source_snapshots"), 0);
        assert_eq!(scalar(&s, "SELECT count(*) FROM audit_events"), audit);
        no_approval(&s);
        clock.advance(Duration::from_secs(60));
    }
    peer.join().unwrap();
    sqlite::integrity(s.read()).unwrap();
}
fn truncate_database(percent: u64) {
    use x_alpha::storage::backup;
    let dir = temporary();
    let path = dir.path().join("state");
    let mut s = opportunity_store(&path, 1);
    let receipt = s.backup(now()).unwrap();
    drop(s);
    let db = path.join(sqlite::DATABASE);
    let reduced = std::fs::metadata(&db).unwrap().len() * percent / 100;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&db)
        .unwrap()
        .set_len(reduced)
        .unwrap();
    let error = match std::panic::catch_unwind(|| Store::open(&path, now() + 1000))
        .expect("Corrupt DB must not panic")
    {
        Ok(_) => panic!("Truncated database opened"),
        Err(e) => e,
    };
    assert!(matches!(error, StoreError::Sql(_) | StoreError::Schema));
    assert_eq!(std::fs::metadata(&db).unwrap().len(), reduced);
    assert_eq!(
        content_hash(std::fs::read(&receipt.file).unwrap()),
        receipt.checksum
    );
    backup::verify(&receipt.file).unwrap();
    let independent = dir.path().join("independent");
    sqlite::private_directory(&independent).unwrap();
    backup::restore(&independent, &receipt.file, now() + 2000).unwrap();
    let s = Store::open(&independent, now() + 2000).unwrap();
    sqlite::integrity(s.read()).unwrap();
    assert_eq!(scalar(&s, "SELECT count(*) FROM jobs"), 1);
    assert_eq!(scalar(&s, "SELECT generation_paused FROM service_state"), 1);
    no_approval(&s);
}
#[test]
fn fuzz_database_truncated_to_twenty_five_percent_preserves_backup() {
    truncate_database(25);
}
#[test]
fn fuzz_database_truncated_to_fifty_percent_preserves_backup() {
    truncate_database(50);
}
#[test]
fn fuzz_database_truncated_to_seventy_five_percent_preserves_backup() {
    truncate_database(75);
}
fn corrupt_migration(case: &str) {
    use x_alpha::storage::backup;
    let dir = temporary();
    let path = dir.path().join("state");
    let mut s = opportunity_store(&path, 1);
    let receipt = s.backup(now()).unwrap();
    // Migrations are embedded SQL. Change their persisted attestations to model
    // a changed file, an empty file, or an unknown newer migration without editing source.
    match case {
        "wrong" => {
            s.read()
                .execute(
                    "UPDATE schema_migrations SET checksum=?1 WHERE version=2",
                    [content_hash(b"ALTER TABLE invalid")],
                )
                .unwrap();
        }
        "empty" => {
            s.read()
                .execute(
                    "UPDATE schema_migrations SET checksum=?1 WHERE version=2",
                    [content_hash(b"")],
                )
                .unwrap();
        }
        "future" => s
            .read()
            .execute_batch(
                "UPDATE schema_migrations SET version=99 WHERE version=3; PRAGMA user_version=99;",
            )
            .unwrap(),
        _ => unreachable!(),
    }
    let history = scalar(&s, "SELECT count(*) FROM audit_events");
    let before = migration_rows(s.read());
    drop(s);
    assert!(matches!(
        std::panic::catch_unwind(|| Store::open(&path, now() + 1000))
            .expect("Schema error must not panic"),
        Err(StoreError::Schema)
    ));
    let c = rusqlite::Connection::open_with_flags(
        path.join(sqlite::DATABASE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(migration_rows(&c), before);
    assert_eq!(
        c.query_row("SELECT count(*) FROM audit_events", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        history
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    backup::verify(&receipt.file).unwrap();
}
fn migration_rows(c: &rusqlite::Connection) -> Vec<(i64, String)> {
    c.prepare("SELECT version,checksum FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}
#[test]
fn fuzz_wrong_migration_checksum_cannot_rebuild_existing_state() {
    corrupt_migration("wrong");
}
#[test]
fn fuzz_unknown_migration_version_cannot_downgrade_existing_state() {
    corrupt_migration("future");
}
#[test]
fn fuzz_empty_migration_checksum_cannot_erase_history() {
    corrupt_migration("empty");
}

fn clock_driver(
    start: DateTime<Utc>,
    activation: i64,
    hour: u8,
    minute: u8,
) -> (tempfile::TempDir, Driver) {
    let dir = temporary();
    let mut s = Store::open(&dir.path().join("state"), start.timestamp_millis()).unwrap();
    set_schedule(
        &mut s,
        "initial-schedule",
        definition(hour, minute),
        activation,
    );
    let mut d = Driver::new(s, Arc::new(TestClock::new(start)), None);
    d.controller.turn(true).unwrap();
    (dir, d)
}
fn tick(d: &mut Driver) {
    d.controller.turn(true).unwrap();
    d.controller
        .store
        .tick_schedules(d.clock.now_utc().timestamp_millis(), 100, 20, 8)
        .unwrap();
}
fn resume(d: &mut Driver, request: &str) {
    repository::enqueue(
        d.controller.store.directory(),
        request,
        &Command::Resume,
        d.clock.now_utc().timestamp_millis(),
    )
    .unwrap();
    d.controller.turn(true).unwrap();
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT clock_blocked FROM service_state"
        ),
        0
    );
}
fn slot_invariants(s: &Store) {
    assert_eq!(scalar(s, "SELECT count(*) FROM (SELECT schedule_id,scheduled_at_utc FROM schedule_slots GROUP BY schedule_id,scheduled_at_utc HAVING count(*)>1)"), 0);
    assert_eq!(
        scalar(s, "SELECT count(*) FROM jobs WHERE slot_id IS NOT NULL"),
        scalar(
            s,
            "SELECT count(*) FROM schedule_slots WHERE disposition='admitted'"
        )
    );
    assert_eq!(
        scalar(
            s,
            "SELECT count(*) FROM schedule_slots WHERE disposition='deferred_capacity'"
        ),
        0
    );
    no_approval(s);
}
#[test]
fn clock_forward_two_hours_across_wib_midnight_accounts_for_missed_and_next_slots() {
    let start: DateTime<Utc> = "2026-12-07T16:30:00Z".parse().unwrap();
    let (_dir, mut d) = clock_driver(start, start.timestamp_millis(), 0, 0);
    d.clock.shift_utc(TimeDelta::hours(2));
    tick(&mut d);
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT clock_blocked FROM service_state"
        ),
        1
    );
    assert_eq!(
        scalar(&d.controller.store, "SELECT count(*) FROM schedule_slots"),
        0
    );
    assert_eq!(
        scalar(&d.controller.store, "SELECT cursor FROM schedules"),
        start.timestamp_millis()
    );
    resume(&mut d, "resume-forward");
    tick(&mut d);
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT count(*) FROM schedule_slots WHERE disposition='skipped_missed'"
        ),
        1
    );
    assert_eq!(scalar(&d.controller.store, "SELECT count(*) FROM jobs"), 0);
    let midnight: DateTime<Utc> = "2026-12-07T17:00:00Z".parse().unwrap();
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT scheduled_at_utc FROM schedule_slots"
        ),
        midnight.timestamp_millis()
    );
    d.clock.advance(Duration::from_secs(22 * 3600 + 30 * 60));
    tick(&mut d);
    tick(&mut d);
    assert_eq!(
        scalar(&d.controller.store, "SELECT count(*) FROM schedule_slots"),
        2
    );
    assert_eq!(scalar(&d.controller.store, "SELECT count(*) FROM jobs"), 1);
    slot_invariants(&d.controller.store);
    let at = d.clock.now_utc().timestamp_millis();
    let s = d.close();
    let path = s.directory().to_owned();
    drop(s);
    let mut s = Store::open(&path, at).unwrap();
    recovery::reconcile(&mut s, at).unwrap();
    s.tick_schedules(at, 100, 20, 8).unwrap();
    slot_invariants(&s);
    assert_eq!(scalar(&s, "SELECT count(*) FROM schedule_slots"), 2);
}
#[test]
fn clock_backward_two_hours_never_replays_a_slot_or_loses_the_next_day() {
    let (_dir, mut d) = clock_driver(fixtures::now(), now() - 3600000, 17, 0);
    tick(&mut d);
    assert_eq!(scalar(&d.controller.store, "SELECT count(*) FROM jobs"), 1);
    let cursor = scalar(&d.controller.store, "SELECT cursor FROM schedules");
    d.clock.shift_utc(TimeDelta::hours(-2));
    tick(&mut d);
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT clock_blocked FROM service_state"
        ),
        1
    );
    assert_eq!(
        scalar(&d.controller.store, "SELECT cursor FROM schedules"),
        cursor
    );
    resume(&mut d, "resume-backward");
    for _ in 0..5 {
        tick(&mut d);
    }
    d.clock.advance(Duration::from_secs(7200));
    tick(&mut d);
    assert_eq!(scalar(&d.controller.store, "SELECT count(*) FROM jobs"), 1);
    d.clock.advance(Duration::from_secs(86400));
    tick(&mut d);
    assert_eq!(scalar(&d.controller.store, "SELECT count(*) FROM jobs"), 2);
    slot_invariants(&d.controller.store);
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT count(*) FROM attempts WHERE operation='send'"
        ),
        0
    );
}
#[test]
fn clock_twenty_alternating_minute_jumps_cross_midnight_with_exactly_one_job() {
    let start: DateTime<Utc> = "2026-12-07T16:50:00Z".parse().unwrap();
    let (_dir, mut d) = clock_driver(start, start.timestamp_millis(), 0, 0);
    for jump in 0..20 {
        d.clock.advance(Duration::from_secs(60));
        d.clock
            .shift_utc(TimeDelta::minutes(if jump % 2 == 0 { 1 } else { -1 }));
        tick(&mut d);
        tick(&mut d);
        assert_eq!(
            scalar(
                &d.controller.store,
                "SELECT clock_blocked FROM service_state"
            ),
            0
        );
        assert!(scalar(&d.controller.store, "SELECT count(*) FROM jobs") <= 1);
        slot_invariants(&d.controller.store);
    }
    assert_eq!(
        scalar(&d.controller.store, "SELECT count(*) FROM schedule_slots"),
        1
    );
    assert_eq!(scalar(&d.controller.store, "SELECT count(*) FROM jobs"), 1);
}
struct GatedProvider {
    inner: ReadyProvider,
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
}
impl ModelProvider for GatedProvider {
    fn identity(&self) -> ProviderIdentity {
        self.inner.identity()
    }
    fn capabilities(&mut self, m: &str) -> Result<ProviderCapabilities, ProviderError> {
        self.inner.capabilities(m)
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        self.inner.quota_status()
    }
    fn complete(&mut self, r: &CompletionRequest) -> Result<CompletionResponse, ProviderError> {
        self.entered.send(()).unwrap();
        self.release.recv_timeout(Duration::from_secs(30)).unwrap();
        self.inner.complete(r)
    }
}
fn inflight_jump(expiring: bool) {
    let dir = temporary();
    let mut s = Store::open(&dir.path().join("state"), now()).unwrap();
    let mut v = fixtures::opportunity_json();
    if expiring {
        v["opportunities"][0]["deadline"] =
            json!((fixtures::now() + TimeDelta::hours(1)).to_rfc3339());
    }
    command(
        &mut s,
        "catalog",
        Command::Import { raw: v.to_string() },
        now(),
    );
    command(
        &mut s,
        "draft",
        Command::Draft {
            format: "article".into(),
            lane: "opportunity".into(),
            opportunity: Some("sample".into()),
        },
        now(),
    );
    let brief = article::brief::ArticleBrief::opportunity(fixtures::opportunity_from(v)).unwrap();
    let content = serde_json::to_string(&fixtures::article_plan(&brief)).unwrap();
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, gate) = mpsc::sync_channel(1);
    let calls = Arc::new(AtomicUsize::new(0));
    let p = GatedProvider {
        inner: ReadyProvider {
            inner: Box::new(provider_fakes::InMemoryProvider {
                replies: BTreeMap::from([("ArticlePlan".into(), content)]),
            }),
            calls: calls.clone(),
        },
        entered,
        release: gate,
    };
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let mut d = Driver::new(s, clock.clone(), Some(Box::new(p)));
    d.until(|s| s.job(1).unwrap().stage == "generating");
    wait.recv_timeout(Duration::from_secs(30)).unwrap();
    let attempt = d.controller.store.job(1).unwrap().attempt.unwrap();
    clock.shift_utc(TimeDelta::hours(2));
    d.controller.turn(true).unwrap();
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT clock_blocked FROM service_state"
        ),
        1
    );
    release.send(()).unwrap();
    d.until(|s| {
        scalar(
            s,
            "SELECT count(*) FROM attempts WHERE operation='model' AND outcome='received'",
        ) == 1
    });
    assert_eq!(
        scalar(&d.controller.store, "SELECT count(*) FROM drafts"),
        0
    );
    assert_eq!(
        scalar(&d.controller.store, "SELECT count(*) FROM outbox_parts"),
        0
    );
    no_approval(&d.controller.store);
    resume(&mut d, "resume-inflight");
    if expiring {
        assert_eq!(d.controller.store.job(1).unwrap().stage, "expired");
        assert_eq!(
            scalar(
                &d.controller.store,
                "SELECT count(*) FROM article_revisions"
            ),
            0
        );
    } else {
        d.until(|s| s.job(1).unwrap().stage == "complete");
        assert_eq!(
            scalar(
                &d.controller.store,
                "SELECT count(*) FROM article_revisions"
            ),
            1
        );
    }
    assert_eq!(d.controller.store.job(1).unwrap().attempt, Some(attempt));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let s = d.close();
    assert!(s.received(attempt).unwrap().content().is_some());
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM attempts WHERE operation='model'"),
        1
    );
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM attempts WHERE operation='send'"),
        0
    );
    no_approval(&s);
}
#[test]
fn clock_jump_during_generation_retains_one_candidate_until_explicit_resume() {
    inflight_jump(false);
}
#[test]
fn clock_jump_during_generation_never_resurrects_evidence_past_deadline() {
    inflight_jump(true);
}

struct TelegramPeer {
    base: String,
    requests: Arc<Mutex<Vec<Value>>>,
    handle: thread::JoinHandle<()>,
}
impl TelegramPeer {
    fn new(count: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let handle = thread::spawn(move || {
            let limit = Instant::now() + Duration::from_secs(45);
            for index in 0..count {
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < limit, "Missing loopback send");
                            thread::yield_now();
                        }
                        Err(e) => panic!("Loopback accept failed: {e}"),
                    }
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("POST /botTEST_TOKEN/sendMessage "));
                let mut length = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse::<usize>().unwrap();
                        }
                    }
                }
                assert!(length <= 65536);
                let mut raw = vec![0; length];
                reader.read_exact(&mut raw).unwrap();
                let body: Value = serde_json::from_slice(&raw).unwrap();
                captured.lock().unwrap().push(body.clone());
                let response = json!({"ok":true,"result":{"message_id":index+100,"date":fixtures::now().timestamp(),"chat":{"id":12345},"text":body["text"]}}).to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
            }
        });
        Self {
            base,
            requests,
            handle,
        }
    }
    fn finish(self) -> Vec<Value> {
        self.handle.join().unwrap();
        Arc::try_unwrap(self.requests)
            .unwrap()
            .into_inner()
            .unwrap()
    }
}
fn configure(s: &mut Store, at: i64) {
    s.telegram_setup(
        &x_alpha::telegram::client::Identity {
            bot_id: 99,
            destination: DESTINATION.into(),
        },
        at,
    )
    .unwrap();
}
fn send_part(s: &mut Store, base: &str, at: i64) -> i64 {
    let task = s.reserve_send(DESTINATION, at).unwrap().unwrap();
    let id = task.part;
    // This fixture supplies a positive loopback acknowledgment to the production
    // delivery transaction; protocol parsing itself is covered by the client tests.
    let result: Value = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .unwrap()
        .post(format!("{base}/botTEST_TOKEN/sendMessage"))
        .timeout(Duration::from_secs(10))
        .json(&json!({"chat_id":12345,"text":task.payload}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["result"]["chat"]["id"], 12345);
    assert_eq!(result["result"]["text"], task.payload);
    s.finish_send(
        &x_alpha::telegram::deliver::SendEvent {
            task,
            result: Ok(x_alpha::telegram::client::SentMessage {
                message_id: result["result"]["message_id"].as_i64().unwrap(),
                date: result["result"]["date"].as_i64().unwrap(),
                payload_hash: content_hash(result["result"]["text"].as_str().unwrap().as_bytes()),
            }),
            panicked: false,
        },
        at,
    )
    .unwrap();
    id
}

#[test]
fn clock_backward_jump_between_article_parts_never_replays_confirmed_copy() {
    let dir = temporary();
    let (mut s, clock) =
        generated_with_response(&dir.path().join("state"), multipart_article_response());
    let at = clock.now_utc().timestamp_millis();
    configure(&mut s, at);
    let count = scalar(&s, "SELECT count(*) FROM outbox_parts") as usize;
    let peer = TelegramPeer::new(count);
    send_part(&mut s, &peer.base, at);
    send_part(&mut s, &peer.base, at + 1000);
    let mut d = Driver::new(s, clock.clone(), None);
    d.controller.turn(true).unwrap();
    clock.shift_utc(TimeDelta::hours(-2));
    tick(&mut d);
    assert_eq!(
        scalar(
            &d.controller.store,
            "SELECT clock_blocked FROM service_state"
        ),
        1
    );
    for _ in 0..20 {
        assert!(d
            .controller
            .store
            .reserve_send(DESTINATION, at + 2000)
            .unwrap()
            .is_none());
    }
    clock.advance(Duration::from_secs(7202));
    resume(&mut d, "resume-partial-send");
    let mut s = d.close();
    for index in 2..count {
        send_part(&mut s, &peer.base, at + index as i64 * 1000);
    }
    let requests = peer.finish();
    assert_eq!(requests.len(), count);
    assert_eq!(
        requests
            .iter()
            .map(|v| v["text"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        count
    );
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM outbox_parts WHERE state='sent'"),
        count as i64
    );
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM attempts WHERE operation='send'"),
        count as i64
    );
    no_approval(&s);
}

fn checkpoint() -> ! {
    println!("failure-sim checkpoint");
    std::io::stdout().flush().unwrap();
    loop {
        thread::park();
    }
}

// These hooks exist only in a disposable child process. SQLite invokes them
// synchronously while the connection/statement/context pointers remain alive.
// The hook never issues SQL or unwinds through C; the parent kills the parked child.
unsafe extern "C" fn commit_checkpoint(_: *mut std::ffi::c_void) -> i32 {
    checkpoint()
}
static HOOK_CASE: AtomicUsize = AtomicUsize::new(0);
static COMMIT_CONNECTION: std::sync::atomic::AtomicPtr<rusqlite::ffi::sqlite3> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
unsafe extern "C" fn traced_commit(context: *mut std::ffi::c_void) -> i32 {
    if context.cast::<rusqlite::ffi::sqlite3>() == COMMIT_CONNECTION.load(Ordering::SeqCst) {
        checkpoint();
    }
    0
}
unsafe extern "C" fn trace_statement(
    kind: u32,
    context: *mut std::ffi::c_void,
    statement: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> i32 {
    if kind == rusqlite::ffi::SQLITE_TRACE_STMT {
        let sql = unsafe { rusqlite::ffi::sqlite3_sql(statement.cast()) };
        if !sql.is_null() {
            let sql = unsafe { std::ffi::CStr::from_ptr(sql) }
                .to_bytes()
                .trim_ascii_start();
            let target = match HOOK_CASE.load(Ordering::SeqCst) {
                1 => sql.starts_with(b"UPDATE service_state SET review_namespace="),
                2 => sql.starts_with(b"DROP TABLE validation_reports_previous"),
                _ => false,
            };
            if target {
                COMMIT_CONNECTION.store(context.cast(), Ordering::SeqCst);
            }
        }
    }
    0
}
unsafe extern "C" fn attach_hooks(
    db: *mut rusqlite::ffi::sqlite3,
    _: *mut *mut std::ffi::c_char,
    _: *const rusqlite::ffi::sqlite3_api_routines,
) -> i32 {
    unsafe {
        rusqlite::ffi::sqlite3_trace_v2(
            db,
            rusqlite::ffi::SQLITE_TRACE_STMT,
            Some(trace_statement),
            db.cast(),
        );
        rusqlite::ffi::sqlite3_commit_hook(db, Some(traced_commit), db.cast());
    }
    rusqlite::ffi::SQLITE_OK
}
fn intercept_new_connections(case: usize) {
    HOOK_CASE.store(case, Ordering::SeqCst);
    // SQLite retains a static function pointer until this child is killed.
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_auto_extension(Some(attach_hooks)) },
        rusqlite::ffi::SQLITE_OK
    );
}

#[test]
fn chaos_child_checkpoint() {
    let Ok(case) = std::env::var("SQ_ALPHA_LANE_F_CHILD") else {
        return;
    };
    let path = std::path::PathBuf::from(std::env::var("SQ_ALPHA_LANE_F_STATE").unwrap());
    match case.as_str() {
        "write" => {
            let mut s = Store::open(&path, now()).unwrap();
            // The repository has executed its state/audit/counter writes when the
            // engine enters this commit hook, but has not committed the transaction.
            unsafe {
                rusqlite::ffi::sqlite3_commit_hook(
                    s.read().handle(),
                    Some(commit_checkpoint),
                    std::ptr::null_mut(),
                );
            }
            s.process_commands(now(), 100, 20).unwrap();
        }
        "between_parts" => {
            let mut s = Store::open(&path, now() + 20000).unwrap();
            recovery::reconcile(&mut s, now() + 20000).unwrap();
            let base = std::env::var("SQ_ALPHA_LANE_F_PEER").unwrap();
            send_part(&mut s, &base, now() + 20000);
            send_part(&mut s, &base, now() + 21000);
            checkpoint();
        }
        "restore" => {
            intercept_new_connections(1);
            x_alpha::storage::backup::restore(
                &path,
                Path::new(&std::env::var("SQ_ALPHA_LANE_F_BACKUP").unwrap()),
                now() + 1000,
            )
            .unwrap();
        }
        "migration" => {
            intercept_new_connections(2);
            Store::open(&path, now() + 1000).unwrap();
        }
        _ => panic!("Unknown child case"),
    }
    panic!("The requested engine checkpoint was not reached");
}
fn kill_child(path: &Path, case: &str, extra: &[(&str, &std::ffi::OsStr)]) {
    use std::process::{Command as Process, Stdio};
    let mut process = Process::new(std::env::current_exe().unwrap());
    process
        .args(["--exact", "chaos_child_checkpoint", "--nocapture"])
        .env("SQ_ALPHA_LANE_F_CHILD", case)
        .env("SQ_ALPHA_LANE_F_STATE", path)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for (name, value) in extra {
        process.env(name, value);
    }
    let mut child = process.spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (ready, wait) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if line.unwrap() == "failure-sim checkpoint" {
                let _ = ready.send(());
                return;
            }
        }
    });
    let reached = wait.recv_timeout(Duration::from_secs(45));
    let killed = child.kill();
    let status = child.wait().unwrap();
    reader.join().unwrap();
    assert!(reached.is_ok(), "Missing child checkpoint: {case}");
    killed.unwrap();
    assert!(!status.success());
}

#[test]
fn chaos_kill_inside_schedule_commit_rolls_back_state_audit_metrics_and_command_together() {
    let dir = temporary();
    let path = dir.path().join("state");
    let s = Store::open(&path, now()).unwrap();
    repository::enqueue(
        &path,
        "atomic-schedule",
        &Command::ScheduleSet {
            definition: definition(17, 0),
        },
        now(),
    )
    .unwrap();
    let audit = scalar(&s, "SELECT count(*) FROM audit_events");
    let metrics = scalar(&s, "SELECT coalesce(sum(value),0) FROM metric_totals");
    drop(s);
    kill_child(&path, "write", &[]);
    let mut s = Store::open(&path, now() + 1000).unwrap();
    assert_eq!(scalar(&s, "SELECT count(*) FROM schedules"), 0);
    assert_eq!(scalar(&s, "SELECT count(*) FROM audit_events"), audit);
    assert_eq!(
        scalar(&s, "SELECT coalesce(sum(value),0) FROM metric_totals"),
        metrics
    );
    assert_eq!(text(&s, "SELECT status FROM command_inbox"), "pending");
    recovery::reconcile(&mut s, now() + 1000).unwrap();
    s.process_commands(now() + 1000, 100, 20).unwrap();
    s.process_commands(now() + 1000, 100, 20).unwrap();
    assert_eq!(scalar(&s, "SELECT count(*) FROM schedules"), 1);
    assert_eq!(
        scalar(
            &s,
            "SELECT count(*) FROM audit_events WHERE event_type='schedule_activated'"
        ),
        1
    );
    sqlite::integrity(s.read()).unwrap();
    no_approval(&s);
}

#[test]
fn chaos_kill_between_confirmed_article_copy_and_next_part_resumes_without_replay() {
    let dir = temporary();
    let path = dir.path().join("state");
    let (mut s, _) = generated_with_response(&path, multipart_article_response());
    configure(&mut s, now() + 15000);
    let count = scalar(&s, "SELECT count(*) FROM outbox_parts") as usize;
    assert!(scalar(&s, "SELECT count(*) FROM outbox_parts WHERE purpose='copy'") >= 2);
    let copy = text(&s, "SELECT copy FROM article_revisions");
    drop(s);
    let peer = TelegramPeer::new(count);
    kill_child(
        &path,
        "between_parts",
        &[("SQ_ALPHA_LANE_F_PEER", std::ffi::OsStr::new(&peer.base))],
    );
    let mut s = Store::open(&path, now() + 22000).unwrap();
    recovery::reconcile(&mut s, now() + 22000).unwrap();
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM outbox_parts WHERE state='sent'"),
        2
    );
    assert_eq!(
        scalar(
            &s,
            "SELECT count(*) FROM outbox_parts WHERE state='uncertain'"
        ),
        0
    );
    assert_eq!(
        scalar(
            &s,
            "SELECT count(*) FROM outbox_parts WHERE purpose='controls' AND state='pending'"
        ),
        1
    );
    no_approval(&s);
    for index in 2..count {
        send_part(&mut s, &peer.base, now() + 20000 + index as i64 * 1000);
    }
    let requests = peer.finish();
    assert_eq!(requests.len(), count);
    assert_eq!(
        requests
            .iter()
            .map(|v| v["text"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        count
    );
    let reconstructed = requests
        .iter()
        .filter_map(|r| {
            let payload = r["text"].as_str().unwrap();
            let is_copy: bool = s
                .read()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox_parts WHERE payload=?1 AND purpose='copy')",
                    [payload],
                    |r| r.get(0),
                )
                .unwrap();
            is_copy.then(|| payload.split_once('\n').unwrap().1)
        })
        .collect::<String>();
    assert_eq!(reconstructed, copy);
    assert_eq!(text(&s, "SELECT lifecycle FROM drafts"), "awaiting_review");
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM attempts WHERE operation='send'"),
        count as i64
    );
    assert_eq!(scalar(&s, "SELECT max(attempts) FROM outbox_parts"), 1);
    no_approval(&s);
    sqlite::integrity(s.read()).unwrap();
}

#[test]
fn chaos_kill_inside_restore_staging_commit_preserves_original_live_state_and_snapshot() {
    use x_alpha::storage::backup;
    let dir = temporary();
    let path = dir.path().join("state");
    let (mut s, _) = generated(&path);
    let receipt = s.backup(now() + 15000).unwrap();
    let namespace = text(&s, "SELECT review_namespace FROM service_state");
    let copy = text(&s, "SELECT copy FROM article_revisions");
    let audit = scalar(&s, "SELECT count(*) FROM audit_events");
    drop(s);
    kill_child(
        &path,
        "restore",
        &[("SQ_ALPHA_LANE_F_BACKUP", receipt.file.as_os_str())],
    );
    backup::verify(&receipt.file).unwrap();
    assert!(!path.join("restore.pending").exists());
    assert!(path.join("restore.partial").exists());
    let s = Store::open(&path, now() + 20000).unwrap();
    sqlite::integrity(s.read()).unwrap();
    assert_eq!(
        text(&s, "SELECT review_namespace FROM service_state"),
        namespace
    );
    assert_eq!(text(&s, "SELECT copy FROM article_revisions"), copy);
    assert_eq!(scalar(&s, "SELECT count(*) FROM audit_events"), audit);
    assert_eq!(scalar(&s, "SELECT restore_epoch FROM service_state"), 0);
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM attempts WHERE operation='send'"),
        0
    );
    no_approval(&s);
    let staged = rusqlite::Connection::open(path.join("restore.partial")).unwrap();
    sqlite::integrity(&staged).unwrap();
    assert_eq!(
        staged
            .query_row("SELECT restore_epoch FROM service_state", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(staged);
    drop(s);
    assert!(matches!(
        backup::restore(&path, &receipt.file, now() + 30000),
        Err(StoreError::Blocked)
    ));
    let independent = dir.path().join("independent");
    sqlite::private_directory(&independent).unwrap();
    backup::restore(&independent, &receipt.file, now() + 30000).unwrap();
    let restored = Store::open(&independent, now() + 30000).unwrap();
    assert_eq!(text(&restored, "SELECT copy FROM article_revisions"), copy);
    assert_eq!(
        scalar(&restored, "SELECT generation_paused FROM service_state"),
        1
    );
    assert!(text(&restored, "SELECT review_namespace FROM service_state") != namespace);
    no_approval(&restored);
}

fn version_two_store(path: &Path) {
    use x_alpha::storage::migrations;
    sqlite::private_directory(path).unwrap();
    let db = path.join(sqlite::DATABASE);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&db)
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .unwrap();
    }
    drop(file);
    let mut c = rusqlite::Connection::open(db).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
        .unwrap();
    for &(version, sql) in migrations::MIGRATIONS.iter().take(2) {
        let tx = c.transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        if version == 1 {
            tx.execute("INSERT INTO service_state(id,schema_version,installation_id,review_namespace,last_healthy_tick) VALUES(1,2,'lane-f-installation','0123456789abcdef',?1)", [now()]).unwrap();
        }
        tx.execute(
            "INSERT INTO schema_migrations(version,checksum,applied_at) VALUES(?1,?2,?3)",
            rusqlite::params![version, content_hash(sql.as_bytes()), now()],
        )
        .unwrap();
        tx.pragma_update(None, "user_version", version).unwrap();
        tx.commit().unwrap();
    }
    c.execute("INSERT INTO jobs(format,lane,stage,not_before,expires_at,created_at) VALUES('article','market','queued',?1,?2,?1)", [now(), now() + 21600000]).unwrap();
    c.execute("INSERT INTO attempts(operation,job_id,expected_version,request_hash,request_json,started_at,outcome) VALUES('model',1,1,'synthetic','{}',?1,'failed')", [now()]).unwrap();
    c.execute("INSERT INTO validation_reports(job_id,attempt_id,format,schema_version,policy_hash,passed,report_json,checked_at) VALUES(1,1,'article',1,'synthetic',0,'{\"case\":\"migration-history\"}',?1)", [now()]).unwrap();
}
#[test]
fn chaos_kill_inside_migration_three_commit_rolls_back_rebuilt_schema_and_restarts_cleanly() {
    use x_alpha::storage::{backup, migrations};
    let dir = temporary();
    let path = dir.path().join("state");
    version_two_store(&path);
    kill_child(&path, "migration", &[]);
    let read = rusqlite::Connection::open_with_flags(
        path.join(sqlite::DATABASE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    sqlite::integrity(&read).unwrap();
    assert_eq!(migrations::verify(&read).unwrap(), 2);
    assert_eq!(
        read.query_row("SELECT report_json FROM validation_reports", [], |r| r
            .get::<_, String>(
            0
        ))
        .unwrap(),
        "{\"case\":\"migration-history\"}"
    );
    assert_eq!(read.query_row("SELECT count(*) FROM sqlite_master WHERE name IN('human_submissions','review_actions','validation_reports_previous')", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(
        read.query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(read);
    let snapshots: Vec<_> = std::fs::read_dir(path.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sqlite3"))
        .collect();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(backup::verify(&snapshots[0]).unwrap().schema_version, 2);
    let s = Store::open(&path, now() + 2000).unwrap();
    sqlite::integrity(s.read()).unwrap();
    assert_eq!(migrations::verify(s.read()).unwrap(), migrations::VERSION);
    assert_eq!(
        text(&s, "SELECT installation_id FROM service_state"),
        "lane-f-installation"
    );
    assert_eq!(scalar(&s, "SELECT count(*) FROM jobs"), 1);
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM schema_migrations WHERE version=3"),
        1
    );
    assert_eq!(
        text(&s, "SELECT report_json FROM validation_reports"),
        "{\"case\":\"migration-history\"}"
    );
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM validation_reports WHERE passed=0"),
        1
    );
    no_approval(&s);
}
