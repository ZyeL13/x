//! Provider-neutral blocking contract. Wire formats stay in adapters.
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{fmt, time::Duration};
use thiserror::Error;

pub mod coarena;
pub mod inferway;

pub trait ModelProvider: Send {
    fn identity(&self) -> ProviderIdentity;
    fn capabilities(&mut self, selected_model: &str)
        -> Result<ProviderCapabilities, ProviderError>;
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError>;
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIdentity {
    pub name: &'static str,
    pub adapter_version: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Support {
    Supported,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCapabilities {
    pub model: String,
    pub available: Option<bool>,
    pub context_tokens: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub structured_output: Support,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FreeEligibility {
    Eligible,
    Ineligible,
    Unknown,
}

/// How free-only operation is proved. The proofs are not interchangeable
/// evidence and must stay distinguishable in stored quota snapshots:
///
/// - `ZeroCreditBalance`: the provider actually reported a balance of
///   exactly zero.
/// - `FreePlanWithoutCredits`: the provider reports no balance at all (every
///   balance field null/absent) while both metadata endpoints affirmatively
///   report the free plan. This substitutes for a balance field the API does
///   not expose; it is never represented as a synthesized zero balance. It
///   holds only while fresh metadata keeps affirming the free plan with no
///   reported credits — a later numeric balance or non-free plan flips
///   eligibility to Ineligible, and a reported positive balance blocks
///   readiness even if a proof is present.
/// - `LocalDailyTokenBudget`: the provider exposes no metadata endpoint that
///   can prove free status or remaining allowance at all (Inferway: every
///   key/limits/balance route 404s or requires console auth). The proof is
///   local and explicitly weaker: a model pinned to the provider's published
///   free tier, a locally counted daily token budget held far below the
///   console-observed free allowance, and fail-closed pauses on any billing
///   signal (402, free-quota exhaustion). It never claims provider-verified
///   quota; the allowance is shared with other clients on the account, so
///   the local cap bounds worst-case exposure rather than proving zero cost.
///   A billing signal voids this proof (eligibility flips to Ineligible).
/// - `Unproven`: no acceptable proof; generation stays blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FreeProof {
    ZeroCreditBalance,
    FreePlanWithoutCredits,
    LocalDailyTokenBudget,
    #[default]
    Unproven,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaStatus {
    pub support: Support,
    pub free_eligibility: FreeEligibility,
    /// Reported balance only; `None` means the provider reported none. A
    /// missing balance is never synthesized as zero — see `FreeProof`.
    pub credit_balance: Option<Decimal>,
    #[serde(default)]
    pub free_proof: FreeProof,
    pub requests_per_minute: Option<u32>,
    pub concurrent_requests: Option<u32>,
    pub daily_requests: Option<u32>,
    pub requests_used_today: Option<u32>,
    pub daily_cost_usd: Option<Decimal>,
    pub cost_used_today_usd: Option<Decimal>,
    /// Local daily token budget shape (see `FreeProof::LocalDailyTokenBudget`).
    /// `None` for providers whose quota is provider-reported; older stored
    /// snapshots deserialize with both fields absent.
    #[serde(default)]
    pub daily_token_budget: Option<u64>,
    #[serde(default)]
    pub tokens_used_today: Option<u64>,
    pub max_output_tokens: Option<u32>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub reset_at: Option<DateTime<Utc>>,
    pub fresh: bool,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub next_refresh_at: Option<DateTime<Utc>>,
}
impl QuotaStatus {
    pub fn unknown() -> Self {
        Self {
            support: Support::Unknown,
            free_eligibility: FreeEligibility::Unknown,
            credit_balance: None,
            free_proof: FreeProof::Unproven,
            requests_per_minute: None,
            concurrent_requests: None,
            daily_requests: None,
            requests_used_today: None,
            daily_cost_usd: None,
            cost_used_today_usd: None,
            daily_token_budget: None,
            tokens_used_today: None,
            max_output_tokens: None,
            reset_at: None,
            fresh: false,
            next_refresh_at: None,
        }
    }
    /// Readiness requires a daily bound in at least one shape: provider
    /// daily requests, provider daily cost, or a local daily token budget.
    /// Every advertised shape must carry its used counter and headroom
    /// below its cap: at or over any advertised cap (including a zero cap)
    /// is not ready, uniformly across shapes.
    pub fn generation_ready(&self) -> bool {
        self.fresh
            && self.support == Support::Supported
            && self.free_eligibility == FreeEligibility::Eligible
            && self.free_proof != FreeProof::Unproven
            && self
                .credit_balance
                .is_none_or(|balance| balance == Decimal::ZERO)
            && self.requests_per_minute.is_some_and(|n| n > 0)
            && self.concurrent_requests.is_some_and(|n| n > 0)
            && self.max_output_tokens.is_some_and(|n| n > 0)
            && (self.daily_requests.is_some()
                || self.daily_cost_usd.is_some()
                || self.daily_token_budget.is_some())
            && self.daily_requests.is_none_or(|limit| {
                limit > 0 && self.requests_used_today.is_some_and(|used| used < limit)
            })
            && self.daily_cost_usd.is_none_or(|limit| {
                limit > Decimal::ZERO
                    && self
                        .cost_used_today_usd
                        .is_some_and(|used| used >= Decimal::ZERO && used < limit)
            })
            && self.daily_token_budget.is_none_or(|budget| {
                budget > 0 && self.tokens_used_today.is_some_and(|used| used < budget)
            })
    }
}

/// Private payloads are available for restricted persistence, never for routine logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateBytes(Vec<u8>);
impl PrivateBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}
impl fmt::Debug for PrivateBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PrivateBytes({} bytes)", self.0.len())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CompletionRequest {
    pub attempt_id: String,
    pub selected_model: String,
    pub system_instruction: String,
    pub user_evidence: String,
    pub expected_schema: LogicalSchema,
    pub max_output_tokens: u32,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub deadline: DateTime<Utc>,
}
impl fmt::Debug for CompletionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompletionRequest")
            .field("max_output_tokens", &self.max_output_tokens)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalSchema {
    pub name: String,
    pub version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FinishCategory {
    Complete,
    Length,
    Filtered,
    ToolRequest,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseMetadata {
    pub original_model: Option<String>,
    pub substituted_model: Option<String>,
    pub substitution_reported: bool,
    pub dropped_parameters: Vec<String>,
    pub remaining_requests: Option<u64>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub quota_reset_at: Option<DateTime<Utc>>,
    pub body_capture: Option<BodyCapture>,
}
impl fmt::Debug for ResponseMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseMetadata")
            .field("substitution_reported", &self.substitution_reported)
            .field("dropped_parameter_count", &self.dropped_parameters.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyCapture {
    pub complete: bool,
    pub bytes_observed: usize,
    pub byte_limit: usize,
    pub captured_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CompletionResponse {
    pub raw_response: PrivateBytes,
    pub assistant_content: String,
    pub returned_model: String,
    pub provider_request_id: Option<String>,
    pub finish: FinishCategory,
    pub usage: TokenUsage,
    pub reported_cost_usd: Option<Decimal>,
    pub estimated_cost_usd: Option<Decimal>,
    pub elapsed: Duration,
    pub effective_output_tokens: u32,
    pub allowance_reduced: bool,
    pub metadata: ResponseMetadata,
}
impl fmt::Debug for CompletionResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompletionResponse")
            .field("finish", &self.finish)
            .field("elapsed", &self.elapsed)
            .field("effective_output_tokens", &self.effective_output_tokens)
            .field("allowance_reduced", &self.allowance_reduced)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderCategory {
    Transport,
    Timeout,
    TransientService,
    RateLimit,
    DailyQuota,
    Authentication,
    UnavailableModel,
    InvalidRequest,
    MalformedResponse,
    Filtering,
    UnsupportedCapability,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryCertainty {
    NotDispatched,
    ResponseReceived,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum ProviderCode {
    #[error("TRANSPORT_FAILED")]
    Transport,
    #[error("REQUEST_TIMEOUT")]
    Timeout,
    #[error("SERVICE_TRANSIENT")]
    TransientService,
    #[error("RATE_LIMITED")]
    RateLimited,
    #[error("DAILY_QUOTA_EXHAUSTED")]
    DailyQuota,
    #[error("AUTHENTICATION_FAILED")]
    Authentication,
    #[error("FREE_TIER_INELIGIBLE")]
    FreeTierIneligible,
    #[error("MODEL_UNAVAILABLE")]
    ModelUnavailable,
    #[error("MODEL_SUBSTITUTED")]
    ModelSubstituted,
    #[error("INVALID_REQUEST")]
    InvalidRequest,
    #[error("CONTEXT_LIMIT_EXCEEDED")]
    ContextLimit,
    #[error("DEADLINE_EXCEEDED")]
    DeadlineExceeded,
    #[error("MALFORMED_RESPONSE")]
    MalformedResponse,
    #[error("BODY_INCOMPLETE")]
    BodyIncomplete,
    #[error("RESPONSE_TOO_LARGE")]
    ResponseTooLarge,
    #[error("CONTENT_TOO_LARGE")]
    ContentTooLarge,
    #[error("LENGTH_FINISH")]
    LengthFinish,
    #[error("EMPTY_CONTENT")]
    EmptyContent,
    #[error("NULL_CONTENT")]
    NullContent,
    #[error("REASONING_ONLY")]
    ReasoningOnly,
    #[error("TOOL_REQUEST")]
    ToolRequest,
    #[error("CONTENT_REFUSED")]
    Refusal,
    #[error("CONTENT_FILTERED")]
    Filtered,
    #[error("UNKNOWN_FINISH")]
    UnknownFinish,
    #[error("UNSUPPORTED_CAPABILITY")]
    UnsupportedCapability,
    #[error("METADATA_UNKNOWN")]
    MetadataUnknown,
    #[error("METADATA_REFRESH_DUE")]
    MetadataRefreshDue,
    #[error("REQUEST_SPACING")]
    RequestSpacing,
}

#[derive(Clone, Error, Serialize, Deserialize)]
#[error("{code}")]
pub struct ProviderError {
    pub category: ProviderCategory,
    pub code: ProviderCode,
    pub http_status: Option<u16>,
    pub provider_request_id: Option<String>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub retry_after: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub reset_at: Option<DateTime<Utc>>,
    pub retry_after_invalid: bool,
    pub certainty: DeliveryCertainty,
    pub diagnostic: PrivateBytes,
    /// Received bytes/candidate are retained even when unusable. Debug is redacted.
    pub received: Option<Box<CompletionResponse>>,
}
impl ProviderError {
    pub fn new(
        category: ProviderCategory,
        code: ProviderCode,
        certainty: DeliveryCertainty,
    ) -> Self {
        Self {
            category,
            code,
            certainty,
            http_status: None,
            provider_request_id: None,
            retry_after: None,
            reset_at: None,
            retry_after_invalid: false,
            diagnostic: PrivateBytes::new(Vec::new()),
            received: None,
        }
    }
}
impl fmt::Debug for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderError")
            .field("category", &self.category)
            .field("code", &self.code)
            .field("http_status", &self.http_status)
            .field("certainty", &self.certainty)
            .field("retry_after", &self.retry_after)
            .field("has_received_candidate", &self.received.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(crate) mod tests;
