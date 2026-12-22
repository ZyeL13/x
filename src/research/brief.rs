//! The boundary object between the two engines (design section 4.1).
//! Research owns every fact in a brief; Persona receives only the brief,
//! never raw source bodies, fetch logs, or rejected candidates.
use crate::domain::evidence::EvidenceSnapshot;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const RESEARCH_RULES_VERSION: &str = "research-v1";

/// Content category. Research records only a hint; Persona decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Category {
    A,
    B,
    C,
    D,
}
impl Category {
    pub fn letter(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    XPost,
    Reddit,
    News,
    Observation,
    Market,
    Opportunity,
}
impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::XPost => "x_post",
            Self::Reddit => "reddit",
            Self::News => "news",
            Self::Observation => "observation",
            Self::Market => "market",
            Self::Opportunity => "opportunity",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationMethod {
    /// The source body/feed containing the item was fetched and parsed.
    Fetched,
    /// Only a search-result snippet was seen. Never emitted by a v1
    /// adapter; verification rejects it as unverified.
    SearchSnippet,
    /// A human supplied and attested the item (manual X intake,
    /// observations, the human-verified opportunities catalog).
    HumanAttested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContradictionKind {
    Contradiction,
    Irony,
    OverlookedDetail,
    None,
}

/// Structured angle hint: a templated note tied to data, never model prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContradictionNote {
    pub kind: ContradictionKind,
    pub note: String,
    pub fact_ids: Vec<String>,
}
impl ContradictionNote {
    pub fn none() -> Self {
        Self {
            kind: ContradictionKind::None,
            note: String::new(),
            fact_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Verified,
    Speculation,
    Opinion,
}

/// One separated statement. A `verified` claim REQUIRES a `fact_id` or a
/// `source_ref`; construction fails otherwise, so speculation can never be
/// stored as a renderable fact (design R-UNVERIFIED-AS-FACT).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub statement: String,
    pub status: ClaimStatus,
    pub source_ref: Option<String>,
    pub fact_id: Option<String>,
}
impl Claim {
    pub fn verified(
        statement: impl Into<String>,
        source_ref: Option<String>,
        fact_id: Option<String>,
    ) -> Result<Self, String> {
        if source_ref.as_deref().is_none_or(str::is_empty)
            && fact_id.as_deref().is_none_or(str::is_empty)
        {
            return Err(
                "A verified claim requires a fact_id or a source_ref; without one it is speculation or opinion."
                    .into(),
            );
        }
        Ok(Self {
            statement: statement.into(),
            status: ClaimStatus::Verified,
            source_ref,
            fact_id,
        })
    }
    pub fn speculation(statement: impl Into<String>) -> Self {
        Self {
            statement: statement.into(),
            status: ClaimStatus::Speculation,
            source_ref: None,
            fact_id: None,
        }
    }
    pub fn opinion(statement: impl Into<String>) -> Self {
        Self {
            statement: statement.into(),
            status: ClaimStatus::Opinion,
            source_ref: None,
            fact_id: None,
        }
    }
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.statement.trim().is_empty() || self.statement.chars().count() > 500 {
            errors.push("Claim statement must be nonempty and at most 500 characters.".into());
        }
        if self.status == ClaimStatus::Verified
            && self.source_ref.as_deref().is_none_or(str::is_empty)
            && self.fact_id.as_deref().is_none_or(str::is_empty)
        {
            errors.push("A verified claim requires a fact_id or a source_ref.".into());
        }
        errors
    }
}

/// Serializable projection of a ledger fact (design section 4.1 `facts[]`).
/// Values are exact strings; nothing is rounded for the brief.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefFact {
    pub id: String,
    pub subject: String,
    pub kind: String,
    pub value: String,
    pub unit: String,
    pub window: String,
    pub source_path: String,
    pub evidence_url: Option<String>,
    pub permitted_frames: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaturationStatus {
    Fresh,
    Saturated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saturation {
    pub status: SaturationStatus,
    pub reason: String,
    pub prior_cycle_ids: Vec<String>,
}
impl Saturation {
    pub fn fresh() -> Self {
        Self {
            status: SaturationStatus::Fresh,
            reason: String::new(),
            prior_cycle_ids: Vec::new(),
        }
    }
}

/// One verified topic brief. Immutable once emitted; a correction revokes
/// and re-emits, never mutates (Phase B owns audit persistence).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResearchBrief {
    pub brief_id: String,
    pub cycle_id: String,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub created_at_utc: DateTime<Utc>,
    pub topic: String,
    pub category_hint: Option<Category>,
    pub source_kind: SourceKind,
    pub source_url: Option<String>,
    pub source_name: String,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub source_published_at: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub source_fetched_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub observed_at: Option<DateTime<Utc>>,
    pub verification_method: VerificationMethod,
    /// Who attested a `human_attested` brief; `None` for fetched briefs.
    pub attested_by: Option<String>,
    pub what_happened: String,
    pub why_it_matters: String,
    pub contradiction: ContradictionNote,
    pub facts: Vec<BriefFact>,
    pub claims: Vec<Claim>,
    pub saturation: Saturation,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub freshness_deadline: DateTime<Utc>,
    pub research_rules_version: String,
    /// Renderable frame IDs from the brief's ledger. Nonempty only for
    /// market briefs in Phase A; every other kind is commentary-only.
    pub frame_ids: Vec<String>,
    /// Renderer-owned official URL (opportunity briefs only).
    pub official_url: Option<String>,
    /// Bound catalog identity (opportunity briefs only): the entry ID
    /// and version hash this brief was emitted from. Delivery and
    /// human-ready actions re-check both against the active catalog, so
    /// revocation or a source edit blocks the draft even inside its
    /// freshness deadline. `serde(default)` keeps briefs stored before
    /// this binding parseable; they carry `None` and fail the catalog
    /// re-check closed, since their bound version cannot be proven.
    #[serde(default)]
    pub opportunity_id: Option<String>,
    #[serde(default)]
    pub opportunity_version_hash: Option<String>,
    /// Hash of the bound evidence snapshot (market briefs).
    pub snapshot_hash: Option<String>,
    /// Earliest market observation close time (market briefs), for the
    /// stage-based PE-CURRENT windows.
    #[serde(with = "chrono::serde::ts_milliseconds_option")]
    pub market_close_at: Option<DateTime<Utc>>,
    /// Live evidence snapshot for frame rendering. Never serialized: the
    /// brief JSON carries facts and frame IDs; Phase B rebinds the
    /// snapshot from storage when it needs to render.
    #[serde(skip)]
    pub market_snapshot: Option<Arc<EvidenceSnapshot>>,
}
impl ResearchBrief {
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.brief_id.is_empty() || self.brief_id.len() > 128 {
            errors.push("brief_id must be nonempty and at most 128 bytes.".into());
        }
        if self.topic.trim().is_empty() || self.topic.chars().count() > 160 {
            errors.push("topic must be nonempty and at most 160 characters.".into());
        }
        if self.what_happened.trim().is_empty() || self.what_happened.chars().count() > 500 {
            errors.push("what_happened must be nonempty and at most 500 characters.".into());
        }
        if self.why_it_matters.chars().count() > 300 {
            errors.push("why_it_matters must be at most 300 characters.".into());
        }
        if self.contradiction.note.chars().count() > 200 {
            errors.push("contradiction.note must be at most 200 characters.".into());
        }
        match self.source_kind {
            SourceKind::Observation => {
                if self.source_url.is_some() {
                    errors.push("An observation brief has no source_url.".into());
                }
                if self.observed_at.is_none() {
                    errors.push("An observation brief requires observed_at.".into());
                }
            }
            _ => {
                if self
                    .source_url
                    .as_deref()
                    .is_none_or(|url| !url.starts_with("https://"))
                {
                    errors.push("A non-observation brief requires an HTTPS source_url.".into());
                }
            }
        }
        if self.verification_method == VerificationMethod::HumanAttested
            && self.attested_by.as_deref().is_none_or(str::is_empty)
        {
            errors.push("A human_attested brief requires attested_by.".into());
        }
        if self.source_kind != SourceKind::Market && !self.frame_ids.is_empty() {
            errors.push("Only market briefs carry renderable frames in Phase A.".into());
        }
        if self.source_kind != SourceKind::Opportunity && self.official_url.is_some() {
            errors.push("Only opportunity briefs carry an official_url.".into());
        }
        match self.source_kind {
            SourceKind::Opportunity => {
                if self
                    .opportunity_id
                    .as_deref()
                    .is_none_or(|id| id.is_empty() || id.len() > 64)
                    || self
                        .opportunity_version_hash
                        .as_deref()
                        .is_none_or(|hash| hash.is_empty() || hash.len() > 128)
                {
                    errors.push(
                        "An opportunity brief requires its bound opportunity_id and opportunity_version_hash."
                            .into(),
                    );
                }
            }
            _ => {
                if self.opportunity_id.is_some() || self.opportunity_version_hash.is_some() {
                    errors
                        .push("Only opportunity briefs carry a bound opportunity identity.".into());
                }
            }
        }
        for claim in &self.claims {
            errors.extend(claim.schema_errors());
        }
        errors
    }
    /// Human-readable Trend Radar projection of this brief.
    pub fn radar_entry(&self) -> TrendRadarEntry {
        TrendRadarEntry {
            brief_id: self.brief_id.clone(),
            topic: self.topic.clone(),
            source_url: self.source_url.clone(),
            what_happened: self.what_happened.clone(),
            why_it_matters: self.why_it_matters.clone(),
            zyel_angle: if self.contradiction.kind == ContradictionKind::None {
                String::new()
            } else {
                self.contradiction.note.clone()
            },
        }
    }
}

/// Trend Radar entry (spec section 9): one per accepted brief.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendRadarEntry {
    pub brief_id: String,
    pub topic: String,
    pub source_url: Option<String>,
    pub what_happened: String,
    pub why_it_matters: String,
    pub zyel_angle: String,
}
