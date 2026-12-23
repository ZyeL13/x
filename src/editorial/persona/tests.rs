//! Persona suite (design section 9.2): fixed golden briefs, fixed plans,
//! no live research and no live model.
use super::{
    evaluate,
    plan::{Candidate, PersonaPlan, RejectedCandidate, Scores, Verdict, WritingPattern},
    prompt, render,
    validate::{DeliveredHash, PersonaContext, PersonaValidator},
};
use crate::{
    editorial::{fixtures, memory::SharedCopy},
    research::{
        brief::{Category, ResearchBrief, SourceKind, VerificationMethod},
        classify,
        sources::{ResearchConfig, SourceCandidate},
    },
};
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::BTreeMap;

fn now() -> DateTime<Utc> {
    fixtures::now()
}
fn brief(kind: SourceKind, id: &str, title: &str) -> ResearchBrief {
    let mut candidate = SourceCandidate::new(kind, "fixture", title, now());
    candidate.url = Some(format!("https://example.org/{id}"));
    candidate.published_at = Some(now() - TimeDelta::hours(2));
    candidate.what_happened = format!("{title} happened, per the fixture source.");
    candidate.why_it_matters = "The fixture says it matters.".into();
    if kind == SourceKind::Observation {
        candidate.url = None;
        candidate.observed_at = Some(now() - TimeDelta::days(1));
        candidate.published_at = candidate.observed_at;
        candidate.verification_method = VerificationMethod::HumanAttested;
        candidate.attested_by = Some("zyel".into());
    }
    classify::build_brief(
        &candidate,
        &ResearchConfig::default(),
        "20261207",
        id.into(),
        now(),
    )
    .unwrap()
}
fn briefs() -> Vec<ResearchBrief> {
    let market_candidate = classify::market_candidate(fixtures::market(), now());
    let market = classify::build_brief(
        &market_candidate,
        &ResearchConfig::default(),
        "20261207",
        "r-market".into(),
        now(),
    )
    .unwrap();
    let catalog = crate::sources::opportunities::parse_file(
        &serde_json::to_vec(&fixtures::opportunity_json()).unwrap(),
        now(),
    )
    .unwrap();
    let opportunity_candidate =
        classify::opportunity_candidate(catalog.entries()[0].clone(), now());
    let opportunity = classify::build_brief(
        &opportunity_candidate,
        &ResearchConfig::default(),
        "20261207",
        "r-opportunity".into(),
        now(),
    )
    .unwrap();
    vec![
        market,
        brief(SourceKind::News, "r-news", "Agent framework release"),
        brief(
            SourceKind::Observation,
            "r-observation",
            "Warehouse scanner",
        ),
        opportunity,
    ]
}
fn candidate(
    id: &str,
    brief_id: &str,
    category: Category,
    frame: Option<&str>,
    commentary: &str,
    context: i32,
) -> Candidate {
    Candidate {
        candidate_id: id.into(),
        brief_id: brief_id.into(),
        category,
        factual_frame_id: frame.map(str::to_string),
        commentary: vec![commentary.into()],
        emoji: None,
        angle_explanation: "A dry observation from the mountain.".into(),
        scores: Scores {
            relevance: 8,
            originality: 8,
            personality: 9,
            entertainment: 8,
            context,
        },
        metaphor: None,
        writing_pattern: WritingPattern::DeadpanObservation,
    }
}
fn golden_plan() -> PersonaPlan {
    let candidates = vec![
        candidate(
            "c1",
            "r-market",
            Category::C,
            Some("BTCUSDT.price"),
            "The mortals argue about the mountain while the mountain quietly leaves.",
            9,
        ),
        candidate(
            "c2",
            "r-news",
            Category::B,
            None,
            "A disciple asked for certainty, so I handed him a chair.",
            8,
        ),
        candidate(
            "c3",
            "r-observation",
            Category::A,
            None,
            "The Dao does not hurry, and neither do I.",
            7,
        ),
        candidate(
            "c4",
            "r-opportunity",
            Category::C,
            None,
            "The market shouts, the sect meditates, both call it strategy.",
            7,
        ),
        candidate(
            "c5",
            "r-news",
            Category::D,
            None,
            "Immortality is a long road, and the toll is mostly patience.",
            8,
        ),
    ];
    PersonaPlan {
        schema_version: 1,
        cycle_id: "20261207".into(),
        verdict: Verdict {
            best_candidate_id: "c1".into(),
            reason: "The frame lands and the punchline is dry.".into(),
            rejected: candidates[1..]
                .iter()
                .map(|c| RejectedCandidate {
                    candidate_id: c.candidate_id.clone(),
                    reason: "Weaker than the best.".into(),
                })
                .collect(),
        },
        candidates,
    }
}
/// Validation context whose active catalog still carries every
/// brief's bound opportunity version (the unchanged-catalog case).
fn context_at(at: DateTime<Utc>) -> PersonaContext {
    let mut context = PersonaContext::new(at);
    for brief in briefs() {
        if let (Some(id), Some(hash)) = (&brief.opportunity_id, &brief.opportunity_version_hash) {
            context
                .active_opportunity_versions
                .insert(id.clone(), hash.clone());
        }
    }
    context
}
fn evaluate_plan(plan: &PersonaPlan) -> super::PersonaEvaluation {
    let raw = serde_json::to_vec(plan).unwrap();
    evaluate(&raw, &briefs(), &context_at(now()), &BTreeMap::new())
}
fn rules(evaluation: &super::PersonaEvaluation, candidate_id: &str) -> Vec<&'static str> {
    evaluation
        .candidates
        .iter()
        .find(|c| c.candidate.candidate_id == candidate_id)
        .map(|c| c.report.violations.iter().map(|v| v.rule_id).collect())
        .unwrap_or_default()
}

#[test]
fn golden_plan_passes_and_best_stands() {
    let evaluation = evaluate_plan(&golden_plan());
    assert!(
        evaluation.schema_error.is_none(),
        "{:?}",
        evaluation.schema_error
    );
    for candidate in &evaluation.candidates {
        assert!(
            candidate.report.passed,
            "{}: {:?}",
            candidate.candidate.candidate_id, candidate.report.violations
        );
    }
    assert_eq!(evaluation.chosen_candidate_id.as_deref(), Some("c1"));
    assert!(!evaluation.verdict_corrected);
    assert!(!evaluation.repairable);
    let chosen = &evaluation.candidates[0];
    let text = &chosen.rendered.as_ref().unwrap().text;
    assert!(
        text.starts_with(
            "BTC/USDT on Binance was recorded at 97000.12 USDT at 2026-12-07 10:00 UTC. "
        ),
        "{text}"
    );
    let opportunity = &evaluation.candidates[3];
    assert!(opportunity
        .rendered
        .as_ref()
        .unwrap()
        .text
        .ends_with("\nhttps://example.org/"));
}

#[test]
fn opportunity_catalog_revocation_and_version_change_fail_pe_current() {
    // H2: the bound catalog version is re-checked at validation time.
    // Unchanged active entry passes; revoked (absent), version-changed,
    // and unbound (pre-binding stored brief) all fail PE-CURRENT even
    // inside the freshness deadline.
    let briefs = briefs();
    let opportunity = briefs
        .iter()
        .find(|b| b.source_kind == SourceKind::Opportunity)
        .unwrap();
    assert!(opportunity.opportunity_id.is_some());
    assert!(opportunity.opportunity_version_hash.is_some());
    let plan = golden_plan();
    let candidate = plan
        .candidates
        .iter()
        .find(|c| c.brief_id == opportunity.brief_id)
        .unwrap();
    let copy = render::render(candidate, opportunity).unwrap();

    let unchanged = PersonaValidator::validate(candidate, &copy, opportunity, &context_at(now()));
    assert!(unchanged.passed, "{:?}", unchanged.violations);

    // Revoked: no active entry.
    let revoked =
        PersonaValidator::validate(candidate, &copy, opportunity, &PersonaContext::new(now()));
    assert!(revoked.has("PE-CURRENT"), "{:?}", revoked.violations);
    assert!(!revoked.passed);

    // Version-changed: active hash differs from the bound hash.
    let mut changed = context_at(now());
    for hash in changed.active_opportunity_versions.values_mut() {
        *hash = "changed-version".into();
    }
    let changed = PersonaValidator::validate(candidate, &copy, opportunity, &changed);
    assert!(changed.has("PE-CURRENT"), "{:?}", changed.violations);

    // Unbound brief (stored before the binding existed) fails closed
    // even when the catalog still has an entry.
    let mut unbound = opportunity.clone();
    unbound.opportunity_id = None;
    unbound.opportunity_version_hash = None;
    let unbound = PersonaValidator::validate(candidate, &copy, &unbound, &context_at(now()));
    assert!(unbound.has("PE-CURRENT"), "{:?}", unbound.violations);
}

#[test]
fn generic_voice_and_forced_cultivation_fail() {
    let mut plan = golden_plan();
    plan.candidates[1].commentary =
        vec!["In today's fast-paced world, mortals argue loudly.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-VOICE"));
    assert!(rules(&evaluation, "c2").contains(&"PE-ORIGINALITY"));

    let mut plan = golden_plan();
    plan.candidates[1].commentary =
        vec!["The Dao, the Sect, and every Disciple agree on nothing.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-VOICE"));

    // Non-allowlist cultivation vocabulary is forced terminology.
    let mut plan = golden_plan();
    plan.candidates[1].commentary =
        vec!["His nascent soul trembled before the young master.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-VOICE"));
}

#[test]
fn category_rules_fail() {
    // B on an observation brief: not trending commentary.
    let mut plan = golden_plan();
    plan.candidates[1].brief_id = "r-observation".into();
    plan.candidates[1].scores.context = 7;
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-CATEGORY"));
    // D asserting a market fact frame.
    let mut plan = golden_plan();
    plan.candidates[4].brief_id = "r-market".into();
    plan.candidates[4].factual_frame_id = Some("BTCUSDT.price".into());
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c5").contains(&"PE-CATEGORY"));
    // A frame named on a commentary-only brief fails PE-FACTS.
    let mut plan = golden_plan();
    plan.candidates[1].factual_frame_id = Some("BTCUSDT.price".into());
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-FACTS"));
}

#[test]
fn invented_numbers_and_altered_facts_fail() {
    let mut plan = golden_plan();
    plan.candidates[1].commentary = vec!["The agent deleted 42 databases before lunch.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-NUMBERS"));

    let mut plan = golden_plan();
    plan.candidates[1].commentary =
        vec!["Three thousand years of cultivation, and mortals still argue.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-NUMBERS"));

    let mut plan = golden_plan();
    plan.candidates[1].commentary = vec!["He said \"trust me\" and the sect went quiet.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-NUMBERS"));

    // Altered fact: render the golden candidate, then tamper with the
    // frame's number. The validator re-renders and compares bytes.
    let briefs = briefs();
    let plan = golden_plan();
    let candidate = &plan.candidates[0];
    let mut copy = render::render(candidate, &briefs[0]).unwrap();
    copy.text = copy.text.replace("97000.12", "97001.12");
    let report = PersonaValidator::validate(candidate, &copy, &briefs[0], &context_at(now()));
    assert!(report.has("PE-FACTS"), "{:?}", report.violations);
    assert!(!report.passed);
}

#[test]
fn brief_field_copying_fails_originality() {
    let briefs = briefs();
    let mut plan = golden_plan();
    plan.candidates[1].commentary = vec![briefs[1].what_happened.clone()];
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-ORIGINALITY"));
    assert!(rules(&evaluation, "c2").contains(&"PE-FACTS"));
}

#[test]
fn bad_scores_fail_schema() {
    for mutate in [
        |value: &mut serde_json::Value| {
            value["candidates"][0]["scores"]
                .as_object_mut()
                .unwrap()
                .remove("context");
        },
        |value: &mut serde_json::Value| {
            value["candidates"][0]["scores"]["context"] = serde_json::json!(0);
        },
        |value: &mut serde_json::Value| {
            value["candidates"][0]["scores"]["context"] = serde_json::json!(11);
        },
        |value: &mut serde_json::Value| {
            value["candidates"][0]["scores"]["context"] = serde_json::json!(1.5);
        },
        |value: &mut serde_json::Value| {
            value["candidates"][0]["extra"] = serde_json::json!(true);
        },
    ] {
        let mut value = serde_json::to_value(golden_plan()).unwrap();
        mutate(&mut value);
        let evaluation = evaluate(
            &serde_json::to_vec(&value).unwrap(),
            &briefs(),
            &context_at(now()),
            &BTreeMap::new(),
        );
        assert!(evaluation.schema_error.is_some(), "{value}");
        assert!(evaluation.repairable);
        assert!(evaluation.chosen_candidate_id.is_none());
    }
}

#[test]
fn verdict_incomplete_and_rerank() {
    let mut plan = golden_plan();
    plan.verdict.rejected.pop();
    let evaluation = evaluate_plan(&plan);
    assert!(!evaluation.verdict_errors.is_empty());
    assert!(evaluation.repairable);

    let mut plan = golden_plan();
    plan.verdict.best_candidate_id = "c99".into();
    let evaluation = evaluate_plan(&plan);
    assert!(!evaluation.verdict_errors.is_empty());

    // Best failed a check: pipeline re-ranks to the highest passing total.
    let mut plan = golden_plan();
    plan.candidates[0].commentary =
        vec!["In today's fast-paced world, mortals argue loudly.".into()];
    let evaluation = evaluate_plan(&plan);
    assert!(evaluation.verdict_corrected);
    // c2 and c5 tie on total; under-represented category (both unseen)
    // then earliest candidate_id picks c2.
    assert_eq!(evaluation.chosen_candidate_id.as_deref(), Some("c2"));

    // Distribution tie-break: B already published often, D never.
    let raw = serde_json::to_vec(&plan).unwrap();
    let distribution = BTreeMap::from([(Category::B, 9), (Category::D, 0)]);
    let evaluation = evaluate(&raw, &briefs(), &context_at(now()), &distribution);
    assert_eq!(evaluation.chosen_candidate_id.as_deref(), Some("c5"));
}

#[test]
fn context_gate_and_ceiling() {
    let mut plan = golden_plan();
    plan.candidates[1].scores.context = 5;
    plan.candidates[1].scores.entertainment = 10;
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c2").contains(&"PE-CONTEXT"));

    // Human-attested brief caps context at 7.
    let mut plan = golden_plan();
    plan.candidates[2].scores.context = 9;
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c3").contains(&"PE-CONTEXT"));
}

#[test]
fn repair_bound_logic() {
    // Every candidate generic: nothing passes, a rewrite could fix it.
    let mut plan = golden_plan();
    for candidate in &mut plan.candidates {
        candidate.commentary = vec!["In today's fast-paced world, mortals argue loudly.".into()];
    }
    let evaluation = evaluate_plan(&plan);
    assert!(evaluation.chosen_candidate_id.is_none());
    assert!(evaluation.repairable);

    // Duplicate delivery: rewriting cannot fix it.
    let plan = golden_plan();
    let briefs = briefs();
    let delivered: Vec<DeliveredHash> = plan
        .candidates
        .iter()
        .map(|candidate| {
            let brief = briefs
                .iter()
                .find(|b| b.brief_id == candidate.brief_id)
                .unwrap();
            let copy = render::render(candidate, brief).unwrap();
            DeliveredHash::from_copy(&copy.text, "7")
        })
        .collect();
    let mut context = context_at(now());
    context.delivered = delivered;
    let evaluation = evaluate(
        &serde_json::to_vec(&plan).unwrap(),
        &briefs,
        &context,
        &BTreeMap::new(),
    );
    assert!(evaluation.chosen_candidate_id.is_none());
    assert!(!evaluation.repairable);
    assert!(rules(&evaluation, "c1").contains(&"PE-DUPLICATE"));

    // Stale briefs: currentness is not repairable by rewriting.
    let mut context = context_at(now() + TimeDelta::days(10));
    context.stage = crate::domain::draft::CurrentnessStage::Ready;
    let evaluation = evaluate(
        &serde_json::to_vec(&golden_plan()).unwrap(),
        &briefs,
        &context,
        &BTreeMap::new(),
    );
    assert!(evaluation.chosen_candidate_id.is_none());
    assert!(!evaluation.repairable);
    assert!(rules(&evaluation, "c1").contains(&"PE-CURRENT"));
}

#[test]
fn memory_warning_is_advisory_and_still_passes() {
    let shared = SharedCopy {
        draft_id: 3,
        copy: "The mortals argue about the mountain while the mountain quietly leaves.".into(),
        plan_json: "{}".into(),
        content_hash: "abc".into(),
        shared_asserted_at: Some(now() - TimeDelta::days(2)),
    };
    let mut context = context_at(now());
    context.memory = vec![shared];
    let evaluation = evaluate(
        &serde_json::to_vec(&golden_plan()).unwrap(),
        &briefs(),
        &context,
        &BTreeMap::new(),
    );
    let c1 = &evaluation.candidates[0];
    assert!(c1.report.passed, "{:?}", c1.report.violations);
    assert!(!c1.report.warnings.is_empty());
    assert!(c1
        .report
        .warnings
        .iter()
        .all(|w| w.severity == crate::domain::draft::Severity::Warning));
    assert_eq!(evaluation.chosen_candidate_id.as_deref(), Some("c1"));
}

#[test]
fn prompt_is_bounded_and_empty_briefs_error() {
    let briefs = briefs();
    let request = prompt::build(
        "20261207",
        &briefs,
        &[],
        None,
        "attempt-1".into(),
        "gpt-6-luna",
        now() + TimeDelta::minutes(5),
    )
    .unwrap();
    assert!(request.system_instruction.contains("persona-prompt-v2"));
    // v2 tuning anchors: specificity tests, decorative-term ban, score
    // caps for generic lines, and a specificity-argued verdict.
    for anchor in [
        "Swap test",
        "Deletion test",
        "concrete, specific detail from its own brief",
        "caps personality at 5",
        "originality 3, personality 4",
        "invented for this prompt only",
        "beats the nearest alternate on specificity",
    ] {
        assert!(
            request.system_instruction.contains(anchor),
            "missing prompt anchor: {anchor}"
        );
    }
    assert!(request.system_instruction.len() + request.user_evidence.len() <= 24 * 1024);
    assert!(request.user_evidence.contains("r-market"));
    assert!(request.user_evidence.contains("BTCUSDT.price"));
    assert_eq!(request.expected_schema.name, "PersonaPlan");
    assert!(prompt::build(
        "20261207",
        &[],
        &[],
        None,
        "attempt-1".into(),
        "gpt-6-luna",
        now(),
    )
    .is_err());
}

#[test]
fn fenced_and_unfenced_plans_parse_fenced_garbage_fails() {
    // Regression (live trial 2026-12-20): Qwen4 returned a complete plan
    // wrapped in a ```json fence and the strict parser rejected it.
    let raw = serde_json::to_string(&golden_plan()).unwrap();
    let unfenced = PersonaPlan::parse(raw.as_bytes()).unwrap();
    assert_eq!(unfenced, golden_plan());
    for wrapped in [
        format!("```json\n{raw}\n```"),
        format!("```\n{raw}\n```"),
        format!("  \n```json\n{raw}\n```\n  "),
        format!("```json{raw}```"),
    ] {
        assert_eq!(
            PersonaPlan::parse(wrapped.as_bytes()).unwrap(),
            golden_plan(),
            "{wrapped:.40}"
        );
    }
    // Fenced garbage, prose around a fence, a missing closing fence, an
    // unknown tag, and a double fence must still fail (PE-SCHEMA upstream).
    for bad in [
        "```json\nnot json\n```".to_string(),
        "```json\n{\"schema_version\":1}\n```".to_string(),
        format!("Here is the plan:\n```json\n{raw}\n```"),
        format!("```json\n{raw}"),
        format!("```python\n{raw}\n```"),
        format!("```json\n```json\n{raw}\n```\n```"),
        format!("{raw}\ntrailing prose"),
    ] {
        assert!(PersonaPlan::parse(bad.as_bytes()).is_err(), "{bad:.40}");
    }
    // The hardened prompt says so explicitly, twice.
    let request = prompt::build(
        "20261207",
        &briefs(),
        &[],
        None,
        "attempt-1".into(),
        "gpt-6-luna",
        now() + TimeDelta::minutes(5),
    )
    .unwrap();
    assert!(request.system_instruction.contains("Return raw JSON only"));
    assert!(request
        .system_instruction
        .contains("no markdown code fence"));
}

#[test]
fn n12_normalized_duplicate_variant_fails_pe_duplicate() {
    // Delivered copy differs only in case/whitespace/punctuation.
    let plan = golden_plan();
    let briefs = briefs();
    let copy = render::render(&plan.candidates[0], &briefs[0]).unwrap();
    let variant = copy.text.to_uppercase().replace(". ", "  !  ");
    assert_ne!(variant, copy.text);
    let mut context = context_at(now());
    context.delivered = vec![DeliveredHash::from_copy(&variant, "9:1")];
    let evaluation = evaluate(
        &serde_json::to_vec(&plan).unwrap(),
        &briefs,
        &context,
        &BTreeMap::new(),
    );
    assert!(
        rules(&evaluation, "c1").contains(&"PE-DUPLICATE"),
        "{:?}",
        evaluation.candidates[0].report.violations
    );
}

#[test]
fn n13_duplicate_rendered_copy_in_plan_never_chosen() {
    let mut plan = golden_plan();
    // c2 renders identical copy to c1 (same brief, frame, commentary)
    // but carries a different category: identity would be ambiguous.
    plan.candidates[1].brief_id = plan.candidates[0].brief_id.clone();
    plan.candidates[1].factual_frame_id = plan.candidates[0].factual_frame_id.clone();
    plan.candidates[1].commentary = plan.candidates[0].commentary.clone();
    plan.candidates[1].category = Category::B;
    let evaluation = evaluate_plan(&plan);
    assert!(rules(&evaluation, "c1").contains(&"PE-ORIGINALITY"));
    assert!(rules(&evaluation, "c2").contains(&"PE-ORIGINALITY"));
    assert_ne!(evaluation.chosen_candidate_id.as_deref(), Some("c1"));
    assert_ne!(evaluation.chosen_candidate_id.as_deref(), Some("c2"));
}

#[test]
fn n15_one_unrepairable_candidate_does_not_block_plan_repair() {
    // c1 duplicates a delivered copy (unrepairable); every other
    // candidate fails a repairable voice rule. Nothing is chosen and
    // the bounded repair must still be offered.
    let mut plan = golden_plan();
    for candidate in &mut plan.candidates[1..] {
        candidate.commentary = vec!["In today's fast-paced world, mortals argue loudly.".into()];
    }
    let briefs = briefs();
    let copy = render::render(&plan.candidates[0], &briefs[0]).unwrap();
    let mut context = context_at(now());
    context.delivered = vec![DeliveredHash::from_copy(&copy.text, "9:1")];
    let evaluation = evaluate(
        &serde_json::to_vec(&plan).unwrap(),
        &briefs,
        &context,
        &BTreeMap::new(),
    );
    assert!(evaluation.chosen_candidate_id.is_none());
    assert!(rules(&evaluation, "c1").contains(&"PE-DUPLICATE"));
    assert!(evaluation.repairable, "{:?}", evaluation.repair_errors);
}

#[test]
fn w10_pe_facts_only_plan_gets_bounded_repair() {
    // Every candidate names a frame that does not belong to its brief:
    // the only failures are PE-FACTS (frame choice), which a rewrite
    // can fix, so the bounded repair must be offered (W10; the
    // repairable() doc comment always said so).
    let mut plan = golden_plan();
    for candidate in &mut plan.candidates {
        candidate.factual_frame_id = Some("nope.frame".into());
    }
    // c5 is Category::D (wisdom), which would also trip PE-CATEGORY
    // for naming a frame; keep the failure PE-FACTS-only.
    plan.candidates[4].category = Category::B;
    let evaluation = evaluate_plan(&plan);
    assert!(evaluation.chosen_candidate_id.is_none());
    for candidate in &evaluation.candidates {
        assert!(
            !candidate.report.passed,
            "{}",
            candidate.candidate.candidate_id
        );
        assert!(
            candidate
                .report
                .violations
                .iter()
                .all(|v| v.rule_id == "PE-FACTS"),
            "{}: {:?}",
            candidate.candidate.candidate_id,
            candidate.report.violations
        );
    }
    assert!(evaluation.repairable, "{:?}", evaluation.repair_errors);
    // Truly unrepairable classes (PE-DUPLICATE, PE-CURRENT) still veto:
    // covered by repair_bound_logic above.
}

#[test]
fn policy_false_positives_may_march_one_single() {
    for commentary in [
        "The one that survives may keep the single quiet menu.",
        "Mortals march toward the gate and call it progress.",
        "May the sect stay lazy while mortals argue.",
    ] {
        let mut plan = golden_plan();
        plan.candidates[1].commentary = vec![commentary.into()];
        let evaluation = evaluate_plan(&plan);
        assert!(
            !rules(&evaluation, "c2").contains(&"PE-NUMBERS"),
            "{commentary}: {:?}",
            evaluation.candidates[1].report.violations
        );
    }
    // Month-shaped uses and real number words still fail.
    for commentary in [
        "The gate opened in May and mortals queued.",
        "Two disciples argued about the same chair.",
    ] {
        let mut plan = golden_plan();
        plan.candidates[1].commentary = vec![commentary.into()];
        let evaluation = evaluate_plan(&plan);
        assert!(
            rules(&evaluation, "c2").contains(&"PE-NUMBERS"),
            "{commentary}"
        );
    }
}

#[test]
fn n17_prompt_bounds_wired_and_shrink_covers_all_fields() {
    let mut briefs = briefs();
    // Configured bounds are stated in the prompt, not hardcoded 5-8.
    let request = prompt::build_bounded(
        "20261207",
        &briefs,
        &[],
        None,
        "attempt-1".into(),
        "gpt-6-luna",
        now() + TimeDelta::minutes(5),
        6,
        6,
    )
    .unwrap();
    assert!(
        request
            .system_instruction
            .contains("candidates:array of 6 to 6 candidate objects"),
        "{}",
        request.system_instruction
    );
    assert!(request.user_evidence.contains("\"candidate_bounds\""));

    // Twelve briefs with huge fields still fit via the shrink loop.
    for brief in &mut briefs {
        brief.source_name = "x".repeat(4000);
        brief.source_url = Some(format!("https://example.org/{}", "y".repeat(4000)));
        brief.what_happened = "word ".repeat(1000);
        brief.why_it_matters = "word ".repeat(1000);
        brief.contradiction.note = "word ".repeat(1000);
        brief.contradiction.fact_ids = (0..50)
            .map(|i| format!("fact-{i}-{}", "z".repeat(200)))
            .collect();
    }
    let many: Vec<_> = (0..12).map(|i| briefs[i % briefs.len()].clone()).collect();
    let repair: Vec<String> = (0..50)
        .map(|i| format!("error {i} {}", "e".repeat(2000)))
        .collect();
    let request = prompt::build_bounded(
        "20261207",
        &many,
        &[],
        Some(&repair),
        "attempt-1".into(),
        "gpt-6-luna",
        now() + TimeDelta::minutes(5),
        5,
        8,
    )
    .unwrap();
    assert!(request.system_instruction.len() + request.user_evidence.len() <= 24 * 1024);

    // Brief count itself is bounded.
    let too_many: Vec<_> = (0..13).map(|i| briefs[i % briefs.len()].clone()).collect();
    assert!(prompt::build_bounded(
        "20261207",
        &too_many,
        &[],
        None,
        "attempt-1".into(),
        "gpt-6-luna",
        now(),
        5,
        8,
    )
    .is_err());
}
