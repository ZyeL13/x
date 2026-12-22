//! Everyday observations, human-supplied via `inputs/observations.json`.
//! Same fail-closed parsing as the X manual intake: a missing file is zero
//! candidates; a malformed file yields no briefs and a recorded error.
use super::{
    is_example_marker, truncate_chars, CollectOutcome, SourceAdapter, SourceCandidate, SourceError,
};
use crate::research::brief::{SourceKind, VerificationMethod};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::PathBuf;

pub struct ObservationsAdapter {
    pub path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservationsFile {
    schema_version: u32,
    observations: Vec<Observation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    text: String,
    observed_at: String,
    attested_by: String,
}

impl SourceAdapter for ObservationsAdapter {
    fn name(&self) -> &str {
        "observations"
    }
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(CollectOutcome::default());
            }
            Err(e) => {
                return Err(SourceError::new(
                    "observations",
                    format!("cannot read {}: {e}", self.path.display()),
                ));
            }
        };
        if bytes.len() > 256 * 1024 {
            return Err(SourceError::new(
                "observations",
                "observations file exceeds 256 KiB; refusing it whole (fail closed)",
            ));
        }
        let file: ObservationsFile = serde_json::from_slice(&bytes).map_err(|e| {
            SourceError::new(
                "observations",
                format!("malformed observations file, no briefs from it (fail closed): {e}"),
            )
        })?;
        if file.schema_version != 1 {
            return Err(SourceError::new(
                "observations",
                format!(
                    "observations schema_version must be 1, got {}; no briefs from it (fail closed)",
                    file.schema_version
                ),
            ));
        }
        if file.observations.len() > 50 {
            return Err(SourceError::new(
                "observations",
                "observations file holds more than 50 entries; refusing it whole (fail closed)",
            ));
        }
        // Collect-time validation is the import-time validation
        // (including the EXAMPLE-entry guard), fail closed whole.
        if let Err(detail) = validate_observations(&file) {
            return Err(SourceError::new(
                "observations",
                format!("invalid observations file, no briefs from it (fail closed): {detail}"),
            ));
        }
        let mut candidates = Vec::new();
        for observation in file.observations {
            if observation.text.trim().is_empty() || observation.text.chars().count() > 500 {
                return Err(SourceError::new(
                    "observations",
                    "an observation text is empty or over 500 characters; no briefs from this file (fail closed)",
                ));
            }
            let observed = DateTime::parse_from_rfc3339(&observation.observed_at)
                .map(|t| t.with_timezone(&Utc))
                .map_err(|_| {
                    SourceError::new(
                        "observations",
                        "an observation has an unparseable observed_at; no briefs from this file (fail closed)",
                    )
                })?;
            let mut candidate = SourceCandidate::new(
                SourceKind::Observation,
                "observation",
                truncate_chars(&observation.text, 160),
                now,
            );
            candidate.observed_at = Some(observed);
            candidate.published_at = Some(observed);
            candidate.verification_method = VerificationMethod::HumanAttested;
            candidate.attested_by = Some(observation.attested_by);
            candidate.what_happened = truncate_chars(&observation.text, 500);
            candidate.why_it_matters = "A human-attested everyday observation.".into();
            candidates.push(candidate);
        }
        Ok(CollectOutcome {
            candidates,
            errors: Vec::new(),
        })
    }
}

/// Strict validation of an observations file, shared by
/// `research observe`/import and collect time, including the
/// EXAMPLE-entry guard. Returns the entry count.
fn validate_observations(file: &ObservationsFile) -> Result<usize, String> {
    if file.schema_version != 1 {
        return Err(format!(
            "observations schema_version must be 1, got {}",
            file.schema_version
        ));
    }
    if file.observations.len() > 50 {
        return Err("observations file holds more than 50 entries".into());
    }
    for observation in &file.observations {
        if is_example_marker(Some(&observation.attested_by), &[&observation.text]) {
            return Err(
                "an observation is an EXAMPLE entry; replace it with a real attested observation"
                    .into(),
            );
        }
        if observation.text.trim().is_empty() || observation.text.chars().count() > 500 {
            return Err("an observation text is empty or over 500 characters".into());
        }
        if observation.attested_by.trim().is_empty()
            || observation.attested_by.chars().count() > 100
        {
            return Err("an observation attested_by is empty or over 100 characters".into());
        }
        DateTime::parse_from_rfc3339(&observation.observed_at)
            .map_err(|_| "an observation has an unparseable observed_at".to_string())?;
    }
    Ok(file.observations.len())
}

/// Strict validation of an observations file for `research observe`.
/// Returns the entry count.
pub fn validate_observations_bytes(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() > 256 * 1024 {
        return Err("observations file exceeds 256 KiB".into());
    }
    let file: ObservationsFile =
        serde_json::from_slice(bytes).map_err(|e| format!("malformed observations file: {e}"))?;
    validate_observations(&file)
}
