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
    "set to",
    "aims to",
    "hopes to",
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
/// source reported it. Templated kinds (market ledger frames,
/// catalog entry, Reddit post-exists line) keep one verified claim:
/// their `what_happened` is generated from bound evidence, not copied
/// source prose. Neither speculation nor opinion is ever renderable
/// as fact.
pub fn split_claims(candidate: &SourceCandidate) -> Result<Vec<Claim>, String> {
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
    let mut verified_parts: Vec<String> = Vec::new();
    let mut extra_claims: Vec<Claim> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // `extract_only` sentences (the excerpt) contribute speculation /
    // opinion claims only; a factual-sounding excerpt sentence is not
    // promoted to a verified claim on URL presence alone.
    let classify_sentence = |sentence: &str,
                             extract_only: bool,
                             seen: &mut Vec<String>,
                             verified_parts: &mut Vec<String>,
                             extra_claims: &mut Vec<Claim>| {
        let normalized = sentence
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if normalized.is_empty() || seen.contains(&normalized) {
            return;
        }
        seen.push(normalized.clone());
        if SPECULATION_MARKERS.iter().any(|m| normalized.contains(m)) {
            if extra_claims.len() < 3 {
                extra_claims.push(Claim::speculation(truncate_chars(sentence, 500)));
            }
        } else if OPINION_MARKERS.iter().any(|m| normalized.contains(m)) {
            if extra_claims.len() < 3 {
                extra_claims.push(Claim::opinion(truncate_chars(sentence, 500)));
            }
        } else if !extract_only {
            verified_parts.push(sentence.to_string());
        }
    };
    if templated {
        verified_parts.push(truncate_chars(&candidate.what_happened, 500));
        seen.push(
            candidate
                .what_happened
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase(),
        );
    } else {
        let sentences = excerpt_sentences(&candidate.what_happened);
        if sentences.is_empty() {
            // No sentence terminator: the whole summary is one claim
            // and still goes through the marker split.
            let whole = candidate
                .what_happened
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !whole.is_empty() {
                classify_sentence(
                    &whole,
                    false,
                    &mut seen,
                    &mut verified_parts,
                    &mut extra_claims,
                );
            }
        } else {
            for sentence in &sentences {
                classify_sentence(
                    sentence,
                    false,
                    &mut seen,
                    &mut verified_parts,
                    &mut extra_claims,
                );
            }
        }
    }
    for sentence in excerpt_sentences(&candidate.excerpt) {
        classify_sentence(
            &sentence,
            true,
            &mut seen,
            &mut verified_parts,
            &mut extra_claims,
        );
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
    Ok(claims)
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
    let claims = split_claims(candidate)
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
        what_happened: truncate_chars(&candidate.what_happened, 500),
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
