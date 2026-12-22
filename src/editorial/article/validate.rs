use super::{
    brief::{ArticleBrief, ARTICLE_POLICY},
    plan::ArticlePlan,
    render::{self, ArticleBlockKind, RenderedArticle},
};
use crate::{
    domain::{
        draft::{CurrentnessStage, ValidationContext, ValidationReport},
        evidence::EvidenceData,
        ids::content_hash,
    },
    editorial::primitives::{policy, provenance, text},
    sources::facts::{decimal_spans, FrameKind},
};
use chrono::TimeDelta;
use std::collections::BTreeSet;

pub struct ArticleValidator;
impl ArticleValidator {
    pub const NAME: &'static str = "ArticleValidator";
    pub const VERSION: &'static str = "1";
    fn report(bytes: &[u8], brief: &ArticleBrief, context: &ValidationContext) -> ValidationReport {
        ValidationReport::new(
            Self::NAME,
            Self::VERSION,
            content_hash(bytes),
            brief.snapshot().hash(),
            policy::policy_hash(ARTICLE_POLICY),
            context.now,
        )
    }
    pub fn schema_failure(
        raw: &[u8],
        brief: &ArticleBrief,
        context: &ValidationContext,
        explanation: &str,
    ) -> ValidationReport {
        let mut r = Self::report(raw, brief, context);
        r.measured.insert("raw_bytes".into(), raw.len());
        r.reject("AR-SCHEMA", "response", 0..raw.len(), explanation);
        r
    }
    pub fn validate(
        plan: &ArticlePlan,
        copy: &RenderedArticle,
        brief: &ArticleBrief,
        context: &ValidationContext,
    ) -> ValidationReport {
        let mut r = Self::report(copy.text.as_bytes(), brief, context);
        let full = 0..copy.text.len();
        let snapshot = brief.snapshot();
        for error in plan.schema_errors() {
            r.reject("AR-SCHEMA", "plan", full.clone(), error);
        }
        let ids = plan
            .sections
            .iter()
            .flat_map(|s| s.fact_block_ids.iter())
            .collect::<Vec<_>>();
        for id in &ids {
            if !brief.permitted_ids().contains(id) {
                r.reject(
                    "AR-SCHEMA",
                    "fact_block_ids",
                    full.clone(),
                    "Resolve every factual ID against this article's immutable ledger.",
                );
            }
        }
        let mut planned_headings = BTreeSet::new();
        let mut planned_ids = BTreeSet::new();
        let mut planned_paragraphs = BTreeSet::new();
        for (field, value) in plan.authored_fields() {
            let fresh = if field.ends_with(".heading") {
                planned_headings.insert(policy::normalize_words(value))
            } else if field != "title" {
                planned_paragraphs.insert(policy::normalize_words(value))
            } else {
                true
            };
            if !fresh {
                r.reject("AR-REPETITION",field,0..value.len(),"Remove the repeated heading or prose paragraph, including case/whitespace variants.");
            }
        }
        for id in &ids {
            if !planned_ids.insert(id.as_str()) {
                r.reject(
                    "AR-REPETITION",
                    "fact_block_ids",
                    full.clone(),
                    "Select each factual block only once across the article.",
                );
            }
        }
        let expected = render::render(plan, brief);
        if expected.as_ref().is_ok_and(|e| e != copy) {
            r.reject("AR-STRUCTURE","copy",full.clone(),"Use the article renderer's exact planned block order, LF endings, and single blank lines.");
            r.reject(
                "AR-PROVENANCE",
                "copy",
                full.clone(),
                "Restore the bound article rendering and source map.",
            );
        }
        let title_words = text::whitespace_words(&plan.title);
        if !(5..=12).contains(&title_words) || plan.title.chars().count() > 100 {
            r.reject(
                "AR-STRUCTURE",
                "title",
                0..plan.title.len(),
                "Use a title of 5-12 words and at most 100 characters.",
            );
        }
        let mut main_words = 0;
        let mut paragraphs = 0;
        let mut max_paragraph = 0;
        for block in &copy.blocks {
            let value = copy.text.get(block.bytes.clone()).unwrap_or("");
            if matches!(
                block.kind,
                ArticleBlockKind::Lead
                    | ArticleBlockKind::Paragraph(..)
                    | ArticleBlockKind::Fact(_)
                    | ArticleBlockKind::Closing
            ) {
                main_words += text::word_count(value);
            }
            if matches!(
                block.kind,
                ArticleBlockKind::Lead
                    | ArticleBlockKind::Paragraph(..)
                    | ArticleBlockKind::Closing
            ) {
                paragraphs += 1;
                let n = text::word_count(value);
                max_paragraph = max_paragraph.max(n);
                if n > 120 || !text::single_paragraph(value) {
                    r.reject("AR-STRUCTURE","paragraph",block.bytes.clone(),"Each authored paragraph must be nonempty, unbroken, and at most 120 words.");
                }
            }
        }
        r.measured.extend([
            ("main_words".into(), main_words),
            ("title_words".into(), title_words),
            ("paragraphs".into(), paragraphs),
            ("max_paragraph_words".into(), max_paragraph),
            ("sections".into(), plan.sections.len()),
            ("factual_blocks".into(), ids.len()),
            ("scalars".into(), copy.text.chars().count()),
        ]);
        if !(300..=700).contains(&main_words) {
            r.reject("AR-STRUCTURE","copy",full.clone(),"Use 300-700 main-text words including factual blocks; add supported distinct reflection or request more verified material, without padding.");
        }
        if policy::word_spans(&plan.lead, "gue").is_empty()
            && policy::word_spans(&plan.closing, "gue").is_empty()
        {
            r.reject(
                "AR-VOICE",
                "lead/closing",
                full.clone(),
                "Include standalone gue in the lead or closing.",
            );
        }
        for (field, value) in plan.authored_fields() {
            for span in policy::word_spans(value, "saya")
                .into_iter()
                .chain(policy::word_spans(value, "kami"))
                .chain(policy::phrase_spans(value, policy::PROHIBITED_PHRASES))
                .chain(policy::phrase_spans(value, policy::MARKETING_IMPERATIVES))
                .chain(policy::uppercase_spans(value).into_iter().filter(|span| {
                    !provenance::trusted_entity_token(snapshot, &value[span.clone()])
                }))
                .chain(policy::punctuation_spans(value))
            {
                r.reject("AR-VOICE",field.clone(),span,"Use personal observational Indonesian without formal first person, promotion, advice, forecasts, invented causes/experience, exclamations, repeated punctuation, or all-caps emphasis.");
            }
            for span in policy::numeric_spans(value) {
                r.reject("AR-NUMBERS",field.clone(),span,"Remove authored digits and number words; quantities, dates, labels with digits, and comparisons come only from bound factual blocks.");
            }
            for span in text::link_like_spans(value, &[]) {
                r.reject("AR-REFERENCES",field.clone(),span,"Remove model-written links and source lists; references are generated from the ledger.");
            }
            for span in text::markup_spans(value) {
                r.reject(
                    "AR-CHARSET",
                    field.clone(),
                    span,
                    "Use plain copy without Markdown, HTML, mentions, hashtags, or placeholders.",
                );
            }
            if value.contains(['{', '}', '[', ']']) || value.contains("```") {
                r.reject(
                    "AR-SCHEMA",
                    field.clone(),
                    0..value.len(),
                    "Remove unresolved placeholders, embedded candidates, and Markdown fences.",
                );
            }
            for span in policy::phrase_spans(value, policy::CLAIMING_STEPS) {
                r.reject("AR-PROVENANCE",field.clone(),span,"Claiming instructions must be reproduced only as bound verified-note blocks, never authored as new steps.");
            }
        }
        for span in text::charset_spans(&copy.text, true) {
            r.reject("AR-CHARSET","copy",span,"Use printable ASCII, LF block separators, and the six allowed single-scalar emoji only.");
        }
        if copy.text.contains('\r')
            || copy.text.ends_with('\n')
            || copy.text.lines().any(|line| line.ends_with([' ', '\t']))
        {
            r.reject(
                "AR-CHARSET",
                "copy",
                full.clone(),
                "Use LF endings, no trailing whitespace, and no final extra blank line.",
            );
        }
        let emojis = text::emoji_spans(&copy.text);
        r.measured.insert("emoji".into(), emojis.len());
        if emojis.len() > 1
            || emojis.iter().any(|span| {
                copy.segments
                    .iter()
                    .any(|s| text::contains_range(&s.bytes, span))
                    || copy.blocks.iter().any(|b| {
                        matches!(
                            b.kind,
                            ArticleBlockKind::Title | ArticleBlockKind::Heading(_)
                        ) && text::contains_range(&b.bytes, span)
                    })
            })
            || copy
                .text
                .chars()
                .any(|c| !c.is_ascii() && !policy::ALLOWED_EMOJI.contains(&c))
        {
            r.reject("AR-EMOJI","copy",full.clone(),"Use at most one allowlisted emoji in authored body prose, outside the title, headings, factual tokens, and sources.");
        }
        let mut pairs = BTreeSet::new();
        for id in &ids {
            if let Some(frame) = snapshot.ledger().frames.get(*id) {
                match &frame.kind {
                    FrameKind::Price(pair) | FrameKind::QuoteVolume(pair) => {
                        pairs.insert(pair);
                    }
                    FrameKind::Change(pair) => {
                        pairs.insert(pair);
                    }
                    _ => {}
                }
            }
        }
        match snapshot.data() {
            EvidenceData::Market(observations) => {
                let distinct = ids.iter().collect::<BTreeSet<_>>().len();
                let has_quote = ids.iter().any(|id| {
                    snapshot.ledger().frames.get(*id).is_some_and(|f| {
                        matches!(f.kind, FrameKind::Price(_) | FrameKind::QuoteVolume(_))
                    })
                });
                if distinct < 3 || pairs.len() < 2 || !has_quote {
                    r.reject("AR-COVERAGE","fact_block_ids",full.clone(),"Include at least three distinct whole market blocks across at least two pairs, with exchange, quote, and time scope.");
                }
                let max_age = match context.stage {
                    CurrentnessStage::Generation => TimeDelta::minutes(15),
                    CurrentnessStage::Delivery => TimeDelta::hours(6),
                    CurrentnessStage::Ready => TimeDelta::hours(24),
                };
                for o in observations {
                    if o.close_time() < context.now - max_age
                        || o.close_time() > context.now + TimeDelta::minutes(5)
                    {
                        r.reject("AR-CURRENT","snapshot",full.clone(),"Refresh evidence; its close time is outside the article's stage-specific freshness window.");
                    }
                }
            }
            EvidenceData::Opportunity(o) => {
                if !["op.summary", "op.supply", "op.verification"]
                    .iter()
                    .all(|required| ids.iter().any(|id| id.as_str() == *required))
                {
                    r.reject("AR-COVERAGE","fact_block_ids",full.clone(),"Include the summary (free item, costs, deadline), total supply or unknown, and human-verification/source-limit blocks.");
                }
                for error in
                    o.current_errors(context.now, context.active_opportunity_version.as_deref())
                {
                    r.reject("AR-CURRENT", "snapshot", full.clone(), error);
                }
            }
        }
        for issue in provenance::verify_segments(&copy.text, snapshot, &copy.segments) {
            r.reject("AR-PROVENANCE", "copy", issue.bytes, issue.explanation);
        }
        for id in &ids {
            if !copy
                .segments
                .iter()
                .any(|s| s.origin == provenance::SegmentOrigin::Frame((*id).clone()))
            {
                r.reject(
                    "AR-PROVENANCE",
                    "fact_block_ids",
                    full.clone(),
                    "Every selected block must appear exactly with its bound source segment.",
                );
            }
        }
        for span in provenance::unbound_numbers(&copy.text, snapshot, &copy.segments) {
            r.reject(
                "AR-NUMBERS",
                "copy",
                span,
                "This numeric expression lacks an exact independently re-rendered bound segment.",
            );
        }
        let references = copy
            .segments
            .iter()
            .filter(|s| s.origin == provenance::SegmentOrigin::References)
            .collect::<Vec<_>>();
        if references.len() != 1
            || references.iter().any(|s| {
                !provenance::expected_segment(snapshot, &s.origin).is_some_and(|(v, ids)| {
                    copy.text.get(s.bytes.clone()) == Some(v.as_str()) && ids == s.fact_ids
                })
            })
        {
            r.reject("AR-REFERENCES","sources",full.clone(),"Restore the deterministic actual source URLs, scope, and observation or verification timestamp.");
        }
        let urls = provenance::url_ranges(&copy.text, snapshot, &copy.segments);
        let protected = decimal_spans(&copy.text)
            .into_iter()
            .filter(|d| {
                copy.segments
                    .iter()
                    .any(|s| text::contains_range(&s.bytes, d))
            })
            .chain(urls)
            .collect::<Vec<_>>();
        for span in text::link_like_spans(&copy.text, &protected) {
            r.reject(
                "AR-REFERENCES",
                "copy",
                span,
                "Only the exact renderer-owned source URLs may appear.",
            );
        }
        let mut headings = BTreeSet::new();
        let mut prose = BTreeSet::new();
        let mut facts = BTreeSet::new();
        for block in &copy.blocks {
            let value = policy::normalize_words(copy.text.get(block.bytes.clone()).unwrap_or(""));
            let fresh = match &block.kind {
                ArticleBlockKind::Heading(_) => headings.insert(value),
                ArticleBlockKind::Lead
                | ArticleBlockKind::Paragraph(..)
                | ArticleBlockKind::Closing => prose.insert(value),
                ArticleBlockKind::Fact(id) => facts.insert(id.clone()),
                _ => true,
            };
            if !fresh {
                r.reject("AR-REPETITION","block",block.bytes.clone(),"Remove duplicate headings, factual blocks, and paragraphs after ASCII case/whitespace normalization; do not pad the word target.");
            }
        }
        for segment in &copy.segments {
            if matches!(segment.origin, provenance::SegmentOrigin::Frame(_)) {
                let value = copy.text.get(segment.bytes.clone()).unwrap_or("");
                for span in policy::phrase_spans(value, policy::PROHIBITED_PHRASES)
                    .into_iter()
                    .chain(policy::phrase_spans(value, policy::MARKETING_IMPERATIVES))
                    .chain(policy::punctuation_spans(value))
                {
                    r.reject(
                        "AR-VOICE",
                        "factual_block",
                        segment.bytes.start + span.start..segment.bytes.start + span.end,
                        "Correct or revoke source wording containing prohibited claims.",
                    );
                }
            }
        }
        for delivered in &context.delivered {
            // Exact normalized match (ARCH 8.2), as in the short lane.
            if delivered.format == "article"
                && delivered.lane == brief.lane()
                && text::copy_matches_delivered_hash(&copy.text, &delivered.hash)
            {
                r.reject(
                    "AR-DUPLICATE",
                    "copy",
                    full.clone(),
                    format!(
                        "Already delivered as revision {}; return that full-article revision.",
                        delivered.revision_id
                    ),
                );
            }
        }
        r
    }
    pub fn repairable(report: &ValidationReport) -> bool {
        !report.passed
            && report.violations.iter().all(|v| v.field != "factual_block")
            && report.violations.iter().all(|v| {
                matches!(
                    v.rule_id,
                    "AR-SCHEMA"
                        | "AR-STRUCTURE"
                        | "AR-VOICE"
                        | "AR-CHARSET"
                        | "AR-EMOJI"
                        | "AR-REPETITION"
                )
            })
    }
}
