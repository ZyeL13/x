//! Byte-exact source-map checks independent of either editorial acceptance policy.
use super::{
    policy::numeric_spans,
    text::{contains_range, valid_ranges},
};
use crate::{
    domain::evidence::{EvidenceData, EvidenceSnapshot},
    sources::facts::{render_frame, source_references},
};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum SegmentOrigin {
    Frame(String),
    OfficialUrl,
    References,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SourceSegment {
    pub bytes: Range<usize>,
    pub origin: SegmentOrigin,
    pub fact_ids: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceIssue {
    pub bytes: Range<usize>,
    pub explanation: String,
}

pub fn trusted_entity_token(snapshot: &EvidenceSnapshot, token: &str) -> bool {
    let pair_symbol = match snapshot.data() {
        EvidenceData::Market(observations) => observations.iter().any(|o| o.pair().symbol == token),
        _ => false,
    };
    pair_symbol || snapshot.ledger().facts.values().any(|fact| {
        matches!(fact.kind.as_str(), "label" | "project") && matches!(&fact.value,
            crate::sources::facts::FactValue::Text(label) if super::policy::tokens(label).iter().any(|r| &label[r.clone()] == token))
    })
}

pub fn expected_segment(
    snapshot: &EvidenceSnapshot,
    origin: &SegmentOrigin,
) -> Option<(String, Vec<String>)> {
    match origin {
        SegmentOrigin::Frame(id) => Some((
            render_frame(snapshot, id)?,
            snapshot.ledger().frames.get(id)?.fact_ids.clone(),
        )),
        SegmentOrigin::OfficialUrl => match snapshot.data() {
            EvidenceData::Opportunity(o) => {
                Some((o.official_url().into(), vec!["op.official_url".into()]))
            }
            _ => None,
        },
        SegmentOrigin::References => {
            let ids = match snapshot.data() {
                EvidenceData::Market(_) => snapshot
                    .ledger()
                    .facts
                    .keys()
                    .filter(|k| {
                        k.ends_with(".label")
                            || k.ends_with(".closeTime")
                            || k.ends_with(".quote")
                            || k.ends_with(".venue")
                    })
                    .cloned()
                    .collect(),
                EvidenceData::Opportunity(_) => vec![
                    "op.official_url".into(),
                    "op.verification_url".into(),
                    "op.verified_at".into(),
                ],
            };
            Some((source_references(snapshot).join("\n"), ids))
        }
    }
}

pub fn verify_segments(
    text: &str,
    snapshot: &EvidenceSnapshot,
    segments: &[SourceSegment],
) -> Vec<ProvenanceIssue> {
    let mut issues = Vec::new();
    if !valid_ranges(
        text,
        &segments.iter().map(|s| s.bytes.clone()).collect::<Vec<_>>(),
    ) {
        issues.push(ProvenanceIssue {
            bytes: 0..text.len(),
            explanation:
                "Source spans must be ordered, nonoverlapping UTF-8 byte ranges inside the copy."
                    .into(),
        });
    }
    for segment in segments {
        let expected = expected_segment(snapshot, &segment.origin);
        if !expected.is_some_and(|(expected, ids)| {
            text.get(segment.bytes.clone()) == Some(expected.as_str()) && ids == segment.fact_ids
        }) {
            issues.push(ProvenanceIssue { bytes: segment.bytes.clone(), explanation: "Reproduce the complete bound frame and its fact IDs exactly, including subject, value, unit, sign, window, and source.".into() });
        }
    }
    issues
}

pub fn unbound_numbers(
    text: &str,
    snapshot: &EvidenceSnapshot,
    segments: &[SourceSegment],
) -> Vec<Range<usize>> {
    numeric_spans(text)
        .into_iter()
        .filter(|span| {
            !segments.iter().any(|segment| {
                contains_range(&segment.bytes, span)
                    && expected_segment(snapshot, &segment.origin).is_some_and(|(expected, ids)| {
                        text.get(segment.bytes.clone()) == Some(expected.as_str())
                            && ids == segment.fact_ids
                    })
            })
        })
        .collect()
}

pub fn url_ranges(
    text: &str,
    snapshot: &EvidenceSnapshot,
    segments: &[SourceSegment],
) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    for segment in segments {
        if let Some((expected, ids)) = expected_segment(snapshot, &segment.origin) {
            if text.get(segment.bytes.clone()) != Some(expected.as_str()) || ids != segment.fact_ids
            {
                continue;
            }
            match &segment.origin {
                SegmentOrigin::OfficialUrl => result.push(segment.bytes.clone()),
                SegmentOrigin::References => {
                    let mut start = segment.bytes.start;
                    for word in expected.split_inclusive(char::is_whitespace) {
                        let trimmed = word.trim_end_matches(char::is_whitespace);
                        if trimmed.starts_with("https://") {
                            result.push(start..start + trimmed.len());
                        }
                        start += word.len();
                    }
                }
                _ => {}
            }
        }
    }
    result
}

pub fn append_segment(
    text: &mut String,
    segments: &mut Vec<SourceSegment>,
    snapshot: &EvidenceSnapshot,
    origin: SegmentOrigin,
) -> Option<Range<usize>> {
    let (value, fact_ids) = expected_segment(snapshot, &origin)?;
    let start = text.len();
    text.push_str(&value);
    let bytes = start..text.len();
    segments.push(SourceSegment {
        bytes: bytes.clone(),
        origin,
        fact_ids,
    });
    Some(bytes)
}
