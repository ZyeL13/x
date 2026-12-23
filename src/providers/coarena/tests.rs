use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::TcpListener,
    sync::Mutex,
    thread,
};

use super::*;
use crate::{clock::TestClock, config::DEFAULT_SETTINGS};

const GOOD: &[u8] = include_bytes!("../../../tests/fixtures/coarena/good.json");
const MODELS: &[u8] = include_bytes!("../../../tests/fixtures/coarena/models.json");
const KEY: &[u8] = include_bytes!("../../../tests/fixtures/coarena/key.json");
const LIMITS: &[u8] = include_bytes!("../../../tests/fixtures/coarena/limits.json");
// Sanitized captures of the provider's actual native schema.
const NATIVE_KEY: &[u8] = include_bytes!("../../../tests/fixtures/coarena/native-key.json");
const NATIVE_LIMITS: &[u8] = include_bytes!("../../../tests/fixtures/coarena/native-limits.json");

struct Script {
    replies: VecDeque<Result<HttpReply, TransportFailure>>,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}
impl Transport for Script {
    fn execute(&mut self, request: HttpRequest) -> Result<HttpReply, TransportFailure> {
        self.requests.lock().unwrap().push(request);
        self.replies.pop_front().expect("unexpected HTTP attempt")
    }
}
struct Harness {
    adapter: Coarena,
    clock: Arc<TestClock>,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}
fn reply(body: &[u8]) -> HttpReply {
    HttpReply {
        status: 200,
        headers: BTreeMap::new(),
        body: body.to_vec(),
        bytes_observed: body.len(),
        body_failure: None,
    }
}
fn harness(replies: Vec<Result<HttpReply, TransportFailure>>) -> Harness {
    let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
    let clock = Arc::new(TestClock::new("2026-12-07T00:00:00Z".parse().unwrap()));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let adapter = Coarena::with_transport(
        &settings,
        SecretString::new("key-sentinel".to_owned()).unwrap(),
        clock.clone(),
        Box::new(Script {
            replies: replies.into(),
            requests: requests.clone(),
        }),
    );
    Harness {
        adapter,
        clock,
        requests,
    }
}
fn primed(extra: Vec<Result<HttpReply, TransportFailure>>) -> Harness {
    let mut responses = vec![Ok(reply(MODELS)), Ok(reply(KEY)), Ok(reply(LIMITS))];
    responses.extend(extra);
    let mut h = harness(responses);
    assert_eq!(h.adapter.capabilities(MODEL).unwrap().available, Some(true));
    h.clock.advance(METADATA_SPACING);
    assert!(!h.adapter.quota_status().unwrap().generation_ready());
    h.clock.advance(METADATA_SPACING);
    assert!(h.adapter.quota_status().unwrap().generation_ready());
    h
}
fn request(h: &Harness) -> CompletionRequest {
    CompletionRequest {
        attempt_id: "attempt-1".to_owned(),
        selected_model: MODEL.to_owned(),
        system_instruction: "Return the requested JSON schema.".to_owned(),
        user_evidence: "Only this synthetic evidence is available.".to_owned(),
        expected_schema: LogicalSchema {
            name: "ShortPlan".to_owned(),
            version: 1,
        },
        max_output_tokens: 4096,
        deadline: h.clock.now_utc() + TimeDelta::seconds(180),
    }
}
fn parsed(body: &[u8]) -> Result<CompletionResponse, ProviderError> {
    let h = harness(Vec::new());
    h.adapter
        .parse_completion(reply(body), &request(&h), 4096, Duration::from_millis(12))
}

#[test]
fn completion_fixtures_preserve_candidate_and_typed_rejections() {
    let good = parsed(GOOD).unwrap();
    assert_eq!(good.returned_model, MODEL);
    assert_eq!(good.finish, FinishCategory::Complete);
    assert!(good.assistant_content.contains("factual_frame_id"));
    assert_eq!(good.usage.reasoning_tokens, Some(30));
    assert_eq!(good.reported_cost_usd, Some(Decimal::new(9, 3)));
    assert_eq!(
        good.provider_request_id.as_deref(),
        Some("completion-fixture-1")
    );
    for (body, code) in [
        (
            include_bytes!("../../../tests/fixtures/coarena/length.json").as_slice(),
            ProviderCode::LengthFinish,
        ),
        (
            include_bytes!("../../../tests/fixtures/coarena/null.json").as_slice(),
            ProviderCode::NullContent,
        ),
        (
            include_bytes!("../../../tests/fixtures/coarena/substituted.json").as_slice(),
            ProviderCode::ModelSubstituted,
        ),
        (
            include_bytes!("../../../tests/fixtures/coarena/error-200.json").as_slice(),
            ProviderCode::DailyQuota,
        ),
        (
            include_bytes!("../../../tests/fixtures/coarena/malformed.txt").as_slice(),
            ProviderCode::MalformedResponse,
        ),
    ] {
        let error = parsed(body).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.received.unwrap().raw_response.as_bytes(), body);
    }
}

#[test]
fn reasoning_tools_refusals_unknown_finish_and_extra_choices_are_unusable() {
    let original: Value = serde_json::from_slice(GOOD).unwrap();
    for (pointer, replacement, code) in [
        (
            "/choices/0/message/content",
            json!(""),
            ProviderCode::EmptyContent,
        ),
        (
            "/choices/0/message/content",
            json!("  \n"),
            ProviderCode::EmptyContent,
        ),
        (
            "/choices/0/message/role",
            json!("user"),
            ProviderCode::MalformedResponse,
        ),
        (
            "/choices/0/finish_reason",
            json!("unexpected"),
            ProviderCode::UnknownFinish,
        ),
        (
            "/choices/0/finish_reason",
            Value::Null,
            ProviderCode::UnknownFinish,
        ),
        (
            "/choices/0/finish_reason",
            json!("content_filter"),
            ProviderCode::Filtered,
        ),
        (
            "/choices/0/finish_reason",
            json!("tool_calls"),
            ProviderCode::ToolRequest,
        ),
    ] {
        let mut value = original.clone();
        *value.pointer_mut(pointer).unwrap() = replacement;
        assert_eq!(
            parsed(&serde_json::to_vec(&value).unwrap())
                .unwrap_err()
                .code,
            code
        );
    }
    for (field, value, code) in [
        (
            "tool_calls",
            json!([{"id":"call-1"}]),
            ProviderCode::ToolRequest,
        ),
        (
            "function_call",
            json!({"name":"tool"}),
            ProviderCode::ToolRequest,
        ),
        ("refusal", json!("Declined."), ProviderCode::Refusal),
    ] {
        let mut body = original.clone();
        body["choices"][0]["message"][field] = value;
        assert_eq!(
            parsed(&serde_json::to_vec(&body).unwrap())
                .unwrap_err()
                .code,
            code
        );
    }
    for field in ["reasoning", "reasoning_content"] {
        let mut body = original.clone();
        body["choices"][0]["message"]["content"] = Value::Null;
        body["choices"][0]["message"][field] = json!("Never use reasoning as assistant content.");
        let error = parsed(&serde_json::to_vec(&body).unwrap()).unwrap_err();
        assert_eq!(error.code, ProviderCode::ReasoningOnly);
        assert!(error.received.unwrap().assistant_content.is_empty());
    }
    let mut multiple = original.clone();
    multiple["choices"]
        .as_array_mut()
        .unwrap()
        .push(original["choices"][0].clone());
    assert_eq!(
        parsed(&serde_json::to_vec(&multiple).unwrap())
            .unwrap_err()
            .code,
        ProviderCode::MalformedResponse
    );
    let mut duplicate = GOOD.to_vec();
    duplicate.extend_from_slice(b" {}");
    assert_eq!(
        parsed(&duplicate).unwrap_err().code,
        ProviderCode::MalformedResponse
    );
    let duplicate_field = String::from_utf8(GOOD.to_vec()).unwrap().replacen(
        "\"model\": \"gpt-6-luna\"",
        "\"model\": \"gpt-6-luna\", \"model\": \"gpt-6-luna\"",
        1,
    );
    assert_eq!(
        parsed(duplicate_field.as_bytes()).unwrap_err().code,
        ProviderCode::MalformedResponse
    );
}

#[test]
fn substitution_headers_and_dropped_parameters_are_recorded() {
    let h = harness(Vec::new());
    for (name, value) in [
        ("x-model-substituted", "true"),
        ("x-substituted-model", "other-model"),
        ("x-model-used", "other-model"),
    ] {
        let mut r = reply(GOOD);
        r.headers.insert(name.to_owned(), value.to_owned());
        r.headers
            .insert("x-original-model".to_owned(), MODEL.to_owned());
        r.headers.insert(
            "x-dropped-parameters".to_owned(),
            "temperature, response_format".to_owned(),
        );
        let error = h
            .adapter
            .parse_completion(r, &request(&h), 4096, Duration::ZERO)
            .unwrap_err();
        assert_eq!(error.code, ProviderCode::ModelSubstituted);
        let received = error.received.unwrap();
        assert_eq!(received.returned_model, MODEL);
        assert_eq!(
            received.metadata.dropped_parameters,
            ["temperature", "response_format"]
        );
        assert!(!received.assistant_content.is_empty());
    }
}

#[test]
fn complete_sends_only_the_minimal_wire_contract_and_one_attempt() {
    let mut h = primed(vec![Ok(reply(GOOD))]);
    let mut r = request(&h);
    r.max_output_tokens = 12000;
    r.deadline = h.clock.now_utc() + TimeDelta::seconds(30);
    let response = h.adapter.complete(&r).unwrap();
    assert_eq!(response.effective_output_tokens, 8192);
    assert!(response.allowance_reduced);
    let calls = h.requests.lock().unwrap();
    assert_eq!(calls.len(), 4);
    let last = calls.last().unwrap();
    assert_eq!(last.route, "/chat/completions");
    assert_eq!(last.timeout, Duration::from_secs(30));
    let body = last.body.as_ref().unwrap();
    assert_eq!(body.as_object().unwrap().len(), 4);
    assert_eq!(body["model"], MODEL);
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_tokens"], 8192);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["role"], "user");
    assert!(body.get("max_completion_tokens").is_none());
    assert!(body.get("response_format").is_none());
}

#[test]
fn timeout_does_not_retry_or_query_metadata() {
    let mut h = primed(vec![Err(TransportFailure {
        code: ProviderCode::Timeout,
        certainty: DeliveryCertainty::OutcomeUnknown,
    })]);
    let r = request(&h);
    let error = h.adapter.complete(&r).unwrap_err();
    assert_eq!(
        (error.code, error.certainty),
        (ProviderCode::Timeout, DeliveryCertainty::OutcomeUnknown)
    );
    assert_eq!(h.requests.lock().unwrap().len(), 4);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::RequestSpacing
    );
    assert_eq!(h.requests.lock().unwrap().len(), 4);
}

#[test]
fn daily_quota_rejection_requires_an_explicit_metadata_refresh() {
    let mut rejection = reply(include_bytes!(
        "../../../tests/fixtures/coarena/error-200.json"
    ));
    rejection.status = 429;
    let mut h = primed(vec![Ok(rejection), Ok(reply(KEY)), Ok(reply(LIMITS))]);
    let r = request(&h);
    let error = h.adapter.complete(&r).unwrap_err();
    assert_eq!(error.category, ProviderCategory::DailyQuota);
    assert_eq!(
        error.reset_at,
        Some("2026-12-08T00:00:00Z".parse().unwrap())
    );
    assert_eq!(error.certainty, DeliveryCertainty::ResponseReceived);
    assert!(!h.adapter.quota_snapshot().generation_ready());
    assert_eq!(h.requests.lock().unwrap().len(), 4);
    h.clock.advance(METADATA_SPACING);
    assert!(!h.adapter.quota_status().unwrap().generation_ready());
    h.clock.advance(METADATA_SPACING);
    assert!(h.adapter.quota_status().unwrap().generation_ready());
    let calls = h.requests.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[4].route, "/key");
    assert_eq!(calls[5].route, "/limits");
}

#[test]
fn known_daily_exhaustion_and_stale_metadata_prevent_dispatch() {
    for exhaust_cost in [false, true] {
        let mut h = primed(Vec::new());
        let key = h
            .adapter
            .key_metadata
            .as_mut()
            .unwrap()
            .value
            .as_mut()
            .unwrap();
        let usage = key.usage_today.as_mut().unwrap();
        if exhaust_cost {
            usage.cost_usd = Some(MoneyWire::Text("0.50".to_owned()));
        } else {
            usage.requests = Some(80);
        }
        let r = request(&h);
        let error = h.adapter.complete(&r).unwrap_err();
        assert_eq!(error.code, ProviderCode::DailyQuota);
        assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
        assert_eq!(h.requests.lock().unwrap().len(), 3);
    }
    let mut h = primed(Vec::new());
    h.clock.advance(CACHE_TTL);
    let r = request(&h);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::MetadataUnknown
    );
    assert!(!h.adapter.quota_snapshot().generation_ready());
    assert_eq!(h.requests.lock().unwrap().len(), 3);
}

#[test]
fn observed_request_spacing_and_output_limits_are_enforced_at_boundaries() {
    let mut h = primed(vec![Ok(reply(GOOD)), Ok(reply(GOOD))]);
    h.adapter.models.as_mut().unwrap().value[0].max_output_tokens = Some(1024);
    h.adapter
        .limits
        .as_mut()
        .unwrap()
        .value
        .as_mut()
        .unwrap()
        .requests_per_minute = Some(1);
    let r = request(&h);
    let response = h.adapter.complete(&r).unwrap();
    assert_eq!(response.effective_output_tokens, 1024);
    assert!(response.allowance_reduced);
    h.clock.advance(Duration::from_millis(59_999));
    let error = h.adapter.complete(&r).unwrap_err();
    assert_eq!(error.code, ProviderCode::RequestSpacing);
    assert_eq!(
        error.retry_after,
        Some(h.clock.now_utc() + TimeDelta::milliseconds(1))
    );
    assert_eq!(h.requests.lock().unwrap().len(), 4);
    h.clock.advance(Duration::from_millis(1));
    h.adapter.complete(&r).unwrap();
    let calls = h.requests.lock().unwrap();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[3].body.as_ref().unwrap()["max_tokens"], 1024);
}

#[test]
fn prompt_context_and_content_caps_count_utf8_bytes() {
    let mut h = primed(Vec::new());
    let mut r = request(&h);
    r.system_instruction = "s".to_owned();
    r.user_evidence = "é".repeat(12288);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::InvalidRequest
    );
    r.user_evidence = "é".repeat(10);
    r.max_output_tokens = 100;
    h.adapter.models.as_mut().unwrap().value[0].context_tokens = Some(120);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::ContextLimit
    );
    assert_eq!(h.requests.lock().unwrap().len(), 3);

    let mut value: Value = serde_json::from_slice(GOOD).unwrap();
    value["choices"][0]["message"]["content"] = json!("é".repeat(32768));
    assert!(parsed(&serde_json::to_vec(&value).unwrap()).is_ok());
    value["choices"][0]["message"]["content"] = json!(format!("{}x", "é".repeat(32768)));
    let error = parsed(&serde_json::to_vec(&value).unwrap()).unwrap_err();
    assert_eq!(error.code, ProviderCode::ContentTooLarge);
    assert_eq!(error.received.unwrap().assistant_content.len(), 65537);
}

#[test]
fn padded_json_and_absent_usage_preserve_the_response_contract() {
    let mut value: Value = serde_json::from_slice(GOOD).unwrap();
    for field in ["usage", "cost_usd", "estimated_cost_usd"] {
        value.as_object_mut().unwrap().remove(field);
    }
    let mut body = b" \r\n\t".to_vec();
    body.extend_from_slice(&serde_json::to_vec(&value).unwrap());
    body.extend_from_slice(b" \r\n\t");
    let response = parsed(&body).unwrap();
    assert_eq!(response.raw_response.as_bytes(), body);
    assert_eq!(response.usage, TokenUsage::default());
    assert!(response.reported_cost_usd.is_none());
    assert!(response.estimated_cost_usd.is_none());
    assert!(response.metadata.body_capture.unwrap().complete);
}

#[test]
fn admission_rejects_unknown_metadata_missing_model_deadline_and_context() {
    let mut h = harness(Vec::new());
    let r = request(&h);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::MetadataUnknown
    );
    assert!(h.requests.lock().unwrap().is_empty());
    let mut h = primed(Vec::new());
    let mut r = request(&h);
    r.deadline = h.clock.now_utc();
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::DeadlineExceeded
    );
    r.deadline += TimeDelta::minutes(3);
    r.user_evidence = "x".repeat(24577);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::InvalidRequest
    );
    r.user_evidence = "bounded evidence".to_owned();
    h.adapter.models.as_mut().unwrap().value[0].context_tokens = Some(50);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::ContextLimit
    );
    h.adapter.models.as_mut().unwrap().value.clear();
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::ModelUnavailable
    );
    assert_eq!(h.requests.lock().unwrap().len(), 3);
}

#[test]
fn metadata_cache_and_spacing_use_monotonic_time() {
    let mut h = primed(vec![Ok(reply(MODELS))]);
    let quota = h.adapter.quota_status().unwrap();
    assert_eq!(quota.requests_per_minute, Some(20));
    assert_eq!(quota.daily_requests, Some(80));
    assert_eq!(quota.daily_cost_usd, Some(Decimal::new(50, 2)));
    assert_eq!(quota.credit_balance, Some(Decimal::ZERO));
    assert_eq!(quota.free_proof, FreeProof::ZeroCreditBalance);
    h.clock.shift_utc(TimeDelta::days(-2));
    assert!(h.adapter.quota_status().unwrap().generation_ready());
    h.adapter.capabilities(MODEL).unwrap();
    assert_eq!(h.requests.lock().unwrap().len(), 3);
    h.clock.advance(Duration::from_secs(880));
    h.adapter.capabilities(MODEL).unwrap();
    assert_eq!(h.requests.lock().unwrap().len(), 4);
    let mut h = harness(vec![Ok(reply(MODELS))]);
    h.adapter.capabilities(MODEL).unwrap();
    let error = h.adapter.quota_status().unwrap_err();
    assert_eq!(error.code, ProviderCode::MetadataRefreshDue);
    assert_eq!(
        error.retry_after,
        Some(h.clock.now_utc() + TimeDelta::seconds(10))
    );
    assert_eq!(h.requests.lock().unwrap().len(), 1);
}

#[test]
fn unknown_budget_shapes_and_paid_accounts_block_completions() {
    for body in [
        br#"{"data":{"unknown_contract":true}}"#.as_slice(),
        br#"{"data":{"requests_per_minute":{"unlimited":true}}}"#,
        br#"{"data":{"requests_per_minute":0}}"#,
        br#"{"data":{"daily_cost_usd":"unlimited"}}"#,
    ] {
        let mut h = harness(vec![Ok(reply(KEY)), Ok(reply(body))]);
        h.adapter.quota_status().unwrap();
        h.clock.advance(METADATA_SPACING);
        let quota = h.adapter.quota_status().unwrap();
        assert!(!quota.generation_ready());
        assert_eq!(quota.support, Support::Unknown);
        assert!(quota.daily_requests.is_none());
    }
    for (pointer, replacement) in [
        ("/data/is_free_tier", json!(false)),
        ("/data/credit_balance", json!("0.01")),
        ("/data/switches/free_tier_enabled", json!(false)),
    ] {
        let mut key: Value = serde_json::from_slice(KEY).unwrap();
        *key.pointer_mut(pointer).unwrap() = replacement;
        let body = serde_json::to_vec(&key).unwrap();
        let mut h = harness(vec![Ok(reply(MODELS)), Ok(reply(&body)), Ok(reply(LIMITS))]);
        h.adapter.capabilities(MODEL).unwrap();
        h.clock.advance(METADATA_SPACING);
        h.adapter.quota_status().unwrap();
        h.clock.advance(METADATA_SPACING);
        assert_eq!(
            h.adapter.quota_status().unwrap().free_eligibility,
            FreeEligibility::Ineligible
        );
        let r = request(&h);
        assert_eq!(
            h.adapter.complete(&r).unwrap_err().code,
            ProviderCode::FreeTierIneligible
        );
        assert_eq!(h.requests.lock().unwrap().len(), 3);
    }
}

#[test]
fn http_status_and_error_envelopes_have_distinct_categories() {
    let h = harness(Vec::new());
    for (status, code) in [
        (401, ProviderCode::Authentication),
        (403, ProviderCode::Authentication),
        (402, ProviderCode::FreeTierIneligible),
        (429, ProviderCode::RateLimited),
        (408, ProviderCode::Timeout),
        (503, ProviderCode::TransientService),
        (404, ProviderCode::ModelUnavailable),
        (400, ProviderCode::InvalidRequest),
    ] {
        let mut r = reply(b"{}");
        r.status = status;
        r.headers.insert("retry-after".to_owned(), "120".to_owned());
        let error = h.adapter.response_error(&r);
        assert_eq!(error.code, code);
        assert_eq!(
            error.retry_after,
            Some(h.clock.now_utc() + TimeDelta::seconds(120))
        );
    }
    let mut r = reply(b"{}");
    r.status = 429;
    r.headers
        .insert("retry-after".to_owned(), "unparseable".to_owned());
    assert!(h.adapter.response_error(&r).retry_after_invalid);
}

/// One loopback request, bounded reads, and a response that closes the connection.
fn server(response: Vec<u8>) -> (String, thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        loop {
            let mut chunk = [0_u8; 1024];
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0 && bytes.len() + count <= 65536);
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        stream.write_all(&response).unwrap();
        bytes
    });
    (base, task)
}
fn loopback_transport(base: String) -> HttpTransport {
    let client = Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(1))
        .timeout(Duration::from_secs(3))
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    HttpTransport {
        base,
        metadata: client.clone(),
        completion: client,
        key: SecretString::new("key-sentinel".to_owned()).unwrap(),
    }
}

#[test]
fn real_transport_uses_bearer_auth_and_does_not_retry_service_errors() {
    let (base, task) = server(
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            .to_vec(),
    );
    let mut h = primed(Vec::new());
    h.adapter.transport = Box::new(loopback_transport(base));
    let r = request(&h);
    assert_eq!(
        h.adapter.complete(&r).unwrap_err().code,
        ProviderCode::TransientService
    );
    let sent = String::from_utf8(task.join().unwrap()).unwrap();
    assert!(sent.starts_with("POST /chat/completions HTTP/1.1"));
    assert!(sent
        .to_ascii_lowercase()
        .contains("authorization: bearer key-sentinel"));
    let body = sent.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(serde_json::from_str::<Value>(body).unwrap()["model"], MODEL);
}

#[test]
fn public_model_discovery_sends_no_credentials() {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        MODELS.len()
    )
    .into_bytes();
    response.extend_from_slice(MODELS);
    let (base, task) = server(response);
    let mut h = harness(Vec::new());
    h.adapter.transport = Box::new(loopback_transport(base));
    assert_eq!(h.adapter.capabilities(MODEL).unwrap().available, Some(true));
    let sent = String::from_utf8(task.join().unwrap()).unwrap();
    assert!(sent.starts_with("GET /models HTTP/1.1"));
    assert!(!sent.to_ascii_lowercase().contains("authorization:"));
    assert!(!sent.contains("key-sentinel"));
}

#[test]
fn real_transport_retains_incomplete_and_oversize_bodies() {
    let (base, task) = server(
        b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n{\"partial\":"
            .to_vec(),
    );
    let mut h = primed(Vec::new());
    h.adapter.transport = Box::new(loopback_transport(base));
    let r = request(&h);
    let error = h.adapter.complete(&r).unwrap_err();
    assert_eq!(error.code, ProviderCode::BodyIncomplete);
    assert_eq!(error.certainty, DeliveryCertainty::OutcomeUnknown);
    assert_eq!(
        error.received.unwrap().raw_response.as_bytes(),
        b"{\"partial\":"
    );
    task.join().unwrap();
    let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
    response.extend_from_slice(&[b'x'; 200]);
    let (base, task) = server(response);
    let mut h = primed(Vec::new());
    h.adapter.settings.http.completion_max_bytes = 64;
    h.adapter.transport = Box::new(loopback_transport(base));
    let r = request(&h);
    let error = h.adapter.complete(&r).unwrap_err();
    assert_eq!(error.code, ProviderCode::ResponseTooLarge);
    let candidate = error.received.unwrap();
    assert_eq!(candidate.raw_response.as_bytes().len(), 64);
    let capture = candidate.metadata.body_capture.unwrap();
    assert!(!capture.complete);
    assert_eq!((capture.bytes_observed, capture.byte_limit), (65, 64));
    assert_eq!(capture.captured_sha256.len(), 64);
    task.join().unwrap();
}

#[test]
fn real_transport_rejects_redirects_without_following_them() {
    let (base, task) = server(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/not-followed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec());
    let mut transport = loopback_transport(base);
    let r = transport.execute(HttpRequest {
        route: "/key",
        body: None,
        timeout: Duration::from_secs(3),
        max_bytes: 1024,
    });
    assert!(r.is_ok());
    assert_eq!(r.ok().unwrap().status, 302);
    task.join().unwrap();
}

#[test]
fn debug_errors_and_diagnostics_redact_secret_and_content_sentinels() {
    let h = harness(Vec::new());
    let sentinels = [
        "key-sentinel",
        "bot-token-sentinel",
        "987654321",
        "prompt-sentinel",
        "body-sentinel",
    ];
    let body = json!({"error":{"code":"invalid_request_error","message":sentinels.join(" ")}, "key-sentinel":"untrusted key", "https://api.telegram.org/botbot-token-sentinel/getMe":987654321});
    let mut r = reply(&serde_json::to_vec(&body).unwrap());
    r.headers
        .insert("x-request-id".to_owned(), "key-sentinel".to_owned());
    let error = h
        .adapter
        .parse_completion(r, &request(&h), 4096, Duration::ZERO)
        .unwrap_err();
    let diagnostic = String::from_utf8(error.diagnostic.as_bytes().to_vec()).unwrap();
    let displays = format!(
        "{error} {error:?} {:?} {:?} {diagnostic}",
        request(&h),
        error.received
    );
    for sentinel in sentinels {
        assert!(!displays.contains(sentinel));
    }
    assert!(!displays.contains("api.telegram.org"));
    assert!(error.diagnostic.as_bytes().len() <= DIAGNOSTIC_MAX_BYTES);
    assert!(error.provider_request_id.is_none());
}

fn native_primed(extra: Vec<Result<HttpReply, TransportFailure>>) -> Harness {
    let mut responses = vec![
        Ok(reply(MODELS)),
        Ok(reply(NATIVE_KEY)),
        Ok(reply(NATIVE_LIMITS)),
    ];
    responses.extend(extra);
    let mut h = harness(responses);
    assert_eq!(h.adapter.capabilities(MODEL).unwrap().available, Some(true));
    h.clock.advance(METADATA_SPACING);
    assert!(!h.adapter.quota_status().unwrap().generation_ready());
    h.clock.advance(METADATA_SPACING);
    assert!(h.adapter.quota_status().unwrap().generation_ready());
    h
}
fn native_quota(key_body: &[u8], limits_body: &[u8]) -> Harness {
    let mut h = harness(vec![
        Ok(reply(MODELS)),
        Ok(reply(key_body)),
        Ok(reply(limits_body)),
    ]);
    h.adapter.capabilities(MODEL).unwrap();
    h.clock.advance(METADATA_SPACING);
    h.adapter.quota_status().unwrap();
    h.clock.advance(METADATA_SPACING);
    h.adapter.quota_status().unwrap();
    h
}
fn mutated(fixture: &[u8], pointer: &str, replacement: Value) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(fixture).unwrap();
    *value.pointer_mut(pointer).unwrap() = replacement;
    serde_json::to_vec(&value).unwrap()
}
fn inserted(fixture: &[u8], field: &str, value: Value) -> Vec<u8> {
    let mut body: Value = serde_json::from_slice(fixture).unwrap();
    body["data"][field] = value;
    serde_json::to_vec(&body).unwrap()
}
fn routes(h: &Harness) -> Vec<&'static str> {
    h.requests.lock().unwrap().iter().map(|r| r.route).collect()
}

#[test]
fn native_payloads_pass_readiness_with_free_plan_proof() {
    let h = native_primed(Vec::new());
    let quota = h.adapter.quota_snapshot();
    assert!(quota.generation_ready());
    assert_eq!(quota.free_eligibility, FreeEligibility::Eligible);
    assert_eq!(quota.free_proof, FreeProof::FreePlanWithoutCredits);
    // The native API reports no balance; none is synthesized.
    assert_eq!(quota.credit_balance, None);
    assert_eq!(quota.requests_per_minute, Some(10));
    assert_eq!(quota.concurrent_requests, Some(2));
    assert_eq!(quota.daily_requests, None);
    assert_eq!(quota.daily_cost_usd, Some(Decimal::ONE));
    assert_eq!(quota.requests_used_today, Some(0));
    assert_eq!(quota.cost_used_today_usd, Some(Decimal::ZERO));
    // Account ceiling is null; the fresh model ceiling is the output proof.
    assert_eq!(quota.max_output_tokens, Some(16384));
    assert_eq!(
        quota.reset_at,
        DateTime::from_timestamp_millis(1796860800000)
    );
    // One GET per invocation, /key before /limits.
    assert_eq!(routes(&h), ["/models", "/key", "/limits"]);
}

#[test]
fn native_quota_allows_completion_dispatch() {
    let mut h = native_primed(vec![Ok(reply(GOOD))]);
    let r = request(&h);
    let response = h.adapter.complete(&r).unwrap();
    assert_eq!(response.effective_output_tokens, 4096);
    let calls = h.requests.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls.last().unwrap().route, "/chat/completions");
}

#[test]
fn native_denial_signals_make_the_account_ineligible() {
    let cases: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/plan", json!("pro")),
        ),
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/free", json!(false)),
        ),
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/credits", json!(5)),
        ),
        (
            mutated(NATIVE_KEY, "/data/credits", json!("5")),
            NATIVE_LIMITS.to_vec(),
        ),
        (
            mutated(NATIVE_KEY, "/data/switches/api", json!("off")),
            NATIVE_LIMITS.to_vec(),
        ),
        (
            mutated(
                NATIVE_KEY,
                "/data/switches/models_off",
                json!(["gpt-6-luna"]),
            ),
            NATIVE_LIMITS.to_vec(),
        ),
        (
            mutated(NATIVE_KEY, "/data/is_free_tier", json!(false)),
            NATIVE_LIMITS.to_vec(),
        ),
    ];
    for (key_body, limits_body) in cases {
        let mut h = native_quota(&key_body, &limits_body);
        let quota = h.adapter.quota_snapshot();
        assert_eq!(quota.free_eligibility, FreeEligibility::Ineligible);
        assert_eq!(quota.free_proof, FreeProof::Unproven);
        assert!(!quota.generation_ready());
        let r = request(&h);
        assert_eq!(
            h.adapter.complete(&r).unwrap_err().code,
            ProviderCode::FreeTierIneligible
        );
        assert_eq!(h.requests.lock().unwrap().len(), 3);
    }
}

#[test]
fn native_invalid_payloads_stay_blocked() {
    let cases: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/usd_per_day", json!(0)),
        ),
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/usd_per_day", json!(-1)),
        ),
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/requests_per_minute_key", json!(0)),
        ),
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/concurrency", json!(0)),
        ),
        (
            NATIVE_KEY.to_vec(),
            mutated(NATIVE_LIMITS, "/data/today/used_usd", json!("unlimited")),
        ),
        (
            mutated(NATIVE_KEY, "/data/usage_today/cost_usd", json!(-0.5)),
            NATIVE_LIMITS.to_vec(),
        ),
        (
            mutated(NATIVE_KEY, "/data/usage_today/resets_at", json!("tomorrow")),
            NATIVE_LIMITS.to_vec(),
        ),
        (
            mutated(NATIVE_KEY, "/data/limits/max_output_tokens", json!(0)),
            NATIVE_LIMITS.to_vec(),
        ),
    ];
    for (key_body, limits_body) in cases {
        let h = native_quota(&key_body, &limits_body);
        let quota = h.adapter.quota_snapshot();
        assert!(!quota.generation_ready());
        assert_ne!(quota.free_eligibility, FreeEligibility::Eligible);
    }
}

#[test]
fn contradictory_aliases_merge_conservatively() {
    let limits = inserted(NATIVE_LIMITS, "requests_per_minute", json!(3));
    let h = native_quota(NATIVE_KEY, &limits);
    assert_eq!(h.adapter.quota_snapshot().requests_per_minute, Some(3));

    let limits = inserted(NATIVE_LIMITS, "daily_cost_usd", json!("0.25"));
    let h = native_quota(NATIVE_KEY, &limits);
    assert_eq!(
        h.adapter.quota_snapshot().daily_cost_usd,
        Some(Decimal::new(25, 2))
    );

    let limits = mutated(NATIVE_LIMITS, "/data/requests_per_day", json!(50));
    let limits = inserted(&limits, "daily_requests", json!(40));
    let h = native_quota(NATIVE_KEY, &limits);
    let quota = h.adapter.quota_snapshot();
    assert_eq!(quota.daily_requests, Some(40));
    assert!(quota.generation_ready());
}

#[test]
fn held_funds_count_against_the_daily_budget() {
    let mut limits: Value = serde_json::from_slice(NATIVE_LIMITS).unwrap();
    limits["data"]["today"]["used_usd"] = json!(0.6);
    limits["data"]["today"]["held_usd"] = json!(0.5);
    let mut h = native_quota(NATIVE_KEY, &serde_json::to_vec(&limits).unwrap());
    let quota = h.adapter.quota_snapshot();
    assert_eq!(quota.cost_used_today_usd, Some(Decimal::new(11, 1)));
    // Used+held over the daily cost cap is not generation-ready.
    assert!(!quota.generation_ready());
    let r = request(&h);
    let error = h.adapter.complete(&r).unwrap_err();
    assert_eq!(error.code, ProviderCode::DailyQuota);
    assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
    assert_eq!(h.requests.lock().unwrap().len(), 3);

    let mut limits: Value = serde_json::from_slice(NATIVE_LIMITS).unwrap();
    limits["data"]["today"]["used_usd"] = json!(0.6);
    limits["data"]["today"]["held_usd"] = json!(0.3);
    let mut h = harness(vec![
        Ok(reply(MODELS)),
        Ok(reply(NATIVE_KEY)),
        Ok(reply(&serde_json::to_vec(&limits).unwrap())),
        Ok(reply(GOOD)),
    ]);
    h.adapter.capabilities(MODEL).unwrap();
    h.clock.advance(METADATA_SPACING);
    h.adapter.quota_status().unwrap();
    h.clock.advance(METADATA_SPACING);
    assert!(h.adapter.quota_status().unwrap().generation_ready());
    let r = request(&h);
    assert!(h.adapter.complete(&r).is_ok());
    assert_eq!(h.requests.lock().unwrap().len(), 4);
}

#[test]
fn native_money_is_exact_and_never_rounded() {
    let limits = mutated(NATIVE_LIMITS, "/data/usd_per_day", json!(0.1));
    let h = native_quota(NATIVE_KEY, &limits);
    assert_eq!(
        h.adapter.quota_snapshot().daily_cost_usd,
        Some(Decimal::new(1, 1))
    );

    let limits = mutated(NATIVE_LIMITS, "/data/usd_per_day", json!("0.10"));
    let h = native_quota(NATIVE_KEY, &limits);
    assert_eq!(
        h.adapter.quota_snapshot().daily_cost_usd,
        Some(Decimal::new(1, 1))
    );

    // Exponent form is rejected, never rounded into validity: money must be
    // a plain exact decimal (the provider sends plain numbers/strings).
    let limits = mutated(NATIVE_LIMITS, "/data/usd_per_day", json!(1e-7));
    let h = native_quota(NATIVE_KEY, &limits);
    assert!(!h.adapter.quota_snapshot().generation_ready());

    // Beyond Decimal scale: invalid payload, never rounded into validity.
    let limits = mutated(
        NATIVE_LIMITS,
        "/data/usd_per_day",
        json!("0.00000000000000000000000000001"),
    );
    let h = native_quota(NATIVE_KEY, &limits);
    assert!(!h.adapter.quota_snapshot().generation_ready());
}

#[test]
fn cached_invalid_limits_recover_after_ttl() {
    let invalid = mutated(NATIVE_LIMITS, "/data/usd_per_day", json!(0));
    let mut h = harness(vec![
        Ok(reply(MODELS)),
        Ok(reply(NATIVE_KEY)),
        Ok(reply(&invalid)),
        Ok(reply(MODELS)),
        Ok(reply(NATIVE_KEY)),
        Ok(reply(NATIVE_LIMITS)),
    ]);
    h.adapter.capabilities(MODEL).unwrap();
    h.clock.advance(METADATA_SPACING);
    h.adapter.quota_status().unwrap();
    h.clock.advance(METADATA_SPACING);
    assert!(!h.adapter.quota_status().unwrap().generation_ready());
    // Fresh-but-invalid cache: no corrective refetch is attempted.
    assert!(!h.adapter.quota_status().unwrap().generation_ready());
    assert_eq!(h.requests.lock().unwrap().len(), 3);
    // After the 900s TTL every cache expires. Recovery mirrors the
    // controller cycle: capabilities first, then two spaced quota reads,
    // one GET each.
    h.clock.advance(CACHE_TTL);
    h.adapter.capabilities(MODEL).unwrap();
    h.clock.advance(METADATA_SPACING);
    assert!(!h.adapter.quota_status().unwrap().generation_ready());
    h.clock.advance(METADATA_SPACING);
    assert!(h.adapter.quota_status().unwrap().generation_ready());
    assert_eq!(
        routes(&h),
        ["/models", "/key", "/limits", "/models", "/key", "/limits"]
    );
}

#[test]
fn extreme_decimal_quota_metadata_never_panics_and_fails_closed() {
    // used+held near Decimal::MAX panicked on Add overflow before the
    // magnitude bound; now the metadata is invalid and not ready.
    let huge = "79228162514264337593543950335"; // Decimal::MAX
    let mut limits: Value = serde_json::from_slice(NATIVE_LIMITS).unwrap();
    limits["data"]["today"]["used_usd"] = json!(huge);
    limits["data"]["today"]["held_usd"] = json!(huge);
    let h = native_quota(NATIVE_KEY, &serde_json::to_vec(&limits).unwrap());
    let quota = h.adapter.quota_snapshot();
    assert!(!quota.generation_ready());
    assert_eq!(quota.cost_used_today_usd, None);

    // Same via the key endpoint's usage_today shape.
    let mut key: Value = serde_json::from_slice(NATIVE_KEY).unwrap();
    if key["data"]["usage_today"].is_object() {
        key["data"]["usage_today"]["used_usd"] = json!(huge);
        key["data"]["usage_today"]["held_usd"] = json!(huge);
        let h = native_quota(&serde_json::to_vec(&key).unwrap(), NATIVE_LIMITS);
        assert!(!h.adapter.quota_snapshot().generation_ready());
    }

    // Direct arithmetic guard: checked_add saturates, never panics.
    let max = MoneyWire::Text(huge.to_owned());
    assert_eq!(max.decimal(), None);
    assert_eq!(parse_decimal(huge), None);
    assert_eq!(parse_decimal("1000000"), Some(Decimal::from(1_000_000)));
    assert_eq!(parse_decimal("1000000.01"), None);
}

#[test]
fn a2_sibling_renamed_or_deep_cost_is_recorded_not_hidden() {
    // A1/A2 sibling (Coarena): a charge under a renamed/deep/array
    // field raises the retained reported cost instead of hiding
    // spend; an unparseable charge or duplicate keys fail closed.
    let original: Value = serde_json::from_slice(GOOD).unwrap();
    for mutate in [
        |value: &mut Value| value["total_cost"] = json!(0.25),
        |value: &mut Value| value["usage"]["cost"] = json!("0.25"),
        |value: &mut Value| value["billing"] = json!({"amount": 0.25}),
        |value: &mut Value| value["choices"][0]["cost_usd"] = json!(0.25),
    ] {
        let mut value = original.clone();
        mutate(&mut value);
        let response = parsed(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(
            response.reported_cost_usd,
            Some(Decimal::new(25, 2)),
            "{value}"
        );
    }
    // Unparseable renamed charge: malformed, candidate retained.
    let mut value = original.clone();
    value["total_cost"] = json!("not-money");
    let error = parsed(&serde_json::to_vec(&value).unwrap()).unwrap_err();
    assert_eq!(error.code, ProviderCode::MalformedResponse);
    assert!(error.received.is_some());
    // Duplicate keys: unscannable body with a candidate fails closed.
    let good = String::from_utf8(GOOD.to_vec()).unwrap();
    let dup = format!("{{\"x\":1,\"x\":2,{}", &good[1..]);
    let error = parsed(dup.as_bytes()).unwrap_err();
    assert_eq!(error.code, ProviderCode::MalformedResponse);
}
