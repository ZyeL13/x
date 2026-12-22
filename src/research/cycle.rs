//! Cycle orchestration: collect -> verify -> classify -> select.
//! Deterministic given the same inputs and clock: stable sorts everywhere,
//! no hash-map iteration leaks into the output. Zero model calls by
//! construction: this module (and the whole research tree) never imports
//! the provider layer.
use super::{
    brief::{ResearchBrief, TrendRadarEntry},
    classify,
    sources::{
        news::NewsAdapter, observations::ObservationsAdapter, reddit::RedditAdapter,
        x::XManualAdapter, MarketAdapter, OpportunityAdapter, ResearchConfig, SourceAdapter,
        SourceCandidate, SourceError,
    },
    verify::{self, ReasonCode, Rejection},
};
use crate::{domain::evidence::EvidenceSnapshot, sources::opportunities::Opportunity};
use chrono::{DateTime, Utc};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleStatus {
    /// At least `briefs_min` live briefs were emitted.
    BriefsEmitted,
    /// Live briefs were emitted but fewer than the configured
    /// `briefs_min`: a degraded cycle (e.g. only the market brief
    /// survived source failures). The briefs still emit -- suppressing
    /// a verified market brief because other sources failed would
    /// contradict the degradation design -- but the shortfall is an
    /// explicit, recorded outcome, never silent.
    BriefsEmittedBelowMin,
    /// No verified brief survived. A Research outcome, never a Persona
    /// failure; Persona is not invoked on an empty brief set.
    CycleEmpty,
}

#[derive(Debug)]
pub struct CycleOutcome {
    pub cycle_id: String,
    pub status: CycleStatus,
    pub briefs: Vec<ResearchBrief>,
    pub radar: Vec<TrendRadarEntry>,
    /// Every collected candidate that did not become a brief, plus one
    /// entry per failed source, each with a reason code.
    pub rejections: Vec<Rejection>,
    pub source_errors: Vec<SourceError>,
    pub candidates_collected: usize,
    /// Whether the emitted brief count met `config.briefs_min`.
    pub briefs_min_met: bool,
}

/// The default adapter set for a cycle: Reddit, news, X manual intake,
/// observations, plus the folded-in market snapshot and opportunity
/// catalog entries passed in by the caller (Phase B owns fetching those
/// through the existing paths).
pub fn default_adapters(
    config: &ResearchConfig,
    market_snapshot: Option<Arc<EvidenceSnapshot>>,
    opportunities: Vec<Opportunity>,
) -> Vec<Box<dyn SourceAdapter>> {
    vec![
        Box::new(RedditAdapter {
            subs: config.reddit_subs.clone(),
            base_url: config.reddit_base_url.clone(),
            limit_per_sub: config.reddit_limit_per_sub,
            user_agent: config.user_agent.clone(),
        }),
        Box::new(NewsAdapter {
            feeds: config.news_feeds.clone(),
            limit_per_feed: config.news_limit_per_feed,
            user_agent: config.user_agent.clone(),
        }),
        Box::new(XManualAdapter {
            path: config.trends_path.clone(),
        }),
        Box::new(ObservationsAdapter {
            path: config.observations_path.clone(),
        }),
        Box::new(MarketAdapter {
            snapshot: market_snapshot,
        }),
        Box::new(OpportunityAdapter {
            entries: opportunities,
        }),
    ]
}

/// Deterministic ranking key: freshest first, then source kind, then
/// title, then URL. No randomness, no insertion-order dependence beyond
/// the collected order for exact ties.
fn rank_key(candidate: &SourceCandidate) -> (i64, u8, String, String) {
    let published = candidate
        .published_at
        .or(candidate.observed_at)
        .map(|t| -t.timestamp_millis())
        .unwrap_or(i64::MAX);
    let kind_rank = match candidate.source_kind {
        super::brief::SourceKind::Market => 0,
        super::brief::SourceKind::Opportunity => 1,
        super::brief::SourceKind::XPost => 2,
        super::brief::SourceKind::Reddit => 3,
        super::brief::SourceKind::News => 4,
        super::brief::SourceKind::Observation => 5,
    };
    (
        published,
        kind_rank,
        candidate.title.clone(),
        candidate.url.clone().unwrap_or_default(),
    )
}

/// Run one research cycle. `prior_briefs` is the saturation window data
/// (Phase B queries it from the audit log). Emits between zero and
/// `config.briefs_max` briefs, selecting maximally toward
/// `config.briefs_min`: if fewer than `briefs_min` verified candidates
/// exist, what exists is emitted with `BriefsEmittedBelowMin` status
/// (possibly zero, which is the `cycle_empty` outcome, not an error),
/// so a below-minimum cycle is always visible in the outcome and the
/// rejection log instead of silently invoking Persona on one brief.
pub fn run_cycle(
    config: &ResearchConfig,
    cycle_id: &str,
    mut adapters: Vec<Box<dyn SourceAdapter>>,
    prior_briefs: &[ResearchBrief],
    now: DateTime<Utc>,
) -> CycleOutcome {
    let mut collected: Vec<SourceCandidate> = Vec::new();
    let mut rejections: Vec<Rejection> = Vec::new();
    let mut source_errors: Vec<SourceError> = Vec::new();
    for adapter in &mut adapters {
        match adapter.collect(now) {
            Ok(outcome) => {
                for error in outcome.errors {
                    rejections.push(Rejection {
                        source_kind: None,
                        source_name: error.source.clone(),
                        title: error.source.clone(),
                        source_url: None,
                        reason_code: ReasonCode::FetchFailed,
                        detail: error.message.clone(),
                        prior_cycle_ids: Vec::new(),
                    });
                    source_errors.push(error);
                }
                collected.extend(outcome.candidates);
            }
            Err(error) => {
                rejections.push(Rejection {
                    source_kind: None,
                    source_name: error.source.clone(),
                    title: error.source.clone(),
                    source_url: None,
                    reason_code: ReasonCode::FetchFailed,
                    detail: error.message.clone(),
                    prior_cycle_ids: Vec::new(),
                });
                source_errors.push(error);
            }
        }
    }
    let candidates_collected = collected.len();
    collected.sort_by_cached_key(rank_key);

    // Verify, then saturation against prior briefs and this cycle's
    // already-accepted candidates (in rank order, so the freshest copy of
    // a duplicated topic wins).
    let mut accepted: Vec<SourceCandidate> = Vec::new();
    for candidate in collected {
        if let Err(rejection) = verify::verify(&candidate, config, now) {
            rejections.push(*rejection);
            continue;
        }
        if let Some(rejection) =
            classify::saturation_rejection(&candidate, config, now, prior_briefs, &accepted)
        {
            rejections.push(rejection);
            continue;
        }
        accepted.push(candidate);
    }

    // Select up to briefs_max with source diversity: first pass takes the
    // best-ranked candidate of each source kind, second pass fills the
    // remaining slots in rank order.
    let max = config.briefs_max.max(1);
    let mut selected: Vec<SourceCandidate> = Vec::new();
    let mut rest: Vec<SourceCandidate> = Vec::new();
    let mut kinds_seen = std::collections::BTreeSet::new();
    for candidate in accepted {
        if selected.len() < max && kinds_seen.insert(candidate.source_kind) {
            selected.push(candidate);
        } else {
            rest.push(candidate);
        }
    }
    for candidate in rest {
        if selected.len() < max {
            selected.push(candidate);
        } else {
            rejections.push(Rejection::of(
                &candidate,
                ReasonCode::NotSelected,
                "verified but outside this cycle's brief selection",
            ));
        }
    }
    selected.sort_by_cached_key(rank_key);

    let mut briefs = Vec::new();
    for (index, candidate) in selected.iter().enumerate() {
        let brief_id = format!("r-{cycle_id}-{}", index + 1);
        match classify::build_brief(candidate, config, cycle_id, brief_id, now) {
            Ok(brief) => briefs.push(brief),
            Err(rejection) => rejections.push(*rejection),
        }
    }
    // A brief whose freshness deadline already passed is dropped, not
    // handed to Persona.
    briefs.retain(|brief| brief.freshness_deadline > now);
    for (index, brief) in briefs.iter_mut().enumerate() {
        brief.brief_id = format!("r-{cycle_id}-{}", index + 1);
    }
    let radar = briefs.iter().map(|brief| brief.radar_entry()).collect();
    let briefs_min_met = briefs.len() >= config.briefs_min;
    if !briefs.is_empty() && !briefs_min_met {
        rejections.push(Rejection {
            source_kind: None,
            source_name: "research_cycle".into(),
            title: "briefs_min".into(),
            source_url: None,
            reason_code: ReasonCode::NotSelected,
            detail: format!(
                "cycle emitted {} brief(s), below the configured briefs_min {}; degraded cycle, briefs still emit",
                briefs.len(),
                config.briefs_min
            ),
            prior_cycle_ids: Vec::new(),
        });
    }
    let status = if briefs.is_empty() {
        CycleStatus::CycleEmpty
    } else if briefs_min_met {
        CycleStatus::BriefsEmitted
    } else {
        CycleStatus::BriefsEmittedBelowMin
    };
    CycleOutcome {
        cycle_id: cycle_id.to_string(),
        status,
        briefs,
        radar,
        rejections,
        source_errors,
        candidates_collected,
        briefs_min_met,
    }
}
