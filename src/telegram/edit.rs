//! Human input is reconstructed into the same independently validated format plans.
use crate::{
    domain::{
        draft::{ValidationContext, ValidationReport},
        evidence::{EvidenceData, EvidenceSnapshot},
    },
    editorial::{
        article::{
            brief::ArticleBrief,
            plan::{ArticlePlan, ArticleSection},
            render as ar,
            validate::ArticleValidator,
        },
        persona::{
            plan::{Candidate, Scores, WritingPattern},
            render as pr,
            validate::{PersonaContext, PersonaValidator},
            PERSONA_RENDERER_VERSION,
        },
        primitives::{provenance::SourceSegment, text},
        short::{
            brief::ShortBrief,
            plan::{ShortEmoji, ShortPlan},
            render as sp,
            validate::ShortPostValidator,
        },
    },
    sources::facts::render_frame,
};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

pub struct EvaluatedEdit {
    pub report: ValidationReport,
    pub plan: Value,
    pub copy: String,
    pub segments: Vec<SourceSegment>,
    pub renderer: &'static str,
}
pub fn short(
    raw: &str,
    snapshot: Arc<EvidenceSnapshot>,
    context: &ValidationContext,
    original_frame_id: Option<&str>,
) -> Result<EvaluatedEdit, String> {
    // A human edit reconstructs the original revision's frame (the
    // caller threads the stored plan's factual_frame_id through);
    // re-rotating could bind the edit to a different pair than the
    // copy it edits. Without a stored frame, rotation is the only
    // reconstruction available.
    let brief = match snapshot.data() {
        EvidenceData::Market(_) => match original_frame_id {
            Some(frame_id) => ShortBrief::market_with_frame(snapshot, frame_id),
            None => ShortBrief::market(snapshot, &BTreeMap::new()),
        },
        EvidenceData::Opportunity(_) => ShortBrief::opportunity(snapshot),
    }?;
    let parsed = (|| {
        let frame = render_frame(brief.snapshot(), brief.frame_id())
            .ok_or("Restore the exact known factual sentence.")?;
        let mut body = raw;
        if let EvidenceData::Opportunity(o) = brief.snapshot().data() {
            body = body
                .strip_suffix(&format!("\n{}", o.official_url()))
                .ok_or("Retain the exact official URL on its final line.")?;
        }
        let mut rest=body.strip_prefix(&frame).ok_or_else(||format!("Restore the bound factual sentence, including subject, numbers, units, venue and time. Known source wording: {frame}"))?;
        let mut emoji = None;
        for candidate in [
            ShortEmoji::Thinking,
            ShortEmoji::Eyes,
            ShortEmoji::Note,
            ShortEmoji::Search,
            ShortEmoji::Seedling,
            ShortEmoji::Smile,
        ] {
            if let Some(without) = rest.strip_suffix(&format!(" {}", candidate.scalar())) {
                rest = without;
                emoji = Some(candidate);
                break;
            }
        }
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        let commentary = if rest.is_empty() {
            Vec::new()
        } else {
            text::sentence_spans(rest, &[])
                .iter()
                .map(|r| rest[r.clone()].trim().to_owned())
                .collect()
        };
        let plan = ShortPlan {
            schema_version: 1,
            factual_frame_id: brief.frame_id().into(),
            commentary,
            emoji,
        };
        let copy = sp::render(&plan, &brief)?;
        if copy.text != raw {
            return Err("Use exact factual bytes and ordinary sentence spacing; do not drop or hide replacement text.".into());
        }
        Ok::<_, String>((plan, copy))
    })();
    Ok(match parsed {
        Ok((plan, copy)) => EvaluatedEdit {
            report: ShortPostValidator::validate(&plan, &copy, &brief, context),
            plan: serde_json::to_value(plan).map_err(|_| "Cannot encode short plan.")?,
            copy: copy.text,
            segments: copy.segments,
            renderer: sp::SHORT_RENDERER_VERSION,
        },
        Err(reason) => EvaluatedEdit {
            report: ShortPostValidator::schema_failure(raw.as_bytes(), &brief, context, &reason),
            plan: Value::Null,
            copy: raw.into(),
            segments: Vec::new(),
            renderer: sp::SHORT_RENDERER_VERSION,
        },
    })
}

pub fn article(
    raw: &str,
    snapshot: Arc<EvidenceSnapshot>,
    context: &ValidationContext,
) -> Result<EvaluatedEdit, String> {
    let brief = match snapshot.data() {
        EvidenceData::Market(_) => ArticleBrief::market(snapshot),
        EvidenceData::Opportunity(_) => ArticleBrief::opportunity(snapshot),
    }?;
    let parsed = parse_article(raw, &brief);
    Ok(match parsed {
        Ok(plan) => match ar::render(&plan, &brief) {
            Ok(copy) => EvaluatedEdit {
                report: ArticleValidator::validate(&plan, &copy, &brief, context),
                plan: serde_json::to_value(plan).map_err(|_| "Cannot encode article plan.")?,
                copy: copy.text,
                segments: copy.segments,
                renderer: ar::ARTICLE_RENDERER_VERSION,
            },
            Err(reason) => failed_article(raw, &brief, context, &reason),
        },
        Err(reason) => failed_article(raw, &brief, context, &reason),
    })
}
fn failed_article(
    raw: &str,
    brief: &ArticleBrief,
    context: &ValidationContext,
    reason: &str,
) -> EvaluatedEdit {
    EvaluatedEdit {
        report: ArticleValidator::schema_failure(raw.as_bytes(), brief, context, reason),
        plan: Value::Null,
        copy: raw.into(),
        segments: Vec::new(),
        renderer: ar::ARTICLE_RENDERER_VERSION,
    }
}
fn parse_article(raw: &str, brief: &ArticleBrief) -> Result<ArticlePlan, String> {
    let fail = || {
        "Use # title, a lead, two to four ## sections, and ## Penutup with closing prose. Keep factual paragraphs byte-exact and after each section's commentary.".to_owned()
    };
    if raw.contains('\r') || raw.len() > 65536 {
        return Err(fail());
    }
    let raw = raw.strip_suffix('\n').unwrap_or(raw);
    let (title, rest) = raw.split_once('\n').ok_or_else(fail)?;
    let title = title
        .strip_prefix("# ")
        .filter(|t| !t.is_empty())
        .ok_or_else(fail)?;
    let blocks = rest
        .trim_start_matches('\n')
        .split("\n\n")
        .collect::<Vec<_>>();
    let lead = blocks
        .first()
        .filter(|b| !b.starts_with("## "))
        .ok_or_else(fail)?
        .to_string();
    let mut sections: Vec<ArticleSection> = Vec::new();
    let mut closing = None;
    let mut in_closing = false;
    let mut sources = false;
    for block in blocks.iter().skip(1) {
        if *block == "## Sumber" {
            sources = true;
            continue;
        }
        if sources {
            continue;
        }
        if *block == "## Penutup" {
            if in_closing {
                return Err(fail());
            }
            in_closing = true;
            continue;
        }
        if let Some(heading) = block.strip_prefix("## ") {
            if in_closing || heading.contains('\n') {
                return Err(fail());
            }
            sections.push(ArticleSection {
                heading: heading.into(),
                paragraphs: Vec::new(),
                fact_block_ids: Vec::new(),
            });
            continue;
        }
        if in_closing {
            if closing.replace((*block).to_string()).is_some() {
                return Err(fail());
            }
            continue;
        }
        let section = sections.last_mut().ok_or_else(fail)?;
        if let Some(id) = brief
            .permitted_ids()
            .iter()
            .find(|id| render_frame(brief.snapshot(), id).as_deref() == Some(*block))
        {
            section.fact_block_ids.push(id.clone());
        } else {
            if !section.fact_block_ids.is_empty() {
                return Err(fail());
            }
            section.paragraphs.push((*block).to_string());
        }
    }
    let plan = ArticlePlan {
        schema_version: 1,
        title: title.into(),
        lead,
        sections,
        closing: closing.ok_or_else(fail)?,
    };
    if !plan.schema_errors().is_empty() {
        return Err(plan.schema_errors().join(" "));
    }
    Ok(plan)
}
pub fn editable(plan: &ArticlePlan, brief: &ArticleBrief) -> Result<String, String> {
    let mut blocks = vec![format!("# {}", plan.title), plan.lead.clone()];
    for section in &plan.sections {
        blocks.push(format!("## {}", section.heading));
        blocks.extend(section.paragraphs.clone());
        for id in &section.fact_block_ids {
            blocks.push(render_frame(brief.snapshot(), id).ok_or("Unknown factual block.")?);
        }
    }
    blocks.extend(["## Penutup".into(), plan.closing.clone()]);
    Ok(blocks.join("\n\n"))
}

/// Human edit of a persona draft: the human text is validated as a
/// commentary-only candidate (PE rules, no factual frame) against the
/// original candidate's brief. The stored plan_json is a human-edit
/// wrapper carrying the reconstructed candidate so approval can
/// re-render and re-validate it exactly. Scores are neutral placeholders
/// (the human did not score anything); context is set to the gate,
/// capped at 7 for human-attested briefs, so PE-CONTEXT reflects the
/// brief the human edited against rather than invented quality.
pub fn persona(
    raw: &str,
    original: &Candidate,
    brief: &crate::research::brief::ResearchBrief,
    context: &PersonaContext,
    anchor_hash: &str,
) -> EvaluatedEdit {
    let parsed = (|| {
        let mut body = raw;
        if let Some(url) = &brief.official_url {
            body = body
                .strip_suffix(&format!("\n{url}"))
                .ok_or("Retain the exact official URL on its final line.")?;
        }
        let mut rest = body;
        let mut emoji = None;
        for candidate in [
            ShortEmoji::Thinking,
            ShortEmoji::Eyes,
            ShortEmoji::Note,
            ShortEmoji::Search,
            ShortEmoji::Seedling,
            ShortEmoji::Smile,
        ] {
            if let Some(without) = rest.strip_suffix(&format!(" {}", candidate.scalar())) {
                rest = without;
                emoji = Some(candidate);
                break;
            }
        }
        let commentary: Vec<String> = text::sentence_spans(rest, &[])
            .iter()
            .map(|range| rest[range.clone()].trim().to_owned())
            .filter(|sentence| !sentence.is_empty())
            .collect();
        if commentary.is_empty() {
            return Err("Write one or two commentary sentences.".into());
        }
        let context_score = if brief.verification_method
            == crate::research::brief::VerificationMethod::HumanAttested
        {
            context.context_gate.min(7)
        } else {
            context.context_gate
        };
        let candidate = Candidate {
            candidate_id: "human".into(),
            brief_id: brief.brief_id.clone(),
            category: original.category,
            factual_frame_id: None,
            commentary,
            emoji,
            angle_explanation: "Human edit of a persona draft.".into(),
            scores: Scores {
                relevance: 7,
                originality: 7,
                personality: 7,
                entertainment: 7,
                context: context_score.clamp(1, 10),
            },
            metaphor: None,
            writing_pattern: WritingPattern::DeadpanObservation,
        };
        let copy = pr::render(&candidate, brief)?;
        if copy.text != raw {
            return Err(
                "Use ordinary sentence spacing; do not drop or hide replacement text.".into(),
            );
        }
        Ok::<_, String>((candidate, copy))
    })();
    match parsed {
        Ok((candidate, copy)) => {
            let mut report = PersonaValidator::validate(&candidate, &copy, brief, context);
            report.snapshot_hash = anchor_hash.into();
            EvaluatedEdit {
                report,
                plan: serde_json::json!({
                    "schema_version": 1,
                    "human_edit": true,
                    "cycle_id": brief.cycle_id,
                    "candidate": candidate,
                }),
                copy: copy.text,
                segments: copy.segments,
                renderer: PERSONA_RENDERER_VERSION,
            }
        }
        Err(reason) => {
            let mut report =
                PersonaValidator::schema_failure(raw.as_bytes(), brief, context, &reason);
            report.snapshot_hash = anchor_hash.into();
            EvaluatedEdit {
                report,
                plan: Value::Null,
                copy: raw.into(),
                segments: Vec::new(),
                renderer: PERSONA_RENDERER_VERSION,
            }
        }
    }
}
