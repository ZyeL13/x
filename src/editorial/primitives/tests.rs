use super::{
    policy,
    provenance::{self, SegmentOrigin},
    text,
};
use crate::{
    domain::ids::content_hash,
    editorial::{article::render as article_render, fixtures::*, short::render as short_render},
};

#[test]
fn provenance_rejects_forged_ids_overlapping_missing_and_non_boundary_spans() {
    let b = short_brief(false);
    let c = short_render::render(&short_plan(&b), &b).unwrap();
    let mut segments = c.segments.clone();
    segments[0].fact_ids = vec!["ETHUSDT.lastPrice".into()];
    assert!(!provenance::verify_segments(&c.text, b.snapshot(), &segments).is_empty());
    assert!(!provenance::unbound_numbers(&c.text, b.snapshot(), &segments).is_empty());
    let mut segments = c.segments.clone();
    segments.push(segments[0].clone());
    assert!(!provenance::verify_segments(&c.text, b.snapshot(), &segments).is_empty());
    let mut segments = c.segments.clone();
    segments[0].bytes = 0..usize::MAX;
    assert!(!provenance::verify_segments(&c.text, b.snapshot(), &segments).is_empty());
    assert!(!provenance::unbound_numbers(&c.text, b.snapshot(), &[]).is_empty());
    let mut segments = c.segments.clone();
    segments[0].origin = SegmentOrigin::Frame("unknown".into());
    assert!(!provenance::verify_segments(&c.text, b.snapshot(), &segments).is_empty());
    assert!(!text::valid_ranges("🙂", std::slice::from_ref(&(1..3))));
}
#[test]
fn numeric_scanner_handles_compounded_cardinals_ordinals_counts_and_symbols() {
    for value in [
        "duapuluh",
        "ketigabelas",
        "keseratusdua",
        "twentyone",
        "onehundred",
        "twenty-first",
        "sebuah",
        "seorang",
        "twice",
        "percent",
        "%",
        "$",
        // D05: inflected number words still assert a count ("ketiganya" is all
        // three of them; "seribuan" is around a thousand), so they need ledger
        // backing like any other numeric expression.
        "ketiganya",
        "seribuan",
    ] {
        assert!(!policy::numeric_spans(value).is_empty(), "{value}");
    }
    for value in [
        // Standalone "one"/"single" are pronoun/adjective in
        // commentary, not count assertions (policy false positives).
        "one",
        "single",
        "someone",
        "stone",
        "kesatuan",
        "pengamatan",
        "catatan",
        "semuanya",
    ] {
        assert!(policy::numeric_spans(value).is_empty(), "{value}");
    }
}
#[test]
fn phrase_offsets_refer_to_original_utf8_bytes_after_whitespace_normalization() {
    let text = "Gue mencatat BAKAL \t  NAIK hari ini.";
    let spans = policy::phrase_spans(text, policy::PROHIBITED_PHRASES);
    assert_eq!(spans.len(), 1);
    assert_eq!(&text[spans[0].clone()], "BAKAL \t  NAIK");
}
#[test]
fn typed_decimal_and_percent_are_protected_but_multi_dot_addresses_are_not() {
    let text = "Perubahan -1.25%.";
    let decimals = crate::sources::facts::decimal_spans(text);
    assert!(text::link_like_spans(text, &decimals).is_empty());
    assert_eq!(text::sentence_spans(text, &decimals).len(), 1);
    for text in ["1.2.3", "1.2.evil", "evil.1.2", "1.2%evil.test"] {
        assert!(
            !text::link_like_spans(text, &crate::sources::facts::decimal_spans(text)).is_empty()
        );
    }
}
#[test]
fn conservative_budget_corpus_matches_or_exceeds_precomputed_official_rules() {
    // Rule examples pinned 2026-12-07 from the references in ARCHITECTURE.md S8:
    // https://docs.x.com/fundamentals/counting-characters
    // ASCII costs one, each allowed emoji two, and each recognized URL 23.
    for (copy, official) in [("Hello world", 11), ("🙂", 2), ("a 👀", 4)] {
        assert_eq!(text::budget(copy, &[]).x_units, official);
    }
    for n in [10, 22, 23, 24, 200, 279, 280, 281, 512] {
        let url = format!("https://a/{}", "a".repeat(n - 10));
        let b = text::budget(&url, std::slice::from_ref(&(0..url.len())));
        assert!(b.x_units >= 23);
    }
    assert!(!text::charset_spans("こんにちは", false).is_empty());
    assert!(!text::charset_spans("👩‍💻", false).is_empty());
}
#[test]
fn referenced_urls_are_derived_only_from_valid_bound_reference_bytes() {
    let b = article_brief(true);
    let c = article_render::render(&article_plan(&b), &b).unwrap();
    let ranges = provenance::url_ranges(&c.text, b.snapshot(), &c.segments);
    assert_eq!(ranges.len(), 2);
    let mut forged = c.clone();
    forged.text = forged
        .text
        .replace("https://example.org/", "https://example.net/");
    assert!(provenance::url_ranges(&forged.text, b.snapshot(), &forged.segments).is_empty());
    assert_ne!(content_hash(&forged.text), content_hash(&c.text));
}
