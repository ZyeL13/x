use std::collections::VecDeque;

use super::*;

#[derive(Default)]
pub(crate) struct InMemoryProvider {
    pub replies: std::collections::BTreeMap<String, String>,
}
pub(crate) struct ScriptedProvider {
    pub outcomes: VecDeque<Result<String, ProviderCode>>,
}

fn capabilities(model: &str) -> ProviderCapabilities {
    ProviderCapabilities {
        model: model.to_owned(),
        available: Some(true),
        context_tokens: Some(32000),
        max_output_tokens: Some(8192),
        structured_output: Support::Unknown,
    }
}
fn response(request: &CompletionRequest, content: String) -> CompletionResponse {
    CompletionResponse {
        raw_response: PrivateBytes::new(content.as_bytes().to_vec()),
        assistant_content: content,
        returned_model: request.selected_model.clone(),
        provider_request_id: None,
        finish: FinishCategory::Complete,
        usage: TokenUsage::default(),
        reported_cost_usd: None,
        estimated_cost_usd: None,
        elapsed: Duration::from_millis(1),
        effective_output_tokens: request.max_output_tokens,
        allowance_reduced: false,
        metadata: ResponseMetadata::default(),
    }
}
impl ModelProvider for InMemoryProvider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "in-memory",
            adapter_version: "1",
        }
    }
    fn capabilities(&mut self, model: &str) -> Result<ProviderCapabilities, ProviderError> {
        Ok(capabilities(model))
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        let mut q = QuotaStatus::unknown();
        q.support = Support::Unsupported;
        Ok(q)
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        Ok(response(
            request,
            self.replies
                .get(&request.expected_schema.name)
                .cloned()
                .unwrap_or_else(|| {
                    format!(
                        "{{\"schema\":\"{}\",\"version\":{}}}",
                        request.expected_schema.name, request.expected_schema.version
                    )
                }),
        ))
    }
}
impl ModelProvider for ScriptedProvider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "scripted",
            adapter_version: "2",
        }
    }
    fn capabilities(&mut self, model: &str) -> Result<ProviderCapabilities, ProviderError> {
        Ok(capabilities(model))
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        Ok(QuotaStatus::unknown())
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        self.outcomes
            .pop_front()
            .expect("unexpected call")
            .map(|content| response(request, content))
            .map_err(|code| {
                let category = match code {
                    ProviderCode::Authentication => ProviderCategory::Authentication,
                    ProviderCode::DailyQuota => ProviderCategory::DailyQuota,
                    ProviderCode::ModelUnavailable => ProviderCategory::UnavailableModel,
                    ProviderCode::NullContent | ProviderCode::LengthFinish => {
                        ProviderCategory::MalformedResponse
                    }
                    _ => ProviderCategory::Timeout,
                };
                ProviderError::new(category, code, DeliveryCertainty::OutcomeUnknown)
            })
    }
}

fn request(schema: &str) -> CompletionRequest {
    CompletionRequest {
        attempt_id: "neutral-attempt-1".to_owned(),
        selected_model: "test-model".to_owned(),
        system_instruction: "Return a structured plan.".to_owned(),
        user_evidence: "Synthetic evidence only.".to_owned(),
        expected_schema: LogicalSchema {
            name: schema.to_owned(),
            version: 1,
        },
        max_output_tokens: 4096,
        deadline: "2026-12-07T01:00:00Z".parse().unwrap(),
    }
}

/// Both logical format requests use the same caller and only neutral DTOs.
fn call_core(
    provider: &mut dyn ModelProvider,
    request: &CompletionRequest,
) -> Result<CompletionResponse, ProviderError> {
    assert_eq!(
        provider.capabilities(&request.selected_model)?.model,
        request.selected_model
    );
    provider.complete(request)
}

#[test]
fn two_distinct_providers_work_through_an_unchanged_trait_object_caller() {
    let outcomes = ["ShortPlan", "ArticlePlan"]
        .into_iter()
        .map(|schema| Ok(format!("{{\"schema\":\"{schema}\",\"version\":1}}")))
        .collect();
    let mut providers: Vec<Box<dyn ModelProvider>> = vec![
        Box::new(InMemoryProvider::default()),
        Box::new(ScriptedProvider { outcomes }),
    ];
    assert_ne!(providers[0].identity(), providers[1].identity());
    for schema in ["ShortPlan", "ArticlePlan"] {
        let request = request(schema);
        let first = call_core(providers[0].as_mut(), &request).unwrap();
        let second = call_core(providers[1].as_mut(), &request).unwrap();
        assert_eq!(first.assistant_content, second.assistant_content);
        assert_eq!(first.returned_model, "test-model");
        assert_eq!(second.finish, FinishCategory::Complete);
        assert!(first.usage.total_tokens.is_none());
        assert!(first.reported_cost_usd.is_none());
    }
    for mut provider in providers {
        let quota = provider.quota_status().unwrap();
        assert!(!quota.generation_ready());
        assert!(quota.daily_requests.is_none());
    }
}

#[test]
fn a_provider_error_is_one_attempt_and_does_not_hide_a_retry() {
    let mut provider: Box<dyn ModelProvider> = Box::new(ScriptedProvider {
        outcomes: VecDeque::from([
            Err(ProviderCode::Timeout),
            Ok("next explicit attempt".to_owned()),
        ]),
    });
    let r = request("ArticlePlan");
    let error = call_core(provider.as_mut(), &r).unwrap_err();
    assert_eq!(error.certainty, DeliveryCertainty::OutcomeUnknown);
    assert_eq!(error.code, ProviderCode::Timeout);
    assert_eq!(
        call_core(provider.as_mut(), &r).unwrap().assistant_content,
        "next explicit attempt"
    );
}

#[test]
fn private_payloads_and_requests_have_redacted_debug_output() {
    let mut r = request("body-sentinel");
    r.user_evidence = "evidence-sentinel".to_owned();
    let result = response(&r, "candidate-sentinel".to_owned());
    let displays = format!("{r:?} {result:?} {:?}", result.raw_response);
    for sentinel in ["body-sentinel", "evidence-sentinel", "candidate-sentinel"] {
        assert!(!displays.contains(sentinel));
    }
}

#[test]
fn free_proof_gates_generation_readiness() {
    // Fully qualified: this file is also included into integration-test
    // targets where the parent module's imports differ.
    use rust_decimal::Decimal;
    let mut q = QuotaStatus::unknown();
    q.fresh = true;
    q.support = Support::Supported;
    q.free_eligibility = FreeEligibility::Eligible;
    q.requests_per_minute = Some(10);
    q.concurrent_requests = Some(2);
    q.max_output_tokens = Some(4096);
    q.daily_cost_usd = Some(Decimal::ONE);
    q.cost_used_today_usd = Some(Decimal::ZERO);

    // Free-plan proof with no reported balance is ready.
    q.free_proof = FreeProof::FreePlanWithoutCredits;
    assert!(q.generation_ready());
    // No proof blocks, even with eligibility claimed.
    q.free_proof = FreeProof::Unproven;
    assert!(!q.generation_ready());
    // A reported positive balance blocks even with a proof present.
    q.free_proof = FreeProof::FreePlanWithoutCredits;
    q.credit_balance = Some(Decimal::new(1, 2));
    assert!(!q.generation_ready());
    // Reported zero balance with its own proof is ready.
    q.credit_balance = Some(Decimal::ZERO);
    q.free_proof = FreeProof::ZeroCreditBalance;
    assert!(q.generation_ready());
}

#[test]
fn local_token_budget_shape_gates_generation_readiness() {
    let mut q = QuotaStatus::unknown();
    q.fresh = true;
    q.support = Support::Supported;
    q.free_eligibility = FreeEligibility::Eligible;
    q.free_proof = FreeProof::LocalDailyTokenBudget;
    q.requests_per_minute = Some(10);
    q.concurrent_requests = Some(1);
    q.max_output_tokens = Some(4000);
    q.daily_token_budget = Some(100_000);
    // Missing used counter blocks: the budget is the only guard.
    assert!(!q.generation_ready());
    q.tokens_used_today = Some(99_999);
    assert!(q.generation_ready());
    // At the cap, readiness flips off.
    q.tokens_used_today = Some(100_000);
    assert!(!q.generation_ready());
    // The local proof never substitutes for eligibility or freshness.
    q.tokens_used_today = Some(0);
    q.free_eligibility = FreeEligibility::Ineligible;
    assert!(!q.generation_ready());
    q.free_eligibility = FreeEligibility::Eligible;
    q.fresh = false;
    assert!(!q.generation_ready());
    // Older stored snapshots without the token fields still deserialize.
    let mut value = serde_json::to_value(&q).unwrap();
    value.as_object_mut().unwrap().remove("daily_token_budget");
    value.as_object_mut().unwrap().remove("tokens_used_today");
    let restored: QuotaStatus = serde_json::from_value(value).unwrap();
    assert_eq!(restored.daily_token_budget, None);
    assert_eq!(restored.tokens_used_today, None);
}

#[test]
fn generation_ready_requires_headroom_under_every_cap_shape() {
    use rust_decimal::Decimal;
    let mut q = QuotaStatus::unknown();
    q.fresh = true;
    q.support = Support::Supported;
    q.free_eligibility = FreeEligibility::Eligible;
    q.free_proof = FreeProof::FreePlanWithoutCredits;
    q.requests_per_minute = Some(10);
    q.concurrent_requests = Some(1);
    q.max_output_tokens = Some(4000);

    // Request cap: below is ready, at/over and a zero cap are not.
    q.daily_requests = Some(80);
    q.requests_used_today = Some(79);
    assert!(q.generation_ready());
    q.requests_used_today = Some(80);
    assert!(!q.generation_ready());
    q.requests_used_today = Some(81);
    assert!(!q.generation_ready());
    q.daily_requests = Some(0);
    q.requests_used_today = Some(0);
    assert!(!q.generation_ready());
    q.daily_requests = None;
    q.requests_used_today = None;

    // Cost cap: same boundaries, no zero-cap asymmetry.
    q.daily_cost_usd = Some(Decimal::ONE);
    q.cost_used_today_usd = Some(Decimal::new(99, 2));
    assert!(q.generation_ready());
    q.cost_used_today_usd = Some(Decimal::ONE);
    assert!(!q.generation_ready());
    q.cost_used_today_usd = Some(Decimal::new(101, 2));
    assert!(!q.generation_ready());
    q.daily_cost_usd = Some(Decimal::ZERO);
    q.cost_used_today_usd = Some(Decimal::ZERO);
    assert!(!q.generation_ready());
}
