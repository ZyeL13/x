//! Editorial reports and the human review assertions; delivery lifecycle is separate.
use crate::domain::evidence::Lane;
use chrono::{DateTime, Utc};
use std::{collections::BTreeMap, ops::Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Severity {
    Blocking,
    Warning,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Violation {
    pub rule_id: &'static str,
    pub severity: Severity,
    pub field: String,
    pub byte_range: Range<usize>,
    pub explanation: String,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ValidationReport {
    pub validator_name: &'static str,
    pub validator_version: &'static str,
    pub candidate_hash: String,
    pub snapshot_hash: String,
    pub policy_hash: String,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub checked_at: DateTime<Utc>,
    pub passed: bool,
    pub measured: BTreeMap<String, usize>,
    pub violations: Vec<Violation>,
    /// Advisory findings (e.g. editorial-memory repetition). Warnings never
    /// flip `passed`; the human decides. Serialization-additive: older
    /// stored reports simply have no `warnings` key when read as JSON.
    pub warnings: Vec<Violation>,
}
impl ValidationReport {
    pub fn new(
        name: &'static str,
        version: &'static str,
        candidate_hash: String,
        snapshot_hash: &str,
        policy_hash: String,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            validator_name: name,
            validator_version: version,
            candidate_hash,
            snapshot_hash: snapshot_hash.into(),
            policy_hash,
            checked_at: now,
            passed: true,
            measured: BTreeMap::new(),
            violations: Vec::new(),
            warnings: Vec::new(),
        }
    }
    pub fn reject(
        &mut self,
        rule_id: &'static str,
        field: impl Into<String>,
        byte_range: Range<usize>,
        explanation: impl Into<String>,
    ) {
        self.passed = false;
        self.violations.push(Violation {
            rule_id,
            severity: Severity::Blocking,
            field: field.into(),
            byte_range,
            explanation: explanation.into(),
        });
    }
    /// Attach an advisory warning. Unlike `reject`, this never changes
    /// `passed`: repetition detection is advisory only by design.
    pub fn warn(
        &mut self,
        rule_id: &'static str,
        field: impl Into<String>,
        byte_range: Range<usize>,
        explanation: impl Into<String>,
    ) {
        self.warnings.push(Violation {
            rule_id,
            severity: Severity::Warning,
            field: field.into(),
            byte_range,
            explanation: explanation.into(),
        });
    }
    pub fn has(&self, rule: &str) -> bool {
        self.violations.iter().any(|v| v.rule_id == rule)
    }
}

/// Human review window: a delivered draft stays approvable for 4 hours
/// from delivery completion (operator decision 2026-12-22), regardless
/// of draft kind. Source-currentness gates still apply at generation
/// and delivery dispatch; the Ready-stage bounds below are derived so
/// they never cut this window short for a draft that was delivered
/// inside its delivery-stage bound. The one exception is opportunity
/// evidence, whose external deadline/verification expiry stays hard.
pub const REVIEW_WINDOW_MS: i64 = 4 * 60 * 60 * 1000;
/// Ready-stage market close-age bound for short/persona market frames:
/// delivery dispatch requires close age <= 30 minutes, so a draft
/// approved just inside the 4-hour review window has close age just
/// under 4h30m.
pub const MARKET_READY_MAX_AGE_MINUTES: i64 = 270;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrentnessStage {
    Generation,
    Delivery,
    Ready,
}
#[derive(Debug, Clone)]
pub struct ValidationContext {
    pub now: DateTime<Utc>,
    pub stage: CurrentnessStage,
    pub active_opportunity_version: Option<String>,
    pub delivered: Vec<DeliveredCopy>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredCopy {
    pub lane: Lane,
    pub format: &'static str,
    pub hash: String,
    pub revision_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomatedState {
    Validated,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCheck {
    pub id: &'static str,
    pub assertion: &'static str,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewChecklist {
    pub checks: [ReviewCheck; 5],
}
impl Default for ReviewChecklist {
    fn default() -> Self {
        Self {
            checks: [
                ReviewCheck {
                    id: "voice",
                    assertion: "The voice sounds like me.",
                },
                ReviewCheck {
                    id: "cultivation",
                    assertion: "The cultivation reference, if any, sounds natural.",
                },
                ReviewCheck {
                    id: "meaning",
                    assertion: "The factual meaning matches the sources.",
                },
                ReviewCheck {
                    id: "policy",
                    assertion: "No hype, prediction, or financial advice slipped through.",
                },
                ReviewCheck {
                    id: "timely",
                    assertion: "The draft is still timely.",
                },
            ],
        }
    }
}
