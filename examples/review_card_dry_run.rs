//! Review-card dry run: fixture commentary brief + fixture market
//! brief through the real card renderer (`persona_card_parts` +
//! `package::build`). No live model call, no live network, no Telegram.
//!
//! Regression sample for the 2026-12-22 card-noise defect: a commentary
//! winner must show only its own brief's source, never the cycle anchor
//! snapshot's Binance block; a market winner keeps the Binance block.
//!
//! Run: cargo run --example review_card_dry_run > examples/review-card-dry-run.md
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use std::sync::Arc;
use x_alpha::{
    app::two_engines::PersonaRevision,
    domain::evidence::EvidenceSnapshot,
    editorial::persona::{
        plan::{Candidate, PersonaPlan, RejectedCandidate, Scores, WritingPattern},
        render,
    },
    research::{
        brief::{Category, ResearchBrief, SourceKind},
        classify,
        sources::{ResearchConfig, SourceCandidate},
    },
    sources::{binance, market::Pair},
    telegram::{deliver::persona_card_parts, package},
};

fn now() -> DateTime<Utc> {
    "2026-12-22T12:00:00Z".parse().unwrap()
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

fn news_brief() -> ResearchBrief {
    let mut candidate = SourceCandidate::new(
        SourceKind::News,
        "Fixture News",
        "Wallet app buries seed phrase backup",
        now(),
    );
    candidate.url = Some("https://example.org/wallet-backup".into());
    candidate.published_at = Some(now() - TimeDelta::hours(2));
    candidate.what_happened =
        "A wallet app update hid the seed phrase backup button behind a settings submenu.".into();
    candidate.why_it_matters = "Backup discoverability decides recovery.".into();
    classify::build_brief(
        &candidate,
        &ResearchConfig::default(),
        "cycle-card-dry-run",
        "r-news".into(),
        now(),
    )
    .unwrap()
}

fn market_brief() -> ResearchBrief {
    let candidate = classify::market_candidate(Arc::new(market_snapshot()), now());
    classify::build_brief(
        &candidate,
        &ResearchConfig::default(),
        "cycle-card-dry-run",
        "r-market".into(),
        now(),
    )
    .unwrap()
}

fn candidate(
    id: &str,
    brief_id: &str,
    category: Category,
    frame: Option<&str>,
    commentary: &[&str],
) -> Candidate {
    Candidate {
        candidate_id: id.into(),
        brief_id: brief_id.into(),
        category,
        factual_frame_id: frame.map(str::to_string),
        commentary: commentary.iter().map(|s| s.to_string()).collect(),
        emoji: None,
        angle_explanation: "Fixture angle naming the brief detail.".into(),
        scores: Scores {
            relevance: 8,
            originality: 8,
            personality: 8,
            entertainment: 8,
            context: 8,
        },
        metaphor: None,
        writing_pattern: WritingPattern::DeadpanObservation,
    }
}

fn print_card(title: &str, revision: &PersonaRevision) {
    let (format, lane, provenance, lines) = persona_card_parts(revision);
    let parts = package::build(&package::PackageInput {
        namespace: "0123456789abcdef",
        draft: 2,
        revision: 1,
        format: &format,
        lane: &lane,
        copy: &revision.copy,
        hash: "fixture-hash",
        provenance: &provenance,
        current_until: now().timestamp_millis(),
        extra_lines: &lines,
    })
    .unwrap();
    println!("## {title}");
    println!();
    println!("```text");
    for part in &parts[..2] {
        print!("{}", part.payload);
        if !part.payload.ends_with('\n') {
            println!();
        }
    }
    println!("```");
    println!();
}

fn main() {
    let news = news_brief();
    let market = market_brief();
    let commentary_winner = candidate(
        "c1",
        "r-news",
        Category::B,
        None,
        &[
            "They buried the seed phrase backup behind a settings submenu and called it cleaner design.",
            "The tribulation is not losing the phone, it is discovering the backup was a menu you never opened.",
        ],
    );
    let market_winner = candidate(
        "c2",
        "r-market",
        Category::C,
        Some("BTCUSDT.price"),
        &["The mortals argue about the mountain while the mountain quietly leaves."],
    );
    let plan = |winner: &Candidate, other: &Candidate| PersonaPlan {
        schema_version: 1,
        cycle_id: "cycle-card-dry-run".into(),
        candidates: vec![winner.clone(), other.clone()],
        verdict: x_alpha::editorial::persona::plan::Verdict {
            best_candidate_id: winner.candidate_id.clone(),
            reason: "Fixture verdict naming the specific detail.".into(),
            rejected: vec![RejectedCandidate {
                candidate_id: other.candidate_id.clone(),
                reason: "Fixture rejection.".into(),
            }],
        },
    };
    let commentary_copy = render::render(&commentary_winner, &news).unwrap().text;
    let market_copy = render::render(&market_winner, &market).unwrap().text;

    println!("# Review-card dry run (fixture briefs, scripted candidates)");
    println!();
    println!(
        "No live model call, no live network. Cards rendered by the real \
         `persona_card_parts` + `package::build` path; namespace, draft id, \
         hash, and deadline are fixture values."
    );
    println!();
    print_card(
        "Commentary winner (news brief): only its own source, no Binance block",
        &PersonaRevision {
            candidate: commentary_winner.clone(),
            brief: news,
            plan: Some(plan(&commentary_winner, &market_winner)),
            copy: commentary_copy,
            context: json!({"kind": "research_cycle"}),
            human_edit: false,
            model_best_candidate_id: Some(commentary_winner.candidate_id.clone()),
            verdict_corrected: false,
        },
    );
    print_card(
        "Market winner (market brief): Binance source block retained",
        &PersonaRevision {
            candidate: market_winner.clone(),
            brief: market,
            plan: Some(plan(&market_winner, &commentary_winner)),
            copy: market_copy,
            context: json!({"kind": "research_cycle"}),
            human_edit: false,
            model_best_candidate_id: Some(market_winner.candidate_id.clone()),
            verdict_corrected: false,
        },
    );
}
