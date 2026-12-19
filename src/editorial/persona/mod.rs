//! Persona Engine: the only model caller in the two-engines direction. It
//! writes candidates from verified briefs, scores them, and judges them;
//! the pipeline re-ranks so the chosen best always passes every PE check.
pub mod plan;
pub mod prompt;
pub mod render;
pub mod validate;
pub mod verdict;

#[cfg(test)]
mod tests;

pub use plan::{Candidate, PersonaPlan, RejectedCandidate, Scores, Verdict, WritingPattern};
pub use render::{render, RenderedCandidate, PERSONA_RENDERER_VERSION};
pub use validate::{DeliveredHash, PersonaContext, PersonaValidator, PERSONA_POLICY};
pub use verdict::{rerank, verdict_errors, RerankOutcome};

use crate::{
    domain::draft::ValidationReport,
    research::brief::{Category, ResearchBrief},
};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct CandidateEvaluation {
    pub candidate: Candidate,
    pub rendered: Option<RenderedCandidate>,
    pub report: ValidationReport,
}

#[derive(Debug)]
pub struct PersonaEvaluation {
    /// The parsed plan; `None` when the response was not a strict
    /// PersonaPlan (see `schema_error`).
    pub plan: Option<PersonaPlan>,
    pub schema_error: Option<String>,
    pub candidates: Vec<CandidateEvaluation>,
    pub verdict_errors: Vec<String>,
    /// Chosen best candidate after the pipeline re-rank; `None` when no
    /// candidate passes every PE check.
    pub chosen_candidate_id: Option<String>,
    pub verdict_corrected: bool,
    /// True when one bounded repair call could plausibly fix the outcome.
    pub repairable: bool,
    /// Flat repair feedback for the repair prompt.
    pub repair_errors: Vec<String>,
}

/// Evaluate one raw PersonaPlan response against the cycle's briefs:
/// parse, render and validate each candidate, check the verdict, and
/// re-rank. Pure and deterministic; the caller owns model calls, repair
/// accounting (at most one repair), storage, and audit events.
pub fn evaluate(
    raw: &[u8],
    briefs: &[ResearchBrief],
    context: &PersonaContext,
    distribution: &BTreeMap<Category, usize>,
) -> PersonaEvaluation {
    let plan = match PersonaPlan::parse(raw) {
        Ok(plan) => plan,
        Err(error) => {
            return PersonaEvaluation {
                plan: None,
                schema_error: Some(error.clone()),
                candidates: Vec::new(),
                verdict_errors: Vec::new(),
                chosen_candidate_id: None,
                verdict_corrected: false,
                repairable: true,
                repair_errors: vec![format!("PE-SCHEMA: {error}")],
            };
        }
    };
    let brief_by_id: BTreeMap<&str, &ResearchBrief> = briefs
        .iter()
        .map(|brief| (brief.brief_id.as_str(), brief))
        .collect();
    let mut candidates = Vec::new();
    let mut passed: BTreeMap<String, bool> = BTreeMap::new();
    let mut repair_errors = Vec::new();
    let mut any_repairable_failure = false;
    let mut any_unrepairable_failure = false;
    for candidate in &plan.candidates {
        let Some(brief) = brief_by_id.get(candidate.brief_id.as_str()) else {
            // Unknown brief: a schema-level failure for this candidate.
            let fallback = briefs.first();
            let mut report = match fallback {
                Some(brief) => PersonaValidator::schema_failure(
                    raw,
                    brief,
                    context,
                    "brief_id does not reference an emitted brief of this cycle.",
                ),
                None => {
                    // No briefs at all: still produce a report-shaped error.
                    let mut report = ValidationReport::new(
                        PersonaValidator::NAME,
                        PersonaValidator::VERSION,
                        crate::domain::ids::content_hash(raw),
                        "no-briefs",
                        validate::PERSONA_POLICY.to_string(),
                        context.now,
                    );
                    report.reject(
                        "PE-SCHEMA",
                        "brief_id",
                        0..raw.len(),
                        "brief_id does not reference an emitted brief of this cycle.",
                    );
                    report
                }
            };
            report.candidate_hash = crate::domain::ids::content_hash(
                serde_json::to_string(candidate)
                    .unwrap_or_default()
                    .as_bytes(),
            );
            passed.insert(candidate.candidate_id.clone(), false);
            any_repairable_failure = true;
            repair_errors.push(format!(
                "{} PE-SCHEMA: brief_id {:?} is not an emitted brief of this cycle.",
                candidate.candidate_id, candidate.brief_id
            ));
            candidates.push(CandidateEvaluation {
                candidate: candidate.clone(),
                rendered: None,
                report,
            });
            continue;
        };
        let rendered = render::render(candidate, brief).ok();
        let report = match &rendered {
            Some(copy) => PersonaValidator::validate(candidate, copy, brief, context),
            None => {
                // Render failure (bad frame reference): validate against a
                // commentary-only rendering so every other rule still runs,
                // then add the PE-FACTS failure explicitly.
                let mut frameless = candidate.clone();
                frameless.factual_frame_id = None;
                match render::render(&frameless, brief) {
                    Ok(copy) => {
                        let mut report =
                            PersonaValidator::validate(candidate, &copy, brief, context);
                        report.reject(
                            "PE-FACTS",
                            "factual_frame_id",
                            0..copy.text.len(),
                            "factual_frame_id does not name a renderable frame of this brief.",
                        );
                        report
                    }
                    Err(error) => PersonaValidator::schema_failure(raw, brief, context, &error),
                }
            }
        };
        passed.insert(candidate.candidate_id.clone(), report.passed);
        if !report.passed {
            if PersonaValidator::repairable(&report) {
                any_repairable_failure = true;
            } else {
                any_unrepairable_failure = true;
            }
            for violation in &report.violations {
                repair_errors.push(format!(
                    "{} {}: {}",
                    candidate.candidate_id, violation.rule_id, violation.explanation
                ));
            }
        }
        candidates.push(CandidateEvaluation {
            candidate: candidate.clone(),
            rendered,
            report,
        });
    }
    let verdict_errors = verdict::verdict_errors(&plan);
    for error in &verdict_errors {
        repair_errors.push(format!("PE-VERDICT: {error}"));
    }
    let outcome = verdict::rerank(&plan, &passed, distribution);
    let (chosen_candidate_id, verdict_corrected) = match outcome {
        Some(outcome) => (Some(outcome.chosen_candidate_id), outcome.corrected),
        None => (None, false),
    };
    // Repair is worthwhile only when nothing chosen can stand, or the
    // verdict itself is incomplete, and the failures are of kinds a new
    // model call could fix. A chosen passing candidate needs no repair
    // even if alternates failed.
    let repairable = (chosen_candidate_id.is_none() || !verdict_errors.is_empty())
        && (any_repairable_failure || !verdict_errors.is_empty())
        && !any_unrepairable_failure;
    PersonaEvaluation {
        plan: Some(plan),
        schema_error: None,
        candidates,
        verdict_errors,
        chosen_candidate_id,
        verdict_corrected,
        repairable,
        repair_errors,
    }
}
