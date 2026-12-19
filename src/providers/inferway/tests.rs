use super::*;
use crate::clock::TestClock;
use std::collections::VecDeque;

const SENTINEL: &str = "inferway-test-sentinel-key";

struct Scripted {
    replies: VecDeque<Result<Reply, ProviderError>>,
    calls: Vec<(String, String, Option<Value>)>,
}
impl Scripted {
    fn new(replies: Vec<Result<Reply, ProviderError>>) -> Self {
        Self {
            replies: replies.into(),
            calls: Vec::new(),
        }
    }
}
impl Transport for Scripted {
    fn call(
        &mut self,
        _key: &SecretString,
        method: &str,
        url: &str,
        body: Option<&Value>,
        _timeout: Duration,
        _max_bytes: usize,
    ) -> Result<Reply, ProviderError> {
        self.calls
            .push((method.to_owned(), url.to_owned(), body.cloned()));
        self.replies.pop_front().expect("scripted reply")
    }
}

fn reply(status: u16, body: &[u8]) -> Reply {
    Reply {
        status,
        headers: BTreeMap::new(),
        body: body.to_vec(),
        body_failure: None,
        elapsed: Duration::from_millis(5),
    }
}
fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/inferway/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}
fn settings() -> Settings {
    let mut value: Value = serde_json::from_str(crate::config::DEFAULT_SETTINGS).unwrap();
    value["provider"]["name"] = json!("inferway");
    value["provider"]["model"] = json!(MODEL);
    Settings::parse(&serde_json::to_vec(&value).unwrap()).unwrap()
}
fn make_adapter(
    replies: Vec<Result<Reply, ProviderError>>,
    counted_today: u64,
) -> (Inferway, Arc<TestClock>) {
    let clock = Arc::new(TestClock::new(
        "2026-12-16T03:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    ));
    let adapter = Inferway::with_transport(
        settings(),
        SecretString::new(SENTINEL.to_owned()).unwrap(),
        clock.clone(),
        counted_today,
        Box::new(Scripted::new(replies)),
    );
    (adapter, clock)
}
fn request() -> CompletionRequest {
    CompletionRequest {
        attempt_id: "7".into(),
        selected_model: MODEL.into(),
        system_instruction: "Return strict JSON only.".into(),
        user_evidence: "Evidence packet.".into(),
        expected_schema: LogicalSchema {
            name: "short_plan".into(),
            version: 1,
        },
        max_output_tokens: 4096,
        deadline: "2026-12-16T04:00:00Z".parse().unwrap(),
    }
}
fn primed(
    replies: Vec<Result<Reply, ProviderError>>,
    counted_today: u64,
) -> (Inferway, Arc<TestClock>) {
    let mut all = vec![Ok(reply(200, &fixture("models.json")))];
    all.extend(replies);
    let (mut adapter, clock) = make_adapter(all, counted_today);
    assert_eq!(adapter.capabilities(MODEL).unwrap().available, Some(true));
    (adapter, clock)
}

#[test]
fn capabilities_parse_pinned_model_and_quota_is_local_budget_proof() {
    let (mut adapter, _clock) = make_adapter(vec![Ok(reply(200, &fixture("models.json")))], 1852);
    let capabilities = adapter.capabilities(MODEL).unwrap();
    assert_eq!(capabilities.available, Some(true));
    assert_eq!(capabilities.context_tokens, Some(1_048_576));
    let quota = adapter.quota_status().unwrap();
    assert!(quota.generation_ready());
    assert_eq!(quota.free_proof, FreeProof::LocalDailyTokenBudget);
    assert_eq!(quota.credit_balance, None);
    assert_eq!(quota.daily_token_budget, Some(100_000));
    assert_eq!(quota.tokens_used_today, Some(1852));
    assert_eq!(quota.max_output_tokens, Some(4000));
    // Reset is the next WIB midnight (17:00 UTC), not a provider claim.
    assert_eq!(
        quota.reset_at,
        Some("2026-12-16T17:00:00Z".parse::<DateTime<Utc>>().unwrap())
    );
    // A model that is not listed is unavailable, never substituted.
    let missing = br#"{"data":[{"id":"some/other-model"}]}"#;
    let (mut adapter, _clock) = make_adapter(vec![Ok(reply(200, missing))], 0);
    assert_eq!(adapter.capabilities(MODEL).unwrap().available, Some(false));
    assert_eq!(
        adapter.capabilities("gpt-6-luna").unwrap_err().code,
        ProviderCode::ModelUnavailable
    );
}

#[test]
fn success_counts_usage_caps_output_and_strips_reasoning() {
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &fixture("good.json")))], 0);
    let response = adapter.complete(&request()).unwrap();
    assert_eq!(response.returned_model, MODEL);
    assert!(response.assistant_content.contains("factual_frame_id"));
    assert_eq!(response.usage.total_tokens, Some(1852));
    assert_eq!(response.usage.reasoning_tokens, Some(1533));
    // Request asked 4096; the adapter ceiling is 4000.
    assert_eq!(response.effective_output_tokens, 4000);
    assert!(response.allowance_reduced);
    let raw = String::from_utf8_lossy(response.raw_response.as_bytes()).into_owned();
    assert!(!raw.contains("reasoning_content"), "{raw}");
    assert!(!raw.contains("synthetic reasoning"), "{raw}");
    assert!(!raw.contains(SENTINEL));
    // Usage is counted against the local budget.
    assert_eq!(
        adapter.quota_status().unwrap().tokens_used_today,
        Some(1852)
    );
}

#[test]
fn completion_body_disables_thinking() {
    // Regression 2026-12-19: Qwen4 spent all 4,000 output tokens on
    // reasoning and returned null content for the Persona plan.
    let body = completion_body(&request(), 8192);
    assert_eq!(
        body["chat_template_kwargs"]["enable_thinking"],
        json!(false)
    );
    assert_eq!(body["max_tokens"], json!(8192));
    assert_eq!(body["model"], json!(MODEL));
}

#[test]
fn length_null_and_substitution_are_failures_never_partial_drafts() {
    for (name, code) in [
        ("length.json", ProviderCode::LengthFinish),
        ("null-content.json", ProviderCode::NullContent),
        ("substituted.json", ProviderCode::ModelSubstituted),
    ] {
        let (mut adapter, _clock) = primed(vec![Ok(reply(200, &fixture(name)))], 0);
        let error = adapter.complete(&request()).unwrap_err();
        assert_eq!(error.code, code, "{name}");
        assert_eq!(error.certainty, DeliveryCertainty::ResponseReceived);
        // Reported usage still counts: the tokens were consumed.
        assert!(adapter.quota_status().unwrap().tokens_used_today.unwrap() > 0);
    }
}

#[test]
fn billing_signal_voids_proof_and_blocks_without_transport() {
    let (mut adapter, clock) = primed(vec![Ok(reply(402, &fixture("error-402.json")))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::FreeTierIneligible);
    let quota = adapter.quota_status().unwrap();
    assert_eq!(quota.free_eligibility, FreeEligibility::Ineligible);
    assert_eq!(quota.free_proof, FreeProof::Unproven);
    assert!(!quota.generation_ready());
    // A later call refuses locally; the scripted transport has no replies
    // left, so any dispatch would panic the test.
    clock.advance(Duration::from_secs(60));
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::FreeTierIneligible);
    assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
    // The refusal itself counted no tokens.
    assert_eq!(adapter.quota_status().unwrap().tokens_used_today, Some(0));
}

#[test]
fn free_quota_exhaustion_pauses_until_provider_reset() {
    let mut exhausted = reply(429, &fixture("error-429-free-quota.json"));
    exhausted
        .headers
        .insert("x-ratelimit-reset".into(), "2026-12-17T00:00:00Z".into());
    let (mut adapter, clock) = primed(vec![Ok(exhausted)], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.category, ProviderCategory::DailyQuota);
    assert_eq!(
        error.reset_at,
        Some("2026-12-17T00:00:00Z".parse::<DateTime<Utc>>().unwrap())
    );
    let quota = adapter.quota_status().unwrap();
    assert!(!quota.fresh);
    assert!(!quota.generation_ready());
    assert_eq!(quota.free_proof, FreeProof::LocalDailyTokenBudget);
    // Still paused before reset; no dispatch.
    clock.advance(Duration::from_secs(1800));
    assert_eq!(
        adapter.complete(&request()).unwrap_err().code,
        ProviderCode::DailyQuota
    );
    // After the provider reset the block lifts (WIB rollover also resets
    // the local count).
    clock.advance(Duration::from_secs(21 * 3600));
    assert!(adapter.quota_status().unwrap().generation_ready());
}

#[test]
fn rate_limit_and_5xx_follow_bounded_retry_classification() {
    let mut limited = reply(429, &fixture("error-429-rate.json"));
    limited.headers.insert("retry-after".into(), "30".into());
    let (mut adapter, _clock) = primed(vec![Ok(limited)], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.category, ProviderCategory::RateLimit);
    assert_eq!(
        error.retry_after,
        Some("2026-12-16T03:00:30Z".parse::<DateTime<Utc>>().unwrap())
    );

    let (mut adapter, _clock) = primed(vec![Ok(reply(503, &fixture("error-503.json")))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.category, ProviderCategory::TransientService);
    // Known refusals count no tokens against the local budget.
    assert_eq!(adapter.quota_status().unwrap().tokens_used_today, Some(0));
}

#[test]
fn malformed_and_error_in_200_are_classified() {
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &fixture("malformed.txt")))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::MalformedResponse);
    // A 2xx body without usage counts the worst-case estimate.
    let estimate = estimate_tokens(
        request().system_instruction.len() + request().user_evidence.len(),
        4000,
    );
    assert_eq!(
        adapter.quota_status().unwrap().tokens_used_today,
        Some(estimate)
    );

    // Late-commit: HTTP 200 carrying an error envelope.
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &fixture("error-402.json")))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::FreeTierIneligible);
    assert_eq!(
        adapter.quota_status().unwrap().free_eligibility,
        FreeEligibility::Ineligible
    );
}

#[test]
fn budget_guard_refuses_before_dispatch_and_rollover_resets() {
    // Counted 99,000 of 100,000: the estimate alone exceeds the cap.
    let (mut adapter, clock) = primed(vec![], 99_000);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::DailyQuota);
    assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
    assert_eq!(
        error.reset_at,
        Some("2026-12-16T17:00:00Z".parse::<DateTime<Utc>>().unwrap())
    );
    // Readiness only needs counted < cap; the estimate guard is what
    // refuses this specific call.
    assert!(adapter.quota_status().unwrap().generation_ready());
    // At the cap, readiness flips off entirely.
    let (mut adapter, _clock) = make_adapter(vec![], 100_000);
    assert!(!adapter.quota_status().unwrap().generation_ready());
    // WIB midnight (17:00 UTC) resets the local count.
    clock.advance(Duration::from_secs(14 * 3600 + 60));
    let (mut adapter, _clock) = primed(vec![], 99_000);
    adapter.counted_day_wib = "2026-12-16".into();
    adapter.clock = Arc::new(TestClock::new(
        "2026-12-16T17:00:01Z".parse::<DateTime<Utc>>().unwrap(),
    ));
    let quota = adapter.quota_status().unwrap();
    assert_eq!(quota.tokens_used_today, Some(0));
    assert!(quota.generation_ready());
}

#[test]
fn spacing_and_unknown_outcome_estimate() {
    let unknown = ProviderError::new(
        ProviderCategory::Transport,
        ProviderCode::Transport,
        DeliveryCertainty::OutcomeUnknown,
    );
    let (mut adapter, clock) = primed(vec![Err(unknown)], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.certainty, DeliveryCertainty::OutcomeUnknown);
    let estimate = estimate_tokens(
        request().system_instruction.len() + request().user_evidence.len(),
        4000,
    );
    assert_eq!(
        adapter.quota_status().unwrap().tokens_used_today,
        Some(estimate)
    );
    // Immediate second call is spacing-blocked locally.
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::RequestSpacing);
    clock.advance(Duration::from_secs(6));
    // After spacing, the budget guard is the next local refusal surface;
    // with no scripted replies left a dispatch would panic, so exhaust the
    // budget first via the counted total.
    adapter.counted_tokens = 100_000;
    assert_eq!(
        adapter.complete(&request()).unwrap_err().code,
        ProviderCode::DailyQuota
    );
}
