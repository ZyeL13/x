use super::{
    brief::{ShortBrief, SHORT_POLICY},
    plan::ShortPlan,
    render::{self, RenderedShort},
};
use crate::{
    domain::{
        draft::{
            CurrentnessStage, ValidationContext, ValidationReport, MARKET_READY_MAX_AGE_MINUTES,
        },
        evidence::EvidenceData,
        ids::content_hash,
    },
    editorial::primitives::{policy, provenance, text},
    sources::facts::{decimal_spans, render_frame},
};
use chrono::TimeDelta;

pub struct ShortPostValidator;
impl ShortPostValidator {
    pub const NAME: &'static str = "ShortPostValidator";
    pub const VERSION: &'static str = "1";
    pub fn schema_failure(
        raw: &[u8],
        brief: &ShortBrief,
        context: &ValidationContext,
        explanation: &str,
    ) -> ValidationReport {
        let mut report = Self::report(raw, brief, context);
        report.measured.insert("raw_bytes".into(), raw.len());
        report.reject("SP-SCHEMA", "response", 0..raw.len(), explanation);
        report
    }
    fn report(bytes: &[u8], brief: &ShortBrief, context: &ValidationContext) -> ValidationReport {
        ValidationReport::new(
            Self::NAME,
            Self::VERSION,
            content_hash(bytes),
            brief.snapshot().hash(),
            policy::policy_hash(SHORT_POLICY),
            context.now,
        )
    }
    pub fn validate(
        plan: &ShortPlan,
        copy: &RenderedShort,
        brief: &ShortBrief,
        context: &ValidationContext,
    ) -> ValidationReport {
        let mut r = Self::report(copy.text.as_bytes(), brief, context);
        let full = 0..copy.text.len();
        let snapshot = brief.snapshot();
        for error in plan.schema_errors() {
            r.reject("SP-SCHEMA", "plan", full.clone(), error);
        }
        if plan.factual_frame_id != brief.frame_id()
            || render_frame(snapshot, &plan.factual_frame_id).is_none()
        {
            r.reject(
                "SP-SCHEMA",
                "factual_frame_id",
                full.clone(),
                "Select the known frame from this short brief.",
            );
        }
        let expected = render::render(plan, brief);
        if expected.as_ref().is_ok_and(|expected| expected != copy) {
            r.reject("SP-FACTS", "copy", full.clone(), "Use the short renderer output unchanged, with the factual frame first and the official URL on its own final line.");
        }
        let urls = provenance::url_ranges(&copy.text, snapshot, &copy.segments);
        let budget = text::budget(&copy.text, &urls);
        r.measured.extend([
            ("scalars".into(), budget.scalars),
            ("x_units".into(), budget.x_units),
            ("bytes".into(), copy.text.len()),
            ("commentary_sentences".into(), plan.commentary.len()),
        ]);
        if copy.text.is_empty() || budget.scalars > 280 || budget.x_units > 280 {
            r.reject("SP-LENGTH", "copy", full.clone(), "Write nonempty copy within both 280 scalar values and 280 conservative X units; shorten commentary without changing facts.");
        }
        for span in text::charset_spans(&copy.text, true) {
            r.reject(
                "SP-CHARSET",
                "copy",
                span,
                "Use printable ASCII and one of the six allowed single-scalar emoji only.",
            );
        }
        let protected = decimal_spans(&copy.text)
            .into_iter()
            .filter(|d| {
                copy.segments
                    .iter()
                    .any(|s| text::contains_range(&s.bytes, d))
            })
            .chain(urls.clone())
            .collect::<Vec<_>>();
        let frame_text = copy.text.get(copy.frame.clone()).unwrap_or("");
        let frame_sentences = text::sentence_spans(frame_text, &decimal_spans(frame_text)).len();
        if frame_sentences != 1
            || !frame_text.ends_with('.')
            || text::whitespace_words(frame_text) > 32
        {
            r.reject("SP-SENTENCES", "factual_frame", copy.frame.clone(), "The whole factual frame must be a single sentence of at most 32 words with one terminal full stop.");
        }
        for (i, sentence) in plan.commentary.iter().enumerate() {
            let count = text::sentence_spans(sentence, &[]).len();
            if count != 1
                || !sentence.ends_with(['.', '?', '!'])
                || text::whitespace_words(sentence) > 32
                || !text::single_paragraph(sentence)
            {
                r.reject("SP-SENTENCES", format!("commentary[{i}]"), 0..sentence.len(), "Use exactly one sentence with a single terminal full stop or question mark and at most 32 words.");
            }
        }
        let sentence_protection = protected
            .iter()
            .cloned()
            .chain(text::emoji_spans(&copy.text))
            .collect::<Vec<_>>();
        let sentences = text::sentence_spans(&copy.text, &sentence_protection).len();
        r.measured.insert("sentences".into(), sentences);
        if !(1..=3).contains(&sentences) {
            r.reject(
                "SP-SENTENCES",
                "copy",
                full.clone(),
                "Use one to three sentences, excluding the standalone official URL.",
            );
        }
        if (plan
            .commentary
            .iter()
            .all(|s| policy::word_spans(s, "gue").is_empty())
            && policy::word_spans(frame_text, "gue").is_empty())
            || (plan.commentary.is_empty() && policy::word_spans(frame_text, "gue").is_empty())
        {
            r.reject("SP-VOICE", "copy", full.clone(), "Include standalone gue in commentary; empty commentary requires gue in the bound frame itself.");
        }
        for (i, sentence) in plan.commentary.iter().enumerate() {
            let violations = policy::word_spans(sentence, "saya")
                .into_iter()
                .chain(policy::word_spans(sentence, "kami"))
                .chain(policy::phrase_spans(sentence, policy::PROHIBITED_PHRASES))
                .chain(policy::phrase_spans(
                    sentence,
                    policy::MARKETING_IMPERATIVES,
                ))
                .chain(
                    policy::uppercase_spans(sentence)
                        .into_iter()
                        .filter(|span| {
                            !provenance::trusted_entity_token(snapshot, &sentence[span.clone()])
                        }),
                )
                .chain(policy::punctuation_spans(sentence));
            for span in violations {
                r.reject("SP-VOICE", format!("commentary[{i}]"), span, "Use casual observational gue prose without formal first person, hype, forecast, advice, imperatives, all-caps emphasis, exclamation, or repeated punctuation.");
            }
            for span in text::markup_spans(sentence) {
                r.reject(
                    "SP-CHARSET",
                    format!("commentary[{i}]"),
                    span,
                    "Remove Markdown, HTML, mentions, hashtags, and placeholders.",
                );
            }
            if sentence.contains(['{', '}', '[', ']']) || sentence.contains("```") {
                r.reject("SP-SCHEMA",format!("commentary[{i}]"),0..sentence.len(),"Remove unresolved placeholders, embedded candidate objects, and Markdown fences.");
            }
            for span in policy::phrase_spans(sentence, policy::CLAIMING_STEPS) {
                r.reject("SP-FACTS",format!("commentary[{i}]"),span,"Remove claiming instructions from commentary; the short frame contains only its verified summary.");
            }
            for span in policy::numeric_spans(sentence) {
                r.reject("SP-NUMBERS",format!("commentary[{i}]"),span,"Remove digits and number words from commentary; facts must come only from the bound frame.");
            }
            for span in text::link_like_spans(sentence, &[]) {
                r.reject(
                    "SP-LINKS",
                    format!("commentary[{i}]"),
                    span,
                    "Remove links, domains, email addresses, and dotted tokens from commentary.",
                );
            }
        }
        // Literal source copy is trusted for provenance, but still subject to the phrase and markup policy.
        for span in policy::phrase_spans(frame_text, policy::PROHIBITED_PHRASES)
            .into_iter()
            .chain(policy::phrase_spans(
                frame_text,
                policy::MARKETING_IMPERATIVES,
            ))
            .chain(policy::punctuation_spans(frame_text))
        {
            r.reject("SP-VOICE", "factual_frame", copy.frame.start + span.start..copy.frame.start + span.end, "Correct or revoke source wording containing prohibited promotional, advisory, or causal claims.");
        }
        let emojis = text::emoji_spans(&copy.text);
        r.measured.insert("emoji".into(), emojis.len());
        if emojis.len() > 1
            || emojis.iter().any(|e| {
                copy.emoji.as_ref() != Some(e)
                    || copy
                        .segments
                        .iter()
                        .any(|s| text::contains_range(&s.bytes, e))
            })
            || plan
                .commentary
                .iter()
                .any(|s| !text::emoji_spans(s).is_empty())
            || copy
                .text
                .chars()
                .any(|c| !c.is_ascii() && !policy::ALLOWED_EMOJI.contains(&c))
        {
            r.reject("SP-EMOJI","copy",full.clone(),"Use at most one allowed emoji, supplied exclusively by the emoji identifier and outside facts and URLs.");
        }
        for issue in provenance::verify_segments(&copy.text, snapshot, &copy.segments) {
            r.reject("SP-FACTS", "copy", issue.bytes, issue.explanation);
        }
        if !copy
            .segments
            .iter()
            .any(|s| s.origin == provenance::SegmentOrigin::Frame(plan.factual_frame_id.clone()))
        {
            r.reject(
                "SP-FACTS",
                "factual_frame",
                full.clone(),
                "Retain the complete selected factual frame and source map.",
            );
        }
        for span in provenance::unbound_numbers(&copy.text, snapshot, &copy.segments) {
            r.reject("SP-NUMBERS","copy",span,"This numeric expression does not reproduce a bound whole frame; restore the exact source bytes.");
        }
        for span in text::link_like_spans(&copy.text, &protected) {
            r.reject(
                "SP-LINKS",
                "copy",
                span,
                "Only the renderer-owned exact official opportunity URL is permitted.",
            );
        }
        match snapshot.data() {
            EvidenceData::Market(observations) => {
                if !urls.is_empty() {
                    r.reject(
                        "SP-LINKS",
                        "copy",
                        full.clone(),
                        "Market source links belong in review metadata.",
                    );
                }
                let max_age = match context.stage {
                    CurrentnessStage::Generation => TimeDelta::minutes(15),
                    CurrentnessStage::Delivery => TimeDelta::minutes(30),
                    // 4h review window from delivery + 30m delivery bound.
                    CurrentnessStage::Ready => TimeDelta::minutes(MARKET_READY_MAX_AGE_MINUTES),
                };
                for o in observations {
                    if o.close_time() < context.now - max_age
                        || o.close_time() > context.now + TimeDelta::minutes(5)
                    {
                        r.reject("SP-CURRENT","snapshot",full.clone(),"Refresh the market snapshot; its close time is outside this stage's short freshness window.");
                    }
                }
            }
            EvidenceData::Opportunity(o) => {
                if urls.len() != 1
                    || copy.text.get(urls.first().cloned().unwrap_or(0..0))
                        != Some(o.official_url())
                    || !copy.text.ends_with(&format!("\n{}", o.official_url()))
                {
                    r.reject(
                        "SP-LINKS",
                        "copy",
                        full.clone(),
                        "Put exactly the stored official URL on its own final line.",
                    );
                }
                for error in
                    o.current_errors(context.now, context.active_opportunity_version.as_deref())
                {
                    r.reject("SP-CURRENT", "snapshot", full.clone(), error);
                }
            }
        }
        for delivered in &context.delivered {
            // Exact normalized match (ARCH 8.2): the stored hash may be
            // the raw content hash or the normalized-copy hash, so a
            // case/whitespace/punctuation variant still duplicates.
            if delivered.format == "short"
                && delivered.lane == brief.lane()
                && text::copy_matches_delivered_hash(&copy.text, &delivered.hash)
            {
                r.reject("SP-DUPLICATE","copy",full.clone(),format!("Already delivered as revision {}; return that revision instead of sending again.",delivered.revision_id));
            }
        }
        r
    }
    pub fn repairable(report: &ValidationReport) -> bool {
        !report.passed
            && report.violations.iter().all(|v| v.field != "factual_frame")
            && report.violations.iter().all(|v| {
                matches!(
                    v.rule_id,
                    "SP-SCHEMA"
                        | "SP-CHARSET"
                        | "SP-LENGTH"
                        | "SP-SENTENCES"
                        | "SP-VOICE"
                        | "SP-EMOJI"
                )
            })
    }
}
