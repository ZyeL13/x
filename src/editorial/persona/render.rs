//! Candidate rendering. The renderer owns every factual byte: a market
//! frame renders whole (English, `render_frame_en`) as the first sentence,
//! commentary follows, then the optional emoji, then — opportunity briefs
//! only — the brief's official URL on its own final line. Pure-commentary
//! candidates render commentary only (plus emoji).
use super::plan::Candidate;
use crate::{
    editorial::primitives::provenance::{SegmentOrigin, SourceSegment},
    research::brief::{ResearchBrief, SourceKind},
    sources::facts::render_frame_en,
};
use std::ops::Range;

pub const PERSONA_RENDERER_VERSION: &str = "persona-renderer-v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedCandidate {
    pub text: String,
    pub segments: Vec<SourceSegment>,
    pub frame: Option<Range<usize>>,
    pub commentary: Vec<Range<usize>>,
    pub emoji: Option<Range<usize>>,
    pub official_url: Option<Range<usize>>,
}

pub fn render(candidate: &Candidate, brief: &ResearchBrief) -> Result<RenderedCandidate, String> {
    if candidate.brief_id != brief.brief_id {
        return Err("Candidate does not reference this brief.".into());
    }
    let mut text = String::new();
    let mut segments = Vec::new();
    let mut frame = None;
    if let Some(frame_id) = &candidate.factual_frame_id {
        if brief.source_kind != SourceKind::Market {
            return Err(
                "Only a market brief carries a renderable frame; other briefs are commentary-only."
                    .into(),
            );
        }
        if !brief.frame_ids.iter().any(|id| id == frame_id) {
            return Err("factual_frame_id is not a frame of this brief's ledger.".into());
        }
        let snapshot = brief
            .market_snapshot
            .as_ref()
            .ok_or("Market brief has no bound evidence snapshot to render from.")?;
        let frame_text = render_frame_en(snapshot, frame_id)
            .ok_or("factual_frame_id has no English rendering.")?;
        let fact_ids = snapshot
            .ledger()
            .frames
            .get(frame_id)
            .map(|frame| frame.fact_ids.clone())
            .unwrap_or_default();
        let start = text.len();
        text.push_str(&frame_text);
        let bytes = start..text.len();
        segments.push(SourceSegment {
            bytes: bytes.clone(),
            origin: SegmentOrigin::Frame(frame_id.clone()),
            fact_ids,
        });
        frame = Some(bytes);
    }
    let mut commentary = Vec::new();
    for sentence in &candidate.commentary {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(sentence);
        commentary.push(start..text.len());
    }
    let emoji = candidate.emoji.map(|emoji| {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push(emoji.scalar());
        start..text.len()
    });
    let mut official_url = None;
    if brief.source_kind == SourceKind::Opportunity {
        let url = brief
            .official_url
            .as_deref()
            .ok_or("Opportunity brief has no official URL.")?;
        text.push('\n');
        let start = text.len();
        text.push_str(url);
        let bytes = start..text.len();
        segments.push(SourceSegment {
            bytes: bytes.clone(),
            origin: SegmentOrigin::OfficialUrl,
            fact_ids: vec!["op.official_url".into()],
        });
        official_url = Some(bytes);
    }
    Ok(RenderedCandidate {
        text,
        segments,
        frame,
        commentary,
        emoji,
        official_url,
    })
}
