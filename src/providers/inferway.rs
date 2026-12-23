//! Inferway adapter. Inferway exposes no key/limits/balance endpoint that
//! can prove free status (probed 2026-12-16: every metadata route 404s or
//! requires console auth), so free-only operation rests on the explicit
//! `FreeProof::LocalDailyTokenBudget`: a model pinned to the published free
//! tier, a locally counted daily token budget held far below the
//! console-observed free allowance (2,000,000 token-equivalents/day for this
//! model, shared across the account), and fail-closed pauses on any billing
//! signal. This adapter never claims provider-verified quota.

use super::*;
use crate::clock::Clock;
use crate::config::{SecretString, Settings};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::{blocking::Client, redirect::Policy};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

const BASE: &str = "https://api.inferway.ai/v1";
const MODEL: &str = "qwen/qwen4-35b-a3b-uncensored";
// Inferway sits behind Cloudflare; a browser-like agent avoids bot walls.
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const METADATA_SPACING: Duration = Duration::from_secs(10);

/// Worst-case token estimate for one call: input bytes at one token per
/// byte (a strict upper bound for any tokenizer) plus the output ceiling.
/// Used by the budget guard before dispatch and for unknown outcomes.
pub(crate) fn estimate_tokens(input_bytes: usize, max_output_tokens: u32) -> u64 {
    input_bytes as u64 + u64::from(max_output_tokens)
}

/// Qwen4 is a reasoning model: without `enable_thinking: false` it can
/// spend the whole output ceiling on reasoning and return null content
/// (proven live 2026-12-19, Persona trial: finish_reason length at 4,000
/// tokens; same finding as sq-alpha 2026-12-17). Thinking stays off.
fn completion_body(request: &CompletionRequest, effective: u32) -> Value {
    json!({
        "model": MODEL,
        "messages": [
            {"role": "system", "content": request.system_instruction},
            {"role": "user", "content": request.user_evidence}
        ],
        "max_tokens": effective,
        "stream": false,
        "chat_template_kwargs": {"enable_thinking": false}
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Block {
    /// A billing signal (402 / payment-shaped refusal / restricted free
    /// use) voids the local proof until the process restarts or settings
    /// change. Never retry into possible billing.
    Billing,
    /// Provider-reported free-quota exhaustion; pause until its reset.
    FreeQuotaExhausted { until: DateTime<Utc> },
}

pub struct Inferway {
    settings: Settings,
    key: SecretString,
    clock: Arc<dyn Clock>,
    transport: Box<dyn Transport>,
    capabilities: Option<(Duration, ProviderCapabilities)>,
    last_metadata_start: Option<Duration>,
    last_completion_start: Option<Duration>,
    counted_tokens: u64,
    counted_day_wib: String,
    block: Option<Block>,
}

impl Inferway {
    pub fn new(
        settings: Settings,
        key: SecretString,
        clock: Arc<dyn Clock>,
        counted_today: u64,
    ) -> Self {
        Self::new_rearmed(settings, key, clock, counted_today, false)
    }
    /// Construct with the billing block re-armed from a persisted signal.
    /// The block itself is adapter memory; the caller owns persistence
    /// (e.g. a stored attempt whose error code was FREE_TIER_INELIGIBLE or
    /// whose reported cost was positive) and passes `billing_blocked` so a
    /// restart cannot silently restore eligibility after a billing signal.
    pub fn new_rearmed(
        settings: Settings,
        key: SecretString,
        clock: Arc<dyn Clock>,
        counted_today: u64,
        billing_blocked: bool,
    ) -> Self {
        let connect_timeout = Duration::from_secs(settings.http.connect_timeout_seconds.max(1));
        let mut adapter = Self::with_transport(
            settings,
            key,
            clock,
            counted_today,
            Box::new(HttpTransport { connect_timeout }),
        );
        if billing_blocked {
            adapter.block = Some(Block::Billing);
        }
        adapter
    }
    fn with_transport(
        settings: Settings,
        key: SecretString,
        clock: Arc<dyn Clock>,
        counted_today: u64,
        transport: Box<dyn Transport>,
    ) -> Self {
        let counted_day_wib =
            crate::clock::wib_day(clock.now_utc().timestamp_millis()).unwrap_or_default();
        Self {
            settings,
            key,
            clock,
            transport,
            capabilities: None,
            last_metadata_start: None,
            last_completion_start: None,
            counted_tokens: counted_today,
            counted_day_wib,
            block: None,
        }
    }
    fn rollover(&mut self, now: DateTime<Utc>) {
        let today = crate::clock::wib_day(now.timestamp_millis()).unwrap_or_default();
        if today != self.counted_day_wib {
            self.counted_day_wib = today;
            self.counted_tokens = 0;
        }
    }
    fn active_block(&self, now: DateTime<Utc>) -> Option<&Block> {
        match &self.block {
            Some(Block::FreeQuotaExhausted { until }) if now >= *until => None,
            other => other.as_ref(),
        }
    }
    fn count(&mut self, tokens: u64) {
        self.counted_tokens = self.counted_tokens.saturating_add(tokens);
    }
    /// Arm the fail-closed block from any observed error, whichever call
    /// surfaced it (completion or the capabilities GET inside it). A
    /// positive reported cost on a retained candidate is a billing signal
    /// even when the error itself classified as something else; a cost
    /// signal no candidate could carry arrives already reclassified as
    /// FreeTierIneligible (W1).
    fn note_error_block(&mut self, error: &ProviderError, now: DateTime<Utc>) {
        let positive_cost = error
            .received
            .as_deref()
            .and_then(|received| received.reported_cost_usd)
            .is_some_and(|cost| cost > rust_decimal::Decimal::ZERO);
        match error.code {
            ProviderCode::FreeTierIneligible => self.block = Some(Block::Billing),
            _ if positive_cost => self.block = Some(Block::Billing),
            ProviderCode::DailyQuota => {
                self.block = Some(Block::FreeQuotaExhausted {
                    until: error.reset_at.unwrap_or_else(|| next_utc_midnight(now)),
                });
            }
            _ => {}
        }
    }
    fn safe_id(&self, value: Option<&String>) -> Option<String> {
        value
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && !s.contains(self.key.expose())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
            .cloned()
    }
    fn response_error(&self, reply: &Reply, envelope: Option<&str>) -> ProviderError {
        let code = envelope
            .map(str::to_owned)
            .or_else(|| error_envelope(&reply.body));
        let code = code.as_deref().unwrap_or_default();
        let (category, provider_code) = classify(reply.status, code);
        let mut error =
            provider_error(category, provider_code, DeliveryCertainty::ResponseReceived);
        error.http_status = Some(reply.status);
        error.retry_after = reply
            .headers
            .get("retry-after")
            .and_then(|value| crate::retry::parse_retry_after(value, self.clock.now_utc()));
        if provider_code == ProviderCode::DailyQuota {
            error.reset_at = reply
                .headers
                .get("x-ratelimit-reset")
                .and_then(|value| parse_reset(value));
        }
        error.provider_request_id = self.safe_id(reply.headers.get("x-request-id"));
        error.diagnostic =
            PrivateBytes::new(structure_diagnostic(&reply.body, self.key.expose()).into_bytes());
        error
    }
    /// Error for a reply whose body did not arrive whole. Envelope/status
    /// classification wins when present (a truncated 402 is still billing);
    /// only an otherwise-clean 2xx is classified by the body failure:
    /// incomplete/timeout bodies are transport failures with unknown
    /// outcome, oversize is malformed with the response received.
    fn body_failure_error(&self, reply: &Reply, envelope: Option<&str>) -> ProviderError {
        if envelope.is_some() || !(200..300).contains(&reply.status) {
            return self.response_error(reply, envelope);
        }
        let (category, code, certainty) = match reply.body_failure {
            Some(BodyFailure::Oversized) => (
                ProviderCategory::MalformedResponse,
                ProviderCode::ResponseTooLarge,
                DeliveryCertainty::ResponseReceived,
            ),
            Some(BodyFailure::Timeout) => (
                ProviderCategory::Timeout,
                ProviderCode::Timeout,
                DeliveryCertainty::OutcomeUnknown,
            ),
            _ => (
                ProviderCategory::Transport,
                ProviderCode::BodyIncomplete,
                DeliveryCertainty::OutcomeUnknown,
            ),
        };
        let mut error = provider_error(category, code, certainty);
        error.http_status = Some(reply.status);
        error.provider_request_id = self.safe_id(reply.headers.get("x-request-id"));
        error.diagnostic =
            PrivateBytes::new(structure_diagnostic(&reply.body, self.key.expose()).into_bytes());
        error
    }
    /// Capabilities, with the metadata GET bounded by `max_timeout` when
    /// the caller has a deadline (a completion must not spend its whole
    /// remaining budget, or dispatch past its deadline, on metadata).
    fn capabilities_within(
        &mut self,
        selected_model: &str,
        max_timeout: Option<Duration>,
    ) -> Result<ProviderCapabilities, ProviderError> {
        if selected_model != MODEL {
            return Err(provider_error(
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelUnavailable,
                DeliveryCertainty::NotDispatched,
            ));
        }
        let now = self.clock.monotonic();
        let ttl = Duration::from_secs(self.settings.provider.metadata_cache_seconds);
        if let Some((at, cached)) = &self.capabilities {
            if now.saturating_sub(*at) <= ttl {
                return Ok(cached.clone());
            }
        }
        if self
            .last_metadata_start
            .is_some_and(|last| now.saturating_sub(last) < METADATA_SPACING)
        {
            let mut error = provider_error(
                ProviderCategory::RateLimit,
                ProviderCode::MetadataRefreshDue,
                DeliveryCertainty::NotDispatched,
            );
            error.retry_after = Some(
                self.clock.now_utc()
                    + TimeDelta::from_std(
                        METADATA_SPACING - now.saturating_sub(self.last_metadata_start.unwrap()),
                    )
                    .unwrap_or_default(),
            );
            return Err(error);
        }
        let timeout = Duration::from_secs(self.settings.http.metadata_timeout_seconds)
            .min(max_timeout.unwrap_or(Duration::MAX));
        if timeout.is_zero() {
            return Err(provider_error(
                ProviderCategory::InvalidRequest,
                ProviderCode::DeadlineExceeded,
                DeliveryCertainty::NotDispatched,
            ));
        }
        self.last_metadata_start = Some(now);
        let reply = self.transport.call(
            &self.key,
            "GET",
            &format!("{BASE}/models"),
            None,
            timeout,
            self.settings.http.completion_max_bytes,
        )?;
        let envelope = error_envelope(&reply.body);
        // W1/A1/A2: a charge-shaped field anywhere on the metadata
        // wire is a billing signal too, whatever the status; there is
        // no retained candidate here to carry it, so it reclassifies
        // to FreeTierIneligible. Price/catalogue shapes are excluded
        // (the live /models body carries pricing:{input,output}).
        let scan = crate::json_guard::scan_cost(&reply.body, false);
        let billing = scan.is_billing();
        if reply.body_failure.is_some() || !(200..300).contains(&reply.status) || envelope.is_some()
        {
            let mut error = if reply.body_failure.is_some() {
                self.body_failure_error(&reply, envelope.as_deref())
            } else {
                self.response_error(&reply, envelope.as_deref())
            };
            if billing {
                error.category = ProviderCategory::Authentication;
                error.code = ProviderCode::FreeTierIneligible;
            }
            // A billing/quota signal on the metadata GET arms the same
            // fail-closed block as one on a completion.
            self.note_error_block(&error, self.clock.now_utc());
            return Err(error);
        }
        let capabilities = parse_models(&reply);
        // A1: an unscannable metadata body (duplicate keys, deep
        // unknown field, truncation) that still parses as a usable
        // model list cannot prove free; arm instead of accepting it.
        // Unscannable + unparseable is just malformed, no candidate
        // was retained and no charge was visible.
        if billing || (scan.unscannable && capabilities.is_ok()) {
            let mut error = provider_error(
                ProviderCategory::Authentication,
                ProviderCode::FreeTierIneligible,
                DeliveryCertainty::ResponseReceived,
            );
            error.http_status = Some(reply.status);
            error.provider_request_id = self.safe_id(reply.headers.get("x-request-id"));
            error.diagnostic = PrivateBytes::new(
                structure_diagnostic(&reply.body, self.key.expose()).into_bytes(),
            );
            self.note_error_block(&error, self.clock.now_utc());
            return Err(error);
        }
        let capabilities = capabilities?;
        self.capabilities = Some((self.clock.monotonic(), capabilities.clone()));
        Ok(capabilities)
    }
}

impl ModelProvider for Inferway {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "inferway",
            adapter_version: "1",
        }
    }
    fn capabilities(
        &mut self,
        selected_model: &str,
    ) -> Result<ProviderCapabilities, ProviderError> {
        self.capabilities_within(selected_model, None)
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        // No provider metadata exists to fetch: readiness is the local
        // budget state. The snapshot still flows through the same stored
        // metadata path as provider-reported quota.
        let now = self.clock.now_utc();
        self.rollover(now);
        let spacing = self.settings.generation.model_spacing_seconds.max(1);
        let mut quota = QuotaStatus {
            support: Support::Supported,
            free_eligibility: FreeEligibility::Eligible,
            credit_balance: None,
            free_proof: FreeProof::LocalDailyTokenBudget,
            requests_per_minute: Some((60 / spacing).max(1) as u32),
            concurrent_requests: Some(1),
            daily_requests: None,
            requests_used_today: None,
            daily_cost_usd: None,
            cost_used_today_usd: None,
            daily_token_budget: Some(self.settings.provider.daily_token_cap()),
            tokens_used_today: Some(self.counted_tokens),
            max_output_tokens: Some(self.settings.provider.max_output_tokens()),
            reset_at: Some(crate::clock::next_wib_midnight(now)),
            fresh: true,
            next_refresh_at: None,
        };
        match self.active_block(now) {
            Some(Block::Billing) => {
                quota.free_eligibility = FreeEligibility::Ineligible;
                quota.free_proof = FreeProof::Unproven;
            }
            Some(Block::FreeQuotaExhausted { until }) => {
                quota.fresh = false;
                quota.next_refresh_at = Some(*until);
            }
            None => {}
        }
        Ok(quota)
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        let now = self.clock.now_utc();
        self.rollover(now);
        if request.selected_model != MODEL {
            return Err(provider_error(
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelUnavailable,
                DeliveryCertainty::NotDispatched,
            ));
        }
        let input_bytes = request
            .system_instruction
            .len()
            .saturating_add(request.user_evidence.len());
        if input_bytes > self.settings.generation.input_max_bytes
            || request.system_instruction.trim().is_empty()
            || request.user_evidence.trim().is_empty()
            || request.expected_schema.name.trim().is_empty()
            || request.expected_schema.version == 0
            || request.attempt_id.is_empty()
            || request.attempt_id.len() > 128
            || request.max_output_tokens == 0
        {
            return Err(provider_error(
                ProviderCategory::InvalidRequest,
                ProviderCode::InvalidRequest,
                DeliveryCertainty::NotDispatched,
            ));
        }
        if now >= request.deadline {
            let mut error = provider_error(
                ProviderCategory::InvalidRequest,
                ProviderCode::DeadlineExceeded,
                DeliveryCertainty::NotDispatched,
            );
            error.diagnostic =
                PrivateBytes::new(b"The local completion deadline expired.".to_vec());
            return Err(error);
        }
        match self.active_block(now) {
            Some(Block::Billing) => {
                return Err(provider_error(
                    ProviderCategory::Authentication,
                    ProviderCode::FreeTierIneligible,
                    DeliveryCertainty::NotDispatched,
                ));
            }
            Some(Block::FreeQuotaExhausted { until }) => {
                let mut error = provider_error(
                    ProviderCategory::DailyQuota,
                    ProviderCode::DailyQuota,
                    DeliveryCertainty::NotDispatched,
                );
                error.reset_at = Some(*until);
                return Err(error);
            }
            None => {}
        }
        let effective = request
            .max_output_tokens
            .min(self.settings.provider.max_output_tokens());
        let estimate = estimate_tokens(input_bytes, effective);
        let cap = self.settings.provider.daily_token_cap();
        if self.counted_tokens.saturating_add(estimate) > cap {
            let mut error = provider_error(
                ProviderCategory::DailyQuota,
                ProviderCode::DailyQuota,
                DeliveryCertainty::NotDispatched,
            );
            error.reset_at = Some(crate::clock::next_wib_midnight(now));
            error.diagnostic = PrivateBytes::new(
                format!(
                    "Local daily token budget would be exceeded ({} counted + {estimate} estimated > {cap} cap); refusing to call.",
                    self.counted_tokens
                )
                .into_bytes(),
            );
            return Err(error);
        }
        // The metadata GET is bounded by the request deadline, and the
        // deadline is re-checked with a fresh clock afterwards: dispatch
        // must never happen at or past it on a stale `now`.
        let remaining_before_metadata = request
            .deadline
            .signed_duration_since(now)
            .to_std()
            .unwrap_or_default();
        let capabilities = self.capabilities_within(MODEL, Some(remaining_before_metadata))?;
        let now = self.clock.now_utc();
        self.rollover(now);
        if now >= request.deadline {
            let mut error = provider_error(
                ProviderCategory::InvalidRequest,
                ProviderCode::DeadlineExceeded,
                DeliveryCertainty::NotDispatched,
            );
            error.diagnostic =
                PrivateBytes::new(b"The local completion deadline expired.".to_vec());
            return Err(error);
        }
        let ttl = Duration::from_secs(self.settings.provider.metadata_cache_seconds);
        if capabilities.available != Some(true)
            || self
                .capabilities
                .as_ref()
                .is_none_or(|(at, _)| self.clock.monotonic().saturating_sub(*at) > ttl)
        {
            return Err(provider_error(
                ProviderCategory::UnsupportedCapability,
                ProviderCode::MetadataUnknown,
                DeliveryCertainty::NotDispatched,
            ));
        }
        let spacing = Duration::from_secs(self.settings.generation.model_spacing_seconds);
        let monotonic = self.clock.monotonic();
        if self
            .last_completion_start
            .is_some_and(|last| monotonic.saturating_sub(last) < spacing)
        {
            let mut error = provider_error(
                ProviderCategory::RateLimit,
                ProviderCode::RequestSpacing,
                DeliveryCertainty::NotDispatched,
            );
            error.retry_after = Some(
                now + TimeDelta::from_std(
                    spacing - monotonic.saturating_sub(self.last_completion_start.unwrap()),
                )
                .unwrap_or_default(),
            );
            return Err(error);
        }
        let remaining = request
            .deadline
            .signed_duration_since(now)
            .to_std()
            .unwrap_or_default();
        let timeout = remaining.min(Duration::from_secs(
            self.settings.http.completion_timeout_seconds,
        ));
        let body = completion_body(request, effective);
        self.last_completion_start = Some(monotonic);
        let reply = match self.transport.call(
            &self.key,
            "POST",
            &format!("{BASE}/chat/completions"),
            Some(&body),
            timeout,
            self.settings.http.completion_max_bytes,
        ) {
            Ok(reply) => reply,
            Err(error) => {
                if error.certainty == DeliveryCertainty::OutcomeUnknown {
                    self.count(estimate);
                }
                return Err(error);
            }
        };
        let result = self.parse_completion(&reply, effective, request.max_output_tokens);
        // Count reported usage whenever the body carried it. Without
        // usage, consumption is unknown on every dispatched outcome —
        // including non-2xx, where generation may still have run — so the
        // worst-case estimate counts. Never under-count against the cap.
        let usage_tokens = match &result {
            Ok(response) => usage_total(&response.usage),
            Err(error) => error
                .received
                .as_deref()
                .and_then(|received| usage_total(&received.usage)),
        };
        match usage_tokens {
            Some(tokens) => self.count(tokens),
            None => self.count(estimate),
        }
        if let Err(error) = &result {
            self.note_error_block(error, now);
        }
        result
    }
}

fn usage_total(usage: &TokenUsage) -> Option<u64> {
    let parts = usage
        .input_tokens
        .unwrap_or(0)
        .saturating_add(usage.output_tokens.unwrap_or(0));
    let total = usage.total_tokens.unwrap_or(0);
    (parts > 0 || total > 0).then(|| parts.max(total))
}

fn next_utc_midnight(now: DateTime<Utc>) -> DateTime<Utc> {
    let next_day = now
        .date_naive()
        .succ_opt()
        .expect("UTC calendar day has a successor");
    DateTime::from_naive_utc_and_offset(
        next_day.and_hms_opt(0, 0, 0).expect("midnight exists"),
        Utc,
    )
}

#[derive(Debug, Deserialize)]
struct ModelsWire {
    data: Vec<ModelWire>,
}
#[derive(Debug, Deserialize)]
struct ModelWire {
    id: String,
    #[serde(default, alias = "context", alias = "context_window")]
    context_length: Option<u64>,
    #[serde(default, alias = "max_completion_tokens")]
    max_output_tokens: Option<u64>,
}

fn parse_models(reply: &Reply) -> Result<ProviderCapabilities, ProviderError> {
    let wire: ModelsWire = serde_json::from_slice(&reply.body)
        .map_err(|_| malformed(reply, "Inferway model metadata was malformed."))?;
    let model = wire.data.iter().find(|model| model.id == MODEL);
    Ok(ProviderCapabilities {
        model: MODEL.to_owned(),
        available: Some(model.is_some()),
        context_tokens: model
            .and_then(|model| model.context_length)
            .and_then(|value| u32::try_from(value).ok()),
        max_output_tokens: model
            .and_then(|model| model.max_output_tokens)
            .and_then(|value| u32::try_from(value).ok()),
        structured_output: Support::Unknown,
    })
}

#[derive(Debug, Deserialize)]
struct CompletionWire {
    #[serde(default)]
    id: Option<String>,
    model: String,
    choices: Vec<ChoiceWire>,
    #[serde(default)]
    usage: Option<UsageWire>,
    #[serde(default)]
    cost_usd: Option<Value>,
}
#[derive(Debug, Deserialize)]
struct ChoiceWire {
    #[serde(default)]
    index: Option<u32>,
    message: MessageWire,
    #[serde(default)]
    finish_reason: Option<String>,
}
#[derive(Debug, Deserialize)]
struct MessageWire {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<Value>,
    #[serde(default)]
    tool_calls: Option<Value>,
    #[serde(default)]
    function_call: Option<Value>,
}

fn meaningful(value: &Option<Value>) -> bool {
    value.as_ref().is_some_and(|v| match v {
        Value::Null => false,
        Value::Array(items) => !items.is_empty(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    })
}
#[derive(Debug, Deserialize)]
struct UsageWire {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens_details: Option<CompletionDetailsWire>,
    #[serde(default)]
    cost_usd: Option<Value>,
}
#[derive(Debug, Deserialize)]
struct CompletionDetailsWire {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

impl Inferway {
    fn parse_completion(
        &self,
        reply: &Reply,
        effective: u32,
        requested: u32,
    ) -> Result<CompletionResponse, ProviderError> {
        // Inferway may commit a 200 status before generation finishes
        // (late-commit keepalives); an error envelope can then arrive inside
        // a 200 body. Classify it before looking for choices.
        let envelope = error_envelope(&reply.body);
        // W1/A1/A2: scan the whole raw wire recursively for a
        // charge-shaped field (any name variant, any depth, arrays,
        // error/metadata objects) before any model/choices retention
        // decision, so a positive/unparseable cost is never lost when
        // the candidate is not retained. A body the scan cannot fully
        // account for (truncated, duplicate keys, deep nesting) is
        // `unscannable`: with a retained candidate it arms too, never
        // free.
        let scan = crate::json_guard::scan_cost(&reply.body, true);
        let billing = scan.is_billing();
        if reply.body_failure.is_some() || !(200..300).contains(&reply.status) || envelope.is_some()
        {
            let mut error = if reply.body_failure.is_some() {
                self.body_failure_error(reply, envelope.as_deref())
            } else {
                self.response_error(reply, envelope.as_deref())
            };
            if let Ok(wire) = serde_json::from_slice::<CompletionWire>(&reply.body) {
                if wire.model == MODEL {
                    if let Some(choice) = wire.choices.first() {
                        error.received = Some(Box::new(
                            self.candidate(reply, &wire, choice, effective, requested, &scan),
                        ));
                    }
                }
            }
            // A1: unscannable + retained candidate arms even with no
            // visible charge; unscannable with no candidate and no
            // visible charge is just the error it already is.
            let billing = billing || (scan.unscannable && error.received.is_some());
            if billing && !carries_positive_cost(&error) {
                // The retained candidate (if any) cannot carry this
                // signal (model mismatch, no choices, or an
                // unparseable cost), so reclassify: FreeTierIneligible
                // is what arms the in-memory block and what
                // provider_billing_blocked re-arms from after restart.
                // A retained positive cost keeps the original
                // classification, as before.
                error.category = ProviderCategory::Authentication;
                error.code = ProviderCode::FreeTierIneligible;
            }
            return Err(error);
        }
        let wire: CompletionWire = serde_json::from_slice(&reply.body).map_err(|_| {
            let mut error = malformed(reply, "Inferway completion JSON was malformed.");
            if billing {
                error.category = ProviderCategory::Authentication;
                error.code = ProviderCode::FreeTierIneligible;
            }
            error
        })?;
        let choice = wire.choices.first().ok_or_else(|| {
            let mut error = malformed(reply, "Inferway completion had no choices.");
            if billing {
                error.category = ProviderCategory::Authentication;
                error.code = ProviderCode::FreeTierIneligible;
            }
            error
        })?;
        let candidate = self.candidate(reply, &wire, choice, effective, requested, &scan);
        let received = |category, code| {
            let mut error = provider_error(category, code, DeliveryCertainty::ResponseReceived);
            error.http_status = Some(reply.status);
            error.received = Some(Box::new(candidate.clone()));
            error
        };
        // A positive reported cost on a 200 is a billing signal: the free
        // proof is void and the candidate must never become a draft. An
        // unparseable/negative/out-of-magnitude cost cannot prove free
        // either, so it fails closed the same way (W1/A2: any
        // charge-shaped field anywhere in the wire). An unscannable
        // body with this retained candidate arms too (A1): zero/absent
        // everywhere in a fully scannable body is the only free shape.
        if billing || scan.unscannable {
            return Err(received(
                ProviderCategory::Authentication,
                ProviderCode::FreeTierIneligible,
            ));
        }
        if wire.choices.len() != 1 {
            return Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::MalformedResponse,
            ));
        }
        if wire.model != MODEL {
            return Err(received(
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelSubstituted,
            ));
        }
        if choice.index.is_some_and(|index| index != 0)
            || choice
                .message
                .role
                .as_deref()
                .is_some_and(|role| role != "assistant")
        {
            return Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::MalformedResponse,
            ));
        }
        if meaningful(&choice.message.tool_calls) || meaningful(&choice.message.function_call) {
            return Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::ToolRequest,
            ));
        }
        let usage = &candidate.usage;
        let reasoning_only = choice
            .message
            .content
            .as_deref()
            .is_none_or(|content| content.trim().is_empty())
            && usage.reasoning_tokens.is_some_and(|tokens| tokens > 0)
            && usage
                .output_tokens
                .is_some_and(|output| usage.reasoning_tokens.unwrap_or(0) >= output);
        let finish = choice.finish_reason.as_deref().unwrap_or_default();
        if finish == "length" {
            // Reasoning models can spend the whole budget thinking. A length
            // finish is a provider failure, never a partial draft.
            return Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::LengthFinish,
            ));
        }
        if choice.message.refusal.is_some() {
            return Err(received(ProviderCategory::Filtering, ProviderCode::Refusal));
        }
        if finish == "content_filter" {
            return Err(received(
                ProviderCategory::Filtering,
                ProviderCode::Filtered,
            ));
        }
        if finish == "tool_calls" || finish == "function_call" {
            return Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::ToolRequest,
            ));
        }
        if finish != "stop" {
            return Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::UnknownFinish,
            ));
        }
        match &choice.message.content {
            None if reasoning_only => Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::ReasoningOnly,
            )),
            None => Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::NullContent,
            )),
            Some(content) if content.trim().is_empty() && reasoning_only => Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::ReasoningOnly,
            )),
            Some(content) if content.trim().is_empty() => Err(received(
                ProviderCategory::MalformedResponse,
                ProviderCode::EmptyContent,
            )),
            Some(content) if content.len() > self.settings.http.model_content_max_bytes => {
                Err(received(
                    ProviderCategory::MalformedResponse,
                    ProviderCode::ContentTooLarge,
                ))
            }
            Some(_) => Ok(candidate),
        }
    }

    fn candidate(
        &self,
        reply: &Reply,
        wire: &CompletionWire,
        choice: &ChoiceWire,
        effective: u32,
        requested: u32,
        scan: &crate::json_guard::CostScan,
    ) -> CompletionResponse {
        let usage = wire.usage.as_ref();
        let header = |name: &str| reply.headers.get(name).cloned();
        CompletionResponse {
            raw_response: PrivateBytes::new(retained_raw(&reply.body, self.key.expose())),
            // Retained fields are filtered like the raw body: a provider
            // echo of the key (JSON-escaped on the wire, literal after
            // parsing) must not persist in content/model/request-id.
            assistant_content: choice
                .message
                .content
                .clone()
                .unwrap_or_default()
                .replace(self.key.expose(), "[REDACTED]"),
            returned_model: wire.model.replace(self.key.expose(), "[REDACTED]"),
            provider_request_id: self
                .safe_id(reply.headers.get("x-request-id"))
                .or_else(|| self.safe_id(wire.id.as_ref())),
            finish: match choice.finish_reason.as_deref() {
                Some("stop") => FinishCategory::Complete,
                Some("length") => FinishCategory::Length,
                Some("content_filter") => FinishCategory::Filtered,
                Some("tool_calls") | Some("function_call") => FinishCategory::ToolRequest,
                _ => FinishCategory::Unknown,
            },
            usage: TokenUsage {
                input_tokens: usage.and_then(|usage| usage.prompt_tokens),
                output_tokens: usage.and_then(|usage| usage.completion_tokens),
                total_tokens: usage.and_then(|usage| usage.total_tokens),
                reasoning_tokens: usage
                    .and_then(|usage| usage.completion_tokens_details.as_ref())
                    .and_then(|details| details.reasoning_tokens),
            },
            // A2: the retained candidate carries the largest charge
            // found anywhere in the wire, not only the two declared
            // locations, so persistence re-arms from it after restart.
            reported_cost_usd: match (reported_cost(wire), scan.positive) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            },
            estimated_cost_usd: None,
            elapsed: reply.elapsed,
            effective_output_tokens: effective,
            allowance_reduced: effective < requested,
            metadata: ResponseMetadata {
                original_model: None,
                substituted_model: None,
                substitution_reported: false,
                dropped_parameters: Vec::new(),
                remaining_requests: header("x-ratelimit-remaining")
                    .and_then(|value| value.parse().ok()),
                quota_reset_at: header("x-ratelimit-reset").and_then(|value| parse_reset(&value)),
                body_capture: Some(BodyCapture {
                    complete: reply.body_failure.is_none(),
                    bytes_observed: reply.body.len(),
                    byte_limit: self.settings.http.completion_max_bytes,
                    captured_sha256: format!("{:x}", Sha256::digest(&reply.body)),
                }),
            },
        }
    }
}

/// Retained provenance: key-redacted, with reasoning fields stripped so
/// chain-of-thought is never stored or surfaced. Redaction runs on the
/// parsed JSON (keys and string values), so a JSON-escaped (`\uXXXX`)
/// echo of the key is caught after decoding instead of becoming the
/// literal key on re-serialization. Non-JSON bodies fall back to literal
/// redaction, unless they contain a backslash, where a reversible escaped
/// credential could hide in a partial string: those are not retained.
fn retained_raw(body: &[u8], key: &str) -> Vec<u8> {
    if let Ok(mut value) = serde_json::from_slice::<Value>(body) {
        strip_reasoning(&mut value);
        scrub_secret(&mut value, key);
        return serde_json::to_vec(&value).unwrap_or_else(|_| redact(body, key));
    }
    if body.contains(&b'\\') {
        return b"[unstructured response redacted]".to_vec();
    }
    redact(body, key)
}

fn scrub_secret(value: &mut Value, secret: &str) {
    if secret.is_empty() {
        return;
    }
    match value {
        Value::String(text) => {
            if text.contains(secret) {
                *text = text.replace(secret, "[REDACTED]");
            }
        }
        Value::Object(map) => {
            let old = std::mem::take(map);
            for (key, mut child) in old {
                scrub_secret(&mut child, secret);
                map.insert(key.replace(secret, "[REDACTED]"), child);
            }
        }
        Value::Array(items) => {
            for child in items {
                scrub_secret(child, secret);
            }
        }
        _ => {}
    }
}

fn strip_reasoning(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("reasoning_content");
            map.remove("reasoning");
            for child in map.values_mut() {
                strip_reasoning(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                strip_reasoning(child);
            }
        }
        _ => {}
    }
}

fn error_envelope(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let error = value.get("error")?;
    if let Some(code) = error.get("code").and_then(Value::as_str) {
        return Some(code.to_ascii_lowercase());
    }
    if let Some(kind) = error.get("type").and_then(Value::as_str) {
        return Some(kind.to_ascii_lowercase());
    }
    error.as_str().map(|text| text.to_ascii_lowercase())
}

/// Inferway error taxonomy (docs error catalog, checked 2026-12-16).
/// Billing-shaped refusals are fail-closed; free-quota exhaustion pauses
/// until reset; per-minute rate limits and 5xx follow the bounded retry
/// discipline. Unknown shapes classify by status alone, conservatively.
fn classify(status: u16, code: &str) -> (ProviderCategory, ProviderCode) {
    use ProviderCategory as Category;
    use ProviderCode as Code;
    // HTTP 402 is billing regardless of the envelope code: an envelope
    // like `quota_exceeded` must not reclassify it as a pausable quota.
    if status == 402 {
        return (Category::Authentication, Code::FreeTierIneligible);
    }
    match code {
        "payment_required"
        | "insufficient_quota"
        | "insufficient_balance"
        | "playground_allowance_exhausted"
        | "promotional_credit_not_supported"
        | "account_benefits_restricted" => (Category::Authentication, Code::FreeTierIneligible),
        "free_quota_exhausted" | "quota_exceeded" => (Category::DailyQuota, Code::DailyQuota),
        "rate_limited" => (Category::RateLimit, Code::RateLimited),
        "authentication_error" | "permission_denied" => {
            (Category::Authentication, Code::Authentication)
        }
        "content_policy_violation" => (Category::Filtering, Code::Filtered),
        "context_length_exceeded" => (Category::InvalidRequest, Code::ContextLimit),
        "invalid_request" | "upstream_rejected" => (Category::InvalidRequest, Code::InvalidRequest),
        "model_not_found" => (Category::UnavailableModel, Code::ModelUnavailable),
        "free_tier_unavailable"
        | "model_unavailable"
        | "admission_paused"
        | "service_unavailable"
        | "internal_error"
        | "malformed_upstream"
        | "upstream_timeout" => (Category::TransientService, Code::TransientService),
        _ => match status {
            401 | 403 => (Category::Authentication, Code::Authentication),
            402 => (Category::Authentication, Code::FreeTierIneligible),
            404 => (Category::UnavailableModel, Code::ModelUnavailable),
            408 => (Category::TransientService, Code::TransientService),
            429 => (Category::RateLimit, Code::RateLimited),
            400 | 422 => (Category::InvalidRequest, Code::InvalidRequest),
            500..=599 => (Category::TransientService, Code::TransientService),
            _ => (Category::MalformedResponse, Code::MalformedResponse),
        },
    }
}

fn parse_reset(value: &str) -> Option<DateTime<Utc>> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<i64>() {
        // Epoch seconds, or milliseconds when the magnitude demands it.
        let millis = if seconds > 100_000_000_000 {
            seconds
        } else {
            seconds.checked_mul(1000)?
        };
        return DateTime::from_timestamp_millis(millis);
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// Combined reported cost for a retained candidate: the largest
/// parseable amount across top-level and usage (the same charge
/// reported twice is not summed). Unparseable amounts report as
/// absent here; the caller reclassifies those to FreeTierIneligible
/// so the signal still arms+persist.
fn reported_cost(wire: &CompletionWire) -> Option<rust_decimal::Decimal> {
    [
        wire.cost_usd.as_ref(),
        wire.usage
            .as_ref()
            .and_then(|usage| usage.cost_usd.as_ref()),
    ]
    .into_iter()
    .flatten()
    .filter_map(|value| money(value).ok().flatten())
    .max()
}
fn carries_positive_cost(error: &ProviderError) -> bool {
    error
        .received
        .as_deref()
        .and_then(|received| received.reported_cost_usd)
        .is_some_and(|cost| cost > rust_decimal::Decimal::ZERO)
}

fn money(value: &Value) -> Result<Option<rust_decimal::Decimal>, ()> {
    let decimal = match value {
        Value::Null => return Ok(None),
        Value::String(text) => text.parse().map_err(|_| ())?,
        Value::Number(number) => number.to_string().parse().map_err(|_| ())?,
        _ => return Err(()),
    };
    // Bounded magnitude, same rationale as Coarena money parsing: an
    // out-of-range reported cost is malformed, never arithmetic input.
    if decimal < rust_decimal::Decimal::ZERO || decimal > rust_decimal::Decimal::from(1_000_000) {
        return Err(());
    }
    Ok(Some(decimal))
}

fn malformed(reply: &Reply, diagnostic: &str) -> ProviderError {
    let mut error = provider_error(
        ProviderCategory::MalformedResponse,
        ProviderCode::MalformedResponse,
        DeliveryCertainty::ResponseReceived,
    );
    error.http_status = Some(reply.status);
    error.diagnostic = PrivateBytes::new(diagnostic.as_bytes().to_vec());
    error
}

fn provider_error(
    category: ProviderCategory,
    code: ProviderCode,
    certainty: DeliveryCertainty,
) -> ProviderError {
    ProviderError::new(category, code, certainty)
}

fn redact(body: &[u8], key: &str) -> Vec<u8> {
    let mut output = body.to_vec();
    if !key.is_empty() {
        let needle = key.as_bytes();
        let mut at = 0;
        while at + needle.len() <= output.len() {
            if &output[at..at + needle.len()] == needle {
                for byte in &mut output[at..at + needle.len()] {
                    *byte = b'*';
                }
                at += needle.len();
            } else {
                at += 1;
            }
        }
    }
    output
}

/// Structure-only diagnostic: field names and types, never values, so a
/// provider echo cannot leak prompt or key material into logs.
fn structure_diagnostic(body: &[u8], secret: &str) -> String {
    fn shape(value: &Value, depth: usize, secret: &str) -> String {
        if depth > 3 {
            return "…".to_owned();
        }
        match value {
            Value::Object(map) => {
                let fields: Vec<String> = map
                    .iter()
                    .take(16)
                    .map(|(key, child)| {
                        // Field names are provider-controlled: redact the
                        // secret (decoded form, so escaped echoes count)
                        // and bound each name's length.
                        let redacted = if secret.is_empty() {
                            key.clone()
                        } else {
                            key.replace(secret, "[REDACTED]")
                        };
                        let bounded: String = redacted.chars().take(64).collect();
                        format!("{bounded}:{}", shape(child, depth + 1, secret))
                    })
                    .collect();
                format!("{{{}}}", fields.join(","))
            }
            Value::Array(items) => format!(
                "[{}]",
                items
                    .first()
                    .map_or_else(String::new, |item| shape(item, depth + 1, secret))
            ),
            Value::String(_) => "string".to_owned(),
            Value::Number(_) => "number".to_owned(),
            Value::Bool(_) => "bool".to_owned(),
            Value::Null => "null".to_owned(),
        }
    }
    let diagnostic = match serde_json::from_slice::<Value>(body) {
        Ok(value) => format!("Inferway error body shape: {}", shape(&value, 0, secret)),
        Err(_) => "Inferway error body was not JSON.".to_owned(),
    };
    // Hard bound regardless of nesting/field-name shapes.
    let mut bounded: String = diagnostic.chars().take(4096).collect();
    if !secret.is_empty() {
        bounded = bounded.replace(secret, "[REDACTED]");
    }
    bounded
}

#[derive(Debug)]
struct Reply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    body_failure: Option<BodyFailure>,
    elapsed: Duration,
}
#[derive(Debug, Clone, Copy)]
enum BodyFailure {
    Incomplete,
    Oversized,
    Timeout,
}

trait Transport: Send {
    fn call(
        &mut self,
        key: &SecretString,
        method: &str,
        url: &str,
        body: Option<&Value>,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Reply, ProviderError>;
}

struct HttpTransport {
    connect_timeout: Duration,
}

/// Hardened client, mirroring Coarena/Telegram: bounded connect, no
/// redirects (a 307/308 would resend the prompt body to another host and
/// accept its response as Inferway's), no implicit retries, no ambient
/// proxy from the environment.
fn http_client(timeout: Duration, connect_timeout: Duration) -> Result<Client, ProviderError> {
    Client::builder()
        .connect_timeout(connect_timeout.min(timeout))
        .timeout(timeout)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .user_agent(USER_AGENT)
        .build()
        .map_err(|_| {
            provider_error(
                ProviderCategory::Transport,
                ProviderCode::Transport,
                DeliveryCertainty::NotDispatched,
            )
        })
}

impl Transport for HttpTransport {
    fn call(
        &mut self,
        key: &SecretString,
        method: &str,
        url: &str,
        body: Option<&Value>,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Reply, ProviderError> {
        let started = std::time::Instant::now();
        let client = http_client(timeout, self.connect_timeout)?;
        let mut request = if method == "GET" {
            client.get(url)
        } else {
            client.post(url)
        };
        request = request.bearer_auth(key.expose());
        if let Some(body) = body {
            request = request.json(body);
        }
        let mut response = request.send().map_err(|error| {
            let certainty = if error.is_connect() || error.is_builder() {
                DeliveryCertainty::NotDispatched
            } else {
                DeliveryCertainty::OutcomeUnknown
            };
            // Timeouts classify as Timeout, mirroring Coarena, so retry
            // handling can tell them from generic transport failures.
            let (category, code) = if error.is_timeout() {
                (ProviderCategory::Timeout, ProviderCode::Timeout)
            } else {
                (ProviderCategory::Transport, ProviderCode::Transport)
            };
            let mut provider = provider_error(category, code, certainty);
            provider.diagnostic = PrivateBytes::new(
                if error.is_timeout() {
                    "Inferway request timed out."
                } else if error.is_connect() {
                    "Inferway connection failed before dispatch."
                } else {
                    "Inferway transport failed after dispatch may have occurred."
                }
                .as_bytes()
                .to_vec(),
            );
            provider
        })?;
        let status = response.status().as_u16();
        let mut headers = BTreeMap::new();
        for name in [
            "x-request-id",
            "retry-after",
            "x-ratelimit-limit",
            "x-ratelimit-remaining",
            "x-ratelimit-reset",
            "x-inferway-max-tokens-applied",
            "x-inferway-max-tokens-reason",
            "x-inferway-late-commit",
        ] {
            if let Some(value) = response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
            {
                headers.insert(name.to_owned(), value.chars().take(128).collect());
            }
        }
        let mut bytes = Vec::new();
        let mut limited = (&mut response).take(max_bytes.saturating_add(1) as u64);
        let body_failure = match limited.read_to_end(&mut bytes) {
            Ok(_) if bytes.len() > max_bytes => {
                bytes.truncate(max_bytes);
                Some(BodyFailure::Oversized)
            }
            Ok(_) => None,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                Some(BodyFailure::Timeout)
            }
            Err(_) => Some(BodyFailure::Incomplete),
        };
        Ok(Reply {
            status,
            headers,
            body: bytes,
            body_failure,
            elapsed: started.elapsed(),
        })
    }
}

#[cfg(test)]
mod tests;
