//! Strict PersonaPlan v1 schema (design section 3.3). The plan JSON is
//! stored verbatim as the revision `plan_json` (alternates inside it); the
//! candidate record is the candidate object itself.
use crate::{
    editorial::{primitives::text, short::plan::ShortEmoji},
    research::brief::Category,
};
use serde::{Deserialize, Deserializer, Serialize};

pub use crate::research::brief::Category as PersonaCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WritingPattern {
    FactThenPunchline,
    OneLineAbsurd,
    ContrastPair,
    RhetoricalQuestion,
    DeadpanObservation,
    Aphorism,
}
impl WritingPattern {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FactThenPunchline => "FactThenPunchline",
            Self::OneLineAbsurd => "OneLineAbsurd",
            Self::ContrastPair => "ContrastPair",
            Self::RhetoricalQuestion => "RhetoricalQuestion",
            Self::DeadpanObservation => "DeadpanObservation",
            Self::Aphorism => "Aphorism",
        }
    }
}

/// Integer 1-10 scores, all required. Range is a schema error (not a parse
/// error) so the validator can cite PE-SCHEMA with the offending value;
/// missing or non-integer scores fail parsing, also PE-SCHEMA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scores {
    pub relevance: i32,
    pub originality: i32,
    pub personality: i32,
    pub entertainment: i32,
    pub context: i32,
}
impl Scores {
    pub fn total(&self) -> i32 {
        self.relevance + self.originality + self.personality + self.entertainment + self.context
    }
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (name, value) in [
            ("relevance", self.relevance),
            ("originality", self.originality),
            ("personality", self.personality),
            ("entertainment", self.entertainment),
            ("context", self.context),
        ] {
            if !(1..=10).contains(&value) {
                errors.push(format!(
                    "scores.{name} must be an integer from 1 to 10, got {value}."
                ));
            }
        }
        errors
    }
}

fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub candidate_id: String,
    pub brief_id: String,
    pub category: Category,
    /// Null = pure commentary. Non-null only for market briefs, naming a
    /// frame from that brief's ledger; every other brief kind is
    /// commentary-only (Phase A decision 1).
    #[serde(deserialize_with = "required_nullable")]
    pub factual_frame_id: Option<String>,
    /// One to two commentary sentences, each a single sentence.
    pub commentary: Vec<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub emoji: Option<ShortEmoji>,
    pub angle_explanation: String,
    pub scores: Scores,
    #[serde(deserialize_with = "required_nullable")]
    pub metaphor: Option<String>,
    pub writing_pattern: WritingPattern,
}
impl Candidate {
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.candidate_id.is_empty() || self.candidate_id.len() > 64 {
            errors.push("candidate_id must be nonempty and at most 64 bytes.".into());
        }
        if self.brief_id.is_empty() || self.brief_id.len() > 128 {
            errors.push("brief_id must reference an emitted brief of this cycle.".into());
        }
        if self
            .factual_frame_id
            .as_deref()
            .is_some_and(|id| id.is_empty() || id.len() > 128)
        {
            errors.push("factual_frame_id must be null or a nonempty frame ID.".into());
        }
        if self.commentary.is_empty()
            || self.commentary.len() > 2
            || self.commentary.iter().any(|sentence| {
                sentence.is_empty() || sentence.len() > 512 || !text::single_paragraph(sentence)
            })
        {
            errors.push(
                "Use one to two nonempty commentary sentences, each at most 512 bytes and without newlines or surrounding whitespace."
                    .into(),
            );
        }
        if self.angle_explanation.is_empty() || self.angle_explanation.len() > 500 {
            errors.push("angle_explanation must be nonempty and at most 500 bytes.".into());
        }
        if self
            .metaphor
            .as_deref()
            .is_some_and(|m| m.trim().is_empty() || m.chars().count() > 160)
        {
            errors.push("metaphor must be null or nonempty and at most 160 characters.".into());
        }
        errors.extend(self.scores.schema_errors());
        errors
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RejectedCandidate {
    pub candidate_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    pub best_candidate_id: String,
    pub reason: String,
    pub rejected: Vec<RejectedCandidate>,
}
impl Verdict {
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.best_candidate_id.is_empty() {
            errors.push("verdict.best_candidate_id must name a candidate.".into());
        }
        if self.reason.trim().is_empty() || self.reason.chars().count() > 500 {
            errors.push("verdict.reason must be nonempty and at most 500 characters.".into());
        }
        for rejected in &self.rejected {
            if rejected.candidate_id.is_empty()
                || rejected.reason.trim().is_empty()
                || rejected.reason.chars().count() > 500
            {
                errors.push(
                    "Every rejected candidate needs its candidate_id and a reason of at most 500 characters."
                        .into(),
                );
                break;
            }
        }
        errors
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonaPlan {
    pub schema_version: u32,
    pub cycle_id: String,
    pub candidates: Vec<Candidate>,
    pub verdict: Verdict,
}
/// Strip a single outer markdown code fence (``` or ```json), tolerant of
/// surrounding whitespace/newlines. Anything else is returned unchanged so
/// strict parsing still rejects it: prose around a fence, a missing closing
/// fence, an unknown language tag, or a second nested fence all fail as
/// before (PE-SCHEMA). JSON is never extracted from arbitrary prose.
fn strip_markdown_fence(bytes: &[u8]) -> &[u8] {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes;
    };
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return bytes;
    };
    let Some(inner) = rest.strip_suffix("```") else {
        return bytes;
    };
    // Opening fence: only an empty tag or `json` (any case), followed by
    // whitespace/newlines or the JSON object itself.
    let inner = if inner
        .get(..4)
        .is_some_and(|tag| tag.eq_ignore_ascii_case("json"))
    {
        &inner[4..]
    } else if inner.starts_with(|c: char| c.is_whitespace() || c == '{') {
        inner
    } else {
        return bytes;
    };
    inner.trim().as_bytes()
}

impl PersonaPlan {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 64 * 1024 {
            return Err("PersonaPlan exceeds 64 KiB.".into());
        }
        let plan: Self = serde_json::from_slice(strip_markdown_fence(bytes))
            .map_err(|e| format!("Return only a strict PersonaPlan v1 JSON object: {e}"))?;
        let errors = plan.schema_errors();
        if errors.is_empty() {
            Ok(plan)
        } else {
            Err(errors.join(" "))
        }
    }
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.schema_version != 1 {
            errors.push("PersonaPlan schema_version must be 1.".into());
        }
        if self.cycle_id.is_empty() || self.cycle_id.len() > 128 {
            errors.push("cycle_id must name the research cycle.".into());
        }
        if !(5..=8).contains(&self.candidates.len()) {
            errors.push(format!(
                "PersonaPlan needs 5 to 8 candidates, got {}.",
                self.candidates.len()
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        for candidate in &self.candidates {
            if !ids.insert(candidate.candidate_id.as_str()) {
                errors.push(format!(
                    "candidate_id {:?} is duplicated.",
                    candidate.candidate_id
                ));
            }
            errors.extend(
                candidate
                    .schema_errors()
                    .into_iter()
                    .map(|e| format!("candidate {}: {e}", candidate.candidate_id)),
            );
        }
        errors.extend(self.verdict.schema_errors());
        errors
    }
    pub fn candidate(&self, candidate_id: &str) -> Option<&Candidate> {
        self.candidates
            .iter()
            .find(|candidate| candidate.candidate_id == candidate_id)
    }
}
