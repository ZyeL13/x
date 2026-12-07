use super::{brief::ShortBrief, plan::ShortPlan};
use crate::{
    domain::evidence::EvidenceData,
    editorial::primitives::provenance::{append_segment, SegmentOrigin, SourceSegment},
};
use std::ops::Range;

pub const SHORT_RENDERER_VERSION: &str = "short-renderer-v1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedShort {
    pub text: String,
    pub segments: Vec<SourceSegment>,
    pub frame: Range<usize>,
    pub commentary: Vec<Range<usize>>,
    pub emoji: Option<Range<usize>>,
}

pub fn render(plan: &ShortPlan, brief: &ShortBrief) -> Result<RenderedShort, String> {
    if !plan.schema_errors().is_empty() || plan.factual_frame_id != brief.frame_id() {
        return Err(
            "Select exactly the short brief's bound factual frame and conform to ShortPlan v1."
                .into(),
        );
    }
    let mut text = String::new();
    let mut segments = Vec::new();
    let frame = append_segment(
        &mut text,
        &mut segments,
        brief.snapshot(),
        SegmentOrigin::Frame(plan.factual_frame_id.clone()),
    )
    .ok_or("Unknown factual frame.")?;
    let mut commentary = Vec::new();
    for sentence in &plan.commentary {
        text.push(' ');
        let start = text.len();
        text.push_str(sentence);
        commentary.push(start..text.len());
    }
    let emoji = plan.emoji.map(|e| {
        text.push(' ');
        let start = text.len();
        text.push(e.scalar());
        start..text.len()
    });
    if let EvidenceData::Opportunity(_) = brief.snapshot().data() {
        text.push('\n');
        append_segment(
            &mut text,
            &mut segments,
            brief.snapshot(),
            SegmentOrigin::OfficialUrl,
        )
        .ok_or("Missing stored official URL.")?;
    }
    Ok(RenderedShort {
        text,
        segments,
        frame,
        commentary,
        emoji,
    })
}
