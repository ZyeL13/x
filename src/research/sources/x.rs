//! X trends via manual intake only (design section 6). There is no X
//! client, X auth, or x.com scraping anywhere in this application; a human
//! supplies `inputs/trends.json` and attests each entry. A missing file is
//! zero candidates, not an error. A malformed file fails closed: no briefs
//! from it, and the error is recorded in the cycle rejection log.
use super::{
    is_example_marker, truncate_chars, CollectOutcome, SourceAdapter, SourceCandidate, SourceError,
};
use crate::research::brief::{SourceKind, VerificationMethod};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::PathBuf;

pub struct XManualAdapter {
    pub path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrendsFile {
    schema_version: u32,
    trends: Vec<Trend>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trend {
    url: String,
    topic: String,
    what_happened: String,
    #[serde(default)]
    why_it_matters: Option<String>,
    published_at: String,
    attested_by: String,
    #[serde(default)]
    note: Option<String>,
}

impl SourceAdapter for XManualAdapter {
    fn name(&self) -> &str {
        "x_manual"
    }
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(CollectOutcome::default());
            }
            Err(e) => {
                return Err(SourceError::new(
                    "x_manual",
                    format!("cannot read {}: {e}", self.path.display()),
                ));
            }
        };
        if bytes.len() > 256 * 1024 {
            return Err(SourceError::new(
                "x_manual",
                "trends file exceeds 256 KiB; refusing it whole (fail closed)",
            ));
        }
        let file: TrendsFile = serde_json::from_slice(&bytes).map_err(|e| {
            SourceError::new(
                "x_manual",
                format!("malformed trends file, no briefs from it (fail closed): {e}"),
            )
        })?;
        if file.schema_version != 1 {
            return Err(SourceError::new(
                "x_manual",
                format!(
                    "trends schema_version must be 1, got {}; no briefs from it (fail closed)",
                    file.schema_version
                ),
            ));
        }
        if file.trends.len() > 50 {
            return Err(SourceError::new(
                "x_manual",
                "trends file holds more than 50 entries; refusing it whole (fail closed)",
            ));
        }
        // Collect-time validation is the import-time validation: a
        // file that `research import` would refuse (bad URL, oversized
        // fields, EXAMPLE entries) yields no candidates here either,
        // instead of weaker collect-time truncation.
        if let Err(detail) = validate_trends(&file) {
            return Err(SourceError::new(
                "x_manual",
                format!("invalid trends file, no briefs from it (fail closed): {detail}"),
            ));
        }
        let mut candidates = Vec::new();
        for trend in file.trends {
            let published = DateTime::parse_from_rfc3339(&trend.published_at)
                .map(|t| t.with_timezone(&Utc))
                .map_err(|_| {
                    SourceError::new(
                        "x_manual",
                        format!(
                            "trend {:?} has an unparseable published_at; no briefs from this file (fail closed)",
                            trend.topic
                        ),
                    )
                })?;
            let mut candidate =
                SourceCandidate::new(SourceKind::XPost, "X", trend.topic.clone(), now);
            candidate.url = Some(trend.url);
            candidate.published_at = Some(published);
            candidate.claimed_published_at = Some(published);
            candidate.verification_method = VerificationMethod::HumanAttested;
            candidate.attested_by = Some(trend.attested_by);
            candidate.what_happened = truncate_chars(&trend.what_happened, 500);
            candidate.why_it_matters = trend
                .why_it_matters
                .as_deref()
                .map(|why| truncate_chars(why, 300))
                .unwrap_or_default();
            candidate.excerpt = trend.note.unwrap_or_default();
            candidates.push(candidate);
        }
        Ok(CollectOutcome {
            candidates,
            errors: Vec::new(),
        })
    }
}

/// Strict validation of a trends file, shared by `research import`
/// and collect time: field bounds, HTTPS URL shape, parseable dates,
/// and the EXAMPLE-entry guard. Returns the entry count.
fn validate_trends(file: &TrendsFile) -> Result<usize, String> {
    if file.schema_version != 1 {
        return Err(format!(
            "trends schema_version must be 1, got {}",
            file.schema_version
        ));
    }
    if file.trends.len() > 50 {
        return Err("trends file holds more than 50 entries".into());
    }
    for trend in &file.trends {
        if is_example_marker(
            Some(&trend.attested_by),
            &[
                &trend.topic,
                &trend.what_happened,
                trend.why_it_matters.as_deref().unwrap_or(""),
                trend.note.as_deref().unwrap_or(""),
            ],
        ) {
            return Err(format!(
                "trend {:?} is an EXAMPLE entry; replace it with a real human-attested trend",
                trend.topic
            ));
        }
        if !crate::app::two_engines::valid_shared_url(&trend.url) {
            return Err(format!(
                "trend {:?} url must be an HTTPS URL of at most 512 bytes",
                trend.topic
            ));
        }
        if trend.topic.trim().is_empty() || trend.topic.chars().count() > 200 {
            return Err("a trend topic is empty or over 200 characters".into());
        }
        if trend.what_happened.trim().is_empty() || trend.what_happened.chars().count() > 500 {
            return Err(format!(
                "trend {:?} what_happened is empty or over 500 characters",
                trend.topic
            ));
        }
        if trend.attested_by.trim().is_empty() || trend.attested_by.chars().count() > 100 {
            return Err(format!(
                "trend {:?} attested_by is empty or over 100 characters",
                trend.topic
            ));
        }
        DateTime::parse_from_rfc3339(&trend.published_at)
            .map_err(|_| format!("trend {:?} has an unparseable published_at", trend.topic))?;
    }
    Ok(file.trends.len())
}

/// Strict validation of a trends file for `research import`.
/// Returns the entry count.
pub fn validate_trends_bytes(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() > 256 * 1024 {
        return Err("trends file exceeds 256 KiB".into());
    }
    let file: TrendsFile =
        serde_json::from_slice(bytes).map_err(|e| format!("malformed trends file: {e}"))?;
    validate_trends(&file)
}
