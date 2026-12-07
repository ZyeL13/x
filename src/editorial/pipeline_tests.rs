use super::{
    article::{
        brief::ArticleBrief,
        pipeline::{ArticleJob, ArticlePipeline, ArticleState},
    },
    fixtures::*,
    journal::*,
    short::{
        brief::ShortBrief,
        pipeline::{ShortJob, ShortPostPipeline, ShortState},
    },
};
use crate::{
    clock::TestClock,
    domain::{
        draft::{AutomatedState, DeliveredCopy},
        ids::content_hash,
    },
    providers::{
        tests::{InMemoryProvider, ScriptedProvider},
        *,
    },
};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

fn request() -> JobRequest {
    JobRequest {
        id: "job-fixture".into(),
        expected_version: 1,
        selected_model: "test-model".into(),
        expires_at: now() + chrono::TimeDelta::hours(1),
    }
}
struct Harness {
    clock: TestClock,
    budget: ModelBudget,
    journal: MemoryJournal,
}
impl Harness {
    fn new() -> Self {
        Self {
            clock: TestClock::new(now()),
            budget: ModelBudget::default(),
            journal: MemoryJournal::default(),
        }
    }
    fn runtime<'a>(&'a mut self, provider: &'a mut dyn ModelProvider) -> EditorialRuntime<'a> {
        EditorialRuntime {
            provider,
            clock: &self.clock,
            journal: &mut self.journal,
            budget: &mut self.budget,
            admission: AdmissionState::default(),
        }
    }
}
fn script(contents: Vec<String>) -> ScriptedProvider {
    ScriptedProvider {
        outcomes: contents.into_iter().map(Ok).collect(),
    }
}
fn short_run(lane: bool, provider: &mut dyn ModelProvider, h: &mut Harness) -> ShortJob {
    let s = if lane { opportunity() } else { market() };
    let ctx = context(&s);
    if lane {
        ShortPostPipeline
            .run_opportunity(request(), s, &ctx, &mut h.runtime(provider))
            .unwrap()
    } else {
        ShortPostPipeline
            .run_market(
                request(),
                s,
                &BTreeMap::new(),
                &ctx,
                &mut h.runtime(provider),
            )
            .unwrap()
    }
}
fn article_run(lane: bool, provider: &mut dyn ModelProvider, h: &mut Harness) -> ArticleJob {
    let s = if lane { opportunity() } else { market() };
    let ctx = context(&s);
    if lane {
        ArticlePipeline
            .run_opportunity(request(), s, &ctx, &mut h.runtime(provider))
            .unwrap()
    } else {
        ArticlePipeline
            .run_market(request(), s, &ctx, &mut h.runtime(provider))
            .unwrap()
    }
}
fn short_content(lane: bool) -> String {
    serde_json::to_string(&short_plan(&short_brief(lane))).unwrap()
}
fn article_content(lane: bool) -> String {
    serde_json::to_string(&article_plan(&article_brief(lane))).unwrap()
}

#[test]
fn four_paths_reach_only_their_own_validator_with_both_phase3_fake_adapters() {
    for lane in [false, true] {
        let replies = BTreeMap::from([
            ("ShortPlan".into(), short_content(lane)),
            ("ArticlePlan".into(), article_content(lane)),
        ]);
        let mut a = InMemoryProvider { replies };
        let mut b = script(vec![short_content(lane), article_content(lane)]);
        let mut reports = Vec::new();
        for provider in [
            &mut a as &mut dyn ModelProvider,
            &mut b as &mut dyn ModelProvider,
        ] {
            let mut h = Harness::new();
            let short = short_run(lane, provider, &mut h);
            assert_eq!(
                short.state,
                ShortState::Validated,
                "{:?}",
                short.candidates[0].report
            );
            h.clock.advance(Duration::from_secs(6));
            let article = article_run(lane, provider, &mut h);
            assert_eq!(
                article.state,
                ArticleState::Validated,
                "{:?}",
                article.candidates[0].report
            );
            assert_eq!(h.budget.posts_today, 2);
            assert!(short
                .candidates
                .iter()
                .all(|c| c.report.validator_name == "ShortPostValidator"));
            assert!(article
                .candidates
                .iter()
                .all(|c| c.report.validator_name == "ArticleValidator"));
            for revision in [
                short.revision.as_ref().unwrap(),
                article.revision.as_ref().unwrap(),
            ] {
                assert_eq!(revision.state, AutomatedState::Validated);
                assert_eq!(revision.checklist.checks.len(), 4);
                assert!(revision.report.passed);
            }
            let names = h
                .journal
                .events
                .iter()
                .filter_map(|e| match e {
                    JournalEvent::Report { report, .. } => Some(report.validator_name),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(names, ["ShortPostValidator", "ArticleValidator"]);
            reports.push((
                short.candidates[0].report.clone(),
                article.candidates[0].report.clone(),
            ));
        }
        assert_eq!(reports[0], reports[1]);
    }
}
#[test]
fn short_repair_keeps_first_candidate_and_identical_evidence_policy() {
    let mut p = short_plan(&short_brief(false));
    p.commentary = vec!["Saya membaca catatan ini.".into()];
    let bad = serde_json::to_string(&p).unwrap();
    let mut provider = script(vec![bad.clone(), short_content(false)]);
    let mut h = Harness::new();
    let mut job = short_run(false, &mut provider, &mut h);
    assert!(matches!(job.state, ShortState::RepairQueued(_)));
    assert!(job.candidates[0].report.has("SP-VOICE"));
    assert_eq!(job.candidates[0].received.content(), Some(bad.as_str()));
    let ctx = context(job.brief().unwrap().snapshot());
    ShortPostPipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.candidates.len(), 1);
    h.clock.advance(Duration::from_secs(6));
    ShortPostPipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.state, ShortState::Validated);
    assert_eq!(job.candidates.len(), 2);
    assert_eq!(
        job.candidates[0].report.snapshot_hash,
        job.candidates[1].report.snapshot_hash
    );
    assert_eq!(
        job.candidates[0].report.policy_hash,
        job.candidates[1].report.policy_hash
    );
    let requests = h
        .journal
        .events
        .iter()
        .filter_map(|e| match e {
            JournalEvent::Intent { request, .. } => Some(request),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].user_evidence.contains("SP-VOICE"));
    assert_eq!(
        requests[0].system_instruction,
        requests[1].system_instruction
    );
}
#[test]
fn article_repair_keeps_failed_candidate_without_another_outline_call() {
    let mut p = article_plan(&article_brief(false));
    p.title = "Too brief".into();
    let bad = serde_json::to_string(&p).unwrap();
    let mut provider = script(vec![bad.clone(), article_content(false)]);
    let mut h = Harness::new();
    let mut job = article_run(false, &mut provider, &mut h);
    assert!(matches!(job.state, ArticleState::RepairQueued(_)));
    assert!(job.candidates[0].report.has("AR-STRUCTURE"));
    let ctx = context(job.brief().unwrap().snapshot());
    h.clock.advance(Duration::from_secs(6));
    ArticlePipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.state, ArticleState::Validated);
    assert_eq!(job.candidates.len(), 2);
    assert_eq!(job.candidates[0].received.content(), Some(bad.as_str()));
    assert_eq!(
        job.candidates[0].report.snapshot_hash,
        job.candidates[1].report.snapshot_hash
    );
    assert_eq!(
        job.candidates[0].report.policy_hash,
        job.candidates[1].report.policy_hash
    );
    assert_eq!(h.budget.posts_today, 2);
    let requests = h
        .journal
        .events
        .iter()
        .filter_map(|e| match e {
            JournalEvent::Intent { request, .. } => Some(request),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(requests[1].user_evidence.contains("AR-STRUCTURE"));
}
#[test]
fn both_formats_stop_after_one_failed_repair() {
    let mut provider = script(vec!["{}".into(), "{}".into(), "should not run".into()]);
    let mut h = Harness::new();
    let mut job = short_run(false, &mut provider, &mut h);
    let ctx = context(job.brief().unwrap().snapshot());
    h.clock.advance(Duration::from_secs(6));
    ShortPostPipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.state, ShortState::QualityFailed);
    h.clock.advance(Duration::from_secs(6));
    ShortPostPipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.candidates.len(), 2);
    assert_eq!(provider.outcomes.len(), 1);
    let mut provider = script(vec!["{}".into(), "{}".into(), "should not run".into()]);
    let mut h = Harness::new();
    let mut job = article_run(false, &mut provider, &mut h);
    let ctx = context(job.brief().unwrap().snapshot());
    h.clock.advance(Duration::from_secs(6));
    ArticlePipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.state, ArticleState::QualityFailed);
    h.clock.advance(Duration::from_secs(6));
    ArticlePipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.candidates.len(), 2);
    assert_eq!(provider.outcomes.len(), 1);
}
#[test]
fn malformed_null_fenced_wrong_schema_and_hallucinated_ids_are_retained() {
    for bad in [
        "null".to_owned(),
        "{".into(),
        "{} {}".into(),
        "```json\n{}\n```".into(),
        article_content(false),
        short_content(false).replace("BTCUSDT.price", "invented.frame"),
    ] {
        let mut provider = script(vec![bad.clone()]);
        let mut h = Harness::new();
        let job = short_run(false, &mut provider, &mut h);
        assert!(job.candidates[0].report.has("SP-SCHEMA"));
        assert_eq!(job.candidates[0].received.raw(), bad.as_bytes());
        assert!(job.revision.is_none());
    }
    for bad in [
        "null".to_owned(),
        "{".into(),
        "{} {}".into(),
        "```json\n{}\n```".into(),
        short_content(false),
        article_content(false).replace("BTCUSDT.price", "invented.frame"),
    ] {
        let mut provider = script(vec![bad.clone()]);
        let mut h = Harness::new();
        let job = article_run(false, &mut provider, &mut h);
        assert!(job.candidates[0].report.has("AR-SCHEMA"));
        assert_eq!(job.candidates[0].received.raw(), bad.as_bytes());
        assert!(job.revision.is_none());
    }
}
#[test]
fn numeric_commentary_is_a_terminal_quality_failure_in_both_formats() {
    for word in [
        "zero",
        "nol",
        "dua",
        "seperempat",
        "goceng",
        "twenty-one",
        "Layer2",
    ] {
        let mut p = short_plan(&short_brief(false));
        p.commentary = vec![format!("Gue catat {word}.")];
        let mut provider = script(vec![serde_json::to_string(&p).unwrap()]);
        let mut h = Harness::new();
        let job = short_run(false, &mut provider, &mut h);
        assert_eq!(job.state, ShortState::QualityFailed);
        assert!(job.candidates[0].report.has("SP-NUMBERS"));
        let mut p = article_plan(&article_brief(false));
        p.lead.push_str(&format!(" Gue catat {word}."));
        let mut provider = script(vec![serde_json::to_string(&p).unwrap()]);
        let mut h = Harness::new();
        let job = article_run(false, &mut provider, &mut h);
        assert_eq!(job.state, ArticleState::QualityFailed);
        assert!(job.candidates[0].report.has("AR-NUMBERS"));
    }
}
#[test]
fn overlong_copy_is_saved_before_bounded_repair() {
    let mut p = short_plan(&short_brief(false));
    p.commentary = vec![format!("Gue {}.", "a".repeat(300))];
    let raw = serde_json::to_string(&p).unwrap();
    let mut provider = script(vec![raw.clone()]);
    let mut h = Harness::new();
    let job = short_run(false, &mut provider, &mut h);
    assert!(job.candidates[0].report.has("SP-LENGTH"));
    assert!(matches!(job.state, ShortState::RepairQueued(_)));
    assert_eq!(job.candidates[0].received.raw(), raw.as_bytes());
}

struct ModifiedProvider {
    inner: ScriptedProvider,
    change: fn(&mut CompletionResponse),
}
impl ModelProvider for ModifiedProvider {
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
        let mut reply = self.inner.complete(r)?;
        (self.change)(&mut reply);
        Ok(reply)
    }
}
#[test]
fn empty_substituted_and_length_responses_never_reach_plan_parsing() {
    type Change = fn(&mut CompletionResponse);
    for (change, code, repairable) in [
        (
            (|r: &mut CompletionResponse| r.assistant_content.clear()) as Change,
            "EMPTY_CONTENT",
            false,
        ),
        (
            |r| r.returned_model = "other-model".into(),
            "MODEL_SUBSTITUTED",
            false,
        ),
        (|r| r.finish = FinishCategory::Length, "LENGTH_FINISH", true),
        (
            |r| r.metadata.substitution_reported = true,
            "MODEL_SUBSTITUTED",
            false,
        ),
    ] {
        let mut provider = ModifiedProvider {
            inner: script(vec![short_content(false)]),
            change,
        };
        let mut h = Harness::new();
        let job = short_run(false, &mut provider, &mut h);
        assert!(job.candidates[0].report.has("SP-SCHEMA"));
        assert_eq!(job.candidates[0].report.violations[0].explanation, code);
        assert!(job.candidates[0].rendered.is_none());
        assert_eq!(matches!(job.state, ShortState::RepairQueued(_)), repairable);
        let mut provider = ModifiedProvider {
            inner: script(vec![article_content(false)]),
            change,
        };
        let mut h = Harness::new();
        let job = article_run(false, &mut provider, &mut h);
        assert!(job.candidates[0].report.has("AR-SCHEMA"));
        assert_eq!(job.candidates[0].report.violations[0].explanation, code);
        assert!(job.candidates[0].rendered.is_none());
        assert_eq!(
            matches!(job.state, ArticleState::RepairQueued(_)),
            repairable
        );
    }
}
#[test]
fn provider_auth_quota_unavailable_and_null_are_not_repaired() {
    for code in [
        ProviderCode::Authentication,
        ProviderCode::DailyQuota,
        ProviderCode::ModelUnavailable,
        ProviderCode::NullContent,
    ] {
        let mut provider = ScriptedProvider {
            outcomes: VecDeque::from([Err(code)]),
        };
        let mut h = Harness::new();
        let job = short_run(false, &mut provider, &mut h);
        assert!(matches!(job.state, ShortState::Blocked(_)));
        assert!(job.candidates[0].report.has("SP-SCHEMA"));
        assert_eq!(
            job.candidates[0].report.violations[0].explanation,
            code.to_string()
        );
        let mut provider = ScriptedProvider {
            outcomes: VecDeque::from([Err(code)]),
        };
        let mut h = Harness::new();
        let job = article_run(false, &mut provider, &mut h);
        assert!(matches!(job.state, ArticleState::Blocked(_)));
        assert!(job.candidates[0].report.has("AR-SCHEMA"));
    }
}
#[test]
fn stale_revoked_and_insufficient_sources_cause_zero_calls() {
    let mut provider = script(vec![]);
    let mut h = Harness::new();
    h.clock.advance(Duration::from_secs(901));
    assert!(matches!(
        short_run(false, &mut provider, &mut h).state,
        ShortState::InputFailed(_)
    ));
    assert!(matches!(
        article_run(false, &mut provider, &mut h).state,
        ArticleState::InputFailed(_)
    ));
    assert_eq!(h.budget.posts_today, 0);
    let mut h = Harness::new();
    let s = opportunity();
    let mut ctx = context(&s);
    ctx.active_opportunity_version = None;
    assert!(matches!(
        ShortPostPipeline
            .run_opportunity(request(), s.clone(), &ctx, &mut h.runtime(&mut provider))
            .unwrap()
            .state,
        ShortState::InputFailed(_)
    ));
    assert!(matches!(
        ArticlePipeline
            .run_opportunity(request(), s, &ctx, &mut h.runtime(&mut provider))
            .unwrap()
            .state,
        ArticleState::InputFailed(_)
    ));
    assert_eq!(h.budget.posts_today, 0);
    let snapshot = market();
    let crate::domain::evidence::EvidenceData::Market(observations) = snapshot.data() else {
        unreachable!()
    };
    let s = std::sync::Arc::new(
        crate::domain::evidence::EvidenceSnapshot::market(
            "insufficient",
            now(),
            vec![],
            observations[..1].to_vec(),
        )
        .unwrap(),
    );
    let job = ArticlePipeline
        .run_market(
            request(),
            s.clone(),
            &context(&s),
            &mut h.runtime(&mut provider),
        )
        .unwrap();
    assert!(
        matches!(job.state,ArticleState::InputFailed(ref reason) if reason.contains("INSUFFICIENT_ARTICLE_EVIDENCE"))
    );
}
#[test]
fn repair_rechecks_currentness_without_rebinding_snapshot() {
    let mut provider = script(vec!["{}".into()]);
    let mut h = Harness::new();
    let mut job = short_run(true, &mut provider, &mut h);
    let mut ctx = context(job.brief().unwrap().snapshot());
    ctx.active_opportunity_version = None;
    h.clock.advance(Duration::from_secs(6));
    ShortPostPipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert!(matches!(job.state, ShortState::InputFailed(_)));
    assert_eq!(job.candidates.len(), 1);
}
#[test]
fn admission_and_daily_caps_block_without_provider_calls() {
    let mut provider = script(vec![]);
    let mut h = Harness::new();
    h.budget.posts_today = 8;
    assert!(matches!(
        short_run(false, &mut provider, &mut h).state,
        ShortState::Blocked(_)
    ));
    assert!(matches!(
        article_run(false, &mut provider, &mut h).state,
        ArticleState::Blocked(_)
    ));
    h.budget.posts_today = 0;
    let s = market();
    let ctx = context(&s);
    let mut rt = h.runtime(&mut provider);
    rt.admission.undecided_drafts = 20;
    assert!(matches!(
        ArticlePipeline
            .run_market(request(), s, &ctx, &mut rt)
            .unwrap()
            .state,
        ArticleState::Blocked(_)
    ));
    assert_eq!(h.budget.posts_today, 0);
}
#[test]
fn pipeline_deduplication_returns_previously_delivered_revision() {
    let s = market();
    let mut ctx = context(&s);
    let b = ShortBrief::market(s.clone(), &BTreeMap::new()).unwrap();
    let text = super::short::render::render(&short_plan(&b), &b)
        .unwrap()
        .text;
    ctx.delivered.push(DeliveredCopy {
        lane: s.lane(),
        format: "short",
        hash: content_hash(text),
        revision_id: "old-short".into(),
    });
    let mut provider = script(vec![short_content(false)]);
    let mut h = Harness::new();
    let job = ShortPostPipeline
        .run_market(
            request(),
            s,
            &BTreeMap::new(),
            &ctx,
            &mut h.runtime(&mut provider),
        )
        .unwrap();
    assert_eq!(job.state, ShortState::Deduplicated("old-short".into()));
    assert!(job.revision.is_none());
    let s = market();
    let mut ctx = context(&s);
    let b = ArticleBrief::market(s.clone()).unwrap();
    let text = super::article::render::render(&article_plan(&b), &b)
        .unwrap()
        .text;
    ctx.delivered.push(DeliveredCopy {
        lane: s.lane(),
        format: "article",
        hash: content_hash(text),
        revision_id: "old-article".into(),
    });
    let mut provider = script(vec![article_content(false)]);
    let mut h = Harness::new();
    let job = ArticlePipeline
        .run_market(request(), s, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert_eq!(job.state, ArticleState::Deduplicated("old-article".into()));
    assert!(job.revision.is_none());
}
#[test]
fn raw_journal_acknowledgment_precedes_validation_and_commit() {
    let mut provider = script(vec![short_content(false)]);
    let mut h = Harness::new();
    short_run(false, &mut provider, &mut h);
    let events = &h.journal.events;
    assert!(matches!(events[0], JournalEvent::Admitted { .. }));
    assert!(matches!(events[1], JournalEvent::EvidenceBound { .. }));
    assert!(matches!(events[2], JournalEvent::Intent { .. }));
    assert!(matches!(events[3], JournalEvent::CandidateSaved { .. }));
    assert!(matches!(events[4], JournalEvent::Report { .. }));
    assert!(matches!(events[5], JournalEvent::Validated(_)));
}
struct RejectJournal {
    fail_on_raw: bool,
    events: Vec<JournalEvent>,
}
impl EditorialJournal for RejectJournal {
    fn record(&mut self, event: JournalEvent) -> Result<(), JournalError> {
        if matches!(event, JournalEvent::Intent { .. }) && !self.fail_on_raw
            || matches!(event, JournalEvent::CandidateSaved { .. }) && self.fail_on_raw
        {
            return Err(JournalError);
        }
        self.events.push(event);
        Ok(())
    }
}
#[test]
fn journal_failures_stop_dispatch_or_parsing_and_never_commit() {
    for raw in [false, true] {
        let s = market();
        let ctx = context(&s);
        let mut provider = script(vec![short_content(false)]);
        let clock = TestClock::new(now());
        let mut journal = RejectJournal {
            fail_on_raw: raw,
            events: vec![],
        };
        let mut budget = ModelBudget::default();
        let mut rt = EditorialRuntime {
            provider: &mut provider,
            clock: &clock,
            journal: &mut journal,
            budget: &mut budget,
            admission: AdmissionState::default(),
        };
        assert!(ShortPostPipeline
            .run_market(request(), s, &BTreeMap::new(), &ctx, &mut rt)
            .is_err());
        assert_eq!(budget.posts_today, u32::from(raw));
        assert!(journal
            .events
            .iter()
            .all(|e| !matches!(e, JournalEvent::Report { .. } | JournalEvent::Validated(_))));
    }
}
#[test]
fn prompts_do_not_disclose_local_labels_and_make_one_request() {
    let mut provider = script(vec![short_content(true), article_content(true)]);
    let mut h = Harness::new();
    short_run(true, &mut provider, &mut h);
    h.clock.advance(Duration::from_secs(6));
    article_run(true, &mut provider, &mut h);
    for event in h.journal.events {
        if let JournalEvent::Intent { request, .. } = event {
            assert!(!request.user_evidence.contains("private-label-sentinel"));
            assert!(request.system_instruction.len() + request.user_evidence.len() <= 24 * 1024);
            assert_eq!(request.expected_schema.version, 1);
        }
    }
}

#[test]
fn invalid_content_has_identical_reports_through_both_existing_fakes() {
    let short = short_content(false).replace("Gue nyimak", "Saya nyimak");
    let mut article = article_plan(&article_brief(false));
    article.lead.push_str(" Harga bakal naik.");
    let article = serde_json::to_string(&article).unwrap();
    let mut first = InMemoryProvider {
        replies: BTreeMap::from([
            ("ShortPlan".into(), short.clone()),
            ("ArticlePlan".into(), article.clone()),
        ]),
    };
    let mut second = script(vec![short, article]);
    let mut results = Vec::new();
    for provider in [
        &mut first as &mut dyn ModelProvider,
        &mut second as &mut dyn ModelProvider,
    ] {
        let mut h = Harness::new();
        let short = short_run(false, provider, &mut h);
        h.clock.advance(Duration::from_secs(6));
        let article = article_run(false, provider, &mut h);
        assert!(short.candidates[0].report.has("SP-VOICE"));
        assert!(article.candidates[0].report.has("AR-VOICE"));
        results.push((
            short.candidates[0].report.clone(),
            article.candidates[0].report.clone(),
        ));
    }
    assert_eq!(results[0], results[1]);
}

struct ErrorWithCandidate {
    inner: ScriptedProvider,
    code: ProviderCode,
    substituted: bool,
}
impl ModelProvider for ErrorWithCandidate {
    fn identity(&self) -> ProviderIdentity {
        self.inner.identity()
    }
    fn capabilities(&mut self, m: &str) -> Result<ProviderCapabilities, ProviderError> {
        self.inner.capabilities(m)
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        self.inner.quota_status()
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        let mut response = self.inner.complete(request)?;
        if self.substituted {
            response.returned_model = "substituted-model".into();
        }
        let mut error = ProviderError::new(
            ProviderCategory::MalformedResponse,
            self.code,
            DeliveryCertainty::ResponseReceived,
        );
        error.diagnostic = PrivateBytes::new(b"bounded diagnostic".to_vec());
        error.received = Some(Box::new(response));
        Err(error)
    }
}

#[test]
fn provider_errors_with_received_candidates_preserve_raw_and_never_salvage_them() {
    for (code, substituted, repairable) in [
        (ProviderCode::NullContent, false, false),
        (ProviderCode::LengthFinish, false, true),
        (ProviderCode::LengthFinish, true, false),
    ] {
        let raw = short_content(false);
        let mut provider = ErrorWithCandidate {
            inner: script(vec![raw.clone()]),
            code,
            substituted,
        };
        let mut h = Harness::new();
        let job = short_run(false, &mut provider, &mut h);
        assert!(job.candidates[0].rendered.is_none());
        assert_eq!(job.candidates[0].received.raw(), raw.as_bytes());
        assert_eq!(matches!(job.state, ShortState::RepairQueued(_)), repairable);
        let raw = article_content(false);
        let mut provider = ErrorWithCandidate {
            inner: script(vec![raw.clone()]),
            code,
            substituted,
        };
        let mut h = Harness::new();
        let job = article_run(false, &mut provider, &mut h);
        assert!(job.candidates[0].rendered.is_none());
        assert_eq!(job.candidates[0].received.raw(), raw.as_bytes());
        assert_eq!(
            matches!(job.state, ArticleState::RepairQueued(_)),
            repairable
        );
    }
}

#[test]
fn article_repair_rechecks_opportunity_version_and_store_failure_stops_validation() {
    let mut provider = script(vec!["{}".into()]);
    let mut h = Harness::new();
    let mut job = article_run(true, &mut provider, &mut h);
    let mut ctx = context(job.brief().unwrap().snapshot());
    ctx.active_opportunity_version = Some("new-version".into());
    h.clock.advance(Duration::from_secs(6));
    ArticlePipeline
        .resume_repair(&mut job, &ctx, &mut h.runtime(&mut provider))
        .unwrap();
    assert!(matches!(job.state, ArticleState::InputFailed(_)));
    assert_eq!(job.candidates.len(), 1);
    for raw in [false, true] {
        let s = market();
        let ctx = context(&s);
        let mut provider = script(vec![article_content(false)]);
        let clock = TestClock::new(now());
        let mut journal = RejectJournal {
            fail_on_raw: raw,
            events: vec![],
        };
        let mut budget = ModelBudget::default();
        let mut rt = EditorialRuntime {
            provider: &mut provider,
            clock: &clock,
            journal: &mut journal,
            budget: &mut budget,
            admission: AdmissionState::default(),
        };
        assert!(ArticlePipeline
            .run_market(request(), s, &ctx, &mut rt)
            .is_err());
        assert_eq!(budget.posts_today, u32::from(raw));
        assert!(journal
            .events
            .iter()
            .all(|e| !matches!(e, JournalEvent::Report { .. } | JournalEvent::Validated(_))));
    }
}

#[test]
fn both_job_queue_bounds_and_completion_spacing_are_applied_without_sleeps() {
    let mut provider = script(vec![]);
    let mut h = Harness::new();
    let s = market();
    let ctx = context(&s);
    let mut rt = h.runtime(&mut provider);
    rt.admission.unstarted_jobs = 100;
    assert!(matches!(
        ShortPostPipeline
            .run_market(request(), s.clone(), &BTreeMap::new(), &ctx, &mut rt)
            .unwrap()
            .state,
        ShortState::Blocked(_)
    ));
    assert!(matches!(
        ArticlePipeline
            .run_market(request(), s, &ctx, &mut rt)
            .unwrap()
            .state,
        ArticleState::Blocked(_)
    ));
    h.budget.last_start = Some(Duration::ZERO);
    assert!(matches!(
        short_run(false, &mut provider, &mut h).state,
        ShortState::Blocked(_)
    ));
    assert!(matches!(
        article_run(false, &mut provider, &mut h).state,
        ArticleState::Blocked(_)
    ));
    assert_eq!(h.budget.posts_today, 0);
}

struct SlowProvider<'a> {
    inner: ScriptedProvider,
    clock: &'a TestClock,
}
impl ModelProvider for SlowProvider<'_> {
    fn identity(&self) -> ProviderIdentity {
        self.inner.identity()
    }
    fn capabilities(&mut self, m: &str) -> Result<ProviderCapabilities, ProviderError> {
        self.inner.capabilities(m)
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        self.inner.quota_status()
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        self.clock.advance(Duration::from_secs(10));
        self.inner.complete(request)
    }
}

#[test]
fn completion_past_job_deadline_is_saved_with_a_failed_currentness_report() {
    let clock = TestClock::new(now());
    let mut budget = ModelBudget::default();
    let mut journal = MemoryJournal::default();
    let mut provider = SlowProvider {
        inner: script(vec![short_content(false), article_content(false)]),
        clock: &clock,
    };
    let mut job_request = request();
    job_request.expires_at = now() + chrono::TimeDelta::seconds(5);
    let s = market();
    let mut runtime = EditorialRuntime {
        provider: &mut provider,
        clock: &clock,
        journal: &mut journal,
        budget: &mut budget,
        admission: AdmissionState::default(),
    };
    let job = ShortPostPipeline
        .run_market(
            job_request,
            s.clone(),
            &BTreeMap::new(),
            &context(&s),
            &mut runtime,
        )
        .unwrap();
    assert_eq!(job.state, ShortState::QualityFailed);
    assert!(job.candidates[0].report.has("SP-CURRENT"));
    assert!(job.revision.is_none());
    clock.advance(Duration::from_secs(6));
    let mut job_request = request();
    job_request.expires_at = now() + chrono::TimeDelta::seconds(20);
    let job = ArticlePipeline
        .run_market(job_request, s.clone(), &context(&s), &mut runtime)
        .unwrap();
    assert_eq!(job.state, ArticleState::QualityFailed);
    assert!(job.candidates[0].report.has("AR-CURRENT"));
    assert!(job.revision.is_none());
}
