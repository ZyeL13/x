//! Persistence boundary for editorial records. The storage phase implements it durably.
use super::primitives::provenance::SourceSegment;
use crate::{
    clock::Clock,
    domain::{
        draft::{AutomatedState, ReviewChecklist, ValidationReport},
        evidence::Lane,
    },
    providers::{
        CompletionRequest, CompletionResponse, FinishCategory, ModelProvider, ProviderCode,
        ProviderError,
    },
};
use chrono::{DateTime, TimeDelta, Utc};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct JobRequest {
    pub id: String,
    pub expected_version: u32,
    pub selected_model: String,
    pub expires_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Default)]
pub struct AdmissionState {
    pub unstarted_jobs: usize,
    pub undecided_drafts: usize,
}

/// The caller owns installation-wide reservations. This phase uses an in-memory budget.
#[derive(Debug, Clone)]
pub struct ModelBudget {
    pub posts_today: u32,
    pub daily_limit: u32,
    pub last_start: Option<Duration>,
    pub spacing: Duration,
}
impl Default for ModelBudget {
    fn default() -> Self {
        Self {
            posts_today: 0,
            daily_limit: 8,
            last_start: None,
            spacing: Duration::from_secs(6),
        }
    }
}
impl ModelBudget {
    pub fn ready(&self, clock: &dyn Clock) -> Result<(), String> {
        if self.daily_limit == 0 || self.daily_limit > 8 || self.posts_today >= self.daily_limit {
            return Err("DAILY_QUOTA_EXHAUSTED: completion reservation unavailable.".into());
        }
        if self.spacing < Duration::from_secs(6) {
            return Err("REQUEST_SPACING: spacing must be at least six seconds.".into());
        }
        if self.last_start.is_some_and(|last| {
            clock
                .monotonic()
                .checked_sub(last)
                .is_none_or(|elapsed| elapsed < self.spacing)
        }) {
            return Err("REQUEST_SPACING: resume after the required completion spacing.".into());
        }
        Ok(())
    }
    pub fn reserve(&mut self, clock: &dyn Clock) -> Result<(), String> {
        self.ready(clock)?;
        self.posts_today += 1;
        self.last_start = Some(clock.monotonic());
        Ok(())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum ReceivedAttempt {
    Response(Box<CompletionResponse>),
    Error(ProviderError),
}
impl ReceivedAttempt {
    pub fn response(&self) -> Option<&CompletionResponse> {
        match self {
            Self::Response(r) => Some(r),
            Self::Error(e) => e.received.as_deref(),
        }
    }
    pub fn raw(&self) -> &[u8] {
        match self {
            Self::Response(r) => r.raw_response.as_bytes(),
            Self::Error(e) => e
                .received
                .as_ref()
                .map_or(e.diagnostic.as_bytes(), |r| r.raw_response.as_bytes()),
        }
    }
    pub fn content(&self) -> Option<&str> {
        self.response().map(|r| r.assistant_content.as_str())
    }
    pub fn problem(&self, selected_model: &str) -> Option<String> {
        if self.response().is_some_and(|r| {
            r.returned_model != selected_model
                || r.metadata.substitution_reported
                || r.metadata.substituted_model.is_some()
        }) {
            return Some(ProviderCode::ModelSubstituted.to_string());
        }
        if let Self::Error(e) = self {
            return Some(e.code.to_string());
        }
        let r = self.response()?;
        if r.returned_model != selected_model
            || r.metadata.substitution_reported
            || r.metadata.substituted_model.is_some()
        {
            return Some(ProviderCode::ModelSubstituted.to_string());
        }
        if r.metadata
            .body_capture
            .as_ref()
            .is_some_and(|capture| !capture.complete)
        {
            return Some(ProviderCode::BodyIncomplete.to_string());
        }
        if r.raw_response.as_bytes().len() > 2 * 1024 * 1024 {
            return Some(ProviderCode::ResponseTooLarge.to_string());
        }
        if r.assistant_content.len() > 64 * 1024 {
            return Some(ProviderCode::ContentTooLarge.to_string());
        }
        if r.assistant_content.trim().is_empty() {
            return Some(ProviderCode::EmptyContent.to_string());
        }
        match r.finish {
            FinishCategory::Complete => None,
            FinishCategory::Length => Some(ProviderCode::LengthFinish.to_string()),
            FinishCategory::Filtered => Some(ProviderCode::Filtered.to_string()),
            FinishCategory::ToolRequest => Some(ProviderCode::ToolRequest.to_string()),
            FinishCategory::Unknown => Some(ProviderCode::UnknownFinish.to_string()),
        }
    }
    pub fn repairable_length(&self) -> bool {
        match self {
            Self::Response(r) => r.finish == FinishCategory::Length,
            Self::Error(e) => {
                e.code == ProviderCode::LengthFinish
                    && e.category == crate::providers::ProviderCategory::MalformedResponse
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RevisionRecord {
    pub job_id: String,
    pub expected_version: u32,
    pub format: &'static str,
    pub lane: Lane,
    pub snapshot_hash: String,
    pub copy: String,
    pub segments: Vec<SourceSegment>,
    pub report: ValidationReport,
    pub state: AutomatedState,
    pub checklist: ReviewChecklist,
    pub prompt_hash: String,
    pub renderer_version: &'static str,
}
#[derive(Debug, Clone)]
pub enum JournalEvent {
    Admitted {
        job: JobRequest,
        format: &'static str,
        lane: Lane,
    },
    EvidenceBound {
        job_id: String,
        snapshot_hash: String,
        policy_hash: String,
    },
    Intent {
        job_id: String,
        request: CompletionRequest,
    },
    CandidateSaved {
        job_id: String,
        attempt_id: String,
        received: ReceivedAttempt,
    },
    Report {
        job_id: String,
        attempt_id: String,
        report: ValidationReport,
    },
    RepairQueued {
        job_id: String,
        due: DateTime<Utc>,
    },
    Failed {
        job_id: String,
        reason: String,
    },
    Deduplicated {
        job_id: String,
        revision_id: String,
    },
    Validated(Box<RevisionRecord>),
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Editorial persistence failed; stop before any further provider call or commit.")]
pub struct JournalError;
pub trait EditorialJournal {
    /// Append durably before returning. `Validated` must atomically bind revision and report.
    fn record(&mut self, event: JournalEvent) -> Result<(), JournalError>;
}
#[derive(Debug, Default)]
pub struct MemoryJournal {
    pub events: Vec<JournalEvent>,
}
impl EditorialJournal for MemoryJournal {
    fn record(&mut self, event: JournalEvent) -> Result<(), JournalError> {
        self.events.push(event);
        Ok(())
    }
}

pub struct EditorialRuntime<'a> {
    pub provider: &'a mut dyn ModelProvider,
    pub clock: &'a dyn Clock,
    pub journal: &'a mut dyn EditorialJournal,
    pub budget: &'a mut ModelBudget,
    pub admission: AdmissionState,
}

pub fn prompt_hash(request: &CompletionRequest) -> String {
    crate::domain::ids::ordered_hash([
        request.selected_model.clone(),
        request.system_instruction.clone(),
        request.user_evidence.clone(),
        request.expected_schema.name.clone(),
        request.expected_schema.version.to_string(),
        request.max_output_tokens.to_string(),
    ])
}
pub fn repair_failure() -> crate::retry::Failure {
    crate::retry::Failure {
        kind: crate::retry::FailureKind::RepairableCandidate,
        certainty: crate::providers::DeliveryCertainty::ResponseReceived,
        retry_after: None,
        reset_at: None,
    }
}
pub fn spacing_until(now: DateTime<Utc>, budget: &ModelBudget) -> DateTime<Utc> {
    now + TimeDelta::from_std(budget.spacing).unwrap_or(TimeDelta::seconds(6))
}
pub fn policy_hash(policy: &str) -> String {
    super::primitives::policy::policy_hash(policy)
}
