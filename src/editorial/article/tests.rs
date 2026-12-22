use super::{
    brief::*,
    plan::*,
    render::{self, ArticleBlockKind},
    validate::ArticleValidator,
};
use crate::{
    domain::{
        draft::{CurrentnessStage, DeliveredCopy},
        ids::content_hash,
    },
    editorial::{
        fixtures::*,
        primitives::{
            policy,
            provenance::{self, SegmentOrigin},
        },
    },
};
use chrono::TimeDelta;

fn report(p: &ArticlePlan, b: &ArticleBrief) -> crate::domain::draft::ValidationReport {
    ArticleValidator::validate(p, &render::render(p, b).unwrap(), b, &context(b.snapshot()))
}
#[test]
fn both_article_lanes_pass_independent_validator() {
    for lane in [false, true] {
        let b = article_brief(lane);
        let p = article_plan(&b);
        let r = report(&p, &b);
        assert!(r.passed, "{:?}", r.violations);
        assert_eq!(r.validator_name, "ArticleValidator");
        assert!(r.measured["scalars"] > 280);
        assert!((300..=700).contains(&r.measured["main_words"]));
    }
}
#[test]
fn article_plan_strict_envelope_and_wrong_plan_type() {
    let b = article_brief(false);
    let valid = serde_json::to_string(&article_plan(&b)).unwrap();
    assert!(ArticlePlan::parse(valid.as_bytes()).is_ok());
    for bad in [
        format!("{valid} {{}}"),
        format!("```json\n{valid}\n```"),
        valid.replacen('{', "{\"extra\":true,", 1),
        valid.replacen('{', "{\"schema_version\":1,", 1),
        valid.replacen("\"heading\":", "\"extra\":true,\"heading\":", 1),
        valid.replacen("\"heading\":", "\"heading\":\"duplicate\",\"heading\":", 1),
        "null".into(),
        "{}".into(),
    ] {
        assert!(ArticlePlan::parse(bad.as_bytes()).is_err(), "{bad}");
    }
    let mut value = serde_json::to_value(article_plan(&b)).unwrap();
    for field in ["title", "lead", "closing", "sections"] {
        let mut bad = value.clone();
        bad.as_object_mut().unwrap().remove(field);
        assert!(ArticlePlan::parse(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    value["sections"][1]["fact_block_ids"] = value["sections"][0]["fact_block_ids"].clone();
    assert!(ArticlePlan::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    let s = short_plan(&short_brief(false));
    assert!(ArticlePlan::parse(&serde_json::to_vec(&s).unwrap()).is_err());
}
#[test]
fn ar_schema_reports_unresolved_blocks_and_schema_details() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    let c = render::render(&p, &b).unwrap();
    p.schema_version = 2;
    p.sections[0].fact_block_ids.push("unknown".into());
    let r = ArticleValidator::validate(&p, &c, &b, &context(b.snapshot()));
    assert!(r.has("AR-SCHEMA"));
    assert!(r.violations.len() > 1);
}
#[test]
fn ar_structure_title_word_and_character_boundaries() {
    let b = article_brief(false);
    for n in [4, 5, 12, 13] {
        let mut p = article_plan(&b);
        p.title = std::iter::repeat_n("catatan", n)
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(report(&p, &b).has("AR-STRUCTURE"), !(5..=12).contains(&n));
    }
    let mut p = article_plan(&b);
    p.title = format!("{} a b c d", "a".repeat(93));
    assert!(report(&p, &b).has("AR-STRUCTURE"));
}
#[test]
fn ar_structure_main_word_and_paragraph_bounds() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    let baseline = report(&p, &b).measured["main_words"];
    // Keep the rest of the fixture intact and adjust closing to cross the exact lower boundary.
    let old = crate::editorial::primitives::text::word_count(&p.closing);
    let other = baseline - old;
    for n in [299, 300] {
        p.closing = std::iter::repeat_n("catatan", n - other)
            .collect::<Vec<_>>()
            .join(" ");
        let r = report(&p, &b);
        assert_eq!(r.measured["main_words"], n);
        assert_eq!(r.has("AR-STRUCTURE"), n < 300);
    }
    p = article_plan(&b);
    p.sections[0].paragraphs[0] = std::iter::repeat_n("catatan", 121)
        .collect::<Vec<_>>()
        .join(" ");
    assert!(report(&p, &b).has("AR-STRUCTURE"));
    p = article_plan(&b);
    for section in &mut p.sections {
        section.paragraphs = vec![
            "catatan ".repeat(120).trim().to_owned(),
            "refleksi ".repeat(120).trim().to_owned(),
            "pengamatan ".repeat(120).trim().to_owned(),
        ];
    }
    assert!(report(&p, &b).measured["main_words"] > 700);
    assert!(report(&p, &b).has("AR-STRUCTURE"));
}
#[test]
fn ar_voice_requires_gue_in_lead_or_closing_and_blocks_every_phrase() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.lead = p.lead.replace("Gue", "Aku");
    p.closing = p.closing.replace("gue", "aku");
    p.sections[0].paragraphs[0].push_str(" Gue nyimak.");
    assert!(report(&p, &b).has("AR-VOICE"));
    for phrase in policy::PROHIBITED_PHRASES
        .iter()
        .chain(policy::MARKETING_IMPERATIVES)
    {
        let mut p = article_plan(&b);
        p.sections[0].paragraphs[0]
            .push_str(&format!(" {}.", phrase.to_uppercase().replace(' ', "  ")));
        assert!(report(&p, &b).has("AR-VOICE"), "{phrase}");
    }
}
#[test]
fn ar_voice_formality_punctuation_and_caps() {
    let b = article_brief(false);
    for suffix in [
        " Saya baca.",
        " Kami baca.",
        " Hebat!",
        " Begitu..",
        " SANGAT jelas.",
    ] {
        let mut p = article_plan(&b);
        p.lead.push_str(suffix);
        assert!(report(&p, &b).has("AR-VOICE"), "{suffix}");
    }
}
#[test]
fn ar_charset_rejects_markup_unicode_and_hidden_controls() {
    let b = article_brief(false);
    for suffix in [
        " é.",
        " **catatan**.",
        " #tag.",
        " <b>catatan</b>.",
        " \u{202e}.",
    ] {
        let mut p = article_plan(&b);
        p.lead.push_str(suffix);
        assert!(report(&p, &b).has("AR-CHARSET"), "{suffix}");
    }
}
#[test]
fn ar_emoji_all_allowed_and_disallowed_locations() {
    let b = article_brief(false);
    for e in policy::ALLOWED_EMOJI {
        let mut p = article_plan(&b);
        p.lead.push(' ');
        p.lead.push(e);
        assert!(report(&p, &b).passed);
        p.closing.push(' ');
        p.closing.push(e);
        assert!(report(&p, &b).has("AR-EMOJI"));
    }
    for s in ["👀", "👀\u{fe0f}", "👍"] {
        let mut p = article_plan(&b);
        p.title.push(' ');
        p.title.push_str(s);
        assert!(report(&p, &b).has("AR-EMOJI"));
    }
}
#[test]
fn ar_market_coverage_requires_three_blocks_and_two_pairs() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.sections[0].fact_block_ids = vec!["BTCUSDT.price".into()];
    assert!(report(&p, &b).has("AR-COVERAGE"));
    p.sections[0].fact_block_ids = vec!["BTCUSDT.price".into(), "BTCUSDT.change".into()];
    assert!(report(&p, &b).has("AR-COVERAGE"));
    assert!(report(&article_plan(&b), &b).passed);
}
#[test]
fn ar_opportunity_coverage_requires_all_qualifications_and_unknowns() {
    let b = article_brief(true);
    for missing in ["op.summary", "op.supply", "op.verification"] {
        let mut p = article_plan(&b);
        for s in &mut p.sections {
            s.fact_block_ids.retain(|id| id != missing);
        }
        assert!(report(&p, &b).has("AR-COVERAGE"), "{missing}");
    }
    let c = render::render(&article_plan(&b), &b).unwrap();
    assert!(c.text.contains("total pasokan belum diketahui"));
    assert!(c.text.contains("tenggat belum diketahui"));
    assert!(c.text.contains("gas tetap dibayar pengguna"));
}
#[test]
fn ar_provenance_rejects_swapped_subject_unit_sign_and_invented_value() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.sections[1].fact_block_ids = vec!["BTCUSDT.change".into()];
    let c = render::render(&p, &b).unwrap();
    for (old, new) in [
        (
            "BTC/USDT di Binance tercatat",
            "ETH/USDT di Binance tercatat",
        ),
        ("97000.12", "97000.13"),
        ("USDT pada", "USD pada"),
        ("-1.25%", "+1.25%"),
    ] {
        let mut bad = c.clone();
        bad.text = bad.text.replacen(old, new, 1);
        let r = ArticleValidator::validate(&p, &bad, &b, &context(b.snapshot()));
        assert!(r.has("AR-PROVENANCE") && r.has("AR-NUMBERS"), "{old}");
    }
}
#[test]
fn ar_numbers_in_title_heading_prose_and_closing_are_rejected() {
    let b = article_brief(false);
    for word in [
        "nol",
        "zero",
        "satu",
        "dua",
        "sembilan",
        "puluh",
        "belas",
        "ratus",
        "ribu",
        "juta",
        "miliar",
        "triliun",
        "ketiga",
        "setengah",
        "seperempat",
        "sepasang",
        "cepek",
        "goceng",
        "twenty-one",
        "first",
        "quarter",
        "billionth",
        "Layer2",
        "0",
    ] {
        for field in 0..4 {
            let mut p = article_plan(&b);
            let target = match field {
                0 => &mut p.title,
                1 => &mut p.sections[0].heading,
                2 => &mut p.lead,
                _ => &mut p.closing,
            };
            target.push_str(&format!(" {word}"));
            assert!(report(&p, &b).has("AR-NUMBERS"), "{word}");
        }
    }
}
#[test]
fn ar_references_require_exact_sources_and_reject_model_urls() {
    let b = article_brief(true);
    let p = article_plan(&b);
    let c = render::render(&p, &b).unwrap();
    for old in ["https://example.org/", "2026-12-07 09:30 UTC"] {
        let mut bad = c.clone();
        bad.text = bad.text.replace(old, "invented");
        assert!(
            ArticleValidator::validate(&p, &bad, &b, &context(b.snapshot())).has("AR-REFERENCES")
        );
    }
    let mut p = p;
    p.lead.push_str(" Sumber example.com.");
    assert!(report(&p, &b).has("AR-REFERENCES"));
}
#[test]
fn ar_current_all_stage_thresholds_and_future_tolerance() {
    let b = article_brief(false);
    let p = article_plan(&b);
    let c = render::render(&p, &b).unwrap();
    for (stage, age) in [
        (CurrentnessStage::Generation, 15),
        (CurrentnessStage::Delivery, 360),
        (CurrentnessStage::Ready, 1440),
    ] {
        let mut x = context(b.snapshot());
        x.stage = stage;
        x.now += TimeDelta::minutes(age);
        assert!(!ArticleValidator::validate(&p, &c, &b, &x).has("AR-CURRENT"));
        x.now += TimeDelta::milliseconds(1);
        assert!(ArticleValidator::validate(&p, &c, &b, &x).has("AR-CURRENT"));
    }
    let mut x = context(b.snapshot());
    x.now -= TimeDelta::minutes(5);
    assert!(!ArticleValidator::validate(&p, &c, &b, &x).has("AR-CURRENT"));
    x.now -= TimeDelta::milliseconds(1);
    assert!(ArticleValidator::validate(&p, &c, &b, &x).has("AR-CURRENT"));
}
#[test]
fn ar_current_opportunity_active_version_verification_age_and_deadline() {
    let b = article_brief(true);
    let p = article_plan(&b);
    let c = render::render(&p, &b).unwrap();
    let mut x = context(b.snapshot());
    x.active_opportunity_version = None;
    assert!(ArticleValidator::validate(&p, &c, &b, &x).has("AR-CURRENT"));
    x = context(b.snapshot());
    x.now += TimeDelta::hours(24);
    assert!(ArticleValidator::validate(&p, &c, &b, &x).has("AR-CURRENT"));
    let mut v = opportunity_json();
    v["opportunities"][0]["deadline"] = serde_json::json!("2026-12-07T10:00:00Z");
    let b = ArticleBrief::opportunity(opportunity_from(v)).unwrap();
    assert!(report(&article_plan(&b), &b).has("AR-CURRENT"));
}
#[test]
fn ar_repetition_rejects_case_and_whitespace_padding() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.sections[1].paragraphs[0] = p.sections[0].paragraphs[0]
        .to_ascii_uppercase()
        .replace(' ', "  ");
    assert!(report(&p, &b).has("AR-REPETITION"));
    let p = article_plan(&b);
    let mut c = render::render(&p, &b).unwrap();
    let h = c
        .blocks
        .iter()
        .find(|b| matches!(b.kind, ArticleBlockKind::Heading(0)))
        .unwrap()
        .clone();
    c.blocks.push(h);
    assert!(ArticleValidator::validate(&p, &c, &b, &context(b.snapshot())).has("AR-REPETITION"));
}
#[test]
fn ar_duplicate_uses_full_copy_hash_and_format_lane() {
    let b = article_brief(false);
    let p = article_plan(&b);
    let c = render::render(&p, &b).unwrap();
    let mut x = context(b.snapshot());
    x.delivered.push(DeliveredCopy {
        lane: b.lane(),
        format: "short",
        hash: content_hash(&c.text),
        revision_id: "old".into(),
    });
    assert!(!ArticleValidator::validate(&p, &c, &b, &x).has("AR-DUPLICATE"));
    x.delivered[0].format = "article";
    assert!(ArticleValidator::validate(&p, &c, &b, &x).has("AR-DUPLICATE"));
}
#[test]
fn article_renderer_exact_blocks_references_and_spacing() {
    for lane in [false, true] {
        let b = article_brief(lane);
        let c = render::render(&article_plan(&b), &b).unwrap();
        assert!(provenance::verify_segments(&c.text, b.snapshot(), &c.segments).is_empty());
        assert!(provenance::unbound_numbers(&c.text, b.snapshot(), &c.segments).is_empty());
        assert!(!c.text.contains("\r"));
        assert!(!c.text.contains("\n\n\n"));
        assert!(!c.text.ends_with('\n'));
        for s in &c.segments {
            if let SegmentOrigin::Frame(id) = &s.origin {
                assert_eq!(
                    c.text[s.bytes.clone()],
                    crate::sources::facts::render_frame(b.snapshot(), id).unwrap()
                );
            }
        }
    }
}
#[test]
fn article_reports_all_violations_and_complete_metadata() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.title = "bad".into();
    p.lead = "Saya yakin bakal naik 100x!".into();
    p.closing = "No voice.".into();
    let r = report(&p, &b);
    for rule in ["AR-STRUCTURE", "AR-VOICE", "AR-NUMBERS"] {
        assert!(r.has(rule));
    }
    assert!(!r.passed);
    assert_eq!(r.candidate_hash.len(), 64);
    assert_eq!(r.policy_hash.len(), 64);
    assert_eq!(r.snapshot_hash, b.snapshot().hash());
    assert_eq!(r.checked_at, now());
    assert!(r
        .violations
        .iter()
        .all(|v| !v.field.is_empty() && !v.explanation.is_empty()));
}

#[test]
fn ar_change_frame_preserves_signed_percent_without_becoming_a_link() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.sections[1].fact_block_ids = vec!["BTCUSDT.change".into()];
    let r = report(&p, &b);
    assert!(r.passed, "{:?}", r.violations);
}

#[test]
fn ar_structure_exact_upper_word_bound_and_title_character_bound() {
    let b = article_brief(false);
    for target in [700, 701] {
        let mut p = article_plan(&b);
        let baseline = report(&p, &b).measured["main_words"];
        let mut needed = target - baseline;
        for (index, section) in p.sections.iter_mut().enumerate() {
            for j in 0..2 {
                let count = needed.min(120);
                if count > 0 {
                    let word = ["tambahan", "refleksi", "pandangan", "konteks"][index * 2 + j];
                    section.paragraphs.push(
                        std::iter::repeat_n(word, count)
                            .collect::<Vec<_>>()
                            .join(" "),
                    );
                    needed -= count;
                }
            }
        }
        assert_eq!(needed, 0);
        let r = report(&p, &b);
        assert_eq!(r.measured["main_words"], target);
        assert_eq!(r.has("AR-STRUCTURE"), target > 700);
    }
    for n in [100, 101] {
        let mut p = article_plan(&b);
        p.title = format!("{} a b c d", "a".repeat(n - 8));
        assert_eq!(report(&p, &b).has("AR-STRUCTURE"), n > 100);
    }
}

#[test]
fn ar_rejects_fabricated_source_section_and_placeholders() {
    let b = article_brief(false);
    let mut p = article_plan(&b);
    p.sections[0].heading = "Sumber".into();
    assert!(ArticlePlan::parse(&serde_json::to_vec(&p).unwrap()).is_err());
    p = article_plan(&b);
    p.lead.push_str(" [fakta]");
    assert!(report(&p, &b).has("AR-SCHEMA"));
}

#[test]
fn ar_source_hype_is_terminal_but_verified_note_steps_are_bound() {
    let mut input = opportunity_json();
    input["opportunities"][0]["verified_notes"] =
        serde_json::json!(["Kesempatan emas untuk proyek ini."]);
    let b = ArticleBrief::opportunity(opportunity_from(input)).unwrap();
    let mut p = article_plan(&b);
    p.sections[0].fact_block_ids.push("op.note0".into());
    let r = report(&p, &b);
    assert!(r.has("AR-VOICE"));
    assert!(!ArticleValidator::repairable(&r));
    let mut input = opportunity_json();
    input["opportunities"][0]["verified_notes"] =
        serde_json::json!(["Hubungkan dompet sesuai petunjuk sumber resmi."]);
    let b = ArticleBrief::opportunity(opportunity_from(input)).unwrap();
    let mut p = article_plan(&b);
    p.sections[0].fact_block_ids.push("op.note0".into());
    assert!(report(&p, &b).passed);
    p.lead.push_str(" Hubungkan dompet.");
    assert!(report(&p, &b).has("AR-PROVENANCE"));
}

#[test]
fn article_opportunity_total_supply_and_known_deadline_are_exact() {
    let mut input = opportunity_json();
    input["opportunities"][0]["supply"] = serde_json::json!("18446744073709551615");
    input["opportunities"][0]["deadline"] = serde_json::json!("2026-12-08T17:00:00+07:00");
    let b = ArticleBrief::opportunity(opportunity_from(input)).unwrap();
    let c = render::render(&article_plan(&b), &b).unwrap();
    assert!(c
        .text
        .contains("total pasokan diumumkan 18446744073709551615, bukan sisa pasokan"));
    assert!(c.text.contains("tenggat 2026-12-08 10:00 UTC"));
    assert!(report(&article_plan(&b), &b).passed);
}

#[test]
fn ar_duplicate_normalized_variant_matches() {
    let b = article_brief(false);
    let p = article_plan(&b);
    let c = render::render(&p, &b).unwrap();
    let variant = c.text.to_uppercase().replace(". ", "  !  ");
    let mut x = context(b.snapshot());
    x.delivered.push(DeliveredCopy {
        lane: b.lane(),
        format: "article",
        hash: crate::editorial::primitives::text::normalized_copy_hash(&variant),
        revision_id: "old".into(),
    });
    assert!(ArticleValidator::validate(&p, &c, &b, &x).has("AR-DUPLICATE"));
}
