use super::{brief::*, plan::*, render, validate::ShortPostValidator};
use crate::{
    domain::{
        draft::{CurrentnessStage, DeliveredCopy},
        ids::content_hash,
    },
    editorial::{
        fixtures::*,
        primitives::{policy, text},
    },
};
use chrono::TimeDelta;

fn report(plan: &ShortPlan, brief: &ShortBrief) -> crate::domain::draft::ValidationReport {
    ShortPostValidator::validate(
        plan,
        &render::render(plan, brief).unwrap(),
        brief,
        &context(brief.snapshot()),
    )
}
#[test]
fn both_short_lanes_pass_their_validator() {
    for lane in [false, true] {
        let b = short_brief(lane);
        let p = short_plan(&b);
        let r = report(&p, &b);
        assert!(r.passed, "{:?}", r.violations);
        assert_eq!(r.validator_name, "ShortPostValidator");
    }
}
#[test]
fn short_plan_strict_envelope() {
    let b = short_brief(false);
    let valid = serde_json::to_string(&short_plan(&b)).unwrap();
    assert!(ShortPlan::parse(valid.as_bytes()).is_ok());
    for bad in [
        format!("{valid} {{}}"),
        format!("```json\n{valid}\n```"),
        valid.replacen('{', "{\"extra\":true,", 1),
        valid.replacen('{', "{\"schema_version\":1,", 1),
        valid.replace("\"emoji\":null", "\"emoji\":\"fire\""),
        "{\"schema_version\":1,\"factual_frame_id\":\"a\",\"commentary\":[]}".into(),
        "null".into(),
        "{}".into(),
    ] {
        assert!(ShortPlan::parse(bad.as_bytes()).is_err(), "{bad}");
    }
    let a = article_plan(&article_brief(false));
    assert!(ShortPlan::parse(&serde_json::to_vec(&a).unwrap()).is_err());
}
#[test]
fn sp_schema_reports_unknown_frame_and_all_errors() {
    let b = short_brief(false);
    let mut p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    p.schema_version = 2;
    p.factual_frame_id = "invented".into();
    let r = ShortPostValidator::validate(&p, &c, &b, &context(b.snapshot()));
    assert!(r.has("SP-SCHEMA"));
    assert!(r.violations.len() >= 2);
}
#[test]
fn sp_length_boundary_lengths() {
    let b = short_brief(false);
    for n in [279, 280, 281] {
        let mut p = short_plan(&b);
        let base = crate::sources::facts::render_frame(b.snapshot(), b.frame_id())
            .unwrap()
            .len()
            + 1;
        p.commentary = vec![format!("Gue {}.", "a".repeat(n - base - 5))];
        let r = report(&p, &b);
        assert_eq!(r.measured["scalars"], n);
        assert_eq!(r.has("SP-LENGTH"), n > 280);
        if n <= 280 {
            assert!(r.passed, "{:?}", r.violations);
        }
    }
    for n in [0, 1] {
        let p = short_plan(&b);
        let mut c = render::render(&p, &b).unwrap();
        c.text = "a".repeat(n);
        let r = ShortPostValidator::validate(&p, &c, &b, &context(b.snapshot()));
        assert_eq!(r.has("SP-LENGTH"), n == 0);
    }
}
#[test]
fn sp_url_expansion_boundary_is_conservative() {
    let b = short_brief(true);
    let mut p = short_plan(&b);
    let url = "https://example.org/";
    let base = render::render(&p, &b).unwrap().text.len() - p.commentary[0].len();
    for n in [279, 280, 281] {
        p.commentary = vec![format!("Gue {}.", "a".repeat(n - base - 5))];
        let r = report(&p, &b);
        assert_eq!(r.measured["scalars"], n);
        assert_eq!(r.measured["x_units"], n + 23 - url.len());
        assert!(r.has("SP-LENGTH"));
    }
}
#[test]
fn sp_charset_and_emoji_reject_hidden_marked_or_multiple_sequences() {
    let b = short_brief(false);
    for s in [
        "Gue baca é.",
        "Gue baca **catatan**.",
        "Gue 👀 baca.",
        "Gue baca 👍.",
        "Gue baca 👀\u{fe0f}.",
    ] {
        let mut p = short_plan(&b);
        p.commentary = vec![s.into()];
        let r = report(&p, &b);
        assert!(r.has("SP-CHARSET") || r.has("SP-EMOJI"), "{s}");
    }
}
#[test]
fn sp_all_allowed_emoji_are_rendered_once() {
    let b = short_brief(false);
    for e in [
        ShortEmoji::Smile,
        ShortEmoji::Thinking,
        ShortEmoji::Eyes,
        ShortEmoji::Note,
        ShortEmoji::Search,
        ShortEmoji::Seedling,
    ] {
        let mut p = short_plan(&b);
        p.emoji = Some(e);
        let c = render::render(&p, &b).unwrap();
        assert_eq!(text::emoji_spans(&c.text).len(), 1);
        assert!(report(&p, &b).passed);
    }
}
#[test]
fn sp_sentences_reject_bad_boundaries_and_long_sentences() {
    let b = short_brief(false);
    for s in [
        "Gue baca tanpa tanda",
        "Gue baca. Lalu mikir.",
        &format!("Gue {}.", "kata ".repeat(32)),
    ] {
        let mut p = short_plan(&b);
        p.commentary = vec![s.trim().into()];
        assert!(report(&p, &b).has("SP-SENTENCES"), "{s}");
    }
}
#[test]
fn sp_voice_requires_standalone_gue() {
    let b = short_brief(false);
    for s in [
        "Guernya melihat.",
        "Saya baca.",
        "Kami baca.",
        "Gue SANGAT paham.",
        "Gue baca!",
        "Gue baca..",
    ] {
        let mut p = short_plan(&b);
        p.commentary = vec![s.into()];
        assert!(report(&p, &b).has("SP-VOICE"), "{s}");
    }
    let mut p = short_plan(&b);
    p.commentary.clear();
    assert!(report(&p, &b).has("SP-VOICE"));
}
#[test]
fn sp_voice_rejects_every_phrase_even_with_disclaimer() {
    let b = short_brief(false);
    for phrase in policy::PROHIBITED_PHRASES
        .iter()
        .chain(policy::MARKETING_IMPERATIVES)
    {
        let mut p = short_plan(&b);
        p.commentary = vec![format!(
            "Gue catat {}.",
            phrase.to_uppercase().replace(' ', "  ")
        )];
        assert!(report(&p, &b).has("SP-VOICE"), "{phrase}");
    }
}
#[test]
fn sp_numbers_cover_both_languages_and_digit_labels() {
    let b = short_brief(false);
    for word in [
        "nol",
        "zero",
        "satu",
        "sembilan",
        "puluh",
        "belas",
        "ratus",
        "ribu",
        "juta",
        "miliar",
        "triliun",
        "kedua",
        "keempatpuluh",
        "setengah",
        "seperempat",
        "sepasang",
        "cepek",
        "goceng",
        "twenty-one",
        "third",
        "hundred",
        "half",
        "Layer2",
        "0.1",
        "24",
    ] {
        let mut p = short_plan(&b);
        p.commentary = vec![format!("Gue baca {word}.")];
        assert!(report(&p, &b).has("SP-NUMBERS"), "{word}");
    }
    let b = short_brief(true);
    assert!(report(&short_plan(&b), &b).passed);
}
#[test]
fn sp_links_refuse_domains_addresses_and_substituted_official_url() {
    let b = short_brief(true);
    for s in [
        "Gue baca example.com.",
        "Gue baca www.test.",
        "Gue baca a@b.",
        "Gue baca 1.2.3.",
        "Gue baca https://evil.test/.",
    ] {
        let mut p = short_plan(&b);
        p.commentary = vec![s.into()];
        assert!(report(&p, &b).has("SP-LINKS"));
    }
    let p = short_plan(&b);
    let mut c = render::render(&p, &b).unwrap();
    c.text = c
        .text
        .replace("https://example.org/", "https://example.net/");
    assert!(ShortPostValidator::validate(&p, &c, &b, &context(b.snapshot())).has("SP-LINKS"));
}
#[test]
fn sp_facts_and_numbers_reject_subject_unit_sign_and_value_swaps() {
    let b = short_brief(false);
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    for (old, new) in [
        ("BTC/USDT", "ETH/USDT"),
        ("97000.12", "3000.01"),
        ("USDT pada", "USD pada"),
        ("Binance", "Global"),
    ] {
        let mut bad = c.clone();
        bad.text = bad.text.replacen(old, new, 1);
        let r = ShortPostValidator::validate(&p, &bad, &b, &context(b.snapshot()));
        assert!(
            r.has("SP-FACTS") && r.has("SP-NUMBERS"),
            "{old}: {:?}",
            r.violations
        );
    }
}
#[test]
fn sp_current_generation_delivery_ready_boundaries() {
    let b = short_brief(false);
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    for (stage, age) in [
        (CurrentnessStage::Generation, 15),
        (CurrentnessStage::Delivery, 30),
        (CurrentnessStage::Ready, 270),
    ] {
        let mut x = context(b.snapshot());
        x.stage = stage;
        x.now += TimeDelta::minutes(age);
        assert!(!ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
        x.now += TimeDelta::milliseconds(1);
        assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
    }
}
#[test]
fn sp_current_opportunity_revoked_edited_expired_and_deadline() {
    let b = short_brief(true);
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    for version in [None, Some("changed".into())] {
        let mut x = context(b.snapshot());
        x.active_opportunity_version = version;
        assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
    }
    let mut x = context(b.snapshot());
    x.now += TimeDelta::hours(25);
    assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
}
#[test]
fn sp_duplicate_is_scoped_to_format_and_lane() {
    let b = short_brief(false);
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    let mut x = context(b.snapshot());
    x.delivered.push(DeliveredCopy {
        lane: b.lane(),
        format: "article",
        hash: content_hash(&c.text),
        revision_id: "previous".into(),
    });
    assert!(!ShortPostValidator::validate(&p, &c, &b, &x).has("SP-DUPLICATE"));
    x.delivered[0].format = "short";
    assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-DUPLICATE"));
}
#[test]
fn short_preparation_never_omits_required_costs_or_shortens_source() {
    let mut v = opportunity_json();
    v["opportunities"][0]["what_is_free"] = serde_json::json!("kata ".repeat(31).trim());
    let s = opportunity_from(v);
    assert!(ShortBrief::opportunity(s)
        .unwrap_err()
        .contains("SHORT_REQUIRED_FACTS_TOO_LONG"));
}
#[test]
fn short_renderer_golden_frame_and_trusted_link() {
    let b = short_brief(false);
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    assert_eq!(c.text,"BTC/USDT di Binance tercatat 97000.12 USDT pada 2026-12-07 10:00 UTC. Gue nyimak catatan ini pelan-pelan.");
    let b = short_brief(true);
    let c = render::render(&short_plan(&b), &b).unwrap();
    assert!(c.text.ends_with("\nhttps://example.org/"));
    assert!(c.text.contains(
        "Layer2: biaya mint gratis, gas tetap dibayar pengguna, tenggat belum diketahui."
    ));
}

#[test]
fn sp_voice_does_not_count_gue_inside_the_official_url() {
    let mut input = opportunity_json();
    input["opportunities"][0]["official_url"] = serde_json::json!("https://example.org/gue");
    let b = ShortBrief::opportunity(opportunity_from(input)).unwrap();
    let mut p = short_plan(&b);
    p.commentary = vec!["Catatan ini bersumber jelas.".into()];
    assert!(report(&p, &b).has("SP-VOICE"));
}

#[test]
fn sp_source_wording_failures_and_invented_steps_are_never_repaired() {
    let mut input = opportunity_json();
    input["opportunities"][0]["what_is_free"] = serde_json::json!("kesempatan emas");
    let b = ShortBrief::opportunity(opportunity_from(input)).unwrap();
    let r = report(&short_plan(&b), &b);
    assert!(r.has("SP-VOICE"));
    assert!(!ShortPostValidator::repairable(&r));
    let b = short_brief(false);
    let mut p = short_plan(&b);
    p.commentary = vec!["Gue catat, hubungkan dompet.".into()];
    assert!(report(&p, &b).has("SP-FACTS"));
}

#[test]
fn sp_schema_placeholders_and_trusted_asset_caps() {
    let b = short_brief(false);
    let mut p = short_plan(&b);
    p.commentary = vec!["Gue catat [fakta].".into()];
    assert!(report(&p, &b).has("SP-SCHEMA"));
    p.commentary = vec!["Gue nyimak BTCUSDT.".into()];
    assert!(!report(&p, &b).has("SP-VOICE"));
}

#[test]
fn short_pair_selection_is_least_recent_then_lexical() {
    let s = market();
    let mut used = std::collections::BTreeMap::new();
    assert_eq!(
        ShortBrief::market(s.clone(), &used).unwrap().frame_id(),
        "BTCUSDT.price"
    );
    used.insert("BTCUSDT".into(), now());
    assert_eq!(
        ShortBrief::market(s.clone(), &used).unwrap().frame_id(),
        "ETHUSDT.price"
    );
    used.insert("ETHUSDT".into(), now());
    assert_eq!(
        ShortBrief::market(s, &used).unwrap().frame_id(),
        "BTCUSDT.price"
    );
}

#[test]
fn short_opportunity_deadline_and_verification_exact_boundaries() {
    let mut input = opportunity_json();
    input["opportunities"][0]["deadline"] = serde_json::json!("2026-12-08T10:00:00Z");
    input["opportunities"][0]["verified_at"] = serde_json::json!("2026-12-06T10:00:00Z");
    input["opportunities"][0]["costs"] = serde_json::json!("fully_free");
    input["opportunities"][0]["supply"] = serde_json::json!("100");
    let b = ShortBrief::opportunity(opportunity_from(input)).unwrap();
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    let mut x = context(b.snapshot());
    assert!(!ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
    x.now += TimeDelta::milliseconds(1);
    assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
    x.now = now() + TimeDelta::days(1);
    assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-CURRENT"));
}

#[test]
fn sp_official_url_and_emoji_budget_boundaries() {
    for url_length in [22, 23, 24] {
        let mut input = opportunity_json();
        input["opportunities"][0]["official_url"] = serde_json::json!(format!(
            "https://example.org/{}",
            "a".repeat(url_length - 20)
        ));
        let b = ShortBrief::opportunity(opportunity_from(input)).unwrap();
        for target in [279, 280, 281] {
            let mut p = short_plan(&b);
            p.commentary = vec!["Gue.".into()];
            let initial = report(&p, &b).measured["x_units"];
            p.commentary = vec![format!("Gue {}.", "a".repeat(target - initial - 1))];
            let r = report(&p, &b);
            assert_eq!(r.measured["x_units"], target);
            assert_eq!(r.has("SP-LENGTH"), target > 280);
            if target <= 280 {
                assert!(r.passed, "{:?}", r.violations);
            }
        }
    }
    let b = short_brief(false);
    let mut p = short_plan(&b);
    p.emoji = Some(ShortEmoji::Eyes);
    let initial = report(&p, &b).measured["x_units"];
    let n = p.commentary[0].len() + 280 - initial;
    p.commentary = vec![format!("Gue {}.", "a".repeat(n - 5))];
    let r = report(&p, &b);
    assert!(r.passed);
    assert_eq!(r.measured["x_units"], 280);
    assert_eq!(r.measured["scalars"], 279);
}

#[test]
fn sp_duplicate_normalized_variant_matches() {
    // N12: delivered hash is the normalized-copy hash of a
    // case/whitespace/punctuation variant.
    let b = short_brief(false);
    let p = short_plan(&b);
    let c = render::render(&p, &b).unwrap();
    let variant = c.text.to_uppercase().replace(". ", "  !  ");
    let mut x = context(b.snapshot());
    x.delivered.push(DeliveredCopy {
        lane: b.lane(),
        format: "short",
        hash: text::normalized_copy_hash(&variant),
        revision_id: "previous".into(),
    });
    assert!(ShortPostValidator::validate(&p, &c, &b, &x).has("SP-DUPLICATE"));
}

#[test]
fn market_with_frame_reconstructs_chosen_pair() {
    // M1: review/evaluation reconstruction names the generated frame
    // instead of re-rotating to a different pair.
    let s = market();
    let b = ShortBrief::market_with_frame(s, "ETHUSDT.price").unwrap();
    assert_eq!(b.frame_id(), "ETHUSDT.price");
    assert!(ShortBrief::market_with_frame(market(), "DOGEUSDT.price").is_err());
}
