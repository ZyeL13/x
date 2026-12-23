//! Classification: saturation against prior briefs, the fact/speculation
//! split, the structured contradiction note, and brief construction.
//! Deterministic given the same candidate, config, and clock.
use super::{
    brief::{
        BriefFact, Category, Claim, ContradictionKind, ContradictionNote, ResearchBrief,
        Saturation, SaturationStatus, SourceKind, VerificationMethod, RESEARCH_RULES_VERSION,
    },
    sources::{title_jaccard, truncate_chars, ResearchConfig, SourceCandidate},
    verify::{freshness_deadline, ReasonCode, Rejection},
};
use crate::{
    domain::evidence::{EvidenceData, EvidenceSnapshot},
    sources::{
        facts::{render_frame_en, FactValue, MARKET_URL},
        opportunities::{Costs, Opportunity},
    },
};
use chrono::{DateTime, TimeDelta, Utc};
use std::sync::Arc;

/// R-SATURATED: same source URL, or normalized-title Jaccard at or above
/// the configured threshold, against briefs from the saturation window
/// (prior briefs are passed in as data; Phase B queries the audit log) or
/// against candidates already accepted this cycle.
///
/// Market and opportunity candidates are exempt from the prior-brief
/// check: their URL/title are recurring-source identity (the constant
/// market URL and label title; the catalog entry's verification URL and
/// deterministic title), not topic identity. A fresh market snapshot or
/// a re-verified catalog entry is a new brief each cycle, so applying
/// topic saturation to them suppresses the kind for the whole window.
/// Within-cycle duplicate detection still applies to every kind.
pub fn saturation_rejection(
    candidate: &SourceCandidate,
    config: &ResearchConfig,
    now: DateTime<Utc>,
    prior_briefs: &[ResearchBrief],
    accepted: &[SourceCandidate],
) -> Option<Rejection> {
    let window_start = now - TimeDelta::days(config.saturation_days);
    let mut prior_cycle_ids = Vec::new();
    let mut detail = String::new();
    let recurring_source = matches!(
        candidate.source_kind,
        SourceKind::Market | SourceKind::Opportunity
    );
    // R4: exempt kinds' briefs never saturate other kinds either.
    // A market/opportunity brief is re-emitted every cycle, so letting
    // it saturate a news/X candidate on the same URL/title would
    // refresh the window forever and suppress a distinct story
    // indefinitely. Only topic-kind briefs saturate topic candidates.
    for brief in prior_briefs.iter().filter(|brief| {
        !recurring_source
            && !matches!(
                brief.source_kind,
                SourceKind::Market | SourceKind::Opportunity
            )
    }) {
        if brief.created_at_utc < window_start {
            continue;
        }
        let same_url = candidate.url.is_some() && candidate.url == brief.source_url;
        let similarity = title_jaccard(&candidate.title, &brief.topic);
        if same_url || similarity >= config.saturation_similarity {
            if !prior_cycle_ids.contains(&brief.cycle_id) {
                prior_cycle_ids.push(brief.cycle_id.clone());
            }
            if detail.is_empty() {
                detail = if same_url {
                    "same source URL as a brief in the saturation window".into()
                } else {
                    format!(
                        "normalized-title similarity {similarity:.2} with a brief in the saturation window"
                    )
                };
            }
        }
    }
    for other in accepted {
        // Within-cycle duplicate detection still applies to every
        // kind, but not across the exempt/topic boundary: a news
        // candidate sharing an opportunity's verification URL (or the
        // constant market URL) must not suppress the recurring-source
        // brief this cycle, nor the reverse.
        let other_recurring = matches!(
            other.source_kind,
            SourceKind::Market | SourceKind::Opportunity
        );
        if recurring_source != other_recurring {
            continue;
        }
        let same_url = candidate.url.is_some() && candidate.url == other.url;
        let similarity = title_jaccard(&candidate.title, &other.title);
        if (same_url || similarity >= config.saturation_similarity) && detail.is_empty() {
            detail = "duplicate of a candidate already accepted this cycle".into();
        }
    }
    if detail.is_empty() {
        None
    } else {
        let mut rejection = Rejection::of(candidate, ReasonCode::Saturated, detail);
        rejection.prior_cycle_ids = prior_cycle_ids;
        Some(rejection)
    }
}

const SPECULATION_MARKERS: &[&str] = &[
    "might",
    "maybe",
    "perhaps",
    "rumored",
    "rumoured",
    "allegedly",
    "reportedly",
    "speculation",
    "speculated",
    "expected to",
    "could be",
    "may be",
    "possibly",
    "unconfirmed",
    "forecast",
    "predicted",
    "prediction",
    "plans to",
    "plan to",
    "set to",
    "aims to",
    "hopes to",
    // W9: future/intent and hidden-motive phrasing is not a verified
    // present fact ("It will replace...", "going to ship", "the
    // founder is secretly..."). Bare future auxiliaries are matched
    // as tokens in `is_speculation`, not substrings ("william" and
    // "shallot" must not trip).
    "going to",
    "secretly",
    "behind the scenes",
    // W9 sibling: scheduled/tomorrow-class futures demote the same
    // way will/shall/would do.
    "scheduled to",
    "scheduled for",
    "tomorrow",
    "upcoming",
    "next week",
    "next month",
    "next year",
    "in the future",
    "is to",
    "are to",
    "about to",
    "due to launch",
    "due to ship",
    "due to release",
    // Negated-attribution tokens: the attribution verb is present
    // only in negated form, so the clause is not anchored to a
    // source at all (W9 sibling: unpublished/misstated/disconfirmed).
    "unpublished",
    "misstated",
    "misreported",
    "disconfirmed",
    "unsaid",
    "unannounced",
    "unreported",
    "unsubstantiated",
    "unverified",
];
const OPINION_MARKERS: &[&str] = &[
    "i think",
    "i believe",
    "in my opinion",
    "imo",
    "personally",
    "feels like",
    "seems like",
];
/// Phrasing that anchors a clause to its source, matched as whole
/// token sequences (W9 sibling): substring matching let negated
/// forms anchor a claim ("not confirmed", "unpublished",
/// "misstated" contains "stated"). Only an attributed clause (or a
/// human-attested summary, where the attestation covers the whole
/// text) may join the verified claim: the adapter's
/// "<feed> reported: ..." prefix covers its own clause only, so a
/// following unattributed clause must not ride inside the verified
/// claim on that prefix (W9).
const ATTRIBUTION_MARKERS: &[&str] = &[
    "reported",
    "reports",
    "according to",
    "per the",
    "announced",
    "announces",
    "said",
    "says",
    "published",
    "confirmed",
    "confirms",
    "stated",
    "states",
    "disclosed",
    "noted that",
    "wrote that",
];
/// Negation tokens that demote an attribution when they appear in
/// the few tokens before it ("not confirmed", "never announced",
/// "hasn't said", "failed to confirm" via the attribution verb).
const NEGATION_TOKENS: &[&str] = &[
    "not", "never", "no", "without", "failed", "fails", "refused", "refuses", "denied", "denies",
    "yet",
];

/// Word tokens of a normalized clause: alphanumerics and internal
/// apostrophes, so "won't" and "it'll" stay single tokens while
/// punctuation separates.
fn tokens(normalized: &str) -> Vec<&str> {
    normalized
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|word| word.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Start indices where the marker phrase occurs as whole tokens.
fn phrase_positions(words: &[&str], marker: &str) -> Vec<usize> {
    let phrase: Vec<&str> = marker.split_whitespace().collect();
    if phrase.is_empty() || words.len() < phrase.len() {
        return Vec::new();
    }
    (0..=words.len() - phrase.len())
        .filter(|start| words[*start..*start + phrase.len()] == phrase[..])
        .collect()
}

fn is_speculation(normalized: &str) -> bool {
    let words = tokens(normalized);
    if SPECULATION_MARKERS
        .iter()
        .any(|marker| !phrase_positions(&words, marker).is_empty())
    {
        return true;
    }
    // Future auxiliary as a whole token: will/shall/would, won't,
    // shan't, and 'll contractions. A noun use ("the founder's will
    // was read") also demotes; that is the fail-safe direction for a
    // verified label.
    words.iter().any(|word| {
        matches!(
            *word,
            "will" | "shall" | "would" | "won't" | "shan't" | "wouldn't"
        ) || word.ends_with("'ll")
    })
}

fn is_opinion(normalized: &str) -> bool {
    let words = tokens(normalized);
    OPINION_MARKERS
        .iter()
        .any(|marker| !phrase_positions(&words, marker).is_empty())
}

/// Token-bounded attribution with negation demotion: an attribution
/// occurrence anchors the clause only when no negation token sits
/// in the three tokens before it and it is not "reported by
/// no/nobody/none". One clean occurrence is enough; a clause whose
/// every attribution is negated is unattributed.
fn is_attributed(normalized: &str) -> bool {
    let words = tokens(normalized);
    ATTRIBUTION_MARKERS.iter().any(|marker| {
        phrase_positions(&words, marker).iter().any(|start| {
            let before = &words[start.saturating_sub(3)..*start];
            let negated_before = before
                .iter()
                .any(|word| NEGATION_TOKENS.contains(word) || word.ends_with("n't"));
            let after = *start + marker.split_whitespace().count();
            let negated_after = words.get(after).is_some_and(|word| *word == "by")
                && words
                    .get(after + 1)
                    .is_some_and(|word| matches!(*word, "no" | "nobody" | "none"));
            !negated_before && !negated_after
        })
    })
}

/// Split a sentence into clauses at separators that can carry an
/// unattributed rider past an attributed head (W9 sibling):
/// semicolons, commas, parentheses/brackets, spaced dashes, and
/// "while"/"whereas". Each clause is classified on its own
/// attribution; the colon in the adapter's "<feed> reported: ..."
/// prefix deliberately does not split, so the attribution stays
/// attached to the claim it anchors. Short fragments (< 12 chars)
/// are dropped when sibling clauses exist, mirroring sentence
/// handling; a lone short clause is kept for the caller to judge.
fn clauses(sentence: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = sentence.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        let spaced_dash = matches!(c, '-' | '–' | '—')
            && (index == 0 || chars[index - 1].is_whitespace())
            && (index + 1 >= chars.len() || chars[index + 1].is_whitespace());
        if matches!(c, ';' | ',' | '(' | ')' | '[' | ']') || spaced_dash {
            parts.push(std::mem::take(&mut current));
            index += 1;
            continue;
        }
        current.push(c);
        index += 1;
    }
    parts.push(current);
    // "while"/"whereas" as whole words split too.
    let mut split: Vec<String> = Vec::new();
    for part in parts {
        let mut rest = part.as_str();
        loop {
            let lower = rest.to_ascii_lowercase();
            let found = [" while ", " whereas "]
                .iter()
                .filter_map(|needle| lower.find(needle).map(|at| (at, needle.len())))
                .min_by_key(|(at, _)| *at);
            match found {
                Some((at, width)) => {
                    split.push(rest[..at].to_string());
                    rest = &rest[at + width..];
                }
                None => {
                    split.push(rest.to_string());
                    break;
                }
            }
        }
    }
    let cleaned: Vec<String> = split
        .into_iter()
        .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|part| !part.is_empty())
        .collect();
    if cleaned.len() <= 1 {
        return cleaned;
    }
    cleaned
        .into_iter()
        .filter(|part| part.chars().count() >= 12)
        .collect()
}

fn excerpt_sentences(excerpt: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    for c in excerpt.chars() {
        current.push(c);
        if matches!(c, '.' | '!' | '?') {
            let sentence = current.split_whitespace().collect::<Vec<_>>().join(" ");
            if sentence.chars().count() >= 12 {
                sentences.push(sentence);
            }
            current = String::new();
        }
    }
    sentences
}

/// Sentences of a summary (`what_happened`), including a trailing
/// fragment with no terminator: the fragment is classified like any
/// other sentence instead of being dropped from the claims while the
/// full text entered the brief verbatim (W9). Short fragments
/// (< 12 chars, e.g. abbreviation debris) are dropped here and, via
/// the reconstruction in `split_claims_detailed`, from the brief too.
fn summary_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        current.push(c);
        if matches!(c, '.' | '!' | '?') {
            let sentence = current.split_whitespace().collect::<Vec<_>>().join(" ");
            if sentence.chars().count() >= 12 {
                sentences.push(sentence);
            }
            current = String::new();
        }
    }
    let fragment = current.split_whitespace().collect::<Vec<_>>().join(" ");
    if fragment.chars().count() >= 12 {
        sentences.push(fragment);
    }
    if sentences.is_empty() {
        // No usable sentence: the whole summary is one claim and still
        // goes through the marker/attribution split.
        let whole = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !whole.is_empty() {
            sentences.push(whole);
        }
    }
    sentences
}

/// Separate facts from speculation and opinion.
///
/// The verified claim is never a blanket label over `what_happened`:
/// for summary kinds (news description, human-attested X/observation
/// summary) `what_happened` is sentence-split and the speculation /
/// opinion split applies to it exactly as to the excerpt, so a
/// forecast sentence in a feed description is stored as speculation,
/// not as a verified fact anchored only by URL presence. News
/// summaries are attribution-shaped by the adapter ("<feed> reported:
/// ..."), so the surviving verified claim asserts only that the
/// source reported it — and only that sentence: a later unattributed
/// or future-tense sentence is demoted to speculation, never verified
/// by riding on the first sentence's attribution (W9). Templated
/// kinds (market ledger frames, catalog entry, Reddit post-exists
/// line) keep one verified claim: their `what_happened` is generated
/// from bound evidence, not copied source prose. Neither speculation
/// nor opinion is ever renderable as fact.
///
/// Returns the claims plus the brief's `what_happened` reconstructed
/// from exactly the summary sentences that were kept in a claim, in
/// order and within the 500-char bound: no sentence or trailing
/// fragment enters the evidence verbatim without a claim label.
fn split_claims_detailed(candidate: &SourceCandidate) -> Result<(Vec<Claim>, String), String> {
    let source_ref = candidate
        .url
        .clone()
        .or_else(|| {
            candidate
                .attested_by
                .as_ref()
                .map(|actor| format!("attested_by:{actor}"))
        })
        .or_else(|| match candidate.source_kind {
            SourceKind::Market => Some(MARKET_URL.to_string()),
            _ => None,
        });
    let templated = matches!(
        candidate.source_kind,
        SourceKind::Market | SourceKind::Opportunity | SourceKind::Reddit
    );
    // A human attestation covers the whole summary text; a fetched
    // summary needs per-sentence attribution.
    let attested = candidate.attested_by.is_some();
    let mut verified_parts: Vec<String> = Vec::new();
    let mut extra_claims: Vec<Claim> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // Summary sentences kept in some claim, in order: the brief's
    // reconstructed `what_happened`.
    let mut kept_summary: Vec<String> = Vec::new();
    // `extract_only` sentences (the excerpt) contribute speculation /
    // opinion claims only; a factual-sounding excerpt sentence is not
    // promoted to a verified claim on URL presence alone.
    let classify_sentence = |sentence: &str,
                             extract_only: bool,
                             seen: &mut Vec<String>,
                             verified_parts: &mut Vec<String>,
                             extra_claims: &mut Vec<Claim>,
                             kept_summary: &mut Vec<String>| {
        let normalized = sentence
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if normalized.is_empty() || seen.contains(&normalized) {
            return;
        }
        seen.push(normalized.clone());
        // Summary sentences beyond the brief's 500-char bound are
        // dropped from claims and evidence alike, never truncated
        // into one but not the other.
        let kept_chars: usize = kept_summary.iter().map(|s| s.chars().count() + 1).sum();
        let fits = extract_only || kept_chars + sentence.chars().count() <= 500;
        if is_speculation(&normalized) {
            if fits && extra_claims.len() < 3 {
                extra_claims.push(Claim::speculation(truncate_chars(sentence, 500)));
                if !extract_only {
                    kept_summary.push(sentence.to_string());
                }
            }
        } else if is_opinion(&normalized) {
            if fits && extra_claims.len() < 3 {
                extra_claims.push(Claim::opinion(truncate_chars(sentence, 500)));
                if !extract_only {
                    kept_summary.push(sentence.to_string());
                }
            }
        } else if !extract_only && fits {
            if attested || is_attributed(&normalized) {
                verified_parts.push(sentence.to_string());
                kept_summary.push(sentence.to_string());
            } else if extra_claims.len() < 3 {
                // Factual-sounding but unattributed: demoted to
                // speculation (never renderable as fact) instead of
                // riding inside the verified claim.
                extra_claims.push(Claim::speculation(truncate_chars(sentence, 500)));
                kept_summary.push(sentence.to_string());
            }
        }
    };
    if templated {
        let whole = truncate_chars(&candidate.what_happened, 500);
        verified_parts.push(whole.clone());
        kept_summary.push(whole);
        seen.push(
            candidate
                .what_happened
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase(),
        );
    } else {
        // W9 sibling: classify per clause, not per sentence, so an
        // unattributed rider after ; , () - or "while" cannot ride
        // inside the verified claim on the head clause's attribution.
        for sentence in summary_sentences(&candidate.what_happened) {
            for clause in clauses(&sentence) {
                classify_sentence(
                    &clause,
                    false,
                    &mut seen,
                    &mut verified_parts,
                    &mut extra_claims,
                    &mut kept_summary,
                );
            }
        }
    }
    for sentence in excerpt_sentences(&candidate.excerpt) {
        for clause in clauses(&sentence) {
            classify_sentence(
                &clause,
                true,
                &mut seen,
                &mut verified_parts,
                &mut extra_claims,
                &mut kept_summary,
            );
        }
    }
    let mut claims = Vec::new();
    if !verified_parts.is_empty() {
        claims.push(Claim::verified(
            truncate_chars(&verified_parts.join(" "), 500),
            source_ref,
            None,
        )?);
    }
    claims.extend(extra_claims);
    if claims.is_empty() {
        return Err(
            "No claim could be separated from what_happened; refusing to label it verified.".into(),
        );
    }
    let what_happened = if kept_summary.is_empty() {
        // Only excerpt claims survived; the evidence text is the first
        // classified claim, never the raw summary verbatim.
        truncate_chars(&claims[0].statement, 500)
    } else {
        truncate_chars(&kept_summary.join(" "), 500)
    };
    Ok((claims, what_happened))
}

pub fn split_claims(candidate: &SourceCandidate) -> Result<Vec<Claim>, String> {
    split_claims_detailed(candidate).map(|(claims, _)| claims)
}

/// Structured angle hint, derived deterministically from the data. Templated
/// notes only; no invented prose.
pub fn contradiction_note(candidate: &SourceCandidate) -> ContradictionNote {
    match candidate.source_kind {
        SourceKind::Market => {
            if let Some(snapshot) = &candidate.market_snapshot {
                if let EvidenceData::Market(observations) = snapshot.data() {
                    for observation in observations {
                        let change = observation.fields().price_change_percent.value();
                        let symbol = &observation.pair().symbol;
                        if change.abs() < rust_decimal::Decimal::new(1, 1) {
                            return ContradictionNote {
                                kind: ContradictionKind::OverlookedDetail,
                                note: truncate_chars(
                                    &format!(
                                        "{} was recorded with a near-flat daily change; the stillness is the detail.",
                                        observation.pair().label
                                    ),
                                    200,
                                ),
                                fact_ids: vec![format!("{symbol}.priceChangePercent")],
                            };
                        }
                        if change.abs() >= rust_decimal::Decimal::new(50, 1) {
                            return ContradictionNote {
                                kind: ContradictionKind::Contradiction,
                                note: truncate_chars(
                                    &format!(
                                        "{} moved sharply over the daily window while the recorded price is a single quiet number.",
                                        observation.pair().label
                                    ),
                                    200,
                                ),
                                fact_ids: vec![
                                    format!("{symbol}.lastPrice"),
                                    format!("{symbol}.priceChangePercent"),
                                ],
                            };
                        }
                    }
                }
            }
            ContradictionNote::none()
        }
        SourceKind::Opportunity => {
            if let Some(entry) = &candidate.opportunity {
                if entry.costs() == Costs::GasOnly {
                    return ContradictionNote {
                        kind: ContradictionKind::Irony,
                        note: "Listed as free, yet the gas is still paid by the user.".into(),
                        fact_ids: vec!["op.costs".into()],
                    };
                }
            }
            ContradictionNote::none()
        }
        SourceKind::Reddit => {
            if let (Some(score), Some(comments)) = (candidate.score, candidate.comment_count) {
                if score >= 1000 && comments < 10 {
                    return ContradictionNote {
                        kind: ContradictionKind::Irony,
                        note: "Heavily upvoted, barely discussed; approval without conversation."
                            .into(),
                        fact_ids: Vec::new(),
                    };
                }
            }
            ContradictionNote::none()
        }
        SourceKind::XPost => {
            if candidate.why_it_matters.trim().is_empty() {
                ContradictionNote::none()
            } else {
                ContradictionNote {
                    kind: ContradictionKind::OverlookedDetail,
                    note: truncate_chars(&candidate.why_it_matters, 200),
                    fact_ids: Vec::new(),
                }
            }
        }
        SourceKind::News | SourceKind::Observation => ContradictionNote::none(),
    }
}

fn category_hint(kind: SourceKind) -> Option<Category> {
    Some(match kind {
        SourceKind::Market | SourceKind::Opportunity => Category::C,
        SourceKind::XPost | SourceKind::Reddit | SourceKind::News => Category::B,
        SourceKind::Observation => Category::A,
    })
}

fn brief_facts(candidate: &SourceCandidate) -> Vec<BriefFact> {
    match candidate.source_kind {
        SourceKind::Market => candidate
            .market_snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .ledger()
                    .facts
                    .values()
                    .map(|fact| BriefFact {
                        id: fact.id.clone(),
                        subject: fact.subject.clone(),
                        kind: fact.kind.clone(),
                        value: match &fact.value {
                            FactValue::Decimal(d) => d.exact(),
                            FactValue::Integer(n) => n.to_string(),
                            FactValue::Text(t) => t.clone(),
                            FactValue::Timestamp(t) => t.to_rfc3339(),
                            FactValue::Unknown => "unknown".into(),
                        },
                        unit: fact.unit.clone(),
                        window: fact.window.clone(),
                        source_path: fact.source_path.clone(),
                        evidence_url: fact.evidence_url.clone(),
                        permitted_frames: fact.permitted_frames.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        SourceKind::Opportunity => candidate
            .opportunity
            .as_ref()
            .map(|entry| {
                let fact = |key: &str, value: String, unit: &str| BriefFact {
                    id: format!("op.{key}"),
                    subject: entry.display_name().into(),
                    kind: key.into(),
                    value,
                    unit: unit.into(),
                    window: "human-verified".into(),
                    source_path: format!("opportunities[{}].{key}", entry.id()),
                    evidence_url: Some(entry.verification_url().into()),
                    permitted_frames: Vec::new(),
                };
                vec![
                    fact("project", entry.display_name().into(), "entity"),
                    fact("free", entry.what_is_free().into(), "item"),
                    fact(
                        "costs",
                        match entry.costs() {
                            Costs::FullyFree => "no cost".into(),
                            Costs::GasOnly => "gas paid by the user".into(),
                        },
                        "costs",
                    ),
                    fact(
                        "deadline",
                        entry
                            .deadline()
                            .map(|t| t.to_rfc3339())
                            .unwrap_or_else(|| "unknown".into()),
                        "UTC",
                    ),
                    fact("official_url", entry.official_url().into(), "URL"),
                    fact("verified_at", entry.verified_at().to_rfc3339(), "UTC"),
                ]
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Build the brief for a verified, unsaturated candidate. Construction
/// failure (e.g. a verified claim with nothing to anchor it) is an
/// `unverified` rejection, never a half-built brief.
pub fn build_brief(
    candidate: &SourceCandidate,
    config: &ResearchConfig,
    cycle_id: &str,
    brief_id: String,
    now: DateTime<Utc>,
) -> Result<ResearchBrief, Box<Rejection>> {
    let (claims, what_happened) = split_claims_detailed(candidate)
        .map_err(|detail| Box::new(Rejection::of(candidate, ReasonCode::Unverified, detail)))?;
    let deadline = freshness_deadline(candidate, config).ok_or_else(|| {
        Box::new(Rejection::of(
            candidate,
            ReasonCode::Unverified,
            "no freshness deadline can be computed",
        ))
    })?;
    let (frame_ids, snapshot_hash, market_close_at) = match &candidate.market_snapshot {
        Some(snapshot) if candidate.source_kind == SourceKind::Market => {
            let frames = snapshot
                .ledger()
                .frames
                .keys()
                .filter(|id| render_frame_en(snapshot, id).is_some())
                .cloned()
                .collect();
            let close = match snapshot.data() {
                EvidenceData::Market(observations) => {
                    observations.iter().map(|o| o.close_time()).min()
                }
                _ => None,
            };
            (frames, Some(snapshot.hash().to_string()), close)
        }
        _ => (Vec::new(), None, None),
    };
    let brief = ResearchBrief {
        brief_id,
        cycle_id: cycle_id.to_string(),
        created_at_utc: now,
        topic: truncate_chars(&candidate.title, 160),
        category_hint: category_hint(candidate.source_kind),
        source_kind: candidate.source_kind,
        source_url: match candidate.source_kind {
            SourceKind::Observation => None,
            SourceKind::Market => Some(MARKET_URL.to_string()),
            SourceKind::Opportunity => candidate
                .opportunity
                .as_ref()
                .map(|entry| entry.verification_url().to_string()),
            _ => candidate.url.clone(),
        },
        source_name: candidate.source_name.clone(),
        source_published_at: match candidate.source_kind {
            SourceKind::Observation => None,
            _ => candidate.published_at,
        },
        source_fetched_at: candidate.fetched_at,
        observed_at: candidate.observed_at,
        verification_method: candidate.verification_method,
        attested_by: candidate.attested_by.clone(),
        // W9: reconstructed from classified sentences, never the raw
        // summary verbatim (see split_claims_detailed).
        what_happened,
        why_it_matters: truncate_chars(&candidate.why_it_matters, 300),
        contradiction: contradiction_note(candidate),
        facts: brief_facts(candidate),
        claims,
        saturation: Saturation {
            status: SaturationStatus::Fresh,
            reason: String::new(),
            prior_cycle_ids: Vec::new(),
        },
        freshness_deadline: deadline,
        research_rules_version: RESEARCH_RULES_VERSION.into(),
        frame_ids,
        official_url: candidate
            .opportunity
            .as_ref()
            .map(|entry| entry.official_url().to_string()),
        opportunity_id: candidate
            .opportunity
            .as_ref()
            .map(|entry| entry.id().to_string()),
        opportunity_version_hash: candidate
            .opportunity
            .as_ref()
            .map(|entry| entry.version_hash().to_string()),
        snapshot_hash,
        market_close_at,
        market_snapshot: candidate.market_snapshot.clone(),
    };
    let errors = brief.schema_errors();
    if errors.is_empty() {
        Ok(brief)
    } else {
        Err(Box::new(Rejection::of(
            candidate,
            ReasonCode::Unverified,
            format!("brief construction failed: {}", errors.join(" ")),
        )))
    }
}

/// Wrap a fetched Binance snapshot as a market candidate. Facts and frame
/// IDs come from the existing ledger; nothing is re-derived here.
pub fn market_candidate(snapshot: Arc<EvidenceSnapshot>, now: DateTime<Utc>) -> SourceCandidate {
    let (labels, close) = match snapshot.data() {
        EvidenceData::Market(observations) => (
            observations
                .iter()
                .map(|o| o.pair().label.clone())
                .collect::<Vec<_>>(),
            observations.iter().map(|o| o.close_time()).min(),
        ),
        _ => (Vec::new(), None),
    };
    let frames: Vec<String> = snapshot
        .ledger()
        .frames
        .keys()
        .filter(|id| render_frame_en(&snapshot, id).is_some())
        .filter_map(|id| render_frame_en(&snapshot, id))
        .collect();
    let mut candidate = SourceCandidate::new(
        SourceKind::Market,
        "Binance",
        truncate_chars(&format!("{} market observation", labels.join(", ")), 160),
        now,
    );
    candidate.url = Some(MARKET_URL.to_string());
    candidate.published_at = close;
    candidate.fetched_at = snapshot.fetched_at();
    candidate.verification_method = VerificationMethod::Fetched;
    candidate.what_happened = truncate_chars(&frames.join(" "), 500);
    candidate.why_it_matters =
        "A verified Binance market observation is available for commentary.".into();
    candidate.market_snapshot = Some(snapshot);
    candidate
}

/// Wrap one catalog entry as an opportunity candidate. The catalog is the
/// human-verified input boundary, so verification is `human_attested`.
pub fn opportunity_candidate(entry: Opportunity, now: DateTime<Utc>) -> SourceCandidate {
    let costs = match entry.costs() {
        Costs::FullyFree => "no cost",
        Costs::GasOnly => "gas paid by the user",
    };
    let mut candidate = SourceCandidate::new(
        SourceKind::Opportunity,
        entry.display_name().to_string(),
        truncate_chars(
            &format!(
                "{}: {} ({})",
                entry.display_name(),
                entry.what_is_free(),
                costs
            ),
            160,
        ),
        now,
    );
    candidate.url = Some(entry.verification_url().to_string());
    candidate.published_at = Some(entry.verified_at());
    candidate.verification_method = VerificationMethod::HumanAttested;
    candidate.attested_by = Some("opportunities-catalog".into());
    candidate.what_happened = truncate_chars(
        &format!(
            "{} offers {} with {}.",
            entry.display_name(),
            entry.what_is_free(),
            costs
        ),
        500,
    );
    candidate.why_it_matters =
        "A human-verified opportunity is open; eligibility is never guaranteed.".into();
    candidate.opportunity = Some(entry);
    candidate
}
