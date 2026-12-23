//! Coarena chat-completions adapter. All calls are single attempts; callers own retries.
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::{blocking::Client, redirect::Policy};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, sync::Arc, time::Duration};

use super::*;
use crate::{
    clock::Clock,
    config::{SecretString, Settings},
};

const BASE: &str = "https://coarena.ai/api/v1";
const MODEL: &str = "gpt-6-luna";
const CACHE_TTL: Duration = Duration::from_secs(900);
const METADATA_SPACING: Duration = Duration::from_secs(10);
const DIAGNOSTIC_MAX_BYTES: usize = 4096;

struct HttpReply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    bytes_observed: usize,
    body_failure: Option<ProviderCode>,
}
struct TransportFailure {
    code: ProviderCode,
    certainty: DeliveryCertainty,
}
struct HttpRequest {
    route: &'static str,
    body: Option<Value>,
    timeout: Duration,
    max_bytes: usize,
}
trait Transport: Send {
    fn execute(&mut self, request: HttpRequest) -> Result<HttpReply, TransportFailure>;
}

struct HttpTransport {
    base: String,
    metadata: Client,
    completion: Client,
    key: SecretString,
}
impl HttpTransport {
    fn new(settings: &Settings, key: SecretString) -> Result<Self, ProviderError> {
        let build = |seconds| {
            Client::builder()
                .connect_timeout(Duration::from_secs(settings.http.connect_timeout_seconds))
                .timeout(Duration::from_secs(seconds))
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .no_proxy()
                .build()
                .map_err(|_| {
                    ProviderError::new(
                        ProviderCategory::Transport,
                        ProviderCode::Transport,
                        DeliveryCertainty::NotDispatched,
                    )
                })
        };
        Ok(Self {
            base: BASE.to_owned(),
            metadata: build(settings.http.metadata_timeout_seconds)?,
            completion: build(settings.http.completion_timeout_seconds)?,
            key,
        })
    }
}
impl Transport for HttpTransport {
    fn execute(&mut self, request: HttpRequest) -> Result<HttpReply, TransportFailure> {
        let url = format!("{}{}", self.base, request.route);
        let builder = if let Some(body) = request.body {
            self.completion.post(url).json(&body)
        } else {
            self.metadata.get(url)
        };
        let builder = if request.route == "/models" {
            builder
        } else {
            builder.bearer_auth(self.key.expose())
        };
        let mut response =
            builder
                .timeout(request.timeout)
                .send()
                .map_err(|error| TransportFailure {
                    code: if error.is_timeout() {
                        ProviderCode::Timeout
                    } else {
                        ProviderCode::Transport
                    },
                    certainty: if error.is_connect() || error.is_builder() {
                        DeliveryCertainty::NotDispatched
                    } else {
                        DeliveryCertainty::OutcomeUnknown
                    },
                })?;
        let status = response.status().as_u16();
        // Keep only relevant bounded headers, never arbitrary headers or a request URL.
        let mut headers = BTreeMap::new();
        for name in [
            "x-request-id",
            "retry-after",
            "x-model-substituted",
            "x-original-model",
            "x-substituted-model",
            "x-model-used",
            "x-dropped-params",
            "x-dropped-parameters",
            "x-ratelimit-remaining-requests",
            "x-ratelimit-reset-requests",
        ] {
            if let Some(value) = response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .filter(|s| s.len() <= 512)
            {
                headers.insert(name.to_owned(), value.to_owned());
            }
        }
        let mut body = Vec::new();
        let mut reader = (&mut response).take((request.max_bytes + 1) as u64);
        let read = reader.read_to_end(&mut body);
        let bytes_observed = body.len();
        let body_failure = if body.len() > request.max_bytes {
            body.truncate(request.max_bytes);
            Some(ProviderCode::ResponseTooLarge)
        } else {
            read.err().map(|e| {
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    ProviderCode::Timeout
                } else {
                    ProviderCode::BodyIncomplete
                }
            })
        };
        Ok(HttpReply {
            status,
            headers,
            body,
            bytes_observed,
            body_failure,
        })
    }
}

#[derive(Clone)]
struct Cached<T> {
    at: Duration,
    value: T,
}
impl<T> Cached<T> {
    fn fresh(&self, now: Duration) -> bool {
        now.saturating_sub(self.at) < CACHE_TTL
    }
}

pub struct Coarena {
    transport: Box<dyn Transport>,
    clock: Arc<dyn Clock>,
    settings: Settings,
    key: SecretString,
    models: Option<Cached<Vec<ProviderCapabilities>>>,
    key_metadata: Option<Cached<Option<KeyData>>>,
    limits: Option<Cached<Option<Limits>>>,
    last_metadata_start: Option<Duration>,
    last_completion_start: Option<Duration>,
}
impl Coarena {
    pub fn new(
        settings: &Settings,
        key: SecretString,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, ProviderError> {
        settings.validate().map_err(|_| {
            ProviderError::new(
                ProviderCategory::InvalidRequest,
                ProviderCode::InvalidRequest,
                DeliveryCertainty::NotDispatched,
            )
        })?;
        Ok(Self::with_transport(
            settings,
            key.clone(),
            clock,
            Box::new(HttpTransport::new(settings, key)?),
        ))
    }
    fn with_transport(
        settings: &Settings,
        key: SecretString,
        clock: Arc<dyn Clock>,
        transport: Box<dyn Transport>,
    ) -> Self {
        Self {
            transport,
            clock,
            settings: settings.clone(),
            key,
            models: None,
            key_metadata: None,
            limits: None,
            last_metadata_start: None,
            last_completion_start: None,
        }
    }
    fn metadata_get(&mut self, route: &'static str) -> Result<HttpReply, ProviderError> {
        let now = self.clock.monotonic();
        if let Some(start) = self.last_metadata_start {
            if now.saturating_sub(start) < METADATA_SPACING {
                let mut error = local_error(
                    ProviderCategory::RateLimit,
                    ProviderCode::MetadataRefreshDue,
                );
                error.retry_after = Some(
                    self.clock.now_utc()
                        + TimeDelta::from_std(METADATA_SPACING - now.saturating_sub(start))
                            .unwrap(),
                );
                return Err(error);
            }
        }
        self.last_metadata_start = Some(now);
        let response = self
            .transport
            .execute(HttpRequest {
                route,
                body: None,
                timeout: Duration::from_secs(self.settings.http.metadata_timeout_seconds),
                max_bytes: self.settings.http.completion_max_bytes,
            })
            .map_err(transport_error)?;
        if response.body_failure.is_some()
            || !(200..300).contains(&response.status)
            || error_envelope(&response.body).is_some()
        {
            return Err(self.response_error(&response));
        }
        Ok(response)
    }
    fn quota_snapshot(&self) -> QuotaStatus {
        let now = self.clock.monotonic();
        let fresh_key = self.key_metadata.as_ref().filter(|c| c.fresh(now));
        let fresh_limits = self.limits.as_ref().filter(|c| c.fresh(now));
        let mut quota = QuotaStatus::unknown();
        quota.next_refresh_at = self.last_metadata_start.map(|t| {
            self.clock.now_utc()
                + TimeDelta::from_std(METADATA_SPACING.saturating_sub(now.saturating_sub(t)))
                    .unwrap()
        });
        let Some(key) = fresh_key.and_then(|c| c.value.as_ref()) else {
            return quota;
        };
        let limits = fresh_limits.and_then(|c| c.value.as_ref());
        // Reported balance only, largest wins; never synthesized. The native
        // API reports no balance (`credits: null`), which the free-plan
        // proof below handles explicitly instead of faking a zero.
        quota.credit_balance = [
            key.credit_balance.as_ref(),
            key.credits.as_ref(),
            limits.and_then(|l| l.credits.as_ref()),
        ]
        .into_iter()
        .flatten()
        .filter_map(MoneyWire::decimal)
        .max();
        let switches_disabled = key.switches.as_ref().is_some_and(Switches::disabled);
        let denied = key.is_free_tier == Some(false)
            || limits.is_some_and(|l| l.free == Some(false))
            || limits.is_some_and(|l| l.plan.as_deref().is_some_and(|plan| plan != "free"))
            || quota
                .credit_balance
                .is_some_and(|balance| balance > Decimal::ZERO)
            || switches_disabled;
        if denied {
            quota.free_eligibility = FreeEligibility::Ineligible;
        } else if key.is_free_tier == Some(true) && quota.credit_balance == Some(Decimal::ZERO) {
            quota.free_eligibility = FreeEligibility::Eligible;
            quota.free_proof = FreeProof::ZeroCreditBalance;
        } else if key.is_free_tier == Some(true)
            && quota.credit_balance.is_none()
            && limits.is_some_and(|l| l.free == Some(true) && l.plan.as_deref() == Some("free"))
        {
            // Substitute proof for the balance field this API does not
            // expose: both endpoints affirm the free plan and neither
            // reports any credits. See FreeProof::FreePlanWithoutCredits.
            quota.free_eligibility = FreeEligibility::Eligible;
            quota.free_proof = FreeProof::FreePlanWithoutCredits;
        }
        let Some(limits) = limits else {
            return quota;
        };
        quota.fresh = true;
        quota.support = Support::Supported;
        let key_limits = key.limits.as_ref();
        quota.requests_per_minute = lower(
            key_limits.and_then(Limits::minute_rate),
            limits.minute_rate(),
        );
        quota.concurrent_requests = lower(
            key_limits.and_then(Limits::concurrency_limit),
            limits.concurrency_limit(),
        );
        quota.max_output_tokens = lower(
            key_limits.and_then(|l| l.max_output_tokens),
            limits.max_output_tokens,
        )
        .or_else(|| self.model_output_ceiling(now));
        quota.daily_requests = lower(
            key_limits.and_then(Limits::daily_request_limit),
            limits.daily_request_limit(),
        );
        quota.daily_cost_usd = lower(
            key_limits.and_then(Limits::daily_cost_limit),
            limits.daily_cost_limit(),
        );
        quota.requests_used_today = [
            key.usage_today.as_ref().and_then(|u| u.requests),
            limits.today.as_ref().and_then(|t| t.requests),
        ]
        .into_iter()
        .flatten()
        .max();
        // Used plus held (reserved) spend, largest report wins.
        quota.cost_used_today_usd = [
            key.usage_today.as_ref().and_then(UsageToday::spent),
            limits.today.as_ref().and_then(TodayUsage::spent),
        ]
        .into_iter()
        .flatten()
        .max();
        quota.reset_at = key.reset().or_else(|| limits.reset());
        quota
    }
    /// The account reports no output ceiling (null/absent: model limits
    /// apply), so the fresh selected-model ceiling is the output proof.
    /// `complete()` independently requires fresh capability and caps the
    /// request at the smallest of request, capability, and quota ceilings.
    fn model_output_ceiling(&self, now: Duration) -> Option<u32> {
        self.models
            .as_ref()
            .filter(|c| c.fresh(now))
            .and_then(|c| c.value.iter().find(|m| m.model == MODEL))
            .and_then(|m| m.max_output_tokens)
            .filter(|n| *n > 0)
    }
    fn response_error(&self, response: &HttpReply) -> ProviderError {
        let (category, code) = classify_response(
            response.status,
            error_envelope(&response.body).as_deref(),
            response.body_failure,
        );
        let certainty = if matches!(
            response.body_failure,
            Some(ProviderCode::Timeout | ProviderCode::BodyIncomplete)
        ) {
            DeliveryCertainty::OutcomeUnknown
        } else {
            DeliveryCertainty::ResponseReceived
        };
        let mut error = ProviderError::new(category, code, certainty);
        error.http_status = Some(response.status);
        error.provider_request_id = self.safe_id(response.headers.get("x-request-id"));
        if let Some(header) = response.headers.get("retry-after") {
            error.retry_after = crate::retry::parse_retry_after(header, self.clock.now_utc());
            error.retry_after_invalid = error.retry_after.is_none();
        }
        error.reset_at = response
            .headers
            .get("x-ratelimit-reset-requests")
            .and_then(|s| parse_utc(s));
        if category == ProviderCategory::DailyQuota && error.reset_at.is_none() {
            error.reset_at = self.quota_snapshot().reset_at;
        }
        error.diagnostic = redacted_diagnostic(&response.body);
        error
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
}

impl ModelProvider for Coarena {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "coarena",
            adapter_version: "1",
        }
    }
    fn capabilities(
        &mut self,
        selected_model: &str,
    ) -> Result<ProviderCapabilities, ProviderError> {
        if selected_model != MODEL {
            return Err(local_error(
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelUnavailable,
            ));
        }
        let now = self.clock.monotonic();
        if !self.models.as_ref().is_some_and(|c| c.fresh(now)) {
            let reply = self.metadata_get("/models")?;
            let models = parse_models(&reply.body).ok_or_else(|| self.response_error(&reply))?;
            self.models = Some(Cached {
                at: self.clock.monotonic(),
                value: models,
            });
        }
        Ok(self
            .models
            .as_ref()
            .unwrap()
            .value
            .iter()
            .find(|m| m.model == selected_model)
            .cloned()
            .unwrap_or(ProviderCapabilities {
                model: selected_model.to_owned(),
                available: Some(false),
                context_tokens: None,
                max_output_tokens: None,
                structured_output: Support::Unknown,
            }))
    }
    fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError> {
        let now = self.clock.monotonic();
        // One GET at most per invocation. The caller schedules the next endpoint after
        // the ten-second minimum; no adapter sleep or implicit retry is hidden here.
        if !self.key_metadata.as_ref().is_some_and(|c| c.fresh(now)) {
            let reply = self.metadata_get("/key")?;
            let value = serde_json::from_slice::<Envelope<KeyData>>(&reply.body)
                .ok()
                .map(|v| v.data)
                .filter(KeyData::valid);
            self.key_metadata = Some(Cached {
                at: self.clock.monotonic(),
                value,
            });
        } else if !self.limits.as_ref().is_some_and(|c| c.fresh(now)) {
            let reply = self.metadata_get("/limits")?;
            let value = serde_json::from_slice::<Envelope<Limits>>(&reply.body)
                .ok()
                .map(|v| v.data)
                .filter(Limits::valid);
            self.limits = Some(Cached {
                at: self.clock.monotonic(),
                value,
            });
        }
        Ok(self.quota_snapshot())
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        let now = self.clock.now_utc();
        let input_bytes = request
            .system_instruction
            .len()
            .checked_add(request.user_evidence.len())
            .ok_or_else(|| {
                local_error(
                    ProviderCategory::InvalidRequest,
                    ProviderCode::InvalidRequest,
                )
            })?;
        if request.selected_model != MODEL {
            return Err(local_error(
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelUnavailable,
            ));
        }
        if input_bytes > self.settings.generation.input_max_bytes
            || request.system_instruction.trim().is_empty()
            || request.user_evidence.trim().is_empty()
            || request.expected_schema.name.trim().is_empty()
            || request.expected_schema.version == 0
            || request.attempt_id.is_empty()
            || request.attempt_id.len() > 128
            || request.max_output_tokens == 0
        {
            return Err(local_error(
                ProviderCategory::InvalidRequest,
                ProviderCode::InvalidRequest,
            ));
        }
        let remaining = (request.deadline - now)
            .to_std()
            .ok()
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                local_error(ProviderCategory::Timeout, ProviderCode::DeadlineExceeded)
            })?;
        let models = self
            .models
            .as_ref()
            .filter(|c| c.fresh(self.clock.monotonic()))
            .ok_or_else(|| {
                local_error(
                    ProviderCategory::UnsupportedCapability,
                    ProviderCode::MetadataUnknown,
                )
            })?;
        let capability = models
            .value
            .iter()
            .find(|m| m.model == MODEL)
            .ok_or_else(|| {
                local_error(
                    ProviderCategory::UnavailableModel,
                    ProviderCode::ModelUnavailable,
                )
            })?;
        if capability.available != Some(true) {
            return Err(local_error(
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelUnavailable,
            ));
        }
        let quota = self.quota_snapshot();
        if quota.free_eligibility == FreeEligibility::Ineligible {
            return Err(local_error(
                ProviderCategory::Authentication,
                ProviderCode::FreeTierIneligible,
            ));
        }
        // Known exhaustion is reported as DailyQuota (with its reset)
        // before the generic readiness gate, which also refuses at/over
        // cap but only as MetadataUnknown.
        if quota
            .daily_requests
            .zip(quota.requests_used_today)
            .is_some_and(|(limit, used)| used >= limit)
            || quota
                .daily_cost_usd
                .zip(quota.cost_used_today_usd)
                .is_some_and(|(limit, used)| used >= limit)
        {
            let mut error = local_error(ProviderCategory::DailyQuota, ProviderCode::DailyQuota);
            error.reset_at = quota.reset_at;
            return Err(error);
        }
        if !quota.generation_ready() {
            return Err(local_error(
                ProviderCategory::UnsupportedCapability,
                ProviderCode::MetadataUnknown,
            ));
        }
        let cap = lower(capability.max_output_tokens, quota.max_output_tokens)
            .unwrap_or(request.max_output_tokens);
        let effective = request.max_output_tokens.min(cap);
        if effective == 0
            || capability
                .context_tokens
                .is_some_and(|limit| (input_bytes as u64 + u64::from(effective)) > u64::from(limit))
        {
            return Err(local_error(
                ProviderCategory::InvalidRequest,
                ProviderCode::ContextLimit,
            ));
        }
        let spacing = Duration::from_secs(
            self.settings
                .generation
                .model_spacing_seconds
                .max(60_u64.div_ceil(u64::from(quota.requests_per_minute.unwrap()))),
        );
        if let Some(last) = self.last_completion_start {
            let elapsed = self.clock.monotonic().saturating_sub(last);
            if elapsed < spacing {
                let mut error =
                    local_error(ProviderCategory::RateLimit, ProviderCode::RequestSpacing);
                error.retry_after = Some(now + TimeDelta::from_std(spacing - elapsed).unwrap());
                return Err(error);
            }
        }
        let body = json!({"model": MODEL, "messages": [{"role":"system", "content":request.system_instruction}, {"role":"user", "content":request.user_evidence}], "stream": false, "max_tokens": effective});
        let remaining = (request.deadline - self.clock.now_utc())
            .to_std()
            .ok()
            .filter(|duration| !duration.is_zero())
            .map(|duration| duration.min(remaining))
            .ok_or_else(|| {
                local_error(ProviderCategory::Timeout, ProviderCode::DeadlineExceeded)
            })?;
        let started = self.clock.monotonic();
        self.last_completion_start = Some(started);
        let reply = self
            .transport
            .execute(HttpRequest {
                route: "/chat/completions",
                body: Some(body),
                timeout: remaining.min(Duration::from_secs(
                    self.settings.http.completion_timeout_seconds,
                )),
                max_bytes: self.settings.http.completion_max_bytes,
            })
            .map_err(transport_error)?;
        let elapsed = self.clock.monotonic().saturating_sub(started);
        let result = self.parse_completion(reply, request, effective, elapsed);
        if let Err(error) = &result {
            if error.category == ProviderCategory::DailyQuota {
                // A quota rejection makes cached usage stale. The next explicit
                // metadata call must refresh it; this call makes no extra GET.
                self.key_metadata = None;
                self.limits = None;
            }
        }
        result
    }
}

fn local_error(category: ProviderCategory, code: ProviderCode) -> ProviderError {
    ProviderError::new(category, code, DeliveryCertainty::NotDispatched)
}
fn transport_error(failure: TransportFailure) -> ProviderError {
    ProviderError::new(
        if failure.code == ProviderCode::Timeout {
            ProviderCategory::Timeout
        } else {
            ProviderCategory::Transport
        },
        failure.code,
        failure.certainty,
    )
}
fn lower<T: Ord>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}
fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}
/// Provider-reported money is bounded well above any plausible daily
/// free-tier amount. An unbounded Decimal near `Decimal::MAX` would panic
/// on `used + held` addition (rust_decimal `Add` panics on overflow), so
/// out-of-magnitude values are rejected as malformed metadata, fail-closed.
const MONEY_MAGNITUDE_MAX: i64 = 1_000_000;

fn parse_decimal(value: &str) -> Option<Decimal> {
    Decimal::from_str_exact(value)
        .ok()
        .filter(|d| *d >= Decimal::ZERO && *d <= Decimal::from(MONEY_MAGNITUDE_MAX))
}

#[derive(Clone, Deserialize)]
struct Envelope<T> {
    data: T,
}
/// Wire shape for `/limits` data and the nested `/key.limits` object. Both
/// the legacy field names and the provider's native names are accepted;
/// canonical accessors merge aliases conservatively (smallest present value
/// wins). Fields the provider reports for other purposes (defaults,
/// requestable maxima, next steps, refusal counters) are deliberately not
/// declared, so they stay ignored and can never become operative quota.
#[derive(Clone, Deserialize)]
struct Limits {
    // Legacy names.
    requests_per_minute: Option<u32>,
    max_concurrent_requests: Option<u32>,
    max_output_tokens: Option<u32>,
    daily_requests: Option<u32>,
    daily_cost_usd: Option<MoneyWire>,
    reset_at: Option<String>,
    // Native names.
    requests_per_minute_key: Option<u32>,
    requests_per_minute_account: Option<u32>,
    requests_per_minute_model: Option<u32>,
    concurrency: Option<u32>,
    requests_per_day: Option<u32>,
    usd_per_day: Option<MoneyWire>,
    free: Option<bool>,
    plan: Option<String>,
    credits: Option<MoneyWire>,
    // Declared for type strictness only: a wrong-typed value invalidates
    // the payload (fail-closed on schema drift). Exhaustion is judged by
    // the used+held budget guard, not by this flag.
    #[allow(dead_code)]
    can_ask: Option<bool>,
    today: Option<TodayUsage>,
}
#[derive(Clone, Deserialize)]
struct TodayUsage {
    used_usd: Option<MoneyWire>,
    held_usd: Option<MoneyWire>,
    left_usd: Option<MoneyWire>,
    requests: Option<u32>,
    /// Epoch milliseconds.
    resets_at: Option<i64>,
}
impl Limits {
    fn minute_rate(&self) -> Option<u32> {
        [
            self.requests_per_minute,
            self.requests_per_minute_key,
            self.requests_per_minute_account,
            self.requests_per_minute_model,
        ]
        .into_iter()
        .flatten()
        .min()
    }
    fn concurrency_limit(&self) -> Option<u32> {
        lower(self.max_concurrent_requests, self.concurrency)
    }
    fn daily_request_limit(&self) -> Option<u32> {
        lower(self.daily_requests, self.requests_per_day)
    }
    fn daily_cost_limit(&self) -> Option<Decimal> {
        lower(
            self.daily_cost_usd.as_ref().and_then(MoneyWire::decimal),
            self.usd_per_day.as_ref().and_then(MoneyWire::decimal),
        )
    }
    fn reset(&self) -> Option<DateTime<Utc>> {
        self.reset_at.as_deref().and_then(parse_utc).or_else(|| {
            self.today
                .as_ref()
                .and_then(|t| t.resets_at)
                .and_then(epoch_ms)
        })
    }
    fn valid(&self) -> bool {
        [
            self.requests_per_minute,
            self.max_concurrent_requests,
            self.max_output_tokens,
            self.daily_requests,
            self.requests_per_minute_key,
            self.requests_per_minute_account,
            self.requests_per_minute_model,
            self.concurrency,
            self.requests_per_day,
        ]
        .into_iter()
        .flatten()
        .all(|n| n > 0)
            && [&self.daily_cost_usd, &self.usd_per_day, &self.credits]
                .into_iter()
                .flatten()
                .all(|m| m.decimal().is_some())
            && self.daily_cost_limit().is_none_or(|v| v > Decimal::ZERO)
            && self.today.as_ref().is_none_or(TodayUsage::valid)
            && self
                .reset_at
                .as_deref()
                .is_none_or(|s| parse_utc(s).is_some())
            && (self.minute_rate().is_some()
                || self.concurrency_limit().is_some()
                || self.max_output_tokens.is_some()
                || self.daily_request_limit().is_some()
                || self.daily_cost_limit().is_some())
    }
}
impl TodayUsage {
    fn valid(&self) -> bool {
        [&self.used_usd, &self.held_usd, &self.left_usd]
            .into_iter()
            .flatten()
            .all(|m| m.decimal().is_some())
            && self.resets_at.is_none_or(|v| epoch_ms(v).is_some())
    }
    /// Used plus held (reserved) spend; a candidate exists when either
    /// component is reported.
    fn spent(&self) -> Option<Decimal> {
        used_plus_held(self.used_usd.as_ref(), self.held_usd.as_ref())
    }
}
#[derive(Clone, Deserialize)]
struct UsageToday {
    requests: Option<u32>,
    cost_usd: Option<MoneyWire>,
    used_usd: Option<MoneyWire>,
    held_usd: Option<MoneyWire>,
    /// Epoch milliseconds.
    resets_at: Option<i64>,
}
impl UsageToday {
    fn valid(&self) -> bool {
        [&self.cost_usd, &self.used_usd, &self.held_usd]
            .into_iter()
            .flatten()
            .all(|m| m.decimal().is_some())
            && self.resets_at.is_none_or(|v| epoch_ms(v).is_some())
    }
    fn spent(&self) -> Option<Decimal> {
        [
            self.cost_usd.as_ref().and_then(MoneyWire::decimal),
            used_plus_held(self.used_usd.as_ref(), self.held_usd.as_ref()),
        ]
        .into_iter()
        .flatten()
        .max()
    }
}
fn used_plus_held(used: Option<&MoneyWire>, held: Option<&MoneyWire>) -> Option<Decimal> {
    match (
        used.and_then(MoneyWire::decimal),
        held.and_then(MoneyWire::decimal),
    ) {
        (None, None) => None,
        // Checked even though parse_decimal bounds magnitudes: overflow
        // saturates to MAX (over every cap, fail-closed), never panics.
        (used, held) => Some(
            used.unwrap_or(Decimal::ZERO)
                .checked_add(held.unwrap_or(Decimal::ZERO))
                .unwrap_or(Decimal::MAX),
        ),
    }
}
fn epoch_ms(value: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(value)
}
#[derive(Clone, Deserialize)]
struct KeyData {
    is_free_tier: Option<bool>,
    credit_balance: Option<MoneyWire>,
    credits: Option<MoneyWire>,
    limits: Option<Limits>,
    usage_today: Option<UsageToday>,
    reset_at: Option<String>,
    switches: Option<Switches>,
}
#[derive(Clone, Deserialize)]
struct Switches {
    model_api_enabled: Option<bool>,
    free_tier_enabled: Option<bool>,
    /// Native switch: "on" enables; anything else present disables.
    api: Option<String>,
    /// Native switch: models the account has switched off.
    models_off: Option<Vec<String>>,
}
impl Switches {
    fn disabled(&self) -> bool {
        self.model_api_enabled == Some(false)
            || self.free_tier_enabled == Some(false)
            || self.api.as_deref().is_some_and(|api| api != "on")
            || self
                .models_off
                .as_ref()
                .is_some_and(|off| off.iter().any(|m| m == MODEL))
    }
}
impl KeyData {
    fn valid(&self) -> bool {
        [&self.credit_balance, &self.credits]
            .into_iter()
            .flatten()
            .all(|m| m.decimal().is_some())
            && self.limits.as_ref().is_none_or(Limits::valid)
            && self.usage_today.as_ref().is_none_or(UsageToday::valid)
            && self
                .reset_at
                .as_deref()
                .is_none_or(|s| parse_utc(s).is_some())
    }
    fn reset(&self) -> Option<DateTime<Utc>> {
        self.reset_at.as_deref().and_then(parse_utc).or_else(|| {
            self.usage_today
                .as_ref()
                .and_then(|u| u.resets_at)
                .and_then(epoch_ms)
        })
    }
}
#[derive(Deserialize)]
struct ModelWire {
    id: String,
    context_length: Option<u32>,
    max_output_tokens: Option<u32>,
    supports_json: Option<bool>,
    available: Option<bool>,
}
fn parse_models(body: &[u8]) -> Option<Vec<ProviderCapabilities>> {
    let envelope: Envelope<Vec<ModelWire>> = serde_json::from_slice(body).ok()?;
    let mut seen = std::collections::HashSet::new();
    if envelope.data.iter().any(|m| {
        m.id.is_empty()
            || !seen.insert(&m.id)
            || m.context_length == Some(0)
            || m.max_output_tokens == Some(0)
    }) {
        return None;
    }
    Some(
        envelope
            .data
            .into_iter()
            .map(|m| ProviderCapabilities {
                model: m.id,
                available: Some(m.available.unwrap_or(true)),
                context_tokens: m.context_length,
                max_output_tokens: m.max_output_tokens,
                structured_output: match m.supports_json {
                    Some(true) => Support::Supported,
                    Some(false) => Support::Unsupported,
                    None => Support::Unknown,
                },
            })
            .collect(),
    )
}

fn error_envelope(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let error = value.get("error")?;
    Some(
        error
            .get("code")
            .or_else(|| error.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_ascii_lowercase(),
    )
}
fn classify_response(
    status: u16,
    envelope: Option<&str>,
    body_failure: Option<ProviderCode>,
) -> (ProviderCategory, ProviderCode) {
    use ProviderCategory as C;
    use ProviderCode as E;
    match (status, envelope) {
        (401 | 403, _) => (C::Authentication, E::Authentication),
        (402, _) => (C::Authentication, E::FreeTierIneligible),
        (_, Some("daily_quota_exceeded" | "daily_limit_exceeded" | "daily_quota_exhausted")) => {
            (C::DailyQuota, E::DailyQuota)
        }
        (429, _) => (C::RateLimit, E::RateLimited),
        (408, _) => (C::Timeout, E::Timeout),
        (500..=599, _) => (C::TransientService, E::TransientService),
        (_, Some("model_not_found" | "model_unavailable")) | (404, _) => {
            (C::UnavailableModel, E::ModelUnavailable)
        }
        (_, Some("content_filter" | "content_filtered")) => (C::Filtering, E::Filtered),
        (_, Some("unsupported_parameter" | "unsupported_capability")) => {
            (C::UnsupportedCapability, E::UnsupportedCapability)
        }
        (400..=499, _) => (C::InvalidRequest, E::InvalidRequest),
        (_, Some("invalid_request_error" | "context_length_exceeded")) => {
            (C::InvalidRequest, E::InvalidRequest)
        }
        (_, Some(_)) => (C::MalformedResponse, E::MalformedResponse),
        (_, None) if body_failure == Some(E::Timeout) => (C::Timeout, E::Timeout),
        (_, None) if body_failure == Some(E::BodyIncomplete) => (C::Transport, E::BodyIncomplete),
        _ => (
            C::MalformedResponse,
            body_failure.unwrap_or(E::MalformedResponse),
        ),
    }
}

/// Preserve bounded JSON structure, redact every scalar (including numeric IDs).
/// Unstructured error text is never safe diagnostic material.
fn redacted_diagnostic(body: &[u8]) -> PrivateBytes {
    fn scrub(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.retain(|key, _| {
                    [
                        "error",
                        "code",
                        "type",
                        "message",
                        "model",
                        "choices",
                        "index",
                        "role",
                        "content",
                        "finish_reason",
                        "usage",
                    ]
                    .contains(&key.as_str())
                });
                for value in map.values_mut() {
                    scrub(value);
                }
            }
            Value::Array(items) => {
                for value in items {
                    scrub(value);
                }
            }
            _ => *value = Value::String("[REDACTED]".to_owned()),
        }
    }
    let bytes = if let Ok(mut value) = serde_json::from_slice::<Value>(body) {
        scrub(&mut value);
        serde_json::to_vec(&value).unwrap_or_default()
    } else {
        b"[unstructured response redacted]".to_vec()
    };
    let mut bytes = bytes;
    bytes.truncate(DIAGNOSTIC_MAX_BYTES);
    PrivateBytes::new(bytes)
}

fn redact_retained(body: &[u8], secret: &str) -> PrivateBytes {
    fn scrub(value: &mut Value, secret: &str) -> bool {
        match value {
            Value::String(text) => {
                let changed = text.contains(secret);
                if changed {
                    *text = text.replace(secret, "[REDACTED]");
                }
                changed
            }
            Value::Object(map) => {
                let old = std::mem::take(map);
                let mut changed = false;
                for (key, mut value) in old {
                    changed |= key.contains(secret);
                    changed |= scrub(&mut value, secret);
                    map.insert(key.replace(secret, "[REDACTED]"), value);
                }
                changed
            }
            Value::Array(items) => {
                // A loop, not `any`/`fold`: every element must be scrubbed even
                // after a match, because scrubbing mutates the value in place.
                let mut changed = false;
                for value in items.iter_mut() {
                    changed |= scrub(value, secret);
                }
                changed
            }
            _ => false,
        }
    }
    if let Ok(mut value) = serde_json::from_slice::<Value>(body) {
        if scrub(&mut value, secret) {
            return PrivateBytes::new(serde_json::to_vec(&value).unwrap_or_default());
        }
    } else if body.contains(&b'\\') {
        // A partial JSON string may contain a reversible escaped credential.
        return redacted_diagnostic(body);
    }
    PrivateBytes::new(
        String::from_utf8_lossy(body)
            .replace(secret, "[REDACTED]")
            .into_bytes(),
    )
}

#[derive(Deserialize)]
struct CompletionWire {
    id: Option<String>,
    model: String,
    choices: Vec<ChoiceWire>,
    usage: Option<UsageWire>,
    cost_usd: Option<MoneyWire>,
    estimated_cost_usd: Option<MoneyWire>,
}
#[derive(Deserialize)]
struct ChoiceWire {
    index: u32,
    message: MessageWire,
    finish_reason: Option<String>,
}
#[derive(Deserialize)]
struct MessageWire {
    role: String,
    content: Option<String>,
    reasoning: Option<String>,
    reasoning_content: Option<String>,
    tool_calls: Option<Value>,
    function_call: Option<Value>,
    refusal: Option<Value>,
}
#[derive(Deserialize)]
struct UsageWire {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
    completion_tokens_details: Option<ReasoningUsageWire>,
    reasoning_tokens: Option<u64>,
    cost_usd: Option<MoneyWire>,
}
#[derive(Deserialize)]
struct ReasoningUsageWire {
    reasoning_tokens: Option<u64>,
}
#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum MoneyWire {
    Text(String),
    Number(serde_json::Number),
}
impl MoneyWire {
    fn decimal(&self) -> Option<Decimal> {
        match self {
            Self::Text(s) => parse_decimal(s),
            Self::Number(n) => parse_decimal(&n.to_string()),
        }
    }
}

fn meaningful(value: &Option<Value>) -> bool {
    value.as_ref().is_some_and(|v| match v {
        Value::Null => false,
        Value::Array(items) => !items.is_empty(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    })
}

impl Coarena {
    fn parse_completion(
        &self,
        reply: HttpReply,
        request: &CompletionRequest,
        effective: u32,
        elapsed: Duration,
    ) -> Result<CompletionResponse, ProviderError> {
        let wire = serde_json::from_slice::<CompletionWire>(&reply.body);
        let header = |name: &str| reply.headers.get(name).cloned();
        let mut candidate = CompletionResponse {
            raw_response: redact_retained(&reply.body, self.key.expose()),
            assistant_content: String::new(),
            returned_model: String::new(),
            provider_request_id: self.safe_id(reply.headers.get("x-request-id")),
            finish: FinishCategory::Unknown,
            usage: TokenUsage::default(),
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed,
            effective_output_tokens: effective,
            allowance_reduced: effective < request.max_output_tokens,
            metadata: ResponseMetadata {
                original_model: header("x-original-model"),
                substituted_model: header("x-substituted-model").or_else(|| header("x-model-used")),
                substitution_reported: header("x-model-substituted").is_some_and(|s| {
                    !matches!(s.to_ascii_lowercase().as_str(), "false" | "0" | "no" | "")
                }),
                dropped_parameters: header("x-dropped-params")
                    .or_else(|| header("x-dropped-parameters"))
                    .map(|s| {
                        s.split(',')
                            .map(str::trim)
                            .filter(|s| {
                                !s.is_empty()
                                    && s.len() <= 64
                                    && !s.contains(self.key.expose())
                                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                            })
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
                remaining_requests: header("x-ratelimit-remaining-requests")
                    .and_then(|s| s.parse().ok()),
                quota_reset_at: header("x-ratelimit-reset-requests").and_then(|s| parse_utc(&s)),
                body_capture: Some(BodyCapture {
                    complete: reply.body_failure.is_none(),
                    bytes_observed: reply.bytes_observed,
                    byte_limit: self.settings.http.completion_max_bytes,
                    captured_sha256: format!("{:x}", Sha256::digest(&reply.body)),
                }),
            },
        };
        let mut choice_issue = None;
        let mut money_invalid = false;
        // A1/A2 sibling scan (see below): run before the wire-shape
        // decision so a charge on an unparseable/error body still
        // lands on the retained candidate record.
        let scan = crate::json_guard::scan_cost(&reply.body, true);
        candidate.reported_cost_usd = scan.positive;
        if let Ok(wire) = &wire {
            candidate.returned_model.clone_from(&wire.model);
            if candidate.provider_request_id.is_none() {
                candidate.provider_request_id = self.safe_id(wire.id.as_ref());
            }
            if let Some(usage) = &wire.usage {
                candidate.usage = TokenUsage {
                    input_tokens: usage.prompt_tokens,
                    output_tokens: usage.completion_tokens,
                    total_tokens: usage.total_tokens,
                    reasoning_tokens: usage
                        .completion_tokens_details
                        .as_ref()
                        .and_then(|d| d.reasoning_tokens)
                        .or(usage.reasoning_tokens),
                };
            }
            let cost = wire
                .cost_usd
                .as_ref()
                .or_else(|| wire.usage.as_ref().and_then(|u| u.cost_usd.as_ref()));
            // The recursive raw scan (estimates and catalogue pricing
            // excluded) raises the reported cost to the largest
            // charge anywhere in the wire; an unparseable charge or
            // an unscannable body with this retained candidate is
            // malformed, fail-closed.
            candidate.reported_cost_usd = match (cost.and_then(MoneyWire::decimal), scan.positive) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            candidate.estimated_cost_usd = wire
                .estimated_cost_usd
                .as_ref()
                .and_then(MoneyWire::decimal);
            money_invalid = cost.is_some() && candidate.reported_cost_usd.is_none()
                || wire.estimated_cost_usd.is_some() && candidate.estimated_cost_usd.is_none()
                || scan.unparseable
                || scan.unscannable;
            if wire.choices.len() == 1 {
                let choice = &wire.choices[0];
                candidate.assistant_content = choice.message.content.clone().unwrap_or_default();
                candidate.finish = match choice.finish_reason.as_deref() {
                    Some("stop") => FinishCategory::Complete,
                    Some("length") => FinishCategory::Length,
                    Some("content_filter") => FinishCategory::Filtered,
                    Some("tool_calls" | "function_call") => FinishCategory::ToolRequest,
                    _ => FinishCategory::Unknown,
                };
                choice_issue = if choice.index != 0 || choice.message.role != "assistant" {
                    Some(ProviderCode::MalformedResponse)
                } else if meaningful(&choice.message.tool_calls)
                    || meaningful(&choice.message.function_call)
                    || candidate.finish == FinishCategory::ToolRequest
                {
                    Some(ProviderCode::ToolRequest)
                } else if meaningful(&choice.message.refusal) {
                    Some(ProviderCode::Refusal)
                } else if candidate.finish == FinishCategory::Length {
                    Some(ProviderCode::LengthFinish)
                } else if candidate.finish == FinishCategory::Filtered {
                    Some(ProviderCode::Filtered)
                } else if candidate.finish == FinishCategory::Unknown {
                    Some(ProviderCode::UnknownFinish)
                } else if choice.message.content.is_none()
                    && (choice
                        .message
                        .reasoning
                        .as_ref()
                        .is_some_and(|s| !s.is_empty())
                        || choice
                            .message
                            .reasoning_content
                            .as_ref()
                            .is_some_and(|s| !s.is_empty()))
                {
                    Some(ProviderCode::ReasoningOnly)
                } else if choice.message.content.is_none() {
                    Some(ProviderCode::NullContent)
                } else if candidate.assistant_content.trim().is_empty() {
                    Some(ProviderCode::EmptyContent)
                } else if candidate.assistant_content.len()
                    > self.settings.http.model_content_max_bytes
                {
                    Some(ProviderCode::ContentTooLarge)
                } else {
                    None
                };
            } else {
                choice_issue = Some(ProviderCode::MalformedResponse);
            }
        }
        let substituted = candidate.metadata.substitution_reported
            || candidate
                .metadata
                .substituted_model
                .as_ref()
                .is_some_and(|m| m != &request.selected_model)
            || candidate
                .metadata
                .original_model
                .as_ref()
                .is_some_and(|m| m != &request.selected_model)
            || wire
                .as_ref()
                .is_ok_and(|w| w.model != request.selected_model);
        let error = if reply.body_failure.is_some()
            || !(200..300).contains(&reply.status)
            || error_envelope(&reply.body).is_some()
        {
            Some(self.response_error(&reply))
        } else {
            let code = if substituted {
                Some(ProviderCode::ModelSubstituted)
            } else if wire.is_err() || money_invalid {
                Some(ProviderCode::MalformedResponse)
            } else {
                choice_issue
            };
            code.map(|code| {
                let category = match code {
                    ProviderCode::ModelSubstituted => ProviderCategory::UnavailableModel,
                    ProviderCode::Filtered | ProviderCode::Refusal => ProviderCategory::Filtering,
                    ProviderCode::ToolRequest => ProviderCategory::UnsupportedCapability,
                    _ => ProviderCategory::MalformedResponse,
                };
                let mut error =
                    ProviderError::new(category, code, DeliveryCertainty::ResponseReceived);
                error.http_status = Some(reply.status);
                error
                    .provider_request_id
                    .clone_from(&candidate.provider_request_id);
                error.diagnostic = redacted_diagnostic(&reply.body);
                error
            })
        };
        candidate.assistant_content = candidate
            .assistant_content
            .replace(self.key.expose(), "[REDACTED]");
        candidate.returned_model = candidate
            .returned_model
            .replace(self.key.expose(), "[REDACTED]");
        for text in [
            &mut candidate.metadata.original_model,
            &mut candidate.metadata.substituted_model,
        ]
        .into_iter()
        .flatten()
        {
            *text = text.replace(self.key.expose(), "[REDACTED]");
        }
        match error {
            Some(mut error) => {
                error.received = Some(Box::new(candidate));
                Err(error)
            }
            None => Ok(candidate),
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod medium_tests {
    use super::*;
    use crate::{
        clock::TestClock,
        config::DEFAULT_SETTINGS,
        editorial::journal::ReceivedAttempt,
        storage::{repository::admit, sqlite::Store},
    };

    struct UnusedTransport;
    impl Transport for UnusedTransport {
        fn execute(&mut self, _: HttpRequest) -> Result<HttpReply, TransportFailure> {
            panic!("no transport expected");
        }
    }

    #[test]
    fn d03_provider_credentials_are_absent_from_retained_attempts_and_backups() {
        let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
        let clock = Arc::new(TestClock::new("2026-12-07T00:00:00Z".parse().unwrap()));
        let sentinel = "provider-diagnostic-sentinel";
        let adapter = Coarena::with_transport(
            &settings,
            SecretString::new(sentinel.into()).unwrap(),
            clock.clone(),
            Box::new(UnusedTransport),
        );
        let request = CompletionRequest {
            attempt_id: "regression".into(),
            selected_model: MODEL.into(),
            system_instruction: "Return JSON.".into(),
            user_evidence: "Synthetic evidence.".into(),
            expected_schema: LogicalSchema {
                name: "ShortPlan".into(),
                version: 1,
            },
            max_output_tokens: 4096,
            deadline: clock.now_utc() + TimeDelta::minutes(3),
        };
        let root = tempfile::tempdir().unwrap();
        let now = clock.now_utc().timestamp_millis();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        for (index, status) in [401, 503, 200].into_iter().enumerate() {
            let body = format!(r#"{{"error":{{"message":"{sentinel}"}},"unexpected":"\u0070rovider-diagnostic-sentinel"}}"#).into_bytes();
            let received = ReceivedAttempt::Error(
                adapter
                    .parse_completion(
                        HttpReply {
                            status,
                            headers: BTreeMap::new(),
                            bytes_observed: body.len(),
                            body,
                            body_failure: None,
                        },
                        &request,
                        4096,
                        Duration::ZERO,
                    )
                    .unwrap_err(),
            );
            assert!(!String::from_utf8_lossy(received.raw()).contains(sentinel));
            let decoded: Value = serde_json::from_slice(received.raw()).unwrap();
            assert!(!decoded.to_string().contains(sentinel));
            let at = now + index as i64 * 60_000;
            let job = store
                .write(at, "test_job", None, json!({}), |tx| {
                    admit(tx, at, "short", "market", None, None, None)
                })
                .unwrap();
            let attempt = store
                .reserve_operation(
                    Some(&store.job(job).unwrap()),
                    crate::retry::Operation::ModelPost,
                    json!({}),
                    at,
                    8,
                    6000,
                )
                .unwrap();
            store
                .save_completion_result(&store.job(job).unwrap(), attempt, &received, "coarena", at)
                .unwrap();
            let retained = store.received(attempt).unwrap();
            assert!(!String::from_utf8_lossy(retained.raw()).contains(sentinel));
            assert!(!serde_json::to_string(&retained).unwrap().contains(sentinel));
        }
        let backup = crate::storage::backup::create(store.directory(), "manual", now).unwrap();
        let bytes = std::fs::read(backup.file).unwrap();
        assert!(!bytes
            .windows(sentinel.len())
            .any(|window| window == sentinel.as_bytes()));
    }

    #[test]
    fn d14_a_reservation_delayed_across_midnight_never_starts_transport() {
        let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
        let before: DateTime<Utc> = "2026-12-07T23:59:59Z".parse().unwrap();
        let clock = Arc::new(TestClock::new(before));
        let mut adapter = Coarena::with_transport(
            &settings,
            SecretString::new("synthetic-provider-key".into()).unwrap(),
            clock.clone(),
            Box::new(UnusedTransport),
        );
        let request = CompletionRequest {
            attempt_id: "midnight".into(),
            selected_model: MODEL.into(),
            system_instruction: "Return JSON.".into(),
            user_evidence: "Synthetic evidence.".into(),
            expected_schema: LogicalSchema {
                name: "ShortPlan".into(),
                version: 1,
            },
            max_output_tokens: 4096,
            deadline: crate::app::controller::completion_day_end(before.timestamp_millis())
                .unwrap(),
        };
        clock.advance(Duration::from_secs(2));
        let error = adapter.complete(&request).unwrap_err();
        assert_eq!(error.code, ProviderCode::DeadlineExceeded);
        assert_eq!(error.certainty, DeliveryCertainty::NotDispatched);
    }
}
