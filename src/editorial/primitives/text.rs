//! Conservative copy alphabet and byte-aware text operations, not a full X parser.
use super::policy::ALLOWED_EMOJI;
use std::ops::Range;

/// Normalized comparison text for duplicate detection (ARCH section
/// 8.2: exact *normalized* match): lowercase alphanumeric words,
/// punctuation/emoji stripped, whitespace collapsed. Case, whitespace,
/// and punctuation variants of the same copy normalize identically.
pub fn normalize_copy(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

/// Hash of the normalized copy. Delivered-copy records that carry this
/// hash (instead of, or in addition to, the raw content hash) match
/// case/whitespace/punctuation variants of the delivered copy.
pub fn normalized_copy_hash(text: &str) -> String {
    crate::domain::ids::content_hash(normalize_copy(text).as_bytes())
}

/// True when `copy` is the delivered copy named by `delivered_hash`,
/// where the stored hash may be the raw content hash (legacy records)
/// or the normalized-copy hash. An empty normalized form never
/// matches: punctuation-only copy is not a duplicate of anything.
pub fn copy_matches_delivered_hash(copy: &str, delivered_hash: &str) -> bool {
    if delivered_hash.is_empty() {
        return false;
    }
    if crate::domain::ids::content_hash(copy.as_bytes()) == delivered_hash {
        return true;
    }
    !normalize_copy(copy).is_empty() && normalized_copy_hash(copy) == delivered_hash
}

pub fn charset_spans(text: &str, allow_lf: bool) -> Vec<Range<usize>> {
    text.char_indices()
        .filter_map(|(i, c)| {
            (!(c.is_ascii_graphic()
                || c == ' '
                || (allow_lf && c == '\n')
                || ALLOWED_EMOJI.contains(&c)))
            .then_some(i..i + c.len_utf8())
        })
        .collect()
}

pub fn emoji_spans(text: &str) -> Vec<Range<usize>> {
    text.char_indices()
        .filter_map(|(i, c)| ALLOWED_EMOJI.contains(&c).then_some(i..i + c.len_utf8()))
        .collect()
}

pub fn contains_range(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

pub fn valid_ranges(text: &str, ranges: &[Range<usize>]) -> bool {
    let mut end = 0;
    ranges.iter().all(|r| {
        let valid = r.start >= end && r.start < r.end && text.get(r.clone()).is_some();
        end = r.end;
        valid
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub scalars: usize,
    pub x_units: usize,
}

pub fn budget(text: &str, renderer_urls: &[Range<usize>]) -> Budget {
    let scalars = text.chars().count();
    // Invalid maps never reduce the budget; provenance separately rejects them.
    if !valid_ranges(text, renderer_urls) {
        return Budget {
            scalars,
            x_units: usize::MAX,
        };
    }
    let mut units = 0;
    let mut cursor = 0;
    for range in renderer_urls {
        units += text[cursor..range.start]
            .chars()
            .map(|c| if ALLOWED_EMOJI.contains(&c) { 2 } else { 1 })
            .sum::<usize>();
        units += text[range.clone()].chars().count().max(23);
        cursor = range.end;
    }
    units += text[cursor..]
        .chars()
        .map(|c| if ALLOWED_EMOJI.contains(&c) { 2 } else { 1 })
        .sum::<usize>();
    Budget {
        scalars,
        x_units: units,
    }
}

/// URL-like tokens include email, dotted names/addresses and scheme-like text.
/// Only a caller-provided, verified decimal or URL span exempts its own bytes.
pub fn link_like_spans(text: &str, protected: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut start = 0;
    for token in text.split_inclusive(char::is_whitespace) {
        let end = start + token.trim_end_matches(char::is_whitespace).len();
        let word = &text[start..end];
        let bytes = word.as_bytes();
        let suspicious = word.contains("://")
            || word.to_ascii_lowercase().contains("www.")
            || word.contains('@')
            || bytes.windows(3).any(|w| {
                w[1] == b'.' && w[0].is_ascii_alphanumeric() && w[2].is_ascii_alphanumeric()
            })
            || (word.matches('.').count() > 1 && word.bytes().any(|b| b.is_ascii_digit()));
        if suspicious && !protected.iter().any(|r| contains_range(r, &(start..end))) {
            // A typed decimal may be followed by a percent sign and punctuation.
            // These suffixes do not exempt any additional dot or address content.
            let core = start..start + word.trim_end_matches(['.', '%', ',', ';', ')']).len();
            if !protected.iter().any(|r| contains_range(r, &core)) {
                result.push(start..end);
            }
        }
        start += token.len();
    }
    result
}

pub fn markup_spans(text: &str) -> Vec<Range<usize>> {
    let mut result: Vec<_> = text
        .char_indices()
        .filter_map(|(i, c)| {
            matches!(
                c,
                '<' | '>' | '#' | '@' | '*' | '_' | '`' | '[' | ']' | '{' | '}' | '\\' | '|'
            )
            .then_some(i..i + c.len_utf8())
        })
        .collect();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("- ")
            || trimmed.starts_with("+ ")
            || (trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-'))
            || (trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'='))
        {
            result.push(start..start + line.trim_end_matches('\n').len());
        }
        start += line.len();
    }
    result
}

pub fn sentence_spans(text: &str, protected: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if matches!(c, '.' | '?' | '!') && !protected.iter().any(|r| contains_range(r, &(i..i + 1)))
        {
            result.push(start..i + 1);
            start = i + 1;
        }
    }
    if text[start..].char_indices().any(|(i, c)| {
        !c.is_whitespace()
            && !protected
                .iter()
                .any(|r| contains_range(r, &(start + i..start + i + c.len_utf8())))
    }) {
        result.push(start..text.len());
    }
    result
}

pub fn word_count(text: &str) -> usize {
    text.split_ascii_whitespace()
        .filter(|w| w.bytes().any(|b| b.is_ascii_alphanumeric()))
        .count()
}

pub fn whitespace_words(text: &str) -> usize {
    text.split_ascii_whitespace().count()
}

pub fn single_paragraph(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains(['\n', '\r']) && text.trim() == text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scalar_and_x_boundaries() {
        for n in [0, 1, 279, 280, 281] {
            assert_eq!(
                budget(&"a".repeat(n), &[]),
                Budget {
                    scalars: n,
                    x_units: n
                }
            );
        }
        for emoji in ALLOWED_EMOJI {
            assert_eq!(
                budget(&emoji.to_string(), &[]),
                Budget {
                    scalars: 1,
                    x_units: 2
                }
            );
        }
    }
    #[test]
    fn short_and_long_urls_charge_maximum() {
        for n in [10, 22, 23, 24, 279, 280, 281, 512] {
            let url = format!("https://a/{}", "a".repeat(n - 10));
            assert_eq!(
                budget(&url, std::slice::from_ref(&(0..n))).x_units,
                n.max(23)
            );
        }
    }
    #[test]
    fn sentence_boundaries_protect_decimal_and_renderer_url() {
        let text = "Harga 1.25. Gue nyimak.\nhttps://a.test/x?a=1.2";
        assert_eq!(sentence_spans(text, &[6..10, 23..text.len()]).len(), 2);
        assert_eq!(
            sentence_spans("Harga 1.25.", std::slice::from_ref(&(6..10))).len(),
            1
        );
    }
    #[test]
    fn alphabet_rejects_hidden_and_complex_emoji() {
        for text in [
            "é",
            "a\t",
            "\u{200d}",
            "👀\u{fe0f}",
            "👍",
            "🇮🇩",
            "1️⃣",
            "\u{202e}",
        ] {
            assert!(!charset_spans(text, false).is_empty());
        }
        for c in ALLOWED_EMOJI {
            assert!(charset_spans(&c.to_string(), false).is_empty());
        }
    }
    #[test]
    fn adversarial_links_and_markup() {
        for text in [
            "a.b",
            "www.test",
            "mail@test",
            "1.2.3",
            "a://b",
            "foo.test.",
        ] {
            assert!(!link_like_spans(text, &[]).is_empty(), "{text}");
        }
        assert!(link_like_spans("Gue baca.", &[]).is_empty());
        assert!(!markup_spans("**catatan**").is_empty());
    }
}
