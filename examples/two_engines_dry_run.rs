//! Two-engines dry run: fixture sources + a scripted PersonaPlan.
//!
//! No live model call and no live network. The Research Engine runs over
//! fixture candidates (market snapshot, news, observation, attested X
//! trend); the Persona Engine path is proven by a scripted plan through
//! the real validator/renderer. Live Qwen4 PersonaPlan conformance is
//! acceptance-sample territory (five real cycles), not something a
//! dry run can claim.
//!
//! Run: cargo run --example two_engines_dry_run > examples/two-engines-dry-run.md
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
use x_alpha::{
    domain::evidence::EvidenceSnapshot,
    editorial::persona::{evaluate, validate::PersonaContext},
    research::{
        brief::{SourceKind, VerificationMethod},
        run_cycle,
        sources::{
            CollectOutcome, MarketAdapter, OpportunityAdapter, ResearchConfig, SourceAdapter,
            SourceCandidate, SourceError,
        },
    },
    sources::{binance, market::Pair, opportunities::parse_file},
};

fn now() -> DateTime<Utc> {
    "2026-12-19T12:00:00Z".parse().unwrap()
}

struct StaticAdapter(Vec<SourceCandidate>);
impl SourceAdapter for StaticAdapter {
    fn name(&self) -> &str {
        "fixture"
    }
    fn collect(&mut self, _now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        Ok(CollectOutcome {
            candidates: std::mem::take(&mut self.0),
            errors: Vec::new(),
        })
    }
}

fn market_snapshot() -> EvidenceSnapshot {
    let pairs = vec![
        Pair {
            symbol: "BTCUSDT".into(),
            label: "BTCUSDT".into(),
            quote: "USDT".into(),
        },
        Pair {
            symbol: "ETHUSDT".into(),
            label: "ETHUSDT".into(),
            quote: "USDT".into(),
        },
        Pair {
            symbol: "SOLUSDT".into(),
            label: "SOLUSDT".into(),
            quote: "USDT".into(),
        },
    ];
    let body: Vec<_> = pairs
        .iter()
        .map(|pair| {
            json!({
                "symbol": pair.symbol,
                "lastPrice": "3000.0100",
                "priceChangePercent": "-1.2500",
                "volume": "200.000",
                "quoteVolume": "12000000.0000",
                "openTime": now().timestamp_millis() - 86_400_000,
                "closeTime": now().timestamp_millis(),
                "highPrice": "100000",
                "lowPrice": "1000",
                "openPrice": "5000",
                "count": 200
            })
        })
        .collect();
    let raw = serde_json::to_vec(&body).unwrap();
    EvidenceSnapshot::market(
        "dry-run-fixture",
        now(),
        raw.clone(),
        binance::decode(&raw, &pairs).unwrap(),
    )
    .unwrap()
}

/// The fixture opportunity catalog, parsed through the real catalog
/// validator. This is the independent source of truth for the active
/// catalog versions below: the PersonaContext map is built from these
/// entries, never copied back out of an emitted brief's binding (that
/// would be self-attestation and could never catch a revocation).
fn fixture_catalog() -> x_alpha::sources::opportunities::ValidatedCatalog {
    let file = json!({"schema_version":1,"opportunities":[{
        "id":"sample","project":"Layer2","kind":"free_mint","what_is_free":"biaya mint",
        "deadline":null,"supply":null,"costs":"gas_only",
        "official_url":"https://example.org/","verification_url":"https://example.org/source",
        "verified_at":"2026-12-19T09:30:00Z","verified_by":"dry-run-fixture",
        "verified_notes":["Klaim memerlukan pemeriksaan kelayakan dari proyek."]}]});
    parse_file(&serde_json::to_vec(&file).unwrap(), now()).unwrap()
}

fn candidate(kind: SourceKind, source: &str, title: &str, hours_ago: i64) -> SourceCandidate {
    let mut candidate = SourceCandidate::new(kind, source, title, now());
    candidate.url = Some("https://example.org/story".into());
    candidate.published_at = Some(now() - TimeDelta::hours(hours_ago));
    candidate.what_happened = format!("{title} happened, per the fixture source.");
    candidate.why_it_matters = "The fixture says it matters.".into();
    candidate
}

fn main() {
    let config = ResearchConfig::default();
    let mut observation = candidate(
        SourceKind::Observation,
        "observation",
        "The warehouse scanner beeped at nobody again",
        3,
    );
    observation.url = None;
    observation.observed_at = observation.published_at;
    observation.verification_method = VerificationMethod::HumanAttested;
    observation.attested_by = Some("zyel".into());
    let mut trend = candidate(SourceKind::XPost, "X", "Agent deletes staging", 4);
    trend.url = Some("https://x.com/example/status/1".into());
    trend.claimed_published_at = trend.published_at;
    trend.verification_method = VerificationMethod::HumanAttested;
    trend.attested_by = Some("zyel".into());

    let catalog = fixture_catalog();
    let outcome = run_cycle(
        &config,
        "cycle-dry-run",
        vec![
            Box::new(MarketAdapter {
                snapshot: Some(Arc::new(market_snapshot())),
            }),
            Box::new(OpportunityAdapter {
                entries: catalog.entries().to_vec(),
            }),
            Box::new(StaticAdapter(vec![
                candidate(SourceKind::News, "Fixture News", "Model agent release", 5),
                observation,
                trend,
            ])),
        ],
        &[],
        now(),
    );

    println!("# Two-engines dry run (fixture sources, scripted PersonaPlan)");
    println!();
    println!(
        "No live model call, no live network. Persona path proven by scripted plan + validator; \
         live Qwen4 PersonaPlan conformance belongs to the five-cycle acceptance sample."
    );
    println!();
    println!(
        "Cycle `cycle-dry-run` at {}: status {:?}, candidates collected {}, briefs {}, rejections {}.",
        now().to_rfc3339(),
        outcome.status,
        outcome.candidates_collected,
        outcome.briefs.len(),
        outcome.rejections.len()
    );
    println!();
    println!("## Radar");
    println!();
    for entry in &outcome.radar {
        println!("- {} — angle: {}", entry.topic, entry.zyel_angle);
    }
    println!();
    println!("## Briefs");
    println!();
    for brief in &outcome.briefs {
        println!(
            "- `{}` [{}] {} ({}) — deadline {}",
            brief.brief_id,
            brief.source_kind.as_str(),
            brief.topic,
            brief.source_name,
            brief.freshness_deadline.to_rfc3339()
        );
        println!("  - What happened: {}", brief.what_happened);
        println!("  - Why it matters: {}", brief.why_it_matters);
    }
    if !outcome.rejections.is_empty() {
        println!();
        println!("## Rejections");
        println!();
        for rejection in &outcome.rejections {
            println!(
                "- {}: {} ({})",
                rejection.title,
                rejection.reason_code.as_str(),
                rejection.detail
            );
        }
    }

    // Scripted PersonaPlan built from the emitted briefs, exactly like
    // the integration-test provider: c1 market frame, c5 context 3.
    let briefs = &outcome.briefs;
    let market = briefs.iter().find(|brief| !brief.frame_ids.is_empty());
    let trending = briefs
        .iter()
        .find(|brief| {
            brief.source_kind != SourceKind::Observation && brief.source_kind != SourceKind::Market
        })
        .unwrap_or(&briefs[0]);
    let pick = |index: usize| &briefs[index % briefs.len()];
    let context_for = |brief: &x_alpha::research::brief::ResearchBrief| {
        if brief.verification_method == VerificationMethod::HumanAttested {
            7
        } else {
            8
        }
    };
    let candidate = |id: &str,
                     brief: &x_alpha::research::brief::ResearchBrief,
                     category: &str,
                     frame: Option<&str>,
                     commentary: &str,
                     context: i64,
                     metaphor: Option<&str>,
                     pattern: &str| {
        json!({
            "candidate_id": id,
            "brief_id": brief.brief_id,
            "category": category,
            "factual_frame_id": frame,
            "commentary": [commentary],
            "emoji": null,
            "angle_explanation": "A dry observation from the mountain.",
            "scores": {"relevance": 8, "originality": 8, "personality": 9, "entertainment": 8, "context": context},
            "metaphor": metaphor,
            "writing_pattern": pattern,
        })
    };
    let (c1_brief, c1_frame) = match market {
        Some(brief) => (brief, Some(brief.frame_ids[0].as_str())),
        None => (pick(0), None),
    };
    let plan = json!({
        "schema_version": 1,
        "cycle_id": "cycle-dry-run",
        "candidates": [
            candidate("c1", c1_brief, "C", c1_frame,
                "The mortals argue about the mountain while the mountain quietly leaves.",
                9, Some("the mountain"), "FactThenPunchline"),
            candidate("c2", trending, "B", None,
                "A disciple asked for certainty, so I handed him a chair.",
                context_for(trending), None, "DeadpanObservation"),
            candidate("c3", pick(2), "A", None,
                "The Dao does not hurry, and neither do I.",
                7, None, "Aphorism"),
            candidate("c4", pick(3), "D", None,
                "Immortality is a long road, and the toll is mostly patience.",
                7, None, "Aphorism"),
            candidate("c5", pick(0), "A", None,
                "The sect calls it strategy because panic sounds undignified.",
                3, None, "DeadpanObservation"),
        ],
        "verdict": {
            "best_candidate_id": "c1",
            "reason": "The frame lands and the punchline is dry.",
            "rejected": [
                {"candidate_id": "c2", "reason": "Weaker than the best."},
                {"candidate_id": "c3", "reason": "Weaker than the best."},
                {"candidate_id": "c4", "reason": "Weaker than the best."},
                {"candidate_id": "c5", "reason": "Context too thin."}
            ]
        }
    });
    // The dry run's catalog is unchanged since emission. The active
    // versions come from the fixture catalog itself — the same source
    // production reads from the opportunities table — so PE-CURRENT
    // compares the brief's binding against an independent record. If
    // the catalog entry were revoked or edited here, the opportunity
    // candidate would fail PE-CURRENT instead of attesting itself.
    let mut persona_context = PersonaContext::new(now());
    for entry in catalog.entries() {
        persona_context
            .active_opportunity_versions
            .insert(entry.id().to_string(), entry.version_hash().to_string());
    }
    let evaluation = evaluate(
        plan.to_string().as_bytes(),
        briefs,
        &persona_context,
        &BTreeMap::new(),
    );

    println!();
    println!("## Candidates (scripted plan, real validator)");
    println!();
    println!("| id | category | brief | scores r/o/p/e/c | passed | copy |");
    println!("|---|---|---|---|---|---|");
    for evaluated in &evaluation.candidates {
        let candidate = &evaluated.candidate;
        let copy = evaluated
            .rendered
            .as_ref()
            .map(|rendered| rendered.text.replace('\n', " "))
            .unwrap_or_else(|| "(unrenderable)".into());
        println!(
            "| {} | {} | {} | {}/{}/{}/{}/{} | {} | {} |",
            candidate.candidate_id,
            candidate.category.letter(),
            candidate.brief_id,
            candidate.scores.relevance,
            candidate.scores.originality,
            candidate.scores.personality,
            candidate.scores.entertainment,
            candidate.scores.context,
            evaluated.report.passed,
            copy
        );
        for violation in &evaluated.report.violations {
            println!(
                "  - {} rejected: {}",
                candidate.candidate_id, violation.explanation
            );
        }
        for warning in &evaluated.report.warnings {
            println!(
                "  - {} warning: {}",
                candidate.candidate_id, warning.explanation
            );
        }
    }
    println!();
    println!("## Verdict");
    println!();
    if let Some(plan) = &evaluation.plan {
        println!(
            "Model best: {} — {}",
            plan.verdict.best_candidate_id, plan.verdict.reason
        );
    }
    println!(
        "Chosen: {}; verdict corrected: {}; repairable: {}.",
        evaluation
            .chosen_candidate_id
            .as_deref()
            .unwrap_or("(none)"),
        evaluation.verdict_corrected,
        evaluation.repairable
    );
    if let Some(chosen_id) = &evaluation.chosen_candidate_id {
        if let Some(chosen) = evaluation
            .candidates
            .iter()
            .find(|candidate| &candidate.candidate.candidate_id == chosen_id)
        {
            if let Some(rendered) = &chosen.rendered {
                println!();
                println!("## Chosen copy");
                println!();
                println!("> {}", rendered.text.replace('\n', "\n> "));
            }
        }
    }
}
