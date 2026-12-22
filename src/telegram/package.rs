//! Plain review envelopes with lossless, ordered copy ranges.
use crate::domain::draft::ReviewChecklist;
use std::ops::Range;

pub const ENVELOPE_UNITS: usize = 3500;
pub const TELEGRAM_CHARACTERS: usize = 4096;

#[derive(Debug, Clone)]
pub struct Part {
    pub purpose: &'static str,
    pub payload: String,
    /// Byte range in the full validated copy, not in the Telegram envelope.
    pub body: Option<Range<usize>>,
}

pub fn bounded(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= TELEGRAM_CHARACTERS
        && text.encode_utf16().count() <= ENVELOPE_UNITS
        && text.len() <= 16384
}

pub fn header(namespace: &str, draft: i64, revision: u32, index: usize, total: usize) -> String {
    format!("Review {namespace} draft {draft} revision {revision} part {index}/{total}\n")
}

/// Prefer paragraphs, then sentence boundaries, then whitespace. Tokens are indivisible:
/// an overlong URL/number fails packaging instead of being cut or truncated.
pub fn split_copy(copy: &str, max_units: usize) -> Result<Vec<Range<usize>>, &'static str> {
    if copy.is_empty() || copy.len() > 65536 || max_units == 0 {
        return Err("PACKAGE_INVALID_COPY");
    }
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < copy.len() {
        let mut units = 0;
        let end = copy[start..]
            .char_indices()
            .take_while(|(_, c)| {
                units += c.len_utf16();
                units <= max_units
            })
            .last()
            .map(|(i, c)| start + i + c.len_utf8())
            .ok_or("PACKAGE_INDIVISIBLE_SPAN")?;
        if end == copy.len() {
            ranges.push(start..end);
            break;
        }
        let prefix = &copy[start..end];
        let mut paragraphs = None;
        let mut sentences = None;
        let mut whitespace = None;
        for (i, c) in prefix.char_indices() {
            if c.is_whitespace() {
                let at = start + i + c.len_utf8();
                whitespace = Some(at);
                if prefix[..i].ends_with(['.', '?', '!']) {
                    sentences = Some(at);
                }
                if c == '\n' && prefix[..i].ends_with('\n') {
                    paragraphs = Some(at);
                }
            }
        }
        let cut = paragraphs
            .or(sentences)
            .or(whitespace)
            .ok_or("PACKAGE_INDIVISIBLE_SPAN")?;
        ranges.push(start..cut);
        start = cut;
    }
    Ok(ranges)
}

pub struct PackageInput<'a> {
    pub namespace: &'a str,
    pub draft: i64,
    pub revision: u32,
    pub format: &'a str,
    pub lane: &'a str,
    pub copy: &'a str,
    pub hash: &'a str,
    pub provenance: &'a str,
    pub current_until: i64,
    /// Optional extra review-card lines (two-engines radar line, verdict
    /// reason, advisory repetition warnings). Empty for legacy drafts.
    pub extra_lines: &'a [String],
}

pub fn build(input: &PackageInput<'_>) -> Result<Vec<Part>, &'static str> {
    if input.namespace.len() != 16
        || !input.namespace.bytes().all(|c| c.is_ascii_hexdigit())
        || input.draft <= 0
        || input.revision == 0
    {
        return Err("PACKAGE_INVALID_IDENTITY");
    }
    // Reserve the worst header width before calculating the stable total.
    let reserve = header(input.namespace, input.draft, input.revision, 999, 999).len();
    let ranges = split_copy(input.copy, ENVELOPE_UNITS - reserve)?;
    let total = ranges.len() + 2;
    let extra = if input.extra_lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", input.extra_lines.join("\n"))
    };
    let mut parts = vec![Part {
        purpose: "review_card",
        payload: format!(
            "{}Draft for human review: {}/{}.\n{}{}\nReview expiry: 4 hours from delivery (delivery currentness limit UTC milliseconds: {}).\nReview the following copy parts, then reply to the final controls. Approval asserts the displayed checklist. Manually copy the body below each header.\n",
            header(input.namespace, input.draft, input.revision, 1, total),
            input.format, input.lane, extra, input.provenance, input.current_until
        ),
        body: None,
    }];
    for range in ranges {
        parts.push(Part {
            purpose: "copy",
            payload: format!(
                "{}{}",
                header(
                    input.namespace,
                    input.draft,
                    input.revision,
                    parts.len() + 1,
                    total
                ),
                &input.copy[range.clone()]
            ),
            body: Some(range),
        });
    }
    let checklist = ReviewChecklist::default()
        .checks
        .iter()
        .map(|c| format!("- {}", c.assertion))
        .collect::<Vec<_>>()
        .join("\n");
    parts.push(Part {
        purpose: "controls",
        payload: format!(
            "{}Human review checklist:\n{}\nCopy SHA-256: {}\nCharacters: {}\nUse the buttons below (Approve/Reject/Edit/Regenerate, plus candidate navigation when alternates exist), or reply approve (Siap disalin), reject <reason> (Tolak), edit followed by replacement text (Revisi), or regenerate. Approve asserts every checklist item. Ready records review only; manually copy the text yourself.",
            header(input.namespace, input.draft, input.revision, total, total), checklist, input.hash, input.copy.chars().count()
        ),
        body: None,
    });
    if parts.iter().any(|p| !bounded(&p.payload)) {
        return Err("PACKAGE_ENVELOPE_TOO_LARGE");
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_preserve_copy_numbers_urls_and_unicode() {
        for size in [1, 279, 280, 3499, 3500, 4095, 4096, 12000] {
            let copy = format!(
                "{}\n\nObservation 123456789.12345 remains exact.\nhttps://example.org/{}\n🙂",
                "Sentence ends here. ".repeat(size / 19 + 1),
                "x".repeat(512)
            );
            let parts = build(&PackageInput {
                namespace: "0123456789abcdef",
                draft: i64::MAX,
                revision: 2147483647,
                format: "article",
                lane: "market",
                copy: &copy,
                hash: "synthetic_hash",
                provenance: "Binance evidence",
                current_until: 123,
                extra_lines: &[],
            })
            .unwrap();
            let reconstructed = parts
                .iter()
                .filter_map(|p| p.body.clone())
                .map(|r| &copy[r])
                .collect::<String>();
            assert_eq!(reconstructed, copy);
            for part in &parts {
                assert!(bounded(&part.payload));
                if let Some(range) = &part.body {
                    if range.end < copy.len() {
                        assert!(copy[..range.end].ends_with(char::is_whitespace));
                    }
                }
            }
            assert_eq!(
                parts
                    .iter()
                    .filter(|p| p.payload.contains("123456789.12345"))
                    .count(),
                1
            );
            assert_eq!(
                parts
                    .iter()
                    .filter(|p| p
                        .payload
                        .contains(&format!("https://example.org/{}", "x".repeat(512))))
                    .count(),
                1
            );
        }
        assert!(split_copy(&format!("https://example.org/{}", "x".repeat(4000)), 3400).is_err());
        assert!(split_copy(&"1".repeat(4000), 3400).is_err());
    }

    #[test]
    fn paragraph_and_sentence_boundaries_take_priority() {
        let copy = "Alpha paragraph.\n\nBeta sentence. More text fits here and continues.";
        let ranges = split_copy(copy, 45).unwrap();
        assert_eq!(&copy[ranges[0].clone()], "Alpha paragraph.\n\n");
        assert!(bounded(&"🙂".repeat(1750)));
        assert!(!bounded(&"🙂".repeat(1751)));
    }
}
