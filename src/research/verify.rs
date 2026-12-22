//! Deterministic verification gates (design section 2.3, R-* rules).
//! A candidate that fails here never reaches Persona; the rejection is
//! recorded with a reason code, never silently dropped.
use super::{
    brief::{SourceKind, VerificationMethod},
    sources::{ResearchConfig, SourceCandidate},
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    Stale,
    WrongDate,
    Fabricated,
    Unverified,
    Saturated,
    FetchFailed,
    OutOfScope,
    /// Verified but not selected this cycle (brief cap / diversity ranking).
    /// Recorded so the rejection log covers every collected candidate.
    NotSelected,
}
impl ReasonCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stale => "stale",
            Self::WrongDate => "wrong_date",
            Self::Fabricated => "fabricated",
            Self::Unverified => "unverified",
            Self::Saturated => "saturated",
            Self::FetchFailed => "fetch_failed",
            Self::OutOfScope => "out_of_scope",
            Self::NotSelected => "not_selected",
        }
    }
}

/// One rejected candidate (or failed source) in the cycle rejection log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rejection {
    pub source_kind: Option<SourceKind>,
    pub source_name: String,
    pub title: String,
    pub source_url: Option<String>,
    pub reason_code: ReasonCode,
    pub detail: String,
    pub prior_cycle_ids: Vec<String>,
}
impl Rejection {
    pub fn of(
        candidate: &SourceCandidate,
        reason_code: ReasonCode,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            source_kind: Some(candidate.source_kind),
            source_name: candidate.source_name.clone(),
            title: candidate.title.clone(),
            source_url: candidate.url.clone(),
            reason_code,
            detail: detail.into(),
            prior_cycle_ids: Vec::new(),
        }
    }
}

fn https_url_ok(url: &str) -> bool {
    // ASCII only, no userinfo-shaped authority ("https://www.reddit.com@evil.example/"
    // names evil.example as host), dotted host of plain labels with an
    // optional numeric port.
    url.len() <= 512
        && url.starts_with("https://")
        && url.is_ascii()
        && !url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
        && url[8..].split('/').next().is_some_and(|authority| {
            if authority.contains('@') {
                return false;
            }
            let host = match authority.rsplit_once(':') {
                Some((host, port)) => {
                    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                        return false;
                    }
                    host
                }
                None => authority,
            };
            host.contains('.')
                && host.split('.').all(|label| {
                    !label.is_empty()
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                })
        })
}

/// Freshness bound for a candidate kind, from config (design section 2.4).
pub fn freshness_bound(kind: SourceKind, config: &ResearchConfig) -> TimeDelta {
    match kind {
        SourceKind::XPost | SourceKind::Reddit => TimeDelta::hours(config.trend_freshness_hours),
        SourceKind::News => TimeDelta::hours(config.news_freshness_hours),
        SourceKind::Observation => TimeDelta::hours(config.observation_freshness_hours),
        // Market/opportunity currentness is stage-based (PE-CURRENT); the
        // brief deadline below is the generation-stage bound.
        SourceKind::Market => TimeDelta::minutes(15),
        SourceKind::Opportunity => TimeDelta::hours(24),
    }
}

/// The instant after which a brief from this candidate is no longer live.
pub fn freshness_deadline(
    candidate: &SourceCandidate,
    config: &ResearchConfig,
) -> Option<DateTime<Utc>> {
    match candidate.source_kind {
        SourceKind::Market => candidate
            .market_snapshot
            .as_ref()
            .and_then(|snapshot| match snapshot.data() {
                crate::domain::evidence::EvidenceData::Market(observations) => {
                    observations.iter().map(|o| o.close_time()).min()
                }
                _ => None,
            })
            .map(|close| close + TimeDelta::minutes(15)),
        SourceKind::Opportunity => candidate.opportunity.as_ref().map(|entry| {
            let verified_deadline = entry.verified_at() + TimeDelta::hours(24);
            entry
                .deadline()
                .map_or(verified_deadline, |d| d.min(verified_deadline))
        }),
        kind => candidate
            .published_at
            .map(|published| published + freshness_bound(kind, config)),
    }
}

/// Verify one candidate. `Ok(())` means it may be classified into a brief;
/// saturation is checked separately in `classify` because it needs the
/// prior-brief window.
pub fn verify(
    candidate: &SourceCandidate,
    config: &ResearchConfig,
    now: DateTime<Utc>,
) -> Result<(), Box<Rejection>> {
    let reject =
        |code, detail: &str| Err(Box::new(Rejection::of(candidate, code, detail.to_string())));
    // R-FABRICATED: the claimed thing does not exist in the source.
    if candidate.title.trim().is_empty() {
        return reject(ReasonCode::Fabricated, "empty title");
    }
    if candidate.what_happened.trim().is_empty() {
        return reject(ReasonCode::Fabricated, "empty what_happened summary");
    }
    match candidate.source_kind {
        SourceKind::Observation => {
            if candidate.url.is_some() {
                return reject(
                    ReasonCode::Fabricated,
                    "an observation candidate must not carry a source URL",
                );
            }
        }
        SourceKind::Market => {
            if candidate.market_snapshot.is_none() {
                return reject(
                    ReasonCode::Fabricated,
                    "market candidate without bound evidence snapshot",
                );
            }
        }
        SourceKind::Opportunity => {
            if candidate.opportunity.is_none() {
                return reject(
                    ReasonCode::Fabricated,
                    "opportunity candidate without a catalog entry",
                );
            }
        }
        _ => match candidate.url.as_deref() {
            None => return reject(ReasonCode::Fabricated, "missing source URL"),
            Some(url) if !https_url_ok(url) => {
                return reject(
                    ReasonCode::Fabricated,
                    "source URL is not a bounded HTTPS URL",
                );
            }
            _ => {}
        },
    }
    if candidate.verification_method == VerificationMethod::HumanAttested
        && candidate.attested_by.as_deref().is_none_or(str::is_empty)
    {
        return reject(
            ReasonCode::Fabricated,
            "human_attested candidate without an attesting actor",
        );
    }
    if !candidate.in_scope {
        return reject(
            ReasonCode::OutOfScope,
            "adapter marked the candidate out of scope",
        );
    }
    // R-UNVERIFIED: nothing solid enough to verify against.
    if candidate.verification_method == VerificationMethod::SearchSnippet {
        return reject(
            ReasonCode::Unverified,
            "search-snippet-only verification is not usable",
        );
    }
    let published = match candidate.source_kind {
        SourceKind::Observation => candidate.observed_at.or(candidate.published_at),
        _ => candidate.published_at,
    };
    let Some(published) = published else {
        return reject(
            ReasonCode::Unverified,
            "no parseable source publication date",
        );
    };
    // R-WRONG-DATE: claimed date disagrees with the source date.
    if let Some(claimed) = candidate.claimed_published_at {
        if (claimed - published).num_milliseconds().abs() > TimeDelta::hours(1).num_milliseconds() {
            return reject(
                ReasonCode::WrongDate,
                "claimed publication date differs from the source date by over one hour",
            );
        }
    }
    if published > now + TimeDelta::minutes(5) {
        return reject(
            ReasonCode::WrongDate,
            "source publication date is in the future",
        );
    }
    // R-STALE: outside the freshness bound for its kind. Exactly at the
    // bound is still fresh; one millisecond past it is stale.
    match candidate.source_kind {
        SourceKind::Market => {
            let snapshot = candidate.market_snapshot.as_ref().expect("checked above");
            if let crate::domain::evidence::EvidenceData::Market(observations) = snapshot.data() {
                if observations.iter().any(|o| {
                    o.close_time() < now - TimeDelta::minutes(15)
                        || o.close_time() > now + TimeDelta::minutes(5)
                }) {
                    return reject(
                        ReasonCode::Stale,
                        "market observation close time is outside the generation freshness window",
                    );
                }
            }
        }
        SourceKind::Opportunity => {
            let entry = candidate.opportunity.as_ref().expect("checked above");
            if entry.supply() == Some(0) {
                return reject(
                    ReasonCode::OutOfScope,
                    "announced supply is zero; the opportunity is ineligible",
                );
            }
            let errors = entry.current_errors(now, Some(entry.version_hash()));
            if !errors.is_empty() {
                return reject(ReasonCode::Stale, &errors.join(" "));
            }
        }
        kind => {
            if now - published > freshness_bound(kind, config) {
                return reject(
                    ReasonCode::Stale,
                    "source publication date is older than the freshness bound for its kind",
                );
            }
        }
    }
    Ok(())
}
