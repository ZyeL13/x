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
fn estimate() -> u64 {
    estimate_tokens(
        request().system_instruction.len() + request().user_evidence.len(),
        4000,
    )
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
    // No usage was reported, so the conservative estimate counted; the
    // local refusal after the block counts nothing more.
    assert_eq!(
        adapter.quota_status().unwrap().tokens_used_today,
        Some(estimate())
    );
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
    // Non-2xx without usage counts the conservative estimate: generation
    // may have run, and the local cap must never under-count.
    assert_eq!(
        adapter.quota_status().unwrap().tokens_used_today,
        Some(estimate())
    );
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

fn good_value() -> Value {
    serde_json::from_slice(&fixture("good.json")).unwrap()
}
fn body_of(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn escaped_key_echo_is_redacted_from_every_retained_field() {
    // The wire body carries the key JSON-escaped (\u0069 = 'i'); parsing
    // decodes it, so literal-only redaction would persist the real key.
    let escaped = "\\u0069nferway-test-sentinel-key";
    let mut value = good_value();
    value["choices"][0]["message"]["content"] = json!(format!("echo {SENTINEL} end"));
    let mut body = body_of(&value);
    // Re-escape the sentinel occurrences in the serialized body.
    let text = String::from_utf8(body).unwrap().replace(SENTINEL, escaped);
    body = text.into_bytes();
    assert!(!String::from_utf8_lossy(&body).contains(SENTINEL));
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body))], 0);
    let response = adapter.complete(&request()).unwrap();
    assert!(!response.assistant_content.contains(SENTINEL));
    assert!(response.assistant_content.contains("[REDACTED]"));
    assert!(!String::from_utf8_lossy(response.raw_response.as_bytes()).contains(SENTINEL));

    // Model and request-id echoes are filtered too.
    let mut value = good_value();
    value["model"] = json!(SENTINEL);
    value["id"] = json!(SENTINEL);
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::ModelSubstituted);
    let received = error.received.unwrap();
    assert_eq!(received.returned_model, "[REDACTED]");
    assert_eq!(received.provider_request_id, None);
    assert!(!String::from_utf8_lossy(received.raw_response.as_bytes()).contains(SENTINEL));
}

#[test]
fn structure_diagnostic_is_bounded_and_redacted() {
    let mut value = json!({});
    value[format!("{SENTINEL}{}", "k".repeat(10_000))] = json!({"nested": [1, 2, 3]});
    for i in 0..40 {
        value[format!("field{i}")] = json!({"a": {"b": {"c": {"d": i}}}});
    }
    let diagnostic = structure_diagnostic(&body_of(&value), SENTINEL);
    assert!(diagnostic.len() <= 4096, "{}", diagnostic.len());
    assert!(!diagnostic.contains(SENTINEL));
}

#[test]
fn positive_or_malformed_cost_on_200_is_a_billing_signal() {
    for cost in [json!(0.01), json!("0.5"), json!("not-money"), json!(-1)] {
        let mut value = good_value();
        value["cost_usd"] = cost.clone();
        let (mut adapter, clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
        let error = adapter.complete(&request()).unwrap_err();
        assert_eq!(error.code, ProviderCode::FreeTierIneligible, "{cost}");
        assert!(error.received.is_some());
        let quota = adapter.quota_status().unwrap();
        assert_eq!(quota.free_eligibility, FreeEligibility::Ineligible);
        assert!(!quota.generation_ready());
        clock.advance(Duration::from_secs(60));
        let error = adapter.complete(&request()).unwrap_err();
        assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
    }
    // Explicit zero cost stays a normal free candidate.
    let mut value = good_value();
    value["cost_usd"] = json!(0);
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    assert!(adapter.complete(&request()).is_ok());
}

#[test]
fn status_402_is_billing_regardless_of_envelope_code() {
    assert_eq!(
        classify(402, "quota_exceeded"),
        (
            ProviderCategory::Authentication,
            ProviderCode::FreeTierIneligible
        )
    );
    let body = br#"{"error":{"code":"quota_exceeded","message":"pay"}}"#;
    let (mut adapter, _clock) = primed(vec![Ok(reply(402, body))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::FreeTierIneligible);
    assert_eq!(
        adapter.quota_status().unwrap().free_eligibility,
        FreeEligibility::Ineligible
    );
}

#[test]
fn body_failure_classifies_by_failure_kind_on_clean_200() {
    for (failure, category, code, certainty) in [
        (
            BodyFailure::Incomplete,
            ProviderCategory::Transport,
            ProviderCode::BodyIncomplete,
            DeliveryCertainty::OutcomeUnknown,
        ),
        (
            BodyFailure::Timeout,
            ProviderCategory::Timeout,
            ProviderCode::Timeout,
            DeliveryCertainty::OutcomeUnknown,
        ),
        (
            BodyFailure::Oversized,
            ProviderCategory::MalformedResponse,
            ProviderCode::ResponseTooLarge,
            DeliveryCertainty::ResponseReceived,
        ),
    ] {
        let mut truncated = reply(200, &fixture("good.json"));
        truncated.body_failure = Some(failure);
        let (mut adapter, _clock) = primed(vec![Ok(truncated)], 0);
        let error = adapter.complete(&request()).unwrap_err();
        assert_eq!(
            (error.category, error.code, error.certainty),
            (category, code, certainty)
        );
    }
    // A truncated 402 is still billing, not a transport failure.
    let mut truncated = reply(402, &fixture("error-402.json"));
    truncated.body_failure = Some(BodyFailure::Incomplete);
    let (mut adapter, _clock) = primed(vec![Ok(truncated)], 0);
    assert_eq!(
        adapter.complete(&request()).unwrap_err().code,
        ProviderCode::FreeTierIneligible
    );
}

#[test]
fn extra_choices_wrong_role_and_tool_calls_are_rejected() {
    let mut value = good_value();
    let choice = value["choices"][0].clone();
    value["choices"] = json!([choice.clone(), choice]);
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    assert_eq!(
        adapter.complete(&request()).unwrap_err().code,
        ProviderCode::MalformedResponse
    );

    let mut value = good_value();
    value["choices"][0]["message"]["role"] = json!("user");
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    assert_eq!(
        adapter.complete(&request()).unwrap_err().code,
        ProviderCode::MalformedResponse
    );

    let mut value = good_value();
    value["choices"][0]["message"]["tool_calls"] =
        json!([{"id": "call-1", "function": {"name": "f"}}]);
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    assert_eq!(
        adapter.complete(&request()).unwrap_err().code,
        ProviderCode::ToolRequest
    );
}

#[test]
fn capabilities_billing_signal_arms_the_block() {
    let (mut adapter, _clock) = make_adapter(vec![Ok(reply(402, &fixture("error-402.json")))], 0);
    assert_eq!(
        adapter.capabilities(MODEL).unwrap_err().code,
        ProviderCode::FreeTierIneligible
    );
    let quota = adapter.quota_status().unwrap();
    assert_eq!(quota.free_eligibility, FreeEligibility::Ineligible);
    assert!(!quota.generation_ready());
}

#[test]
fn rearmed_billing_block_survives_restart_construction() {
    let clock = Arc::new(TestClock::new(
        "2026-12-16T03:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    ));
    let mut adapter = Inferway::new_rearmed(
        settings(),
        SecretString::new(SENTINEL.to_owned()).unwrap(),
        clock,
        0,
        true,
    );
    let quota = adapter.quota_status().unwrap();
    assert_eq!(quota.free_eligibility, FreeEligibility::Ineligible);
    assert_eq!(quota.free_proof, FreeProof::Unproven);
    // Refuses locally before any transport use.
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::FreeTierIneligible);
    assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
}

struct AdvancingTransport {
    clock: Arc<TestClock>,
    calls: Arc<std::sync::Mutex<Vec<(String, Duration)>>>,
}
impl Transport for AdvancingTransport {
    fn call(
        &mut self,
        _key: &SecretString,
        method: &str,
        _url: &str,
        _body: Option<&Value>,
        timeout: Duration,
        _max_bytes: usize,
    ) -> Result<Reply, ProviderError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), timeout));
        // The metadata GET consumes more than the request's remaining time.
        self.clock.advance(Duration::from_secs(10));
        Ok(reply(200, &fixture("models.json")))
    }
}

#[test]
fn metadata_get_is_deadline_bounded_and_dispatch_rechecks_deadline() {
    let clock = Arc::new(TestClock::new(
        "2026-12-16T03:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    ));
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut adapter = Inferway::with_transport(
        settings(),
        SecretString::new(SENTINEL.to_owned()).unwrap(),
        clock.clone(),
        0,
        Box::new(AdvancingTransport {
            clock: clock.clone(),
            calls: calls.clone(),
        }),
    );
    let mut req = request();
    req.deadline = "2026-12-16T03:00:05Z".parse().unwrap();
    let error = adapter.complete(&req).unwrap_err();
    assert_eq!(error.code, ProviderCode::DeadlineExceeded);
    assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
    // Only the metadata GET ran, bounded by the 5s remaining (not the
    // 15s metadata timeout); no POST dispatched past the deadline.
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "GET");
    assert_eq!(calls[0].1, Duration::from_secs(5));
}

#[test]
fn http_transport_does_not_follow_redirects() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        listener.set_nonblocking(false).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let count = stream.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
            if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{addr}/evil\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).unwrap();
        // A followed redirect would arrive as a second connection.
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        let mut second = false;
        while std::time::Instant::now() < deadline {
            if listener.accept().is_ok() {
                second = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (String::from_utf8_lossy(&bytes).into_owned(), second)
    });
    let mut transport = HttpTransport {
        connect_timeout: Duration::from_secs(1),
    };
    let key = SecretString::new(SENTINEL.to_owned()).unwrap();
    let body = json!({"model": MODEL, "messages": []});
    let reply = transport
        .call(
            &key,
            "POST",
            &format!("http://{addr}/chat/completions"),
            Some(&body),
            Duration::from_secs(3),
            65536,
        )
        .unwrap();
    assert_eq!(reply.status, 307);
    let (sent, second) = server.join().unwrap();
    assert!(sent.starts_with("POST /chat/completions"), "{sent}");
    assert!(!second, "redirect target must never be contacted");
}

#[test]
fn w1_cost_anywhere_arms_billing_even_when_candidate_not_retained() {
    // W1: a positive/unparseable cost must arm+persist the billing
    // block regardless of model match, choices, nesting, or status.
    // Persistence rides on FreeTierIneligible or a retained positive
    // reported cost (what provider_billing_blocked re-arms from).
    let quota_envelope = |mut value: Value| {
        value["error"] = json!({"code": "quota_exceeded", "message": "quota"});
        value
    };
    let mut cases: Vec<(u16, Value)> = Vec::new();
    // 429 + quota + top-level cost, model mismatch.
    let mut value = quota_envelope(good_value());
    value["model"] = json!("some/other-model");
    value["cost_usd"] = json!(0.25);
    cases.push((429, value));
    // 429 + quota + top-level cost, no choices.
    let mut value = quota_envelope(good_value());
    value["choices"] = json!([]);
    value["cost_usd"] = json!(0.25);
    cases.push((429, value));
    // 429 + quota + usage-nested cost, model mismatch.
    let mut value = quota_envelope(good_value());
    value["model"] = json!("some/other-model");
    value["usage"]["cost_usd"] = json!(0.25);
    cases.push((429, value));
    // 429 + quota + unparseable cost, no choices.
    let mut value = quota_envelope(good_value());
    value["choices"] = json!([]);
    value["cost_usd"] = json!("not-money");
    cases.push((429, value));
    // 429 + quota + unparseable usage cost, matching model+choice:
    // the retained candidate cannot carry it, so it must not be lost.
    let mut value = quota_envelope(good_value());
    value["usage"]["cost_usd"] = json!(-1);
    cases.push((429, value));
    // 200 + usage-nested positive cost (was accepted, reported None).
    let mut value = good_value();
    value["usage"]["cost_usd"] = json!(0.25);
    cases.push((200, value));
    // 200 + top-level zero but usage positive: any location arms.
    let mut value = good_value();
    value["cost_usd"] = json!(0);
    value["usage"]["cost_usd"] = json!("0.25");
    cases.push((200, value));
    // 200 + no choices + positive cost.
    let mut value = good_value();
    value["choices"] = json!([]);
    value["cost_usd"] = json!(0.25);
    cases.push((200, value));
    // 200 + model mismatch + unparseable usage cost.
    let mut value = good_value();
    value["model"] = json!("some/other-model");
    value["usage"]["cost_usd"] = json!("not-money");
    cases.push((200, value));
    // 503 + positive cost with neither model nor choices fields.
    cases.push((
        503,
        json!({"error": {"code": "service_unavailable"}, "cost_usd": 0.25}),
    ));
    for (status, value) in cases {
        let (mut adapter, _clock) = primed(vec![Ok(reply(status, &body_of(&value)))], 0);
        let error = adapter.complete(&request()).unwrap_err();
        let persists = error.code == ProviderCode::FreeTierIneligible
            || error
                .received
                .as_deref()
                .and_then(|received| received.reported_cost_usd)
                .is_some_and(|cost| cost > rust_decimal::Decimal::ZERO);
        assert!(persists, "status {status} body {value}: {error:?}");
        let quota = adapter.quota_status().unwrap();
        assert_eq!(
            quota.free_eligibility,
            FreeEligibility::Ineligible,
            "status {status} body {value}"
        );
        assert!(!quota.generation_ready(), "status {status} body {value}");
    }
    // Control: zero cost everywhere does not arm; quota stays quota.
    let mut value = quota_envelope(good_value());
    value["model"] = json!("some/other-model");
    value["cost_usd"] = json!(0);
    value["usage"]["cost_usd"] = json!("0.00");
    let (mut adapter, _clock) = primed(vec![Ok(reply(429, &body_of(&value)))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::DailyQuota);
    assert_eq!(
        adapter.quota_status().unwrap().free_eligibility,
        FreeEligibility::Eligible
    );
    // Control: absent cost on 200 usage stays a free candidate, and a
    // zero usage cost is reported as zero, not dropped.
    let mut value = good_value();
    value["usage"]["cost_usd"] = json!(0);
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    let response = adapter.complete(&request()).unwrap();
    assert_eq!(
        response.reported_cost_usd,
        Some(rust_decimal::Decimal::ZERO)
    );
    // Control: matching model+choice on 429 keeps its classification;
    // the retained positive cost arms+persist as before.
    let mut value = quota_envelope(good_value());
    value["usage"]["cost_usd"] = json!(0.25);
    let (mut adapter, _clock) = primed(vec![Ok(reply(429, &body_of(&value)))], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert_eq!(error.code, ProviderCode::DailyQuota);
    assert_eq!(
        error
            .received
            .as_deref()
            .and_then(|received| received.reported_cost_usd),
        Some(rust_decimal::Decimal::new(25, 2))
    );
    assert_eq!(
        adapter.quota_status().unwrap().free_eligibility,
        FreeEligibility::Ineligible
    );
}

#[test]
fn a1_a2_cost_any_name_anywhere_and_unscannable_bodies_arm() {
    // A2: renamed/relocated charge fields arm+persist exactly like
    // cost_usd did; A1: unscannable bodies (deep unknown field,
    // duplicate keys, truncation) with a candidate or a visible
    // charge never read as free.
    let persists = |error: &ProviderError| {
        error.code == ProviderCode::FreeTierIneligible
            || error
                .received
                .as_deref()
                .and_then(|received| received.reported_cost_usd)
                .is_some_and(|cost| cost > rust_decimal::Decimal::ZERO)
    };
    let mut bodies: Vec<(u16, Vec<u8>)> = Vec::new();
    for insert in [
        json!({"usage": {"cost": 0.25}}),
        json!({"usage": {"total_cost": 0.25}}),
        json!({"total_cost": 0.25}),
        json!({"cost": 0.25}),
        json!({"error": {"cost_usd": 0.25}}),
        json!({"billing": {"amount": 0.25}}),
        json!({"data": [{"cost_usd": 0.25}]}),
        json!({"Cost_USD": 0.25}),
        json!({"costUsd": "0.25"}),
        json!({"price": 0.25}),
        json!({"amount_due": 2.5e-1}),
    ] {
        let mut value = good_value();
        for (key, field) in insert.as_object().unwrap() {
            if key == "usage" {
                value["usage"]["cost"] = field["cost"].clone();
                if field.get("total_cost").is_some() {
                    value["usage"]["total_cost"] = field["total_cost"].clone();
                }
            } else {
                value[key] = field.clone();
            }
        }
        bodies.push((200, body_of(&value)));
    }
    // choices[0]-nested and usage.details-nested charges.
    let mut value = good_value();
    value["choices"][0]["cost_usd"] = json!(0.25);
    bodies.push((200, body_of(&value)));
    let mut value = good_value();
    value["usage"]["details"] = json!({"cost_usd": 0.25});
    bodies.push((200, body_of(&value)));
    // 429 quota envelope carrying a renamed charge.
    let mut value = good_value();
    value["error"] = json!({"code": "quota_exceeded", "cost_usd": 0.25});
    bodies.push((429, body_of(&value)));
    // A1 deep unknown field beside a visible cost (Value parse
    // fails on recursion; the candidate still parses).
    let good = String::from_utf8(body_of(&good_value())).unwrap();
    let deep = format!(
        "{{\"cost_usd\":0.25,\"deep\":{}1{},{}",
        "[".repeat(200),
        "]".repeat(200),
        &good[1..]
    );
    bodies.push((200, deep.into_bytes()));
    // A1 duplicate cost keys: malformed wire, visible charge arms.
    let dup = format!("{{\"cost_usd\":0,\"cost_usd\":0.25,{}", &good[1..]);
    bodies.push((200, dup.into_bytes()));
    // A1 duplicate unknown key, zero cost: unscannable candidate
    // arms even with no visible charge.
    let dup_unknown = format!("{{\"cost_usd\":0,\"x\":1,\"x\":2,{}", &good[1..]);
    bodies.push((200, dup_unknown.into_bytes()));
    for (status, body) in bodies {
        let (mut adapter, _clock) = primed(vec![Ok(reply(status, &body))], 0);
        let error = adapter.complete(&request()).unwrap_err();
        assert!(persists(&error), "status {status}: {error:?}");
        assert_eq!(
            adapter.quota_status().unwrap().free_eligibility,
            FreeEligibility::Ineligible,
            "status {status}"
        );
    }
    // Truncated body with visible cost + body failure: arms.
    let mut truncated = reply(200, br#"{"cost_usd":0.25,"choices":[{"message":"#);
    truncated.body_failure = Some(BodyFailure::Incomplete);
    let (mut adapter, _clock) = primed(vec![Ok(truncated)], 0);
    let error = adapter.complete(&request()).unwrap_err();
    assert!(persists(&error), "{error:?}");
    assert_eq!(
        adapter.quota_status().unwrap().free_eligibility,
        FreeEligibility::Ineligible
    );
    // Controls: zero/absent everywhere and catalogue pricing stay
    // free; metadata total_cost arms while pricing does not.
    let mut value = good_value();
    value["usage"]["cost"] = json!(0);
    value["total_cost"] = json!("0.00");
    value["pricing"] = json!({"input": 0.048, "output": 0.288});
    let (mut adapter, _clock) = primed(vec![Ok(reply(200, &body_of(&value)))], 0);
    assert!(adapter.complete(&request()).is_ok());
    let metadata = br#"{"data":[{"id":"qwen/qwen4-35b-a3b-uncensored","total_cost":0.25}]}"#;
    let (mut adapter, _clock) = make_adapter(vec![Ok(reply(200, metadata))], 0);
    assert_eq!(
        adapter.capabilities(MODEL).unwrap_err().code,
        ProviderCode::FreeTierIneligible
    );
    assert_eq!(
        adapter.quota_status().unwrap().free_eligibility,
        FreeEligibility::Ineligible
    );
}
