//! Complete-file validation. Callers replace an active catalog only after `Ok`.
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeSet;

use crate::{
    domain::ids::{content_hash, ordered_hash},
    editorial::primitives::{policy::ALLOWED_EMOJI, text},
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: {explanation}")]
pub struct InputError {
    pub field: String,
    pub explanation: String,
}
impl InputError {
    pub fn new(field: impl Into<String>, explanation: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            explanation: explanation.into(),
        }
    }
}

fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpportunityFile {
    schema_version: u32,
    opportunities: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    project: String,
    display_name_ascii: Option<String>,
    kind: OpportunityKind,
    what_is_free: String,
    #[serde(deserialize_with = "nullable")]
    deadline: Option<String>,
    #[serde(deserialize_with = "nullable")]
    supply: Option<String>,
    costs: Costs,
    official_url: String,
    verification_url: String,
    verified_at: String,
    verified_by: String,
    #[serde(default)]
    verified_notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpportunityKind {
    Airdrop,
    FreeMint,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Costs {
    FullyFree,
    GasOnly,
}
impl Costs {
    pub fn qualifier(self) -> &'static str {
        match self {
            Self::FullyFree => "tanpa biaya",
            Self::GasOnly => "gas tetap dibayar pengguna",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opportunity {
    id: String,
    project: String,
    display_name: String,
    kind: OpportunityKind,
    what_is_free: String,
    deadline: Option<DateTime<Utc>>,
    supply: Option<u64>,
    costs: Costs,
    official_url: String,
    verification_url: String,
    verified_at: DateTime<Utc>,
    verified_by: String,
    verified_notes: Vec<String>,
    version_hash: String,
}
impl Opportunity {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn project(&self) -> &str {
        &self.project
    }
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
    pub fn kind(&self) -> OpportunityKind {
        self.kind
    }
    pub fn what_is_free(&self) -> &str {
        &self.what_is_free
    }
    pub fn deadline(&self) -> Option<DateTime<Utc>> {
        self.deadline
    }
    pub fn supply(&self) -> Option<u64> {
        self.supply
    }
    pub fn costs(&self) -> Costs {
        self.costs
    }
    pub fn official_url(&self) -> &str {
        &self.official_url
    }
    pub fn verification_url(&self) -> &str {
        &self.verification_url
    }
    pub fn verified_at(&self) -> DateTime<Utc> {
        self.verified_at
    }
    pub fn verified_notes(&self) -> &[String] {
        &self.verified_notes
    }
    pub fn version_hash(&self) -> &str {
        &self.version_hash
    }
    pub fn current_errors(&self, now: DateTime<Utc>, active_version: Option<&str>) -> Vec<String> {
        let mut errors = Vec::new();
        if active_version != Some(self.version_hash()) {
            errors.push("Opportunity is revoked or its active source version changed.".into());
        }
        if self.verified_at > now + TimeDelta::minutes(5)
            || self.verified_at < now - TimeDelta::hours(24)
        {
            errors.push(
                "Verification must be within the past day and at most five minutes in the future."
                    .into(),
            );
        }
        if self.deadline.is_some_and(|t| t <= now) {
            errors.push("The stored deadline has passed; select a current opportunity.".into());
        }
        if self.supply == Some(0) {
            errors.push("Announced supply is zero; this opportunity is ineligible.".into());
        }
        errors
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedCatalog {
    pub file_hash: String,
    pub normalized_hash: String,
    entries: Vec<Opportunity>,
}
impl ValidatedCatalog {
    pub fn entries(&self) -> &[Opportunity] {
        &self.entries
    }
}

pub fn checked_https(value: &str, field: &str) -> Result<String, InputError> {
    if value.is_empty()
        || value.len() > 512
        || !value.is_ascii()
        || value
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
    {
        return Err(InputError::new(
            field,
            "Use an ASCII-encoded HTTPS URL of at most 512 bytes without whitespace or controls.",
        ));
    }
    let url = reqwest::Url::parse(value)
        .map_err(|_| InputError::new(field, "Use an absolute HTTPS URL."))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !value.starts_with("https://")
        || url.as_str() != value
    {
        return Err(InputError::new(
            field,
            "Use a canonical absolute HTTPS URL without credentials.",
        ));
    }
    Ok(value.to_owned())
}

pub fn literal_copy(value: &str, max: usize, field: &str) -> Result<(), InputError> {
    if value.trim() != value
        || value.is_empty()
        || value.chars().count() > max
        || !text::charset_spans(value, false).is_empty()
        || !text::markup_spans(value).is_empty()
        || value.chars().any(|c| ALLOWED_EMOJI.contains(&c))
        || !text::link_like_spans(value, &crate::sources::facts::decimal_spans(value)).is_empty()
    {
        return Err(InputError::new(field, format!("Use nonempty plain ASCII copy up to {max} characters, without links, markup, controls, or emoji.")));
    }
    Ok(())
}

fn timestamp(value: &str, field: &str) -> Result<DateTime<Utc>, InputError> {
    DateTime::parse_from_rfc3339(value)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| {
            InputError::new(
                field,
                "Use RFC3339 with an explicit timezone offset, or null where allowed.",
            )
        })
}

pub fn parse_file(bytes: &[u8], now: DateTime<Utc>) -> Result<ValidatedCatalog, InputError> {
    if bytes.len() > 128 * 1024 {
        return Err(InputError::new(
            "file",
            "The opportunity file exceeds 128 KiB.",
        ));
    }
    std::str::from_utf8(bytes)
        .map_err(|_| InputError::new("file", "The complete file must be valid UTF-8."))?;
    let file: OpportunityFile = serde_json::from_slice(bytes).map_err(|e| {
        InputError::new(
            "file",
            format!(
                "Invalid strict opportunity JSON at line {}, column {}: {e}",
                e.line(),
                e.column()
            ),
        )
    })?;
    if file.schema_version != 1 || file.opportunities.len() > 100 {
        return Err(InputError::new(
            "file",
            "Use schema_version 1 and at most 100 opportunities.",
        ));
    }
    let mut ids = BTreeSet::new();
    let mut entries = Vec::new();
    for (index, entry) in file.opportunities.into_iter().enumerate() {
        let path = |field: &str| format!("opportunities[{index}].{field}");
        if entry.id.is_empty()
            || entry.id.len() > 64
            || !entry
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !entry.id.as_bytes()[0].is_ascii_alphanumeric()
            || entry.id.ends_with('-')
            || !ids.insert(entry.id.clone())
        {
            return Err(InputError::new(path("id"), "Use a unique lowercase ASCII slug, 1-64 characters, without leading/trailing hyphens."));
        }
        // EXAMPLE-entry guard: example catalog entries must never be
        // imported as real human-verified opportunities.
        if crate::research::sources::is_example_marker(
            Some(&entry.verified_by),
            &[
                &entry.project,
                entry.display_name_ascii.as_deref().unwrap_or(""),
                &entry.what_is_free,
            ],
        ) || entry
            .verified_notes
            .iter()
            .any(|note| crate::research::sources::is_example_marker(None, &[note]))
        {
            return Err(InputError::new(
                path("verified_by"),
                "This is an EXAMPLE entry; replace it with a real human-verified opportunity.",
            ));
        }
        if entry.project.trim().is_empty()
            || entry.project.chars().count() > 80
            || entry.project.chars().any(char::is_control)
        {
            return Err(InputError::new(
                path("project"),
                "Use a nonempty verified name of at most 80 characters.",
            ));
        }
        let display = entry
            .display_name_ascii
            .clone()
            .unwrap_or_else(|| entry.project.clone());
        literal_copy(&display, 80, &path("display_name_ascii"))?;
        if !display.is_ascii() || display.contains(['.', '?', '!']) {
            return Err(InputError::new(
                path("display_name_ascii"),
                "Supply a faithful ASCII name without dots or sentence terminators.",
            ));
        }
        literal_copy(&entry.what_is_free, 160, &path("what_is_free"))?;
        let deadline = entry
            .deadline
            .as_deref()
            .map(|v| timestamp(v, &path("deadline")))
            .transpose()?;
        let supply = entry
            .supply
            .as_deref()
            .map(|s| {
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(InputError::new(
                        path("supply"),
                        "Supply must be an unsigned base-10 integer string or null.",
                    ));
                }
                s.parse::<u64>()
                    .map_err(|_| InputError::new(path("supply"), "Supply exceeds u64."))
            })
            .transpose()?;
        let official_url = checked_https(&entry.official_url, &path("official_url"))?;
        let verification_url = checked_https(&entry.verification_url, &path("verification_url"))?;
        let verified_at = timestamp(&entry.verified_at, &path("verified_at"))?;
        if verified_at > now + TimeDelta::minutes(5) {
            return Err(InputError::new(
                path("verified_at"),
                "Verification cannot be more than five minutes in the future.",
            ));
        }
        if entry.verified_by.trim().is_empty()
            || entry.verified_by.len() > 160
            || entry.verified_by.chars().any(char::is_control)
        {
            return Err(InputError::new(
                path("verified_by"),
                "Provide a nonempty local human label up to 160 bytes.",
            ));
        }
        if entry.verified_notes.len() > 10 {
            return Err(InputError::new(
                path("verified_notes"),
                "At most ten verified notes are permitted.",
            ));
        }
        for note in &entry.verified_notes {
            literal_copy(note, 240, &path("verified_notes"))?;
        }
        let mut normalized = vec![
            "opportunity-v1".to_owned(),
            entry.id.clone(),
            entry.project.clone(),
            display.clone(),
            format!("{:?}", entry.kind),
            entry.what_is_free.clone(),
            deadline
                .map(|t| t.to_rfc3339())
                .unwrap_or_else(|| "unknown".into()),
            supply
                .map(|s| s.to_string())
                .unwrap_or_else(|| "unknown".into()),
            format!("{:?}", entry.costs),
            official_url.clone(),
            verification_url.clone(),
            verified_at.to_rfc3339(),
            entry.verified_by.clone(),
        ];
        normalized.extend(entry.verified_notes.clone());
        let version_hash = ordered_hash(normalized);
        entries.push(Opportunity {
            id: entry.id,
            project: entry.project,
            display_name: display,
            kind: entry.kind,
            what_is_free: entry.what_is_free,
            deadline,
            supply,
            costs: entry.costs,
            official_url,
            verification_url,
            verified_at,
            verified_by: entry.verified_by,
            verified_notes: entry.verified_notes,
            version_hash,
        });
    }
    let mut versions: Vec<_> = entries
        .iter()
        .map(|e| format!("{}:{}", e.id(), e.version_hash()))
        .collect();
    versions.sort();
    Ok(ValidatedCatalog {
        file_hash: content_hash(bytes),
        normalized_hash: ordered_hash(versions),
        entries,
    })
}
