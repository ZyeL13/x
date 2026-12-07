use super::{brief::ArticleBrief, plan::ArticlePlan};
use crate::editorial::primitives::provenance::{append_segment, SegmentOrigin, SourceSegment};
use std::ops::Range;

pub const ARTICLE_RENDERER_VERSION: &str = "article-renderer-v1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArticleBlockKind {
    Title,
    Lead,
    Heading(usize),
    Paragraph(usize, usize),
    Fact(String),
    Closing,
    References,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleBlock {
    pub kind: ArticleBlockKind,
    pub bytes: Range<usize>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedArticle {
    pub text: String,
    pub blocks: Vec<ArticleBlock>,
    pub segments: Vec<SourceSegment>,
}

fn authored(
    text: &mut String,
    blocks: &mut Vec<ArticleBlock>,
    kind: ArticleBlockKind,
    value: &str,
) {
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    let start = text.len();
    text.push_str(value);
    blocks.push(ArticleBlock {
        kind,
        bytes: start..text.len(),
    });
}

pub fn render(plan: &ArticlePlan, brief: &ArticleBrief) -> Result<RenderedArticle, String> {
    if !plan.schema_errors().is_empty() {
        return Err(plan.schema_errors().join(" "));
    }
    let mut text = String::new();
    let mut blocks = Vec::new();
    let mut segments = Vec::new();
    authored(&mut text, &mut blocks, ArticleBlockKind::Title, &plan.title);
    authored(&mut text, &mut blocks, ArticleBlockKind::Lead, &plan.lead);
    for (i, section) in plan.sections.iter().enumerate() {
        authored(
            &mut text,
            &mut blocks,
            ArticleBlockKind::Heading(i),
            &section.heading,
        );
        for (j, p) in section.paragraphs.iter().enumerate() {
            authored(&mut text, &mut blocks, ArticleBlockKind::Paragraph(i, j), p);
        }
        for id in &section.fact_block_ids {
            if !brief.permitted_ids().contains(id) {
                return Err(format!("Unknown or unbound article fact ID: {id}."));
            }
            text.push_str("\n\n");
            let bytes = append_segment(
                &mut text,
                &mut segments,
                brief.snapshot(),
                SegmentOrigin::Frame(id.clone()),
            )
            .ok_or("Unresolved factual block.")?;
            blocks.push(ArticleBlock {
                kind: ArticleBlockKind::Fact(id.clone()),
                bytes,
            });
        }
    }
    authored(
        &mut text,
        &mut blocks,
        ArticleBlockKind::Closing,
        &plan.closing,
    );
    text.push_str("\n\n");
    let bytes = append_segment(
        &mut text,
        &mut segments,
        brief.snapshot(),
        SegmentOrigin::References,
    )
    .ok_or("Missing source references.")?;
    blocks.push(ArticleBlock {
        kind: ArticleBlockKind::References,
        bytes,
    });
    Ok(RenderedArticle {
        text,
        blocks,
        segments,
    })
}
