//! Editorial memory (design section 8.4, change M1): deterministic
//! extractors over recently shared copies, Jaccard wording similarity, and
//! advisory repetition warnings.
//!
//! Repetition detection is ADVISORY ONLY: a warning never fails validation
//! and never blocks a candidate. Similarity is computed on candidate
//! WORDING versus published WORDING only — the brief/topic is never an
//! input — so the same topic with genuinely different wording produces no
//! warning by construction.
use crate::editorial::primitives::policy::CULTIVATION_TERMS;
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet};

/// One recently shared (published) copy, as read by
/// `Store::recent_shared_copies`. `copy` is the exact approved text; X-side
/// edits after copying are invisible to the application by design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedCopy {
    pub draft_id: i64,
    pub copy: String,
    pub plan_json: String,
    pub content_hash: String,
    /// When the human asserted sharing (`review_actions.result.asserted_at`).
    pub shared_asserted_at: Option<DateTime<Utc>>,
}

/// Normalized comparison text: lowercase, punctuation/emoji stripped,
/// whitespace collapsed.
pub fn normalize_text(text: &str) -> String {
    crate::editorial::primitives::text::normalize_copy(text)
}

fn sentences(text: &str) -> Vec<String> {
    // The standalone official-URL line is not a sentence.
    let body = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("https://"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut result = Vec::new();
    let mut current = String::new();
    for c in body.chars() {
        current.push(c);
        if matches!(c, '.' | '?' | '!') {
            let sentence = normalize_text(&current);
            if !sentence.is_empty() {
                result.push(sentence);
            }
            current = String::new();
        }
    }
    let tail = normalize_text(&current);
    if !tail.is_empty() {
        result.push(tail);
    }
    result
}

/// Last sentence of the copy, normalized. Empty when the copy has no
/// sentence text.
pub fn punchline(copy: &str) -> String {
    sentences(copy).pop().unwrap_or_default()
}

/// First three normalized words of the copy.
pub fn opening_shingle(copy: &str) -> String {
    normalize_text(copy)
        .split(' ')
        .filter(|w| !w.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Per-term cultivation-reference counts over one copy (allowlist only).
pub fn cultivation_counts(copy: &str) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    // Longest terms first so "heavenly dao" is not also counted as "dao".
    let mut remaining = format!(" {} ", normalize_text(copy));
    for term in CULTIVATION_TERMS {
        let needle = format!(" {term} ");
        let mut count = 0;
        while let Some(at) = remaining.find(&needle) {
            count += 1;
            remaining.replace_range(at..at + needle.len(), " ");
        }
        if count > 0 {
            counts.insert(*term, count);
        }
    }
    counts
}

/// Declared metaphor / writing pattern from a stored `plan_json`. Handles
/// the PersonaPlan shape (alternates inside it: the candidate whose
/// commentary appears in the copy wins), a bare candidate object, and
/// legacy ShortPlan/ArticlePlan JSON (neither field: both `None`).
pub fn declared_elements(plan_json: &str, copy: &str) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(plan_json) else {
        return (None, None);
    };
    let from_candidate = |candidate: &serde_json::Value| {
        (
            candidate
                .get("metaphor")
                .and_then(|m| m.as_str())
                .filter(|m| !m.trim().is_empty())
                .map(str::to_string),
            candidate
                .get("writing_pattern")
                .and_then(|p| p.as_str())
                .filter(|p| !p.trim().is_empty())
                .map(str::to_string),
        )
    };
    if let Some(candidates) = value.get("candidates").and_then(|c| c.as_array()) {
        let normalized_copy = normalize_text(copy);
        let matching = candidates.iter().find(|candidate| {
            candidate
                .get("commentary")
                .and_then(|c| c.as_array())
                .is_some_and(|sentences| {
                    !sentences.is_empty()
                        && sentences.iter().all(|sentence| {
                            sentence
                                .as_str()
                                .is_some_and(|s| normalized_copy.contains(&normalize_text(s)))
                        })
                })
        });
        if let Some(candidate) = matching {
            return from_candidate(candidate);
        }
        // Fall back to the verdict's best candidate, then the first.
        let best_id = value
            .get("verdict")
            .and_then(|v| v.get("best_candidate_id"))
            .and_then(|id| id.as_str());
        if let Some(candidate) = candidates
            .iter()
            .find(|candidate| candidate.get("candidate_id").and_then(|id| id.as_str()) == best_id)
        {
            return from_candidate(candidate);
        }
        if let Some(candidate) = candidates.first() {
            return from_candidate(candidate);
        }
        return (None, None);
    }
    from_candidate(&value)
}

/// Everything extracted from one shared copy for comparison and prompting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryEntry {
    pub draft_id: i64,
    pub content_hash: String,
    pub shared_asserted_at: Option<DateTime<Utc>>,
    pub punchline: String,
    pub opening_shingle: String,
    pub metaphor: Option<String>,
    pub writing_pattern: Option<String>,
    pub cultivation: BTreeMap<&'static str, usize>,
}
impl MemoryEntry {
    pub fn from_shared(shared: &SharedCopy) -> Self {
        let (metaphor, writing_pattern) = declared_elements(&shared.plan_json, &shared.copy);
        Self {
            draft_id: shared.draft_id,
            content_hash: shared.content_hash.clone(),
            shared_asserted_at: shared.shared_asserted_at,
            punchline: punchline(&shared.copy),
            opening_shingle: opening_shingle(&shared.copy),
            metaphor,
            writing_pattern,
            cultivation: cultivation_counts(&shared.copy),
        }
    }
}

fn word_shingles(text: &str) -> BTreeSet<String> {
    let normalized = normalize_text(text);
    let words: Vec<&str> = normalized.split(' ').filter(|w| !w.is_empty()).collect();
    if words.len() < 3 {
        return words.iter().map(|w| w.to_string()).collect();
    }
    words
        .windows(3)
        .map(|window| window.join(" "))
        .collect::<BTreeSet<_>>()
}

/// Jaccard similarity over normalized word 3-shingles.
pub fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (word_shingles(a), word_shingles(b));
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / union as f64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryWarningKind {
    SimilarWording,
    SamePunchline,
    SameOpening,
    SameMetaphor,
    SamePattern,
}
impl MemoryWarningKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SimilarWording => "similar_wording",
            Self::SamePunchline => "same_punchline",
            Self::SameOpening => "same_opening",
            Self::SameMetaphor => "same_metaphor",
            Self::SamePattern => "same_pattern",
        }
    }
}

/// One advisory repetition warning. Attached to the candidate's validation
/// report as a non-blocking warning; the human decides.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryWarning {
    pub kind: MemoryWarningKind,
    pub matched_draft_id: i64,
    pub matched_content_hash: String,
    pub matched_shared_asserted_at: Option<DateTime<Utc>>,
    pub similarity: f64,
    pub detail: String,
}

/// Compare one candidate's wording (plus its declared metaphor/pattern)
/// against the memory window. `threshold` is the Jaccard bound for the
/// similar-wording warning (design default 0.80). Element matches warn
/// regardless of overall similarity.
pub fn warnings_for(
    candidate_copy: &str,
    candidate_metaphor: Option<&str>,
    candidate_pattern: Option<&str>,
    window: &[SharedCopy],
    threshold: f64,
) -> Vec<MemoryWarning> {
    let candidate_punchline = punchline(candidate_copy);
    let candidate_opening = opening_shingle(candidate_copy);
    let mut warnings = Vec::new();
    for shared in window {
        let entry = MemoryEntry::from_shared(shared);
        let sim = similarity(candidate_copy, &shared.copy);
        let mut push = |kind, detail: String| {
            warnings.push(MemoryWarning {
                kind,
                matched_draft_id: entry.draft_id,
                matched_content_hash: entry.content_hash.clone(),
                matched_shared_asserted_at: entry.shared_asserted_at,
                similarity: sim,
                detail,
            });
        };
        if sim >= threshold {
            push(
                MemoryWarningKind::SimilarWording,
                format!("wording similarity {sim:.2} with a recently shared post"),
            );
        }
        if !candidate_punchline.is_empty() && candidate_punchline == entry.punchline {
            push(
                MemoryWarningKind::SamePunchline,
                "same normalized punchline as a recently shared post".into(),
            );
        }
        if !candidate_opening.is_empty() && candidate_opening == entry.opening_shingle {
            push(
                MemoryWarningKind::SameOpening,
                "same opening words as a recently shared post".into(),
            );
        }
        if let (Some(mine), Some(theirs)) = (candidate_metaphor, entry.metaphor.as_deref()) {
            if !mine.trim().is_empty() && normalize_text(mine) == normalize_text(theirs) {
                push(
                    MemoryWarningKind::SameMetaphor,
                    "same declared metaphor as a recently shared post".into(),
                );
            }
        }
        if let (Some(mine), Some(theirs)) = (candidate_pattern, entry.writing_pattern.as_deref()) {
            if mine == theirs {
                push(
                    MemoryWarningKind::SamePattern,
                    "same declared writing pattern as a recently shared post".into(),
                );
            }
        }
    }
    // Advisory warnings are capped and prioritized so pattern noise
    // cannot crowd out a genuine similarity warning on the review
    // card (which shows only the first few): strongest signal first,
    // then highest similarity, then newest matched draft. At most
    // MAX_MEMORY_WARNINGS survive; the rest are dropped, never
    // blocking either way.
    fn priority(kind: MemoryWarningKind) -> u8 {
        match kind {
            MemoryWarningKind::SimilarWording => 0,
            MemoryWarningKind::SamePunchline => 1,
            MemoryWarningKind::SameMetaphor => 2,
            MemoryWarningKind::SameOpening => 3,
            MemoryWarningKind::SamePattern => 4,
        }
    }
    warnings.sort_by(|a, b| {
        priority(a.kind)
            .cmp(&priority(b.kind))
            .then_with(|| {
                b.similarity
                    .partial_cmp(&a.similarity)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.matched_draft_id.cmp(&a.matched_draft_id))
    });
    warnings.dedup_by(|a, b| a.kind == b.kind && a.matched_draft_id == b.matched_draft_id);
    warnings.truncate(MAX_MEMORY_WARNINGS);
    warnings
}

/// Upper bound on advisory memory warnings attached to one candidate.
pub const MAX_MEMORY_WARNINGS: usize = 10;

/// Bounded memory summary for the Persona prompt: recent punchlines,
/// openings, metaphors, patterns, and cultivation-term totals. At most
/// `max_entries` shared copies are summarized (design: most recent 10 when
/// the prompt cap binds; the prompt builder truncates further if needed).
pub fn memory_summary(window: &[SharedCopy], max_entries: usize) -> serde_json::Value {
    let entries: Vec<MemoryEntry> = window
        .iter()
        .take(max_entries)
        .map(MemoryEntry::from_shared)
        .collect();
    let mut term_totals: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &entries {
        for (term, count) in &entry.cultivation {
            *term_totals.entry(term).or_default() += count;
        }
    }
    serde_json::json!({
        "recent_punchlines": entries.iter().map(|e| e.punchline.clone()).filter(|p| !p.is_empty()).collect::<Vec<_>>(),
        "recent_openings": entries.iter().map(|e| e.opening_shingle.clone()).filter(|o| !o.is_empty()).collect::<Vec<_>>(),
        "recent_metaphors": entries.iter().filter_map(|e| e.metaphor.clone()).collect::<Vec<_>>(),
        "recent_patterns": entries.iter().filter_map(|e| e.writing_pattern.clone()).collect::<Vec<_>>(),
        "cultivation_term_totals": term_totals,
    })
}
