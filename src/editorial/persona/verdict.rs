//! Editorial verdict completeness (PE-VERDICT) and the pipeline re-rank
//! backstop (design section 3.3): the model's verdict is advisory; the
//! chosen best must pass every PE check.
use super::plan::PersonaPlan;
use crate::research::brief::Category;
use std::collections::BTreeMap;

/// PE-VERDICT errors: the verdict must name a best among the candidates and
/// reject every other candidate exactly once, each with a reason.
pub fn verdict_errors(plan: &PersonaPlan) -> Vec<String> {
    let mut errors = Vec::new();
    let ids: Vec<&str> = plan
        .candidates
        .iter()
        .map(|candidate| candidate.candidate_id.as_str())
        .collect();
    if !ids.contains(&plan.verdict.best_candidate_id.as_str()) {
        errors.push(format!(
            "verdict.best_candidate_id {:?} is not one of the candidates.",
            plan.verdict.best_candidate_id
        ));
    }
    let mut rejected_seen = std::collections::BTreeSet::new();
    for rejected in &plan.verdict.rejected {
        if !ids.contains(&rejected.candidate_id.as_str()) {
            errors.push(format!(
                "verdict rejects unknown candidate {:?}.",
                rejected.candidate_id
            ));
        }
        if rejected.candidate_id == plan.verdict.best_candidate_id {
            errors.push("verdict must not reject its own best candidate.".into());
        }
        if !rejected_seen.insert(rejected.candidate_id.as_str()) {
            errors.push(format!(
                "verdict rejects candidate {:?} more than once.",
                rejected.candidate_id
            ));
        }
        if rejected.reason.trim().is_empty() {
            errors.push(format!(
                "verdict rejection of {:?} needs a reason.",
                rejected.candidate_id
            ));
        }
    }
    for candidate in &plan.candidates {
        if candidate.candidate_id != plan.verdict.best_candidate_id
            && !rejected_seen.contains(candidate.candidate_id.as_str())
        {
            errors.push(format!(
                "verdict does not reject candidate {:?}; every non-best candidate needs a rejection reason.",
                candidate.candidate_id
            ));
        }
    }
    errors
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerankOutcome {
    pub chosen_candidate_id: String,
    /// True when the pipeline overrode the model's best (it failed a PE
    /// check, or was not a candidate). Phase B records the
    /// `persona.verdict_corrected` audit event.
    pub corrected: bool,
}

/// Choose the cycle's best candidate. If the model's best passes every PE
/// check it stands. Otherwise the highest-total-score passing candidate
/// wins; ties break toward the under-represented category (published
/// distribution counts passed in), then the earliest candidate_id.
/// `passed` maps candidate_id -> all-PE-passed. Returns `None` when no
/// candidate passes.
pub fn rerank(
    plan: &PersonaPlan,
    passed: &BTreeMap<String, bool>,
    distribution: &BTreeMap<Category, usize>,
) -> Option<RerankOutcome> {
    let best = &plan.verdict.best_candidate_id;
    if passed.get(best).copied().unwrap_or(false) && plan.candidate(best).is_some() {
        return Some(RerankOutcome {
            chosen_candidate_id: best.clone(),
            corrected: false,
        });
    }
    let mut passing: Vec<&super::plan::Candidate> = plan
        .candidates
        .iter()
        .filter(|candidate| {
            passed
                .get(&candidate.candidate_id)
                .copied()
                .unwrap_or(false)
        })
        .collect();
    if passing.is_empty() {
        return None;
    }
    passing.sort_by(|a, b| {
        b.scores
            .total()
            .cmp(&a.scores.total())
            .then_with(|| {
                distribution
                    .get(&a.category)
                    .copied()
                    .unwrap_or(0)
                    .cmp(&distribution.get(&b.category).copied().unwrap_or(0))
            })
            .then_with(|| a.candidate_id.cmp(&b.candidate_id))
    });
    Some(RerankOutcome {
        chosen_candidate_id: passing[0].candidate_id.clone(),
        corrected: true,
    })
}
