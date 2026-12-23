//! PersonaValidator: the PE-* rules (design section 7). Deterministic
//! machinery is reused from the short pipeline's primitives; the voice and
//! schema rules are the English cultivator persona's. Memory repetition
//! warnings attach as non-blocking report warnings, never failures.
use super::{
    plan::{Candidate, PersonaPlan},
    render::{self, RenderedCandidate},
    verdict,
};
use crate::{
    domain::{
        draft::{CurrentnessStage, ValidationReport, MARKET_READY_MAX_AGE_MINUTES},
        ids::{content_hash, ordered_hash},
    },
    editorial::{
        memory::{self, MemoryWarning, SharedCopy},
        primitives::{policy, provenance::SegmentOrigin, text},
    },
    research::brief::{Category, ResearchBrief, SourceKind, VerificationMethod},
    sources::facts::{decimal_spans, render_frame_en},
};
use chrono::{DateTime, TimeDelta, Utc};
use std::ops::Range;

pub const PERSONA_POLICY: &str =
    "persona-policy-v1;ascii-six-emoji;whole-frames-en;280-dual-budget;32-word-sentences;cultivator-en;phrase-v2;number-v1;context-gate";

/// A previously delivered copy for PE-DUPLICATE (content-hash dedup, same
/// semantics as SP-DUPLICATE: a deduplicated outcome, not a quality
/// rejection of the wording).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredHash {
    /// Raw content hash of the delivered copy.
    pub hash: String,
    /// Hash of the normalized delivered copy (ARCH 8.2 exact
    /// normalized match): case/whitespace/punctuation variants of the
    /// delivered copy duplicate against this. Empty for legacy records
    /// built from a raw hash alone; those match exactly only.
    pub normalized_hash: String,
    pub revision_id: String,
}
impl DeliveredHash {
    pub fn from_copy(copy: &str, revision_id: impl Into<String>) -> Self {
        Self {
            hash: content_hash(copy.as_bytes()),
            normalized_hash: text::normalized_copy_hash(copy),
            revision_id: revision_id.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PersonaContext {
    pub now: DateTime<Utc>,
    pub stage: CurrentnessStage,
    pub delivered: Vec<DeliveredHash>,
    /// Active opportunity catalog versions (entry ID -> version hash)
    /// at validation time. An opportunity brief passes PE-CURRENT only
    /// when its bound ID/version still matches this map: revocation or
    /// a source edit after emission fails closed at generation,
    /// delivery, promote, edit, and approve alike. Empty means no
    /// active entries.
    pub active_opportunity_versions: std::collections::BTreeMap<String, String>,
    /// Context-score hard gate (design default 7).
    pub context_gate: i32,
    /// Editorial-memory window (recent shared copies) for advisory
    /// repetition warnings. Empty disables the check.
    pub memory: Vec<SharedCopy>,
    /// Jaccard bound for the similar-wording warning (design default 0.80).
    pub similarity_threshold: f64,
}
impl PersonaContext {
    pub fn new(now: DateTime<Utc>) -> Self {
        Self {
            now,
            stage: CurrentnessStage::Generation,
            delivered: Vec::new(),
            active_opportunity_versions: std::collections::BTreeMap::new(),
            context_gate: 7,
            memory: Vec::new(),
            similarity_threshold: 0.80,
        }
    }
}

const DATE_WORDS: &[&str] = &[
    "january",
    "february",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "jan",
    "feb",
    "mar",
    "apr",
    "jun",
    "jul",
    "aug",
    "sep",
    "sept",
    "oct",
    "nov",
    "dec",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "yesterday",
    "tomorrow",
    "today",
    "tonight",
];
const CURRENCY_WORDS: &[&str] = &[
    "dollars", "dollar", "usd", "eur", "euros", "yuan", "rupiah", "yen", "pounds",
];

fn persona_policy_hash() -> String {
    let mut fields = vec![PERSONA_POLICY.to_string()];
    fields.extend(policy::PHRASE_V2.iter().map(|s| format!("phrase-v2:{s}")));
    fields.extend(
        policy::CULTIVATION_TERMS
            .iter()
            .map(|s| format!("cultivation:{s}")),
    );
    fields.extend(
        policy::CULTIVATION_BANNED
            .iter()
            .map(|s| format!("cultivation-banned:{s}")),
    );
    // The number/date/currency word lists are enforced policy too;
    // excluding them made the hash blind to changes in those rules.
    fields.extend(policy::NUMBER_WORDS.iter().map(|s| format!("number:{s}")));
    fields.extend(DATE_WORDS.iter().map(|s| format!("date:{s}")));
    fields.extend(CURRENCY_WORDS.iter().map(|s| format!("currency:{s}")));
    ordered_hash(fields)
}

fn normalized(text: &str) -> String {
    memory::normalize_text(text)
}

/// Spans of "May"/"March" used as month names: capitalized, not
/// sentence-initial, and preceded by a time word. Lowercase modal
/// "may" and verb "march" never match.
fn month_word_spans(sentence: &str) -> Vec<Range<usize>> {
    const TIME_WORDS: &[&str] = &[
        "in", "last", "next", "this", "early", "late", "since", "until", "before", "after",
        "during", "by",
    ];
    let tokens = policy::tokens(sentence);
    let mut spans = Vec::new();
    for (index, span) in tokens.iter().enumerate() {
        let word = &sentence[span.clone()];
        if (word == "May" || word == "March") && index > 0 {
            let previous = &sentence[tokens[index - 1].clone()];
            if TIME_WORDS
                .iter()
                .any(|time| previous.eq_ignore_ascii_case(time))
            {
                spans.push(span.clone());
            }
        }
    }
    spans
}

pub struct PersonaValidator;
impl PersonaValidator {
    pub const NAME: &'static str = "PersonaValidator";
    pub const VERSION: &'static str = "1";

    fn report(bytes: &[u8], brief: &ResearchBrief, context: &PersonaContext) -> ValidationReport {
        ValidationReport::new(
            Self::NAME,
            Self::VERSION,
            content_hash(bytes),
            brief.snapshot_hash.as_deref().unwrap_or(&brief.brief_id),
            persona_policy_hash(),
            context.now,
        )
    }

    /// PE-SCHEMA report for an unparseable plan (no candidate to render).
    pub fn schema_failure(
        raw: &[u8],
        brief: &ResearchBrief,
        context: &PersonaContext,
        explanation: &str,
    ) -> ValidationReport {
        let mut report = Self::report(raw, brief, context);
        report.measured.insert("raw_bytes".into(), raw.len());
        report.reject("PE-SCHEMA", "response", 0..raw.len(), explanation);
        report
    }

    /// PE-VERDICT errors for a whole plan (empty when complete).
    pub fn verdict_errors(plan: &PersonaPlan) -> Vec<String> {
        verdict::verdict_errors(plan)
    }

    pub fn validate(
        candidate: &Candidate,
        copy: &RenderedCandidate,
        brief: &ResearchBrief,
        context: &PersonaContext,
    ) -> ValidationReport {
        let mut r = Self::report(copy.text.as_bytes(), brief, context);
        let full = 0..copy.text.len();

        // PE-SCHEMA
        for error in candidate.schema_errors() {
            r.reject("PE-SCHEMA", "candidate", full.clone(), error);
        }
        if candidate.brief_id != brief.brief_id {
            r.reject(
                "PE-SCHEMA",
                "brief_id",
                full.clone(),
                "brief_id must reference the brief this candidate was written from.",
            );
        }

        // PE-FACTS: frame ownership and renderer byte-exactness.
        match (&candidate.factual_frame_id, &copy.frame) {
            (Some(frame_id), Some(frame_range)) => {
                if brief.source_kind != SourceKind::Market
                    || !brief.frame_ids.iter().any(|id| id == frame_id)
                {
                    r.reject(
                        "PE-FACTS",
                        "factual_frame_id",
                        frame_range.clone(),
                        "The frame must belong to this candidate's market brief ledger; other briefs are commentary-only.",
                    );
                } else if let Some(snapshot) = &brief.market_snapshot {
                    let expected = render_frame_en(snapshot, frame_id);
                    if copy.text.get(frame_range.clone()) != expected.as_deref() {
                        r.reject(
                            "PE-FACTS",
                            "factual_frame",
                            frame_range.clone(),
                            "Reproduce the bound English frame exactly, including subject, value, unit, and time.",
                        );
                    }
                    let segment_ok = copy.segments.iter().any(|segment| {
                        segment.bytes == *frame_range
                            && segment.origin == SegmentOrigin::Frame(frame_id.clone())
                    });
                    if !segment_ok {
                        r.reject(
                            "PE-FACTS",
                            "factual_frame",
                            frame_range.clone(),
                            "Retain the complete selected frame and its source map.",
                        );
                    }
                } else {
                    r.reject(
                        "PE-FACTS",
                        "factual_frame",
                        frame_range.clone(),
                        "Market brief has no bound evidence snapshot; the frame cannot be verified.",
                    );
                }
            }
            (Some(_), None) => {
                r.reject(
                    "PE-FACTS",
                    "factual_frame_id",
                    full.clone(),
                    "A named frame must render as the first sentence.",
                );
            }
            (None, Some(frame_range)) => {
                r.reject(
                    "PE-FACTS",
                    "factual_frame",
                    frame_range.clone(),
                    "Rendered copy carries a frame the candidate did not name.",
                );
            }
            (None, None) => {}
        }
        if let Ok(expected) = render::render(candidate, brief) {
            if expected != *copy {
                r.reject(
                    "PE-FACTS",
                    "copy",
                    full.clone(),
                    "Use the persona renderer output unchanged: frame first, commentary, emoji, official URL on its own final line.",
                );
            }
        }

        // PE-LENGTH / PE-CHARSET
        let urls: Vec<Range<usize>> = copy.official_url.iter().cloned().collect();
        let budget = text::budget(&copy.text, &urls);
        r.measured.extend([
            ("scalars".into(), budget.scalars),
            ("x_units".into(), budget.x_units),
            ("bytes".into(), copy.text.len()),
            ("commentary_sentences".into(), candidate.commentary.len()),
            (
                "score_total".into(),
                candidate.scores.total().max(0) as usize,
            ),
        ]);
        if copy.text.is_empty() || budget.scalars > 280 || budget.x_units > 280 {
            r.reject(
                "PE-LENGTH",
                "copy",
                full.clone(),
                "Write nonempty copy within both 280 scalar values and 280 conservative X units; shorten commentary without changing facts.",
            );
        }
        for span in text::charset_spans(&copy.text, true) {
            r.reject(
                "PE-CHARSET",
                "copy",
                span,
                "Use printable ASCII and one of the six allowed single-scalar emoji only.",
            );
        }

        // PE-SENTENCES
        if let Some(frame_range) = &copy.frame {
            let frame_text = copy.text.get(frame_range.clone()).unwrap_or("");
            let count = text::sentence_spans(frame_text, &decimal_spans(frame_text)).len();
            if count != 1 || !frame_text.ends_with('.') || text::whitespace_words(frame_text) > 32 {
                r.reject(
                    "PE-SENTENCES",
                    "factual_frame",
                    frame_range.clone(),
                    "The whole factual frame must be a single sentence of at most 32 words with one terminal full stop.",
                );
            }
        }
        for (i, sentence) in candidate.commentary.iter().enumerate() {
            let count = text::sentence_spans(sentence, &[]).len();
            if count != 1
                || !sentence.ends_with(['.', '?', '!'])
                || text::whitespace_words(sentence) > 32
                || !text::single_paragraph(sentence)
            {
                r.reject(
                    "PE-SENTENCES",
                    format!("commentary[{i}]"),
                    0..sentence.len(),
                    "Use exactly one sentence with a single terminal full stop or question mark and at most 32 words.",
                );
            }
        }
        let protected: Vec<Range<usize>> = decimal_spans(&copy.text)
            .into_iter()
            .filter(|d| {
                copy.segments
                    .iter()
                    .any(|s| text::contains_range(&s.bytes, d))
            })
            .chain(urls.iter().cloned())
            .chain(text::emoji_spans(&copy.text))
            .collect();
        let sentences = text::sentence_spans(&copy.text, &protected).len();
        r.measured.insert("sentences".into(), sentences);
        if !(1..=3).contains(&sentences) {
            r.reject(
                "PE-SENTENCES",
                "copy",
                full.clone(),
                "Use one to three sentences, excluding the standalone official URL.",
            );
        }

        // Trusted uppercase tokens: frame/source-name/topic vocabulary the
        // renderer or brief owns (e.g. BTCUSDT, Binance in caps).
        let trusted: Vec<String> = {
            let mut tokens = Vec::new();
            let mut sources = vec![brief.source_name.as_str(), brief.topic.as_str()];
            if let Some(frame_range) = &copy.frame {
                sources.push(copy.text.get(frame_range.clone()).unwrap_or(""));
            }
            for source in sources {
                for range in policy::tokens(source) {
                    tokens.push(source[range].to_string());
                }
            }
            tokens
        };

        // Per-commentary-sentence voice / numbers / links / originality.
        let mut cultivation_total = 0usize;
        for (i, sentence) in candidate.commentary.iter().enumerate() {
            let field = format!("commentary[{i}]");
            for span in policy::phrase_spans(sentence, policy::PHRASE_V2) {
                let phrase = &sentence[span.clone()];
                r.reject(
                    "PE-VOICE",
                    field.clone(),
                    span.clone(),
                    format!(
                        "Remove the generic/hype phrase {phrase:?}; write in the cultivator voice."
                    ),
                );
                r.reject(
                    "PE-ORIGINALITY",
                    field.clone(),
                    span,
                    format!("Banned generic phrase {phrase:?}; the post could be published by any random account."),
                );
            }
            for span in policy::phrase_spans(sentence, policy::CULTIVATION_BANNED) {
                r.reject(
                    "PE-VOICE",
                    field.clone(),
                    span,
                    "Cultivation vocabulary outside the allowlist (Dao, Sect, Disciple, Tribulation, Immortality, Heavenly Dao, Cultivation, Mortal realm).",
                );
            }
            // Longest-first so "Heavenly Dao" counts once, not as Dao too.
            let mut counted: Vec<Range<usize>> = Vec::new();
            for term in policy::CULTIVATION_TERMS {
                for span in policy::phrase_spans(sentence, &[term]) {
                    if counted.iter().any(|seen| text::contains_range(seen, &span)) {
                        continue;
                    }
                    counted.push(span);
                    cultivation_total += 1;
                }
            }
            for span in policy::uppercase_spans(sentence)
                .into_iter()
                .filter(|span| !trusted.iter().any(|token| token == &sentence[span.clone()]))
            {
                r.reject(
                    "PE-VOICE",
                    field.clone(),
                    span,
                    "No all-caps emphasis or marketing shouting.",
                );
            }
            for span in policy::punctuation_spans(sentence) {
                r.reject(
                    "PE-VOICE",
                    field.clone(),
                    span,
                    "No exclamation or repeated punctuation; deadpan, not loud.",
                );
            }
            for span in text::markup_spans(sentence) {
                r.reject(
                    "PE-CHARSET",
                    field.clone(),
                    span,
                    "Remove Markdown, HTML, mentions, hashtags, and placeholders.",
                );
            }
            if sentence.contains(['{', '}', '[', ']']) || sentence.contains("```") {
                r.reject(
                    "PE-SCHEMA",
                    field.clone(),
                    0..sentence.len(),
                    "Remove unresolved placeholders, embedded candidate objects, and Markdown fences.",
                );
            }
            // PE-NUMBERS: commentary carries no factual payload at all.
            for span in policy::numeric_spans(sentence) {
                r.reject(
                    "PE-NUMBERS",
                    field.clone(),
                    span,
                    "Remove digits and number words from commentary; facts come only from the bound frame.",
                );
            }
            for word in DATE_WORDS.iter().chain(CURRENCY_WORDS) {
                for span in policy::word_spans(sentence, word) {
                    r.reject(
                        "PE-NUMBERS",
                        field.clone(),
                        span,
                        "Remove dates and currency words from commentary; facts come only from the bound frame.",
                    );
                }
            }
            // "may"/"march" are modal/verb far more often than months
            // in commentary; only the month-shaped uses are dates:
            // capitalized May/March after a time preposition or
            // determiner ("in May", "last March"), never sentence
            // initial or lowercase modal/verb use.
            for span in month_word_spans(sentence) {
                r.reject(
                    "PE-NUMBERS",
                    field.clone(),
                    span,
                    "Remove dates and currency words from commentary; facts come only from the bound frame.",
                );
            }
            for (at, c) in sentence.char_indices() {
                if c == '"' {
                    r.reject(
                        "PE-NUMBERS",
                        field.clone(),
                        at..at + 1,
                        "Remove quoted speech from commentary; quotes are facts the brief must own.",
                    );
                }
            }
            for span in text::link_like_spans(sentence, &[]) {
                r.reject(
                    "PE-LINKS",
                    field.clone(),
                    span,
                    "Remove links, domains, email addresses, and dotted tokens from commentary.",
                );
            }
            // PE-FACTS / PE-ORIGINALITY: never copy brief fields verbatim.
            let normalized_sentence = normalized(sentence);
            for (name, brief_field) in [
                ("what_happened", &brief.what_happened),
                ("why_it_matters", &brief.why_it_matters),
                ("topic", &brief.topic),
            ] {
                if !normalized_sentence.is_empty() && normalized_sentence == normalized(brief_field)
                {
                    r.reject(
                        "PE-FACTS",
                        field.clone(),
                        0..sentence.len(),
                        format!("Commentary copies the brief's {name} verbatim; write an original observation."),
                    );
                    r.reject(
                        "PE-ORIGINALITY",
                        field.clone(),
                        0..sentence.len(),
                        format!("Commentary equals the brief's {name}; repeating the source is not a post."),
                    );
                }
            }
        }
        r.measured
            .insert("cultivation_terms".into(), cultivation_total);
        if cultivation_total > 2 {
            r.reject(
                "PE-VOICE",
                "commentary",
                full.clone(),
                "At most two cultivation terms per candidate; seasoning, not the meal.",
            );
        }

        // Declared metaphor must actually appear in the rendered text.
        if let Some(metaphor) = &candidate.metaphor {
            if !normalized(&copy.text).contains(&normalized(metaphor)) {
                r.reject(
                    "PE-ORIGINALITY",
                    "metaphor",
                    full.clone(),
                    "The declared metaphor's key phrase must appear in the rendered text.",
                );
            }
        }

        // Emoji discipline (same allowlist as ShortPlan).
        let emojis = text::emoji_spans(&copy.text);
        r.measured.insert("emoji".into(), emojis.len());
        if emojis.len() > 1
            || emojis.iter().any(|e| copy.emoji.as_ref() != Some(e))
            || candidate
                .commentary
                .iter()
                .any(|s| !text::emoji_spans(s).is_empty())
            || copy
                .text
                .chars()
                .any(|c| !c.is_ascii() && !policy::ALLOWED_EMOJI.contains(&c))
        {
            r.reject(
                "PE-CHARSET",
                "copy",
                full.clone(),
                "Use at most one allowed emoji, supplied exclusively by the emoji identifier.",
            );
        }

        // PE-LINKS on the whole copy: only the renderer-owned official URL.
        let link_protected: Vec<Range<usize>> = protected
            .iter()
            .cloned()
            .chain(copy.segments.iter().map(|segment| segment.bytes.clone()))
            .collect();
        for span in text::link_like_spans(&copy.text, &link_protected) {
            r.reject(
                "PE-LINKS",
                "copy",
                span,
                "Only the renderer-owned exact official opportunity URL is permitted.",
            );
        }
        match brief.source_kind {
            SourceKind::Opportunity => {
                let expected = brief.official_url.as_deref().unwrap_or("");
                if copy.official_url.is_none()
                    || !copy.text.ends_with(&format!("\n{expected}"))
                    || copy
                        .official_url
                        .as_ref()
                        .and_then(|range| copy.text.get(range.clone()))
                        != Some(expected)
                {
                    r.reject(
                        "PE-LINKS",
                        "copy",
                        full.clone(),
                        "Put exactly the brief's official URL on its own final line.",
                    );
                }
            }
            _ => {
                if copy.official_url.is_some() {
                    r.reject(
                        "PE-LINKS",
                        "copy",
                        full.clone(),
                        "Source URLs belong in review metadata, never in copy.",
                    );
                }
            }
        }

        // PE-CURRENT
        match brief.source_kind {
            // A commentary-only candidate on a market brief asserts no
            // market fact, so the legacy market stage windows do not
            // apply; its bound is the cycle window (brief deadline
            // plus 24h, matching the cycle job expiry). A market-frame
            // candidate keeps the stage windows, with Ready derived
            // from the 4-hour review window (see domain::draft).
            SourceKind::Market if candidate.factual_frame_id.is_none() => {
                if context.now > brief.freshness_deadline + TimeDelta::hours(24) {
                    r.reject(
                        "PE-CURRENT",
                        "brief",
                        full.clone(),
                        "The cycle window for this market commentary has passed; research a current topic.",
                    );
                }
            }
            SourceKind::Market => {
                let max_age = match context.stage {
                    CurrentnessStage::Generation => TimeDelta::minutes(15),
                    CurrentnessStage::Delivery => TimeDelta::minutes(30),
                    CurrentnessStage::Ready => TimeDelta::minutes(MARKET_READY_MAX_AGE_MINUTES),
                };
                match brief.market_close_at {
                    Some(close)
                        if close < context.now - max_age
                            || close > context.now + TimeDelta::minutes(5) =>
                    {
                        r.reject(
                            "PE-CURRENT",
                            "brief",
                            full.clone(),
                            "Refresh the market brief; its close time is outside this stage's freshness window.",
                        );
                    }
                    None => {
                        r.reject(
                            "PE-CURRENT",
                            "brief",
                            full.clone(),
                            "Market brief carries no observation close time.",
                        );
                    }
                    _ => {}
                }
            }
            SourceKind::Opportunity => {
                if context.now > brief.freshness_deadline {
                    r.reject(
                        "PE-CURRENT",
                        "brief",
                        full.clone(),
                        "The opportunity verification or deadline has expired; select a current opportunity.",
                    );
                }
                // The bound catalog version is re-checked against the
                // active catalog at every stage, mirroring the legacy
                // current_errors(now, active_opportunity_version) gate:
                // revocation or a source edit after emission blocks the
                // draft even inside its freshness deadline. A brief
                // without a binding (stored before it existed) cannot
                // prove its version and fails closed.
                let bound_current = match (
                    brief.opportunity_id.as_deref(),
                    brief.opportunity_version_hash.as_deref(),
                ) {
                    (Some(id), Some(hash)) => {
                        context
                            .active_opportunity_versions
                            .get(id)
                            .map(String::as_str)
                            == Some(hash)
                    }
                    _ => false,
                };
                if !bound_current {
                    r.reject(
                        "PE-CURRENT",
                        "brief",
                        full.clone(),
                        "The opportunity is revoked or its active catalog version changed since this brief was emitted; select a current opportunity.",
                    );
                }
            }
            _ => {
                // Delivery dispatch already required now <= brief
                // deadline, so at Ready the bound extends by the
                // 4-hour review window: a draft delivered just inside
                // its brief deadline stays approvable for the full
                // window. Generation/Delivery keep the raw deadline.
                // Opportunity above stays hard: its deadline is an
                // external fact expiry, not a freshness preference.
                let bound = if context.stage == CurrentnessStage::Ready {
                    brief.freshness_deadline + TimeDelta::hours(4)
                } else {
                    brief.freshness_deadline
                };
                if context.now > bound {
                    r.reject(
                        "PE-CURRENT",
                        "brief",
                        full.clone(),
                        "The brief's freshness deadline has passed; research a current topic.",
                    );
                }
            }
        }

        // PE-CATEGORY (adapted per Phase A decision 1: category B requires
        // the brief reference, which is always present, not a frame;
        // factual assertions without a frame already fail PE-NUMBERS /
        // PE-FACTS).
        match candidate.category {
            Category::B => {
                if brief.source_kind == SourceKind::Observation {
                    r.reject(
                        "PE-CATEGORY",
                        "category",
                        full.clone(),
                        "Trending Commentary must reference a trending brief, not an everyday observation.",
                    );
                }
            }
            Category::D => {
                if candidate.factual_frame_id.is_some() {
                    r.reject(
                        "PE-CATEGORY",
                        "category",
                        full.clone(),
                        "Cultivator Wisdom must not assert a news or market fact frame.",
                    );
                }
            }
            Category::A | Category::C => {}
        }

        // PE-CONTEXT: hard gate + verification ceiling.
        if candidate.scores.context < context.context_gate {
            r.reject(
                "PE-CONTEXT",
                "scores.context",
                full.clone(),
                format!(
                    "Context score {} is below the gate {}; weak factual foundations are rejected regardless of entertainment.",
                    candidate.scores.context, context.context_gate
                ),
            );
        }
        if brief.verification_method == VerificationMethod::HumanAttested
            && candidate.scores.context > 7
        {
            r.reject(
                "PE-CONTEXT",
                "scores.context",
                full.clone(),
                "A human_attested brief caps the context score at 7.",
            );
        }

        // PE-DUPLICATE: exact normalized match (ARCH 8.2), not only
        // raw-byte equality.
        for delivered in &context.delivered {
            if delivered.hash == r.candidate_hash
                || (!delivered.normalized_hash.is_empty()
                    && delivered.normalized_hash == text::normalized_copy_hash(&copy.text)
                    && !text::normalize_copy(&copy.text).is_empty())
            {
                r.reject(
                    "PE-DUPLICATE",
                    "copy",
                    full.clone(),
                    format!(
                        "Already delivered as revision {}; return that revision instead of sending again.",
                        delivered.revision_id
                    ),
                );
            }
        }

        // Advisory memory warnings: attached, never blocking.
        if !context.memory.is_empty() {
            let warnings: Vec<MemoryWarning> = memory::warnings_for(
                &copy.text,
                candidate.metaphor.as_deref(),
                Some(candidate.writing_pattern.as_str()),
                &context.memory,
                context.similarity_threshold,
            );
            r.measured.insert("memory_warnings".into(), warnings.len());
            for warning in warnings {
                let when = warning
                    .matched_shared_asserted_at
                    .map(|t| format!(" shared {}", t.format("%Y-%m-%d")))
                    .unwrap_or_default();
                r.warn(
                    "PE-ORIGINALITY",
                    "copy",
                    full.clone(),
                    format!(
                        "Advisory repetition warning ({}): {} (matched draft {}{}, similarity {:.2}). The human decides.",
                        warning.kind.as_str(),
                        warning.detail,
                        warning.matched_draft_id,
                        when,
                        warning.similarity
                    ),
                );
            }
        }
        r
    }

    /// A failure is repairable only when a new model call could fix it:
    /// schema, voice, length, sentences, charset, category, verdict,
    /// context-score, and frame-choice (PE-FACTS: naming the wrong
    /// frame, or a frame on a commentary-only brief) problems.
    /// Duplicate and currentness failures are not repairable by
    /// rewriting that candidate.
    pub fn repairable(report: &ValidationReport) -> bool {
        !report.passed
            && !report.violations.is_empty()
            && report.violations.iter().all(|v| {
                matches!(
                    v.rule_id,
                    "PE-SCHEMA"
                        | "PE-CHARSET"
                        | "PE-LENGTH"
                        | "PE-SENTENCES"
                        | "PE-VOICE"
                        | "PE-CATEGORY"
                        | "PE-VERDICT"
                        | "PE-CONTEXT"
                        | "PE-ORIGINALITY"
                        | "PE-NUMBERS"
                        | "PE-LINKS"
                        // W10: frame-choice failures are repairable per
                        // the doc comment above; omitting PE-FACTS here
                        // denied repair to a PE-FACTS-only plan.
                        | "PE-FACTS"
                )
            })
    }
}
