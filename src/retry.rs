//! Pure retry policy. Callers persist decisions and dispatch later; nothing sleeps here.

use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use sha2::{Digest, Sha256};

use crate::providers::{DeliveryCertainty, ProviderCategory, ProviderCode, ProviderError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    MarketGet,
    ModelPost,
    MetadataGet,
    TelegramSend,
    TelegramReceive,
    TelegramSetup,
    StorageTransaction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FailureKind {
    Transport,
    Timeout,
    Http(u16),
    RateLimit,
    DailyQuota,
    Authentication,
    UnavailableModel,
    UnsupportedCapability,
    ModelSubstituted,
    InvalidInput,
    MalformedResponse,
    RepairableCandidate,
    Filtering,
    FloodControl,
    WebhookConflict,
    StorageBusy,
    StorageFault,
    AdmissionDelay,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Failure {
    pub kind: FailureKind,
    pub certainty: DeliveryCertainty,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub retry_after: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub reset_at: Option<DateTime<Utc>>,
}

impl From<&ProviderError> for Failure {
    fn from(error: &ProviderError) -> Self {
        let kind = match error.code {
            ProviderCode::ModelSubstituted => FailureKind::ModelSubstituted,
            ProviderCode::RequestSpacing | ProviderCode::MetadataRefreshDue => {
                FailureKind::AdmissionDelay
            }
            ProviderCode::LengthFinish => FailureKind::RepairableCandidate,
            ProviderCode::BodyIncomplete => FailureKind::Transport,
            _ => match error.category {
                ProviderCategory::Transport => FailureKind::Transport,
                ProviderCategory::Timeout => FailureKind::Timeout,
                ProviderCategory::TransientService => FailureKind::Http(503),
                ProviderCategory::RateLimit => FailureKind::RateLimit,
                ProviderCategory::DailyQuota => FailureKind::DailyQuota,
                ProviderCategory::Authentication => FailureKind::Authentication,
                ProviderCategory::UnavailableModel => FailureKind::UnavailableModel,
                ProviderCategory::InvalidRequest => FailureKind::InvalidInput,
                ProviderCategory::MalformedResponse => FailureKind::MalformedResponse,
                ProviderCategory::Filtering => FailureKind::Filtering,
                ProviderCategory::UnsupportedCapability => FailureKind::UnsupportedCapability,
            },
        };
        Self {
            kind,
            certainty: error.certainty,
            retry_after: error.retry_after,
            reset_at: error.reset_at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    Transient,
    DailyQuota,
    Repair,
    Blocked,
    Permanent,
    Uncertain,
    AdmissionDelay,
}

pub fn classify(operation: Operation, failure: Failure) -> Classification {
    use Classification as C;
    use FailureKind as F;
    use Operation as O;
    if failure.kind == F::AdmissionDelay {
        return C::AdmissionDelay;
    }
    if matches!(
        failure.kind,
        F::Authentication | F::UnavailableModel | F::UnsupportedCapability | F::ModelSubstituted
    ) {
        return C::Blocked;
    }
    // A getUpdates 409 (WebhookConflict) is usually transient: a deploy
    // overlap or a brief second poller. Polling retries with bounded
    // backoff instead of blocking until restart (M3). Setup keeps
    // treating it as blocked: a configured webhook URL is an operator
    // configuration problem, not a transient overlap. Sends likewise
    // stay blocked; a 409 there is not a polling race.
    if failure.kind == F::WebhookConflict {
        return if operation == O::TelegramReceive {
            C::Transient
        } else {
            C::Blocked
        };
    }
    match operation {
        O::ModelPost => match failure.kind {
            F::DailyQuota => C::DailyQuota,
            F::RepairableCandidate => C::Repair,
            F::Transport | F::Timeout | F::RateLimit | F::Http(408 | 429 | 500..=599) => {
                C::Transient
            }
            F::Http(401..=403) => C::Blocked,
            _ => C::Permanent,
        },
        O::MarketGet => match failure.kind {
            F::Http(403 | 418 | 451) => C::Blocked,
            F::Transport | F::Timeout | F::RateLimit | F::Http(408 | 429 | 500..=599) => {
                C::Transient
            }
            _ => C::Permanent,
        },
        O::MetadataGet => match failure.kind {
            F::Transport | F::Timeout | F::RateLimit | F::Http(408 | 429 | 500..=599) => {
                C::Transient
            }
            F::Http(401..=403) => C::Blocked,
            _ => C::Permanent,
        },
        O::TelegramSend => match failure.kind {
            F::FloodControl => C::Transient,
            F::Http(400 | 401 | 403) => C::Blocked,
            F::Transport | F::Timeout if failure.certainty == DeliveryCertainty::NotDispatched => {
                C::Transient
            }
            F::Transport | F::Timeout | F::MalformedResponse | F::Http(408 | 429 | 500..=599) => {
                C::Uncertain
            }
            _ => C::Permanent,
        },
        O::TelegramReceive => match failure.kind {
            F::Http(401 | 403) => C::Blocked,
            // Raw 409 that did not arrive as WebhookConflict: same
            // transient polling race, same bounded backoff (M3).
            F::Transport
            | F::Timeout
            | F::RateLimit
            | F::FloodControl
            | F::Http(408 | 409 | 429 | 500..=599) => C::Transient,
            _ => C::Permanent,
        },
        O::TelegramSetup => match failure.kind {
            F::Http(401 | 403 | 409) => C::Blocked,
            F::Transport
            | F::Timeout
            | F::RateLimit
            | F::FloodControl
            | F::Http(408 | 429 | 500..=599) => C::Transient,
            _ => C::Permanent,
        },
        O::StorageTransaction => {
            if failure.kind == F::StorageBusy {
                C::Transient
            } else {
                C::Blocked
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RetryContext<'a> {
    pub operation_id: &'a str,
    pub now: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// Dispatched attempts include this failure and every unknown outcome.
    pub dispatched_attempts: u32,
    pub candidate_responses: u32,
    pub repairs_used: u32,
    pub request_spacing_until: Option<DateTime<Utc>>,
    pub breaker_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    RetryAt(DateTime<Utc>),
    QuotaAt(DateTime<Utc>),
    RepairAt(DateTime<Utc>),
    Expired,
    Exhausted,
    Blocked,
    Permanent,
    Uncertain,
}

pub fn decide(operation: Operation, failure: Failure, context: &RetryContext<'_>) -> RetryDecision {
    use Classification as C;
    use RetryDecision as D;
    let classification = classify(operation, failure);
    match classification {
        C::Blocked => return D::Blocked,
        C::Permanent => return D::Permanent,
        C::Uncertain => return D::Uncertain,
        _ => {}
    }
    if context.now >= context.expires_at {
        return D::Expired;
    }
    let limit = match operation {
        Operation::MarketGet
        | Operation::ModelPost
        | Operation::MetadataGet
        | Operation::TelegramSetup
        | Operation::StorageTransaction => 3,
        Operation::TelegramSend => 5,
        Operation::TelegramReceive => u32::MAX,
    };
    if context.dispatched_attempts >= limit {
        return D::Exhausted;
    }
    if operation == Operation::ModelPost && context.candidate_responses >= 2 {
        return D::Exhausted;
    }
    if classification == C::AdmissionDelay {
        return due_decision(context.now, failure, context, D::RetryAt);
    }
    if classification == C::DailyQuota {
        let reset = failure
            .reset_at
            .filter(|t| *t > context.now)
            .unwrap_or_else(|| next_daily_reset(context.now));
        return due_decision(reset, failure, context, D::QuotaAt);
    }
    if classification == C::Repair {
        if context.repairs_used >= 1 || context.candidate_responses >= 2 {
            return D::Exhausted;
        }
        return due_decision(context.now, failure, context, D::RepairAt);
    }
    let index = context.dispatched_attempts.saturating_sub(1) as usize;
    let delays: &[i64] = match operation {
        Operation::MarketGet => &[60_000, 120_000],
        Operation::ModelPost | Operation::MetadataGet => &[15_000, 45_000],
        Operation::TelegramSend if failure.kind == FailureKind::FloodControl => &[0],
        Operation::TelegramSend => &[5_000, 20_000, 60_000, 120_000],
        Operation::TelegramReceive | Operation::TelegramSetup => &[5_000, 15_000, 60_000],
        Operation::StorageTransaction => &[100, 300],
    };
    let base = delays[index.min(delays.len() - 1)];
    let delay = if operation == Operation::StorageTransaction {
        base
    } else {
        jittered_millis(base, context.operation_id, context.dispatched_attempts)
    };
    let mut due = add_millis(context.now, delay);
    if operation == Operation::TelegramSend && failure.kind == FailureKind::FloodControl {
        due = add_millis(
            failure.retry_after.unwrap_or(context.now).max(context.now),
            1_000,
        );
    }
    due_decision(due, failure, context, D::RetryAt)
}

fn due_decision(
    base: DateTime<Utc>,
    failure: Failure,
    context: &RetryContext<'_>,
    make: fn(DateTime<Utc>) -> RetryDecision,
) -> RetryDecision {
    let due = [
        failure.retry_after,
        context.request_spacing_until,
        context.breaker_until,
    ]
    .into_iter()
    .flatten()
    .fold(base.max(context.now), DateTime::max);
    if due >= context.expires_at {
        RetryDecision::Expired
    } else {
        make(due)
    }
}

fn add_millis(now: DateTime<Utc>, millis: i64) -> DateTime<Utc> {
    now.checked_add_signed(TimeDelta::milliseconds(millis))
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}

fn jittered_millis(base: i64, operation_id: &str, attempt: u32) -> i64 {
    let mut hash = Sha256::new();
    hash.update(operation_id.as_bytes());
    hash.update([0]);
    hash.update(attempt.to_be_bytes());
    let digest = hash.finalize();
    let sample = u64::from_be_bytes(
        digest[..8]
            .try_into()
            .expect("SHA-256 prefix has eight bytes"),
    );
    base + (sample % (base as u64 / 5 + 1)) as i64
}

pub fn next_daily_reset(now: DateTime<Utc>) -> DateTime<Utc> {
    now.date_naive()
        .succ_opt()
        .and_then(|day| day.and_hms_opt(0, 5, 0))
        .map(|date| date.and_utc())
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}

/// A failed metadata refresh is not immediately restarted by a new job.
pub fn metadata_refresh_after_exhaustion(
    now: DateTime<Utc>,
    server_minimum: Option<DateTime<Utc>>,
    breaker_until: Option<DateTime<Utc>>,
) -> DateTime<Utc> {
    [server_minimum, breaker_until]
        .into_iter()
        .flatten()
        .fold(add_millis(now, 120_000), DateTime::max)
}

/// HTTP delta seconds or HTTP date. A malformed minimum is never guessed.
pub fn parse_retry_after(header: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let header = header.trim();
    if !header.is_empty() && header.bytes().all(|b| b.is_ascii_digit()) {
        return now.checked_add_signed(TimeDelta::seconds(
            header
                .parse::<i64>()
                .ok()
                .filter(|v| *v <= i64::MAX / 1_000)?,
        ));
    }
    DateTime::parse_from_rfc2822(header)
        .ok()
        .map(|t| t.with_timezone(&Utc))
        .or_else(|| {
            ["%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"]
                .into_iter()
                .find_map(|format| {
                    NaiveDateTime::parse_from_str(header, format)
                        .ok()
                        .map(|t| t.and_utc())
                })
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BreakerState {
    Closed,
    Open {
        #[serde(with = "chrono::serde::ts_milliseconds")]
        until: DateTime<Utc>,
    },
    HalfOpen,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct CircuitBreaker {
    pub state: BreakerState,
    pub consecutive_transient_failures: u32,
    pub failed_probes: u32,
}
impl Default for CircuitBreaker {
    fn default() -> Self {
        Self {
            state: BreakerState::Closed,
            consecutive_transient_failures: 0,
            failed_probes: 0,
        }
    }
}
impl CircuitBreaker {
    pub fn try_acquire(&mut self, now: DateTime<Utc>) -> bool {
        match self.state {
            BreakerState::Closed => true,
            BreakerState::Open { until } if now >= until => {
                self.state = BreakerState::HalfOpen;
                true
            }
            _ => false,
        }
    }
    /// Only transient failures feed this breaker. Authentication and quotas are blockers.
    pub fn transient_failure(&mut self, now: DateTime<Utc>) {
        self.consecutive_transient_failures = self.consecutive_transient_failures.saturating_add(1);
        let minutes = match self.state {
            BreakerState::HalfOpen => {
                self.failed_probes = self.failed_probes.saturating_add(1);
                if self.failed_probes == 1 {
                    10
                } else {
                    30
                }
            }
            BreakerState::Closed if self.consecutive_transient_failures >= 3 => 5,
            _ => return,
        };
        self.state = BreakerState::Open {
            until: add_millis(now, minutes * 60_000),
        };
    }
    pub fn success(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ServiceState {
    pub breaker: CircuitBreaker,
    pub metadata_breaker: CircuitBreaker,
    pub blocker: Option<String>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub blocked_until: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub not_before: Option<DateTime<Utc>>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Services {
    pub schema_version: u32,
    pub market: ServiceState,
    pub provider: ServiceState,
}
impl Default for Services {
    fn default() -> Self {
        Self {
            schema_version: 1,
            market: ServiceState::default(),
            provider: ServiceState::default(),
        }
    }
}
/// Blocker recorded when persisted `breakers_json` cannot be parsed.
/// Distinct from `daily_quota`: quota state is unknown, so every
/// service fails closed as blocked until a recorded outcome (the
/// metadata diagnostic path for the provider) or an operator repair
/// replaces the corrupt record. It is never silently cleared: the
/// `service_outcome` audit event carries this blocker in its
/// before-state, and health surfaces it as an active blocker.
pub const BREAKERS_CORRUPT_BLOCKER: &str = "breakers_corrupt_quota_unknown";

impl Services {
    /// Fail-closed state for a corrupt persisted record: both
    /// services blocked with no expiry, so a daily-quota blocker
    /// that may have been inside the corrupt record is never
    /// silently dropped.
    pub fn corrupt_blocked() -> Self {
        let blocked = || ServiceState {
            blocker: Some(BREAKERS_CORRUPT_BLOCKER.into()),
            ..ServiceState::default()
        };
        Self {
            schema_version: 1,
            market: blocked(),
            provider: blocked(),
        }
    }
    /// Parse persisted `breakers_json`. Only the exact initial
    /// schema-only payload `{"schema_version":1}` is the empty state;
    /// the only other valid shape is the full record production
    /// writes (schema_version 1 plus both services, each with every
    /// field). Unknown version, unexpected, or missing fields are
    /// corrupt and fail closed instead of dropping a quota/billing
    /// blocker or erroring every caller into a crash loop (W2).
    pub fn parse_persisted(raw: &str) -> Self {
        Self::parse_persisted_checked(raw).unwrap_or_else(Self::corrupt_blocked)
    }
    /// `Some` only for a valid persisted shape (exact schema-only or
    /// the full production record); `None` is corrupt. Recovery uses
    /// this to persist+audit the corrupt_blocked replacement.
    pub(crate) fn parse_persisted_checked(raw: &str) -> Option<Self> {
        // A3: duplicate keys at any level are corrupt. Value dedups
        // last-wins, so {"schema_version":999,"schema_version":1}
        // would otherwise read as the empty state and a duplicated
        // provider object could hide a blocker behind a clean copy.
        if crate::json_guard::has_duplicate_or_unscannable(raw.as_bytes()) {
            return None;
        }
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let object = value.as_object()?;
        if object.len() == 1 {
            return (object
                .get("schema_version")
                .and_then(serde_json::Value::as_u64)
                == Some(1))
            .then(Self::default);
        }
        if !keys_exact(&value, &["schema_version", "market", "provider"])
            || value["schema_version"].as_u64() != Some(1)
            || !valid_service(&value["market"])
            || !valid_service(&value["provider"])
        {
            return None;
        }
        serde_json::from_value(value).ok()
    }
    pub fn service(&mut self, operation: Operation) -> &mut ServiceState {
        if operation == Operation::MarketGet {
            &mut self.market
        } else {
            &mut self.provider
        }
    }
}

/// Exact key set: no missing, no unexpected fields (W2). Serde alone
/// would default missing `ServiceState` fields and ignore extras.
fn keys_exact(value: &serde_json::Value, expected: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == expected.len() && expected.iter().all(|key| object.contains_key(*key))
    })
}
fn valid_breaker(value: &serde_json::Value) -> bool {
    if !keys_exact(
        value,
        &["state", "consecutive_transient_failures", "failed_probes"],
    ) {
        return false;
    }
    let counter = |field: &str| {
        value[field]
            .as_u64()
            .is_some_and(|count| count <= u64::from(u32::MAX))
    };
    let state = &value["state"];
    let state_ok = match state.as_str() {
        Some("Closed" | "HalfOpen") => true,
        _ => {
            keys_exact(state, &["Open"])
                && keys_exact(&state["Open"], &["until"])
                && state["Open"]["until"].as_i64().is_some()
        }
    };
    state_ok && counter("consecutive_transient_failures") && counter("failed_probes")
}
fn valid_service(value: &serde_json::Value) -> bool {
    if !keys_exact(
        value,
        &[
            "breaker",
            "metadata_breaker",
            "blocker",
            "blocked_until",
            "not_before",
        ],
    ) {
        return false;
    }
    let blocker_ok = value["blocker"].is_null()
        || value["blocker"]
            .as_str()
            .is_some_and(|blocker| !blocker.is_empty());
    let instant_ok = |field: &str| value[field].is_null() || value[field].as_i64().is_some();
    // A3: blocked_until without a blocker is inconsistent — an expiry
    // for a block that does not exist means the record was tampered
    // with or half-written; production only sets the pair together
    // (a blocker with no expiry is the legitimate no-expiry block).
    let pair_ok = value["blocked_until"].is_null() || !value["blocker"].is_null();
    valid_breaker(&value["breaker"])
        && valid_breaker(&value["metadata_breaker"])
        && blocker_ok
        && pair_ok
        && instant_ok("blocked_until")
        && instant_ok("not_before")
}
impl crate::storage::sqlite::Store {
    pub fn services(&self) -> Result<Services, crate::storage::sqlite::StoreError> {
        let raw: String =
            self.connection
                .query_row("SELECT breakers_json FROM service_state", [], |r| r.get(0))?;
        // Corrupt persisted state fails closed (blocked,
        // quota-unknown) instead of erroring into a crash loop.
        Ok(Services::parse_persisted(&raw))
    }
    /// The intent, daily reservation, spacing and half-open probe reservation commit together.
    pub fn reserve_operation(
        &mut self,
        job: Option<&crate::storage::repository::Job>,
        operation: Operation,
        request: serde_json::Value,
        now: i64,
        daily_cap: u32,
        model_spacing: i64,
    ) -> Result<i64, crate::storage::sqlite::StoreError> {
        use crate::storage::{
            repository::utc,
            sqlite::{counter, StoreError},
        };
        use rusqlite::params;
        let mut services = self.services()?;
        let service = services.service(operation);
        if service
            .not_before
            .is_some_and(|at| at.timestamp_millis() > now)
        {
            return Err(StoreError::Blocked);
        }
        if service.blocker.is_some() {
            let diagnostic = operation == Operation::MetadataGet
                && service.blocker.as_deref() != Some("daily_quota");
            if service
                .blocked_until
                .is_some_and(|due| utc(now).is_ok_and(|n| n >= due))
            {
                service.blocker = None;
                service.blocked_until = None;
            } else if !diagnostic {
                return Err(StoreError::Blocked);
            }
        }
        let breaker = if operation == Operation::MetadataGet {
            &mut service.metadata_breaker
        } else {
            &mut service.breaker
        };
        if !breaker.try_acquire(utc(now)?) {
            return Err(StoreError::Blocked);
        }
        let kind = match operation {
            Operation::MarketGet => "market",
            Operation::ModelPost => "model",
            Operation::MetadataGet => "metadata",
            _ => return Err(StoreError::Input),
        };
        let request_json =
            serde_json::to_string(&serde_json::json!({"schema_version":1,"request":request}))?;
        let hash = crate::domain::ids::content_hash(request_json.as_bytes());
        let services = serde_json::to_string(&services)?;
        let day = utc(now)?.format("%Y-%m-%d").to_string();
        let metadata: String =
            self.connection
                .query_row("SELECT metadata_json FROM service_state", [], |r| r.get(0))?;
        let metadata: serde_json::Value = serde_json::from_str(&metadata)?;
        let live_spacing = metadata["metadata"]["quota"]["requests_per_minute"]
            .as_u64()
            .filter(|rate| *rate > 0)
            .map_or(0, |rate| (60_u64.div_ceil(rate) * 1000) as i64);
        let model_spacing = model_spacing.max(live_spacing);
        self.write(now,"operation_started",job.map(|j|j.id),serde_json::json!({"operation":kind}),|tx|{
            let (paused,clock,last_market,last_model,last_metadata):(bool,bool,Option<i64>,Option<i64>,Option<i64>)=tx.query_row("SELECT generation_paused,clock_blocked,last_market_start,last_model_start,last_metadata_start FROM service_state",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
            if paused&&operation!=Operation::MetadataGet||clock {return Err(StoreError::Blocked);}
            let (last,spacing)=match operation {Operation::MarketGet=>(last_market,60000),Operation::ModelPost=>(last_model,model_spacing.max(6000)),_=>(last_metadata,10000)};
            if last.is_some_and(|last|now<last.saturating_add(spacing)) {return Err(StoreError::Blocked);}
            if let Some(job)=job {
                if now>=job.expires||job.attempts>=3&&operation==Operation::ModelPost||job.market_attempts>=3&&operation==Operation::MarketGet||operation==Operation::ModelPost&&job.candidates>=2 {return Err(StoreError::Blocked);}
                let version:i64=tx.query_row("SELECT state_version FROM jobs WHERE id=?1",[job.id],|r|r.get(0))?;
                if version!=job.version {return Err(StoreError::Conflict);}
            }
            if operation==Operation::ModelPost {
                let count:i64=tx.query_row("SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",[&day],|r|r.get(0))?;
                let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM attempts WHERE operation='model' AND outcome='in_flight')",[],|r|r.get(0))?;
                if count>=i64::from(daily_cap.min(8))||active {return Err(StoreError::Blocked);}
                counter(tx,"x_alpha_model_reservations_total","",1)?;
            }
            let expected=job.map_or(1,|j|j.version+1);
            tx.execute("INSERT INTO attempts(operation,job_id,expected_version,request_hash,request_json,started_at,utc_day) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![kind,job.map(|j|j.id),expected,hash,request_json,now,day])?;let attempt=tx.last_insert_rowid();
            if operation==Operation::ModelPost {
                let mut persisted:serde_json::Value=serde_json::from_str(&request_json)?;
                persisted["request"]["attempt_id"]=serde_json::Value::String(attempt.to_string());
                let persisted=serde_json::to_string(&persisted)?;
                tx.execute("UPDATE attempts SET request_json=?1,request_hash=?2 WHERE id=?3",params![persisted,crate::domain::ids::content_hash(persisted.as_bytes()),attempt])?;
                crate::storage::sqlite::event(tx,now,"request_persisted",job.map(|j|j.id),&serde_json::json!({"attempt":attempt,"request_hash":crate::domain::ids::content_hash(persisted.as_bytes())}))?;
                if let Some(job)=job {if job.stage=="repair_queued" && job.repairs==0 {tx.execute("UPDATE jobs SET repairs_used=1,context_json=json_set(context_json,'$.repair_attempt',?1) WHERE id=?2",params![job.attempt,job.id])?;}}
            }
            if let Some(job)=job {tx.execute("UPDATE jobs SET stage=?1,current_attempt=?2,state_version=?3,attempts_used=attempts_used+?4,market_attempts=market_attempts+?5 WHERE id=?6",params![if operation==Operation::ModelPost{"generating"}else{"fetching"},attempt,expected,operation==Operation::ModelPost,operation==Operation::MarketGet,job.id])?;}
            let column=match operation {Operation::MarketGet=>"last_market_start",Operation::ModelPost=>"last_model_start",_=>"last_metadata_start"};
            tx.execute(&format!("UPDATE service_state SET {column}=?1,breakers_json=?2"),params![now,services])?;
            Ok(attempt)
        })
    }
    pub fn service_outcome(
        &mut self,
        operation: Operation,
        failure: Option<Failure>,
        now: i64,
    ) -> Result<(), crate::storage::sqlite::StoreError> {
        let mut services = self.services()?;
        let service = services.service(operation);
        let before = serde_json::to_value(&*service)?;
        if let Some(failure) = failure {
            service.not_before = service
                .not_before
                .into_iter()
                .chain(failure.retry_after)
                .max();
            match classify(operation, failure) {
                Classification::Transient => {
                    let breaker = if operation == Operation::MetadataGet {
                        &mut service.metadata_breaker
                    } else {
                        &mut service.breaker
                    };
                    breaker.transient_failure(crate::storage::repository::utc(now)?);
                }
                Classification::Blocked => {
                    service.blocker = Some(format!("{:?}", failure.kind));
                    service.blocked_until = None;
                }
                Classification::DailyQuota => {
                    service.blocker = Some("daily_quota".into());
                    service.blocked_until = Some(
                        failure
                            .reset_at
                            .into_iter()
                            .chain(failure.retry_after)
                            .max()
                            .filter(|t| t.timestamp_millis() > now)
                            .unwrap_or(next_daily_reset(crate::storage::repository::utc(now)?)),
                    );
                }
                _ => {}
            }
        } else {
            if operation == Operation::MetadataGet {
                service.metadata_breaker.success();
                service.blocker = None;
                service.blocked_until = None;
            } else {
                service.breaker.success();
            }
        }
        let after = serde_json::to_value(&*service)?;
        self.write(now,"service_outcome",None,serde_json::json!({"service":if operation==Operation::MarketGet{"market"}else{"provider"},"before":before,"after":after}),|tx|{tx.execute("UPDATE service_state SET breakers_json=?1",[serde_json::to_string(&services)?])?;Ok(())})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn d02_live_spacing_blocks_before_daily_reservation() {
        use crate::storage::sqlite::{Store, StoreError};
        let root = tempfile::tempdir().unwrap();
        let now = now().timestamp_millis();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        store.read().execute("UPDATE service_state SET metadata_json=?1", [serde_json::json!({"schema_version":1,"metadata":{"quota":{"requests_per_minute":1}}}).to_string()]).unwrap();
        let first = store
            .reserve_operation(
                None,
                Operation::ModelPost,
                serde_json::json!({}),
                now,
                8,
                6000,
            )
            .unwrap();
        store
            .read()
            .execute(
                "UPDATE attempts SET outcome='complete' WHERE id=?1",
                [first],
            )
            .unwrap();
        assert!(matches!(
            store.reserve_operation(
                None,
                Operation::ModelPost,
                serde_json::json!({}),
                now + 6000,
                8,
                6000
            ),
            Err(StoreError::Blocked)
        ));
        let count: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='model'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        assert!(store
            .reserve_operation(
                None,
                Operation::ModelPost,
                serde_json::json!({}),
                now + 60_000,
                8,
                6000
            )
            .is_ok());
    }
    #[test]
    fn d15_metadata_success_preserves_the_completion_breaker_across_restart() {
        use crate::storage::sqlite::Store;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        let at = now().timestamp_millis();
        let mut store = Store::open(&path, at).unwrap();
        for index in 0..3 {
            store
                .service_outcome(
                    Operation::ModelPost,
                    Some(failure(FailureKind::Transport)),
                    at + index * 60_000,
                )
                .unwrap();
        }
        let open = store.services().unwrap().provider.breaker;
        assert!(matches!(open.state, BreakerState::Open { .. }));
        drop(store);
        let mut store = Store::open(&path, at + 420_000).unwrap();
        let metadata = store
            .reserve_operation(
                None,
                Operation::MetadataGet,
                serde_json::json!({}),
                at + 420_000,
                8,
                6000,
            )
            .unwrap();
        store
            .service_outcome(Operation::MetadataGet, None, at + 420_000)
            .unwrap();
        let after_metadata = store.services().unwrap().provider.breaker;
        assert_eq!(after_metadata.state, open.state);
        assert_eq!(after_metadata.consecutive_transient_failures, 3);
        store
            .read()
            .execute(
                "UPDATE attempts SET outcome='complete' WHERE id=?1",
                [metadata],
            )
            .unwrap();
        store
            .reserve_operation(
                None,
                Operation::ModelPost,
                serde_json::json!({}),
                at + 420_000,
                8,
                6000,
            )
            .unwrap();
        store
            .service_outcome(
                Operation::ModelPost,
                Some(failure(FailureKind::Transport)),
                at + 420_000,
            )
            .unwrap();
        assert_eq!(
            store.services().unwrap().provider.breaker.state,
            BreakerState::Open {
                until: now() + TimeDelta::milliseconds(420_000 + 600_000)
            }
        );
        store
            .service_outcome(Operation::ModelPost, None, at + 1_100_000)
            .unwrap();
        assert_eq!(
            store.services().unwrap().provider.breaker.state,
            BreakerState::Closed
        );
    }
    fn now() -> DateTime<Utc> {
        "2026-12-07T23:00:00Z".parse().unwrap()
    }
    fn failure(kind: FailureKind) -> Failure {
        Failure {
            kind,
            certainty: DeliveryCertainty::OutcomeUnknown,
            retry_after: None,
            reset_at: None,
        }
    }
    fn context() -> RetryContext<'static> {
        RetryContext {
            operation_id: "persisted-operation-17",
            now: now(),
            expires_at: now() + TimeDelta::hours(6),
            dispatched_attempts: 1,
            candidate_responses: 0,
            repairs_used: 0,
            request_spacing_until: None,
            breaker_until: None,
        }
    }

    #[test]
    fn server_minimum_spacing_and_breaker_are_never_shortened() {
        let mut c = context();
        c.request_spacing_until = Some(now() + TimeDelta::seconds(70));
        c.breaker_until = Some(now() + TimeDelta::minutes(5));
        let mut f = failure(FailureKind::RateLimit);
        f.retry_after = Some(now() + TimeDelta::minutes(9));
        assert_eq!(
            decide(Operation::ModelPost, f, &c),
            RetryDecision::RetryAt(f.retry_after.unwrap())
        );
        c.expires_at = f.retry_after.unwrap();
        assert_eq!(decide(Operation::ModelPost, f, &c), RetryDecision::Expired);
    }
    #[test]
    fn deterministic_backoff_obeys_each_attempt_bound() {
        for (operation, bases, limit) in [
            (Operation::MarketGet, vec![60, 120], 3),
            (Operation::ModelPost, vec![15, 45], 3),
            (Operation::MetadataGet, vec![15, 45], 3),
            (Operation::TelegramSend, vec![5, 20, 60, 120], 5),
        ] {
            let mut c = context();
            let mut f = failure(FailureKind::Transport);
            f.certainty = DeliveryCertainty::NotDispatched;
            for (i, seconds) in bases.into_iter().enumerate() {
                c.dispatched_attempts = i as u32 + 1;
                let result = decide(operation, f, &c);
                assert_eq!(result, decide(operation, f, &c));
                let RetryDecision::RetryAt(due) = result else {
                    panic!("expected retry")
                };
                let millis = (due - now()).num_milliseconds();
                assert!((seconds * 1_000..=seconds * 1_200).contains(&millis));
            }
            c.dispatched_attempts = limit;
            assert_eq!(decide(operation, f, &c), RetryDecision::Exhausted);
        }
    }
    #[test]
    fn quota_reset_and_repair_share_the_total_post_bound() {
        let mut c = context();
        let quota = failure(FailureKind::DailyQuota);
        assert_eq!(
            decide(Operation::ModelPost, quota, &c),
            RetryDecision::QuotaAt("2026-12-08T00:05:00Z".parse().unwrap())
        );
        c.expires_at = now() + TimeDelta::minutes(30);
        assert_eq!(
            decide(Operation::ModelPost, quota, &c),
            RetryDecision::Expired
        );
        let repair = failure(FailureKind::RepairableCandidate);
        assert_eq!(
            decide(Operation::ModelPost, repair, &c),
            RetryDecision::RepairAt(now())
        );
        c.candidate_responses = 2;
        assert_eq!(
            decide(Operation::ModelPost, repair, &c),
            RetryDecision::Exhausted
        );
        c.candidate_responses = 1;
        c.repairs_used = 1;
        assert_eq!(
            decide(Operation::ModelPost, repair, &c),
            RetryDecision::Exhausted
        );
        c.repairs_used = 0;
        c.dispatched_attempts = 3;
        assert_eq!(
            decide(Operation::ModelPost, repair, &c),
            RetryDecision::Exhausted
        );
    }
    #[test]
    fn admission_delays_and_transport_retries_cannot_bypass_model_caps() {
        let mut c = context();
        let mut f = failure(FailureKind::AdmissionDelay);
        f.retry_after = Some(now() + TimeDelta::seconds(6));
        assert_eq!(
            decide(Operation::ModelPost, f, &c),
            RetryDecision::RetryAt(f.retry_after.unwrap())
        );
        c.dispatched_attempts = 3;
        assert_eq!(
            decide(Operation::ModelPost, f, &c),
            RetryDecision::Exhausted
        );
        c.dispatched_attempts = 2;
        c.candidate_responses = 2;
        for kind in [
            FailureKind::Transport,
            FailureKind::RepairableCandidate,
            FailureKind::AdmissionDelay,
            FailureKind::DailyQuota,
        ] {
            assert_eq!(
                decide(Operation::ModelPost, failure(kind), &c),
                RetryDecision::Exhausted
            );
        }
        c.candidate_responses = 1;
        c.repairs_used = 1;
        assert!(matches!(
            decide(Operation::ModelPost, failure(FailureKind::Transport), &c),
            RetryDecision::RetryAt(_)
        ));
    }
    #[test]
    fn provider_errors_map_to_policy_without_external_text() {
        for (category, code, expected) in [
            (
                ProviderCategory::Timeout,
                ProviderCode::Timeout,
                Classification::Transient,
            ),
            (
                ProviderCategory::Transport,
                ProviderCode::BodyIncomplete,
                Classification::Transient,
            ),
            (
                ProviderCategory::RateLimit,
                ProviderCode::RateLimited,
                Classification::Transient,
            ),
            (
                ProviderCategory::DailyQuota,
                ProviderCode::DailyQuota,
                Classification::DailyQuota,
            ),
            (
                ProviderCategory::UnavailableModel,
                ProviderCode::ModelSubstituted,
                Classification::Blocked,
            ),
            (
                ProviderCategory::MalformedResponse,
                ProviderCode::LengthFinish,
                Classification::Repair,
            ),
            (
                ProviderCategory::MalformedResponse,
                ProviderCode::NullContent,
                Classification::Permanent,
            ),
            (
                ProviderCategory::InvalidRequest,
                ProviderCode::ContextLimit,
                Classification::Permanent,
            ),
        ] {
            let mut error = ProviderError::new(category, code, DeliveryCertainty::ResponseReceived);
            error.retry_after = Some(now() + TimeDelta::seconds(60));
            error.reset_at = Some(now() + TimeDelta::hours(1));
            let f = Failure::from(&error);
            assert_eq!(classify(Operation::ModelPost, f), expected);
            assert_eq!(f.retry_after, error.retry_after);
            assert_eq!(f.reset_at, error.reset_at);
            assert_eq!(f.certainty, DeliveryCertainty::ResponseReceived);
        }
    }
    #[test]
    fn ambiguous_send_never_retries_and_flood_control_gets_one_second() {
        let c = context();
        for kind in [
            FailureKind::Timeout,
            FailureKind::Transport,
            FailureKind::MalformedResponse,
            FailureKind::Http(408),
            FailureKind::Http(429),
            FailureKind::Http(503),
        ] {
            assert_eq!(
                decide(Operation::TelegramSend, failure(kind), &c),
                RetryDecision::Uncertain
            );
        }
        let mut f = failure(FailureKind::FloodControl);
        f.retry_after = Some(now() + TimeDelta::seconds(35));
        assert_eq!(
            decide(Operation::TelegramSend, f, &c),
            RetryDecision::RetryAt(now() + TimeDelta::seconds(36))
        );
        for kind in [
            FailureKind::Http(401),
            FailureKind::Http(403),
            FailureKind::ModelSubstituted,
            FailureKind::UnavailableModel,
        ] {
            assert_eq!(
                classify(Operation::ModelPost, failure(kind)),
                Classification::Blocked
            );
        }
        assert_eq!(
            classify(Operation::MarketGet, failure(FailureKind::Http(418))),
            Classification::Blocked
        );
    }
    #[test]
    fn safe_reads_and_local_transactions_use_their_own_backoff() {
        let mut c = context();
        c.dispatched_attempts = 50;
        let RetryDecision::RetryAt(due) = decide(
            Operation::TelegramReceive,
            failure(FailureKind::Timeout),
            &c,
        ) else {
            panic!("read should retry")
        };
        assert!((60_000..=72_000).contains(&(due - now()).num_milliseconds()));
        for (attempt, millis) in [(1, 100), (2, 300)] {
            c.dispatched_attempts = attempt;
            assert_eq!(
                decide(
                    Operation::StorageTransaction,
                    failure(FailureKind::StorageBusy),
                    &c
                ),
                RetryDecision::RetryAt(now() + TimeDelta::milliseconds(millis))
            );
        }
        assert_eq!(
            classify(
                Operation::StorageTransaction,
                failure(FailureKind::StorageFault)
            ),
            Classification::Blocked
        );
        assert_eq!(
            metadata_refresh_after_exhaustion(now(), None, None),
            now() + TimeDelta::seconds(120)
        );
    }
    #[test]
    fn getupdates_409_retries_with_bounded_backoff_not_permanent_block() {
        // M3: a transient getUpdates 409 (deploy overlap / brief second
        // poller) must retry, never classify Blocked, at any attempt
        // count; the delay stays capped at the last backoff step.
        for kind in [FailureKind::WebhookConflict, FailureKind::Http(409)] {
            assert_eq!(
                classify(Operation::TelegramReceive, failure(kind)),
                Classification::Transient
            );
            for attempts in [1, 2, 3, 50] {
                let mut c = context();
                c.dispatched_attempts = attempts;
                let RetryDecision::RetryAt(due) =
                    decide(Operation::TelegramReceive, failure(kind), &c)
                else {
                    panic!("409 poll failure must schedule a retry, attempts={attempts}")
                };
                let millis = (due - now()).num_milliseconds();
                assert!(
                    (5_000..=72_000).contains(&millis),
                    "attempts={attempts} delay={millis}"
                );
            }
        }
        // Setup/send 409s are configuration problems, still blocked.
        for operation in [Operation::TelegramSetup, Operation::TelegramSend] {
            assert_eq!(
                classify(operation, failure(FailureKind::WebhookConflict)),
                Classification::Blocked
            );
            assert_eq!(
                decide(operation, failure(FailureKind::WebhookConflict), &context()),
                RetryDecision::Blocked
            );
        }
    }
    #[test]
    fn parses_delta_and_http_date_without_overflow() {
        assert_eq!(
            parse_retry_after("120", now()),
            Some(now() + TimeDelta::seconds(120))
        );
        assert_eq!(parse_retry_after("0", now()), Some(now()));
        assert_eq!(
            parse_retry_after("Mon, 07 Dec 2026 23:02:00 GMT", now()),
            Some(now() + TimeDelta::seconds(120))
        );
        for bad in [
            "",
            "-1",
            "+1",
            "1.2",
            "tomorrow",
            "9223372036854775807",
            "999999999999999999999999999999",
        ] {
            assert!(parse_retry_after(bad, now()).is_none());
        }
        assert_eq!(
            parse_retry_after("Sunday, 06-Nov-94 08:49:37 GMT", now()),
            Some("1994-11-06T08:49:37Z".parse().unwrap())
        );
        assert_eq!(
            parse_retry_after("Sun Nov  6 08:49:37 1994", now()),
            Some("1994-11-06T08:49:37Z".parse().unwrap())
        );
    }
    #[test]
    fn breaker_allows_one_probe_and_escalates_to_thirty_minutes() {
        let mut breaker = CircuitBreaker::default();
        for _ in 0..3 {
            breaker.transient_failure(now());
        }
        let mut due = now() + TimeDelta::minutes(5);
        assert_eq!(breaker.state, BreakerState::Open { until: due });
        assert!(!breaker.try_acquire(now()));
        for minutes in [10, 30, 30, 30] {
            assert!(breaker.try_acquire(due));
            assert!(!breaker.try_acquire(due));
            breaker.transient_failure(due);
            due += TimeDelta::minutes(minutes);
            assert_eq!(breaker.state, BreakerState::Open { until: due });
        }
        assert!(breaker.try_acquire(due));
        breaker.success();
        assert_eq!(breaker.state, BreakerState::Closed);
    }
    #[test]
    fn corrupt_breakers_fail_closed_never_cleared() {
        // Schema-only initial payload is the empty state.
        let empty = Services::parse_persisted("{\"schema_version\":1}");
        assert!(empty.market.blocker.is_none() && empty.provider.blocker.is_none());
        for raw in [
            "not json",
            "[]",
            "{\"market\":{\"blocker\":123}}",
            "{\"schema_version\":1,\"market\":null,\"provider\":null}",
        ] {
            let services = Services::parse_persisted(raw);
            assert_eq!(
                services.market.blocker.as_deref(),
                Some(BREAKERS_CORRUPT_BLOCKER),
                "{raw}"
            );
            assert_eq!(
                services.provider.blocker.as_deref(),
                Some(BREAKERS_CORRUPT_BLOCKER),
                "{raw}"
            );
            assert!(services.market.blocked_until.is_none());
            assert!(services.provider.blocked_until.is_none());
        }
        // A recorded daily-quota blocker round-trips untouched.
        let mut quota = Services::default();
        quota.provider.blocker = Some("daily_quota".into());
        let parsed = Services::parse_persisted(&serde_json::to_string(&quota).unwrap());
        assert_eq!(parsed.provider.blocker.as_deref(), Some("daily_quota"));
    }
    #[test]
    fn w2_parse_persisted_only_exact_schema_only_defaults() {
        // W2: fail-open shapes dropped quota/billing blockers. Only
        // the exact schema-only payload defaults; unknown version,
        // unexpected, or missing fields are corrupt (fail closed).
        let full = || serde_json::to_value(Services::default()).unwrap();
        let corrupt = |value: serde_json::Value, label: &str| {
            let services = Services::parse_persisted(&value.to_string());
            assert_eq!(
                services.market.blocker.as_deref(),
                Some(BREAKERS_CORRUPT_BLOCKER),
                "{label}: {value}"
            );
            assert_eq!(
                services.provider.blocker.as_deref(),
                Some(BREAKERS_CORRUPT_BLOCKER),
                "{label}: {value}"
            );
        };
        // Missing market: provider blocker must not vanish into default.
        let mut value = full();
        value.as_object_mut().unwrap().remove("market");
        value["provider"]["blocker"] = serde_json::json!("daily_quota");
        corrupt(value, "missing market");
        // Missing provider.
        let mut value = full();
        value.as_object_mut().unwrap().remove("provider");
        corrupt(value, "missing provider");
        // Unknown / wrong-typed version, full shape otherwise.
        for version in [
            serde_json::json!(999),
            serde_json::json!(0),
            serde_json::json!("1"),
            serde_json::json!(1.0),
            serde_json::json!(null),
        ] {
            let mut value = full();
            value["schema_version"] = version;
            corrupt(value, "unknown version");
        }
        // Schema-only with a wrong version or extra field.
        corrupt(
            serde_json::json!({"schema_version": 999}),
            "schema-only 999",
        );
        corrupt(
            serde_json::json!({"schema_version": 1, "extra": true}),
            "schema-only extra",
        );
        corrupt(serde_json::json!({}), "empty object");
        corrupt(serde_json::json!({"foo": 1}), "single unknown key");
        // Unexpected top-level / service / breaker fields.
        let mut value = full();
        value["extra"] = serde_json::json!(true);
        corrupt(value, "extra top-level");
        let mut value = full();
        value["provider"]["extra"] = serde_json::json!(true);
        corrupt(value, "extra service field");
        let mut value = full();
        value["market"]["breaker"]["extra"] = serde_json::json!(true);
        corrupt(value, "extra breaker field");
        // Missing service / breaker fields production always writes.
        let mut value = full();
        value["provider"]
            .as_object_mut()
            .unwrap()
            .remove("not_before");
        corrupt(value, "missing not_before");
        let mut value = full();
        value["market"]["metadata_breaker"]
            .as_object_mut()
            .unwrap()
            .remove("failed_probes");
        corrupt(value, "missing failed_probes");
        let mut value = full();
        value["provider"].as_object_mut().unwrap().remove("blocker");
        corrupt(value, "missing blocker");
        // Controls: exact schema-only defaults; the full production
        // shape (incl. Open/HalfOpen, blocker, timestamps) round-trips.
        let empty = Services::parse_persisted("{\"schema_version\":1}");
        assert!(empty.market.blocker.is_none() && empty.provider.blocker.is_none());
        let mut services = Services::default();
        services.provider.blocker = Some("daily_quota".into());
        services.provider.blocked_until =
            Some("2026-12-17T00:00:00Z".parse::<DateTime<Utc>>().unwrap());
        services.market.breaker.state = BreakerState::HalfOpen;
        services.provider.breaker.state = BreakerState::Open {
            until: "2026-12-16T04:00:00Z".parse::<DateTime<Utc>>().unwrap(),
        };
        services.provider.not_before =
            Some("2026-12-16T03:30:00Z".parse::<DateTime<Utc>>().unwrap());
        let parsed = Services::parse_persisted(&serde_json::to_string(&services).unwrap());
        assert_eq!(parsed.provider.blocker.as_deref(), Some("daily_quota"));
        assert_eq!(
            parsed.provider.blocked_until,
            services.provider.blocked_until
        );
        assert_eq!(parsed.market.breaker.state, BreakerState::HalfOpen);
        assert_eq!(
            parsed.provider.breaker.state,
            services.provider.breaker.state
        );
        assert_eq!(parsed.provider.not_before, services.provider.not_before);
        assert_eq!(parsed.schema_version, 1);
    }

    #[test]
    fn a3_duplicate_keys_and_inconsistent_blocked_until_are_corrupt() {
        // A3: duplicate keys at any level bypassed exact-shape
        // validation through Value dedup; blocked_until without a
        // blocker is an inconsistent pair. Both fail closed.
        let full = serde_json::to_string(&Services::default()).unwrap();
        let mut quota = Services::default();
        quota.provider.blocker = Some("daily_quota".into());
        let quota_raw = serde_json::to_string(&quota).unwrap();
        let cases = [
            // Duplicate schema_version: last-wins read as empty state.
            "{\"schema_version\":999,\"schema_version\":1}".to_string(),
            // Duplicate provider: clean copy hides the quota blocker.
            format!(
                "{{\"schema_version\":1,\"market\":{},\"provider\":{},\"provider\":{}}}",
                serde_json::to_string(&Services::default().market).unwrap(),
                serde_json::to_string(&quota.provider).unwrap(),
                serde_json::to_string(&Services::default().provider).unwrap(),
            ),
            // Duplicate nested field inside a service.
            full.replacen(
                "\"blocker\":null",
                "\"blocker\":\"daily_quota\",\"blocker\":null",
                1,
            ),
            // Escaped duplicate key.
            "{\"schema_version\":1,\"\\u0073chema_version\":1}".to_string(),
        ];
        for raw in cases {
            assert!(
                Services::parse_persisted_checked(&raw).is_none(),
                "duplicate keys must be corrupt: {raw}"
            );
            let services = Services::parse_persisted(&raw);
            assert_eq!(
                services.provider.blocker.as_deref(),
                Some(BREAKERS_CORRUPT_BLOCKER),
                "{raw}"
            );
        }
        // blocked_until with blocker null: inconsistent pair.
        let mut value = serde_json::to_value(Services::default()).unwrap();
        value["provider"]["blocked_until"] = serde_json::json!(1_797_390_000_000i64);
        assert!(Services::parse_persisted_checked(&value.to_string()).is_none());
        // Controls: the consistent pairs round-trip (blocker with
        // expiry, blocker without expiry, neither).
        let mut paired = Services::default();
        paired.provider.blocker = Some("daily_quota".into());
        paired.provider.blocked_until =
            Some(chrono::DateTime::from_timestamp_millis(1_797_390_000_000).unwrap());
        let raw = serde_json::to_string(&paired).unwrap();
        assert_eq!(
            Services::parse_persisted(&raw).provider.blocker.as_deref(),
            Some("daily_quota")
        );
        assert!(Services::parse_persisted_checked(&quota_raw).is_some());
        assert!(Services::parse_persisted_checked(&full).is_some());
    }
}
