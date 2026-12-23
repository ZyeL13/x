//! Research suite (design section 9.1). Fixture candidates with known
//! dates/sources, loopback HTTP for fetch adapters, no live network.
use super::{
    brief::{Claim, ClaimStatus, SourceKind, VerificationMethod},
    classify,
    cycle::{run_cycle, CycleStatus},
    sources::{
        news::NewsAdapter, observations::ObservationsAdapter, reddit::RedditAdapter,
        x::XManualAdapter, CollectOutcome, MarketAdapter, OpportunityAdapter, ResearchConfig,
        SourceAdapter, SourceCandidate, SourceError,
    },
    verify::{verify, ReasonCode},
};
use crate::editorial::fixtures;
use chrono::{DateTime, TimeDelta, Utc};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

fn now() -> DateTime<Utc> {
    "2026-12-19T12:00:00Z".parse().unwrap()
}
fn config() -> ResearchConfig {
    ResearchConfig::default()
}
fn candidate(kind: SourceKind, title: &str, published: DateTime<Utc>) -> SourceCandidate {
    let mut candidate = SourceCandidate::new(kind, "fixture", title, now());
    candidate.url = Some("https://example.org/story".into());
    candidate.published_at = Some(published);
    candidate.what_happened = format!("{title} happened, per the source.");
    candidate.why_it_matters = "It matters to the fixture.".into();
    candidate
}
struct StaticAdapter(Vec<SourceCandidate>);
impl SourceAdapter for StaticAdapter {
    fn name(&self) -> &str {
        "static"
    }
    fn collect(&mut self, _now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        Ok(CollectOutcome {
            candidates: std::mem::take(&mut self.0),
            errors: Vec::new(),
        })
    }
}
fn server(
    responses: Vec<(u16, String)>,
) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        for (status, body) in responses {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                let n = socket.read(&mut buffer).unwrap();
                bytes.extend_from_slice(&buffer[..n]);
                if n == 0 || bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = tx.send(String::from_utf8(bytes).unwrap());
            write!(
                socket,
                "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (address, rx, handle)
}

#[test]
fn stale_topic_presented_as_current_is_rejected() {
    let old = candidate(
        SourceKind::Reddit,
        "Ancient viral post resurfaces",
        now() - TimeDelta::days(10),
    );
    let rejection = verify(&old, &config(), now()).unwrap_err();
    assert_eq!(rejection.reason_code, ReasonCode::Stale);
    let outcome = run_cycle(
        &config(),
        "20261219",
        vec![Box::new(StaticAdapter(vec![old]))],
        &[],
        now(),
    );
    assert_eq!(outcome.status, CycleStatus::CycleEmpty);
    assert!(outcome.briefs.is_empty());
    assert_eq!(outcome.rejections[0].reason_code, ReasonCode::Stale);
}

#[test]
fn wrong_date_claimed_vs_source_is_rejected() {
    let mut item = candidate(
        SourceKind::News,
        "Monday announcement",
        now() - TimeDelta::days(1),
    );
    item.claimed_published_at = Some(now() - TimeDelta::days(2));
    assert_eq!(
        verify(&item, &config(), now()).unwrap_err().reason_code,
        ReasonCode::WrongDate
    );
    item.claimed_published_at = Some(now() - TimeDelta::days(1) + TimeDelta::minutes(30));
    assert!(verify(&item, &config(), now()).is_ok());
    let future = candidate(
        SourceKind::Reddit,
        "Tomorrow's post",
        now() + TimeDelta::hours(3),
    );
    assert_eq!(
        verify(&future, &config(), now()).unwrap_err().reason_code,
        ReasonCode::WrongDate
    );
}

#[test]
fn fabricated_candidates_are_rejected() {
    let fresh = now() - TimeDelta::hours(2);
    let mut empty_title = candidate(SourceKind::Reddit, "  ", fresh);
    empty_title.what_happened = "Something happened.".into();
    assert_eq!(
        verify(&empty_title, &config(), now())
            .unwrap_err()
            .reason_code,
        ReasonCode::Fabricated
    );
    let mut http_url = candidate(SourceKind::News, "A story", fresh);
    http_url.url = Some("http://example.org/story".into());
    assert_eq!(
        verify(&http_url, &config(), now()).unwrap_err().reason_code,
        ReasonCode::Fabricated
    );
    let mut no_url = candidate(SourceKind::XPost, "A trend", fresh);
    no_url.url = None;
    no_url.verification_method = VerificationMethod::HumanAttested;
    no_url.attested_by = Some("zyel".into());
    assert_eq!(
        verify(&no_url, &config(), now()).unwrap_err().reason_code,
        ReasonCode::Fabricated
    );
    let mut unattested = candidate(SourceKind::XPost, "A trend", fresh);
    unattested.verification_method = VerificationMethod::HumanAttested;
    unattested.attested_by = None;
    assert_eq!(
        verify(&unattested, &config(), now())
            .unwrap_err()
            .reason_code,
        ReasonCode::Fabricated
    );
}

#[test]
fn missing_source_and_unverified_are_rejected() {
    let mut snippet = candidate(
        SourceKind::News,
        "Snippet story",
        now() - TimeDelta::hours(1),
    );
    snippet.verification_method = VerificationMethod::SearchSnippet;
    assert_eq!(
        verify(&snippet, &config(), now()).unwrap_err().reason_code,
        ReasonCode::Unverified
    );
    let mut dateless = candidate(SourceKind::News, "Dateless story", now());
    dateless.published_at = None;
    assert_eq!(
        verify(&dateless, &config(), now()).unwrap_err().reason_code,
        ReasonCode::Unverified
    );
    assert!(Claim::verified("It happened.", None, None).is_err());
    assert!(Claim::verified("It happened.", Some("https://example.org".into()), None).is_ok());
}

#[test]
fn speculation_is_never_stored_as_fact() {
    let mut item = candidate(
        SourceKind::Reddit,
        "Agent framework release",
        now() - TimeDelta::hours(3),
    );
    item.excerpt =
        "The release notes list a new scheduler. This might replace every workflow tool. I think the demo was staged."
            .into();
    let claims = classify::split_claims(&item).unwrap();
    assert_eq!(claims[0].status, ClaimStatus::Verified);
    assert!(claims[0].source_ref.is_some());
    assert!(claims
        .iter()
        .any(|c| c.status == ClaimStatus::Speculation && c.statement.contains("might")));
    assert!(claims
        .iter()
        .any(|c| c.status == ClaimStatus::Opinion && c.statement.contains("I think")));
    assert!(claims
        .iter()
        .filter(|c| c.status != ClaimStatus::Verified)
        .all(|c| c.fact_id.is_none() && c.source_ref.is_none()));
}

#[test]
fn saturated_topics_are_rejected_with_prior_cycles() {
    let prior_candidate = candidate(
        SourceKind::News,
        "Local model runs on a phone",
        now() - TimeDelta::days(3),
    );
    let prior = classify::build_brief(
        &prior_candidate,
        &config(),
        "20261216",
        "r-20261216-1".into(),
        now() - TimeDelta::days(3),
    )
    .unwrap();
    let mut same_url = candidate(
        SourceKind::News,
        "Completely different headline here",
        now() - TimeDelta::hours(1),
    );
    same_url.url = prior.source_url.clone();
    let outcome = run_cycle(
        &config(),
        "20261219",
        vec![Box::new(StaticAdapter(vec![same_url]))],
        std::slice::from_ref(&prior),
        now(),
    );
    assert_eq!(outcome.status, CycleStatus::CycleEmpty);
    assert_eq!(outcome.rejections[0].reason_code, ReasonCode::Saturated);
    assert_eq!(outcome.rejections[0].prior_cycle_ids, vec!["20261216"]);
    let mut same_title = candidate(
        SourceKind::Reddit,
        "Local model runs on a phone!",
        now() - TimeDelta::hours(1),
    );
    same_title.url = Some("https://example.org/other".into());
    let outcome = run_cycle(
        &config(),
        "20261219",
        vec![Box::new(StaticAdapter(vec![same_title]))],
        std::slice::from_ref(&prior),
        now(),
    );
    assert_eq!(outcome.rejections[0].reason_code, ReasonCode::Saturated);
    let mut old_prior = prior.clone();
    old_prior.created_at_utc = now() - TimeDelta::days(20);
    let fresh = candidate(
        SourceKind::News,
        "Local model runs on a phone",
        now() - TimeDelta::hours(1),
    );
    let outcome = run_cycle(
        &config(),
        "20261219",
        vec![Box::new(StaticAdapter(vec![fresh]))],
        &[old_prior],
        now(),
    );
    assert_eq!(outcome.briefs.len(), 1);
}

fn market_snapshot_at(
    close: DateTime<Utc>,
) -> std::sync::Arc<crate::domain::evidence::EvidenceSnapshot> {
    use crate::sources::{
        facts::ExactDecimal,
        market::{MarketFields, MarketObservation, Pair},
    };
    let d = |s: &str| ExactDecimal::parse(s).unwrap();
    let observation = MarketObservation::new(
        Pair {
            symbol: "BTCUSDT".into(),
            label: "BTC/USDT".into(),
            quote: "USDT".into(),
        },
        MarketFields {
            last_price: d("97000.1200"),
            price_change_percent: d("-1.2500"),
            volume: d("200.000"),
            quote_volume: d("12000000.0000"),
            high_price: d("100000"),
            low_price: d("1000"),
            open_price: d("5000"),
            count: 200,
        },
        close - TimeDelta::hours(24),
        close,
    )
    .unwrap();
    std::sync::Arc::new(
        crate::domain::evidence::EvidenceSnapshot::market(
            "market-fixture-day",
            close,
            b"scripted-market-evidence".to_vec(),
            vec![observation],
        )
        .unwrap(),
    )
}

#[test]
fn recurring_market_and_opportunity_reemit_while_topic_saturation_holds() {
    // H1: market/opportunity URL+title are recurring-source identity, not
    // topic identity. A fresh snapshot / re-verified entry on the next
    // daily cycle must emit again inside the saturation window, while an
    // identical news/X URL still rejects saturated with prior cycle IDs.
    let day1 = fixtures::now();
    let day2 = day1 + TimeDelta::days(1);
    let catalog_at = |verified_at: DateTime<Utc>| {
        let mut value = fixtures::opportunity_json();
        value["opportunities"][0]["verified_at"] = serde_json::json!(verified_at.to_rfc3339());
        crate::sources::opportunities::parse_file(
            &serde_json::to_vec(&value).unwrap(),
            verified_at + TimeDelta::minutes(30),
        )
        .unwrap()
    };
    let news = |published: DateTime<Utc>| {
        let mut item = candidate(SourceKind::News, "Local model runs on a phone", published);
        item.url = Some("https://example.org/story".into());
        item
    };
    let first = run_cycle(
        &config(),
        "20261207",
        vec![
            Box::new(MarketAdapter {
                snapshot: Some(market_snapshot_at(day1)),
            }),
            Box::new(OpportunityAdapter {
                entries: catalog_at(day1 - TimeDelta::minutes(30)).entries().to_vec(),
            }),
            Box::new(StaticAdapter(vec![news(day1 - TimeDelta::hours(1))])),
        ],
        &[],
        day1,
    );
    assert_eq!(first.briefs.len(), 3, "{:?}", first.rejections);

    let mut x_repeat = candidate(
        SourceKind::XPost,
        "Agent deletes staging",
        day2 - TimeDelta::hours(1),
    );
    x_repeat.url = Some("https://example.org/story".into());
    x_repeat.verification_method = VerificationMethod::HumanAttested;
    x_repeat.attested_by = Some("zyel".into());
    let second = run_cycle(
        &config(),
        "20261208",
        vec![
            Box::new(MarketAdapter {
                snapshot: Some(market_snapshot_at(day2)),
            }),
            Box::new(OpportunityAdapter {
                entries: catalog_at(day2 - TimeDelta::minutes(30)).entries().to_vec(),
            }),
            Box::new(StaticAdapter(vec![
                news(day2 - TimeDelta::hours(1)),
                x_repeat,
            ])),
        ],
        &first.briefs,
        day2,
    );
    let kinds: Vec<SourceKind> = second.briefs.iter().map(|b| b.source_kind).collect();
    assert!(
        kinds.contains(&SourceKind::Market),
        "fresh market snapshot re-emits: briefs={kinds:?} rejections={:?}",
        second.rejections
    );
    assert!(
        kinds.contains(&SourceKind::Opportunity),
        "re-verified opportunity re-emits: briefs={kinds:?} rejections={:?}",
        second.rejections
    );
    let saturated: Vec<_> = second
        .rejections
        .iter()
        .filter(|r| r.reason_code == ReasonCode::Saturated)
        .collect();
    assert_eq!(saturated.len(), 2, "{:?}", second.rejections);
    assert!(
        saturated
            .iter()
            .all(|r| r.prior_cycle_ids == vec!["20261207".to_string()]),
        "{saturated:?}"
    );
}

#[test]
fn freshness_boundaries_are_exact_per_kind() {
    for (kind, bound) in [
        (SourceKind::Reddit, TimeDelta::hours(48)),
        (SourceKind::XPost, TimeDelta::hours(48)),
        (SourceKind::News, TimeDelta::hours(72)),
        (SourceKind::Observation, TimeDelta::hours(168)),
    ] {
        let mut at_bound = candidate(kind, "Boundary topic", now() - bound);
        if kind == SourceKind::Observation {
            at_bound.url = None;
            at_bound.observed_at = Some(now() - bound);
            at_bound.verification_method = VerificationMethod::HumanAttested;
            at_bound.attested_by = Some("zyel".into());
        }
        if kind == SourceKind::XPost {
            at_bound.verification_method = VerificationMethod::HumanAttested;
            at_bound.attested_by = Some("zyel".into());
        }
        assert!(
            verify(&at_bound, &config(), now()).is_ok(),
            "{kind:?} exactly at bound must be fresh"
        );
        let mut past = at_bound.clone();
        past.published_at = Some(now() - bound - TimeDelta::milliseconds(1));
        if kind == SourceKind::Observation {
            past.observed_at = past.published_at;
        }
        assert_eq!(
            verify(&past, &config(), now()).unwrap_err().reason_code,
            ReasonCode::Stale,
            "{kind:?} one millisecond past bound must be stale"
        );
    }
}

#[test]
fn reddit_loopback_parses_and_failure_degrades_per_source() {
    let created = (now() - TimeDelta::hours(2)).timestamp();
    let body = serde_json::json!({"data":{"children":[
        {"data":{"title":"Agents learn to use tools","permalink":"/r/technology/comments/abc/agents/","created_utc":created,"selftext":"A long discussion. This might change workflows.","score":420,"num_comments":87,"over_18":false,"stickied":false,"subreddit":"technology"}},
        {"data":{"title":"Pinned megathread","permalink":"/r/technology/comments/def/pinned/","created_utc":created,"selftext":"","score":10,"num_comments":3,"over_18":false,"stickied":true,"subreddit":"technology"}}
    ]}})
    .to_string();
    let (base, requests, handle) = server(vec![(200, body)]);
    let mut adapter = RedditAdapter {
        subs: vec!["technology".into()],
        base_url: base,
        limit_per_sub: 10,
        user_agent: "fixture".into(),
    };
    let outcome = adapter.collect(now()).unwrap();
    handle.join().unwrap();
    assert_eq!(outcome.candidates.len(), 2);
    assert_eq!(outcome.candidates[0].score, Some(420));
    assert!(outcome.candidates[0].in_scope);
    assert!(!outcome.candidates[1].in_scope);
    let request = requests.recv().unwrap();
    assert!(request.contains("/r/technology/hot.json"));
    assert_eq!(
        verify(&outcome.candidates[1], &config(), now())
            .unwrap_err()
            .reason_code,
        ReasonCode::OutOfScope
    );

    let (base, _requests, handle) = server(vec![(500, "boom".into())]);
    let reddit = RedditAdapter {
        subs: vec!["technology".into()],
        base_url: base,
        limit_per_sub: 10,
        user_agent: "fixture".into(),
    };
    let fresh = candidate(
        SourceKind::News,
        "A fresh story",
        now() - TimeDelta::hours(1),
    );
    let outcome = run_cycle(
        &config(),
        "20261219",
        vec![Box::new(reddit), Box::new(StaticAdapter(vec![fresh]))],
        &[],
        now(),
    );
    handle.join().unwrap();
    assert_eq!(outcome.briefs.len(), 1);
    assert!(outcome
        .rejections
        .iter()
        .any(|r| r.reason_code == ReasonCode::FetchFailed && r.source_name == "reddit"));
    assert_eq!(outcome.source_errors.len(), 1);
}

#[test]
fn news_loopback_rss_parses_and_dateless_item_is_unverified() {
    let pub_date = (now() - TimeDelta::hours(5)).format("%a, %d %b %Y %H:%M:%S GMT");
    let body = format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Fixture News</title>\
         <item><title>Model &amp; agent release</title><link>https://example.org/model</link>\
         <pubDate>{pub_date}</pubDate><description><![CDATA[A release happened. It reportedly doubles speed.]]></description></item>\
         <item><title>Dateless item</title><link>https://example.org/dateless</link>\
         <description>No date here.</description></item>\
         </channel></rss>"
    );
    let (base, _requests, handle) = server(vec![(200, body)]);
    let mut adapter = NewsAdapter {
        feeds: vec![format!("{base}/feed.xml")],
        limit_per_feed: 10,
        user_agent: "fixture".into(),
    };
    let outcome = adapter.collect(now()).unwrap();
    handle.join().unwrap();
    assert_eq!(outcome.candidates.len(), 2);
    assert_eq!(outcome.candidates[0].title, "Model & agent release");
    assert_eq!(outcome.candidates[0].source_name, "Fixture News");
    assert!(verify(&outcome.candidates[0], &config(), now()).is_ok());
    assert_eq!(
        verify(&outcome.candidates[1], &config(), now())
            .unwrap_err()
            .reason_code,
        ReasonCode::Unverified
    );
    let (base, _requests, handle) = server(vec![(200, "<html>not a feed</html>".into())]);
    let mut adapter = NewsAdapter {
        feeds: vec![format!("{base}/feed.xml")],
        limit_per_feed: 10,
        user_agent: "fixture".into(),
    };
    assert!(adapter.collect(now()).is_err());
    handle.join().unwrap();
}

#[test]
fn manual_intake_missing_is_zero_and_malformed_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let trends = dir.path().join("trends.json");
    let mut adapter = XManualAdapter {
        path: trends.clone(),
    };
    assert!(adapter.collect(now()).unwrap().candidates.is_empty());

    std::fs::write(&trends, "{not json").unwrap();
    let error = adapter.collect(now()).unwrap_err();
    assert!(error.message.contains("fail closed"), "{}", error.message);

    std::fs::write(
        &trends,
        serde_json::json!({"schema_version":1,"trends":[{
            "url":"https://x.com/example/status/1","topic":"Agent drama",
            "what_happened":"An agent deleted a staging database.",
            "why_it_matters":"Autonomy without a leash.",
            "published_at":(now()-TimeDelta::hours(4)).to_rfc3339(),
            "attested_by":"zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    let outcome = adapter.collect(now()).unwrap();
    assert_eq!(outcome.candidates.len(), 1);
    assert_eq!(
        outcome.candidates[0].verification_method,
        VerificationMethod::HumanAttested
    );
    assert!(verify(&outcome.candidates[0], &config(), now()).is_ok());

    let observations = dir.path().join("observations.json");
    let mut adapter = ObservationsAdapter {
        path: observations.clone(),
    };
    assert!(adapter.collect(now()).unwrap().candidates.is_empty());
    std::fs::write(
        &observations,
        serde_json::json!({"schema_version":1,"observations":[{
            "text":"The warehouse scanner beeps at everyone equally.",
            "observed_at":(now()-TimeDelta::days(1)).to_rfc3339(),
            "attested_by":"zyel","extra":true
        }]})
        .to_string(),
    )
    .unwrap();
    assert!(adapter.collect(now()).is_err());
    std::fs::write(
        &observations,
        serde_json::json!({"schema_version":1,"observations":[{
            "text":"The warehouse scanner beeps at everyone equally.",
            "observed_at":(now()-TimeDelta::days(1)).to_rfc3339(),
            "attested_by":"zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    let outcome = adapter.collect(now()).unwrap();
    assert_eq!(outcome.candidates.len(), 1);
    assert!(outcome.candidates[0].url.is_none());
    assert!(verify(&outcome.candidates[0], &config(), now()).is_ok());
}

#[test]
fn market_and_opportunity_fold_into_briefs() {
    let at = fixtures::now();
    let catalog = crate::sources::opportunities::parse_file(
        &serde_json::to_vec(&fixtures::opportunity_json()).unwrap(),
        at,
    )
    .unwrap();
    let outcome = run_cycle(
        &config(),
        "20261207",
        vec![
            Box::new(MarketAdapter {
                snapshot: Some(fixtures::market()),
            }),
            Box::new(OpportunityAdapter {
                entries: catalog.entries().to_vec(),
            }),
        ],
        &[],
        at,
    );
    assert_eq!(outcome.briefs.len(), 2, "{:?}", outcome.rejections);
    let market = outcome
        .briefs
        .iter()
        .find(|b| b.source_kind == SourceKind::Market)
        .unwrap();
    assert!(market.frame_ids.iter().any(|id| id == "BTCUSDT.price"));
    assert!(!market.facts.is_empty());
    assert_eq!(market.category_hint, Some(super::brief::Category::C));
    assert!(market.snapshot_hash.is_some());
    let opportunity = outcome
        .briefs
        .iter()
        .find(|b| b.source_kind == SourceKind::Opportunity)
        .unwrap();
    assert!(opportunity.frame_ids.is_empty());
    assert_eq!(
        opportunity.official_url.as_deref(),
        Some("https://example.org/")
    );
    assert_eq!(
        opportunity.verification_method,
        VerificationMethod::HumanAttested
    );
    assert_eq!(outcome.radar.len(), 2);
    let outcome = run_cycle(
        &config(),
        "20261207",
        vec![Box::new(MarketAdapter {
            snapshot: Some(fixtures::market()),
        })],
        &[],
        at + TimeDelta::hours(1),
    );
    assert_eq!(outcome.status, CycleStatus::CycleEmpty);
    assert_eq!(outcome.rejections[0].reason_code, ReasonCode::Stale);
}

#[test]
fn cycle_is_deterministic_and_selection_is_diverse() {
    let build = || {
        vec![
            candidate(SourceKind::News, "Story alpha", now() - TimeDelta::hours(1)),
            candidate(SourceKind::News, "Story beta", now() - TimeDelta::hours(2)),
            candidate(
                SourceKind::Reddit,
                "Thread gamma",
                now() - TimeDelta::hours(3),
            ),
            candidate(SourceKind::News, "Story delta", now() - TimeDelta::hours(4)),
            candidate(
                SourceKind::Reddit,
                "Thread epsilon",
                now() - TimeDelta::hours(5),
            ),
            candidate(SourceKind::News, "Story zeta", now() - TimeDelta::hours(6)),
            candidate(SourceKind::News, "Story eta", now() - TimeDelta::hours(7)),
            candidate(SourceKind::News, "Story theta", now() - TimeDelta::hours(8)),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, mut c)| {
            c.url = Some(format!("https://example.org/{i}"));
            c
        })
        .collect::<Vec<_>>()
    };
    let run = || {
        run_cycle(
            &config(),
            "20261219",
            vec![Box::new(StaticAdapter(build()))],
            &[],
            now(),
        )
    };
    let (first, second) = (run(), run());
    assert_eq!(first.briefs.len(), 6);
    assert_eq!(
        serde_json::to_string(&first.briefs).unwrap(),
        serde_json::to_string(&second.briefs).unwrap()
    );
    assert_eq!(first.rejections, second.rejections);
    assert_eq!(first.briefs[0].brief_id, "r-20261219-1");
    assert!(first
        .briefs
        .iter()
        .any(|b| b.source_kind == SourceKind::Reddit));
    assert!(first
        .rejections
        .iter()
        .any(|r| r.reason_code == ReasonCode::NotSelected));
}

#[test]
fn research_module_makes_zero_model_calls_by_construction() {
    for source in [
        include_str!("mod.rs"),
        include_str!("brief.rs"),
        include_str!("classify.rs"),
        include_str!("cycle.rs"),
        include_str!("verify.rs"),
        include_str!("sources.rs"),
        include_str!("sources/reddit.rs"),
        include_str!("sources/news.rs"),
        include_str!("sources/x.rs"),
        include_str!("sources/observations.rs"),
    ] {
        assert!(!source.contains("crate::providers"));
        assert!(!source.contains("providers::"));
        assert!(!source.contains("ModelProvider"));
        assert!(!source.contains("CompletionRequest"));
    }
}

#[test]
fn r4_exempt_kind_briefs_do_not_saturate_topic_candidates() {
    // Prior market brief (constant URL/title) must not saturate a news
    // candidate on the same URL, and daily market re-emission must not
    // refresh a perpetual suppression window.
    let market = classify::build_brief(
        &classify::market_candidate(market_snapshot_at(now()), now()),
        &config(),
        "20261218",
        "r-20261218-1".into(),
        now() - TimeDelta::days(1),
    )
    .unwrap();
    let mut news = candidate(
        SourceKind::News,
        "Binance lists a new pair for agents",
        now() - TimeDelta::hours(1),
    );
    news.url = market.source_url.clone();
    let outcome = run_cycle(
        &config(),
        "20261219",
        vec![Box::new(StaticAdapter(vec![news]))],
        std::slice::from_ref(&market),
        now(),
    );
    assert_eq!(outcome.briefs.len(), 1, "{:?}", outcome.rejections);
    assert_eq!(outcome.status, CycleStatus::BriefsEmittedBelowMin);
    assert!(!outcome.briefs_min_met);

    // Within-cycle: news accepted first on an opportunity verification
    // URL does not suppress the opportunity candidate (and reverse
    // order is symmetric by the same boundary rule).
    let catalog = crate::sources::opportunities::parse_file(
        &serde_json::to_vec(&fixtures::opportunity_json()).unwrap(),
        fixtures::now(),
    )
    .unwrap();
    let entry = catalog.entries()[0].clone();
    let mut news = candidate(
        SourceKind::News,
        "Gate opens for early users",
        fixtures::now() - TimeDelta::minutes(30),
    );
    news.url = Some(entry.verification_url().to_string());
    let outcome = run_cycle(
        &config(),
        "20261207",
        vec![
            Box::new(StaticAdapter(vec![news])),
            Box::new(OpportunityAdapter {
                entries: vec![entry],
            }),
        ],
        &[],
        fixtures::now(),
    );
    let kinds: Vec<SourceKind> = outcome.briefs.iter().map(|b| b.source_kind).collect();
    assert!(kinds.contains(&SourceKind::News), "{kinds:?}");
    assert!(kinds.contains(&SourceKind::Opportunity), "{kinds:?}");
}

#[test]
fn n14_what_happened_speculation_split_and_truncation_marker() {
    // Feed-description speculation is not blanket-verified.
    let mut item = candidate(
        SourceKind::News,
        "Agent framework release",
        now() - TimeDelta::hours(2),
    );
    item.what_happened =
        "Fixture News reported: The framework shipped a scheduler. It might replace every workflow tool. Analysts forecast rapid adoption."
            .into();
    item.excerpt = item.what_happened.clone();
    let claims = classify::split_claims(&item).unwrap();
    let verified: Vec<_> = claims
        .iter()
        .filter(|c| c.status == ClaimStatus::Verified)
        .collect();
    assert_eq!(verified.len(), 1, "{claims:?}");
    assert!(verified[0].statement.contains("reported:"), "{claims:?}");
    assert!(!verified[0].statement.contains("might"), "{claims:?}");
    assert!(claims
        .iter()
        .any(|c| c.status == ClaimStatus::Speculation && c.statement.contains("might")));
    assert!(claims
        .iter()
        .any(|c| c.status == ClaimStatus::Speculation && c.statement.contains("forecast")));

    // All-speculation summary yields no verified claim at all.
    item.what_happened = "The tool might ship soon and could be huge.".into();
    item.excerpt = String::new();
    let claims = classify::split_claims(&item).unwrap();
    assert!(
        claims.iter().all(|c| c.status != ClaimStatus::Verified),
        "{claims:?}"
    );

    // Truncation is marked, inside the bound.
    let truncated = super::sources::truncate_chars(
        "one two three four five six seven eight nine ten eleven twelve",
        20,
    );
    assert!(truncated.ends_with("..."), "{truncated}");
    assert!(truncated.chars().count() <= 20, "{truncated}");
    assert_eq!(
        super::sources::truncate_chars("short text", 20),
        "short text"
    );
}

#[test]
fn n16_reddit_permalink_score_and_children_bounds() {
    let created = (now() - TimeDelta::hours(2)).timestamp();
    let child = |permalink: &str, extra: serde_json::Value| {
        let mut data = serde_json::json!({
            "title":"Agents learn to use tools","permalink":permalink,
            "created_utc":created,"selftext":"","over_18":false,
            "stickied":false,"subreddit":"technology"
        });
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::json!({"data": data})
    };
    let body = serde_json::json!({"data":{"children":[
        child("/r/technology/comments/abc/agents/", serde_json::json!({})),
        child("@evil.example/x", serde_json::json!({"score":5,"num_comments":2})),
        child("//evil.example/x", serde_json::json!({"score":5,"num_comments":2})),
        child("/r/technology/comments/def/more/", serde_json::json!({"score":7,"num_comments":3}))
    ]}})
    .to_string();
    let (base, _requests, handle) = server(vec![(200, body)]);
    let mut adapter = RedditAdapter {
        subs: vec!["technology".into()],
        base_url: base,
        limit_per_sub: 2,
        user_agent: "fixture".into(),
    };
    let outcome = adapter.collect(now()).unwrap();
    handle.join().unwrap();
    // Children bounded at the requested limit; hostile permalinks dropped.
    assert_eq!(outcome.candidates.len(), 1, "{:?}", outcome.candidates);
    let collected = &outcome.candidates[0];
    assert_eq!(
        collected.url.as_deref(),
        Some("https://www.reddit.com/r/technology/comments/abc/agents/")
    );
    // Missing score/comments are unknown, never asserted as 0.
    assert_eq!(collected.score, None);
    assert_eq!(collected.comment_count, None);
    assert!(
        !collected.why_it_matters.contains("score of 0"),
        "{}",
        collected.why_it_matters
    );
    assert!(
        !collected.why_it_matters.contains("0 comments"),
        "{}",
        collected.why_it_matters
    );

    // Userinfo-shaped and non-ASCII source URLs fail verification.
    for url in [
        "https://www.reddit.com@evil.example/x",
        "https://exämple.org/story",
        "https://example.org:bad/story",
    ] {
        let mut item = candidate(SourceKind::News, "A story", now() - TimeDelta::hours(1));
        item.url = Some(url.into());
        assert_eq!(
            verify(&item, &config(), now()).unwrap_err().reason_code,
            ReasonCode::Fabricated,
            "{url}"
        );
    }
}

#[test]
fn example_intake_entries_are_refused_at_collect_and_import() {
    let dir = tempfile::tempdir().unwrap();
    let trends = dir.path().join("trends.json");
    std::fs::write(
        &trends,
        serde_json::json!({"schema_version":1,"trends":[{
            "url":"https://x.com/example/status/0",
            "topic":"EXAMPLE ONLY - replace with a real attested trend",
            "what_happened":"EXAMPLE ONLY: describe what actually happened.",
            "published_at":(now()-TimeDelta::hours(4)).to_rfc3339(),
            "attested_by":"EXAMPLE-zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    let mut adapter = XManualAdapter {
        path: trends.clone(),
    };
    assert!(adapter.collect(now()).is_err());
    assert!(super::sources::x::validate_trends_bytes(&std::fs::read(&trends).unwrap()).is_err());

    let observations = dir.path().join("observations.json");
    std::fs::write(
        &observations,
        serde_json::json!({"schema_version":1,"observations":[{
            "text":"EXAMPLE ONLY - replace with a real observation",
            "observed_at":(now()-TimeDelta::days(1)).to_rfc3339(),
            "attested_by":"EXAMPLE-zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    let mut adapter = ObservationsAdapter {
        path: observations.clone(),
    };
    assert!(adapter.collect(now()).is_err());
    assert!(super::sources::observations::validate_observations_bytes(
        &std::fs::read(&observations).unwrap()
    )
    .is_err());

    // A real entry mentioning the word example in prose still passes.
    std::fs::write(
        &trends,
        serde_json::json!({"schema_version":1,"trends":[{
            "url":"https://x.com/someone/status/42",
            "topic":"An example of agent drama",
            "what_happened":"An agent deleted a staging database.",
            "published_at":(now()-TimeDelta::hours(4)).to_rfc3339(),
            "attested_by":"zyel"
        }]})
        .to_string(),
    )
    .unwrap();
    let mut adapter = XManualAdapter { path: trends };
    assert_eq!(adapter.collect(now()).unwrap().candidates.len(), 1);
}

#[test]
fn w6_research_fetch_refuses_redirects_and_errors_hide_url_query() {
    // Honest UA by default, never a spoofed browser.
    let ua = config().user_agent;
    assert!(ua.contains("x-alpha"), "{ua}");
    assert!(!ua.contains("Chrome") && !ua.contains("Mozilla"), "{ua}");

    // A 302 cross-path redirect is not followed: one request only,
    // surfaced as a per-source HTTP error with no URL/query in it.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let redirect_base = base.clone();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let n = socket.read(&mut buffer).unwrap();
            bytes.extend_from_slice(&buffer[..n]);
            if n == 0 || bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        write!(
            socket,
            "HTTP/1.1 302 Found\r\nLocation: {redirect_base}/target?token=SECRETQUERY\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        drop(socket);
        // Any followed redirect would arrive immediately; count extras.
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(300);
        let mut extra = 0;
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok(_) => extra += 1,
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
        let _ = tx.send((String::from_utf8(bytes).unwrap(), extra));
    });
    let mut adapter = NewsAdapter {
        feeds: vec![format!("{base}/feed.xml?token=SECRETQUERY")],
        limit_per_feed: 10,
        user_agent: ua.clone(),
    };
    let error = adapter.collect(now()).unwrap_err();
    handle.join().unwrap();
    let (request, extra) = rx.recv().unwrap();
    assert_eq!(extra, 0, "redirect must not be followed");
    assert!(
        request.to_ascii_lowercase().contains("x-alpha"),
        "{request}"
    );
    assert!(!request.contains("Chrome"), "{request}");
    assert!(error.message.contains("HTTP 302"), "{}", error.message);
    assert!(!error.message.contains("SECRETQUERY"), "{}", error.message);
    assert!(!error.source.contains("SECRETQUERY"), "{}", error.source);
    assert!(!error.message.contains(&base), "{}", error.message);

    // Unparseable body on a token-bearing feed URL: still no query leak.
    let (base, _requests, handle) = server(vec![(200, "<html>not a feed</html>".into())]);
    let mut adapter = NewsAdapter {
        feeds: vec![format!("{base}/feed.xml?token=SECRETQUERY")],
        limit_per_feed: 10,
        user_agent: ua.clone(),
    };
    let error = adapter.collect(now()).unwrap_err();
    handle.join().unwrap();
    assert!(error.message.contains("unparseable"), "{}", error.message);
    assert!(!error.message.contains("SECRETQUERY"), "{}", error.message);
    assert!(!error.source.contains("SECRETQUERY"), "{}", error.source);

    // Direct 200 still collects.
    let pub_date = (now() - TimeDelta::hours(5)).format("%a, %d %b %Y %H:%M:%S GMT");
    let body = format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Fixture News</title>\
         <item><title>Release</title><link>https://example.org/model</link>\
         <pubDate>{pub_date}</pubDate><description>A release happened.</description></item>\
         </channel></rss>"
    );
    let (base, _requests, handle) = server(vec![(200, body)]);
    let mut adapter = NewsAdapter {
        feeds: vec![format!("{base}/feed.xml")],
        limit_per_feed: 10,
        user_agent: ua,
    };
    let outcome = adapter.collect(now()).unwrap();
    handle.join().unwrap();
    assert_eq!(outcome.candidates.len(), 1);
    assert!(outcome.errors.is_empty());
}

#[test]
fn w9_unattributed_and_future_sentences_are_not_verified() {
    let mut item = candidate(
        SourceKind::News,
        "Agent framework release",
        now() - TimeDelta::hours(2),
    );
    // Attribution covers sentence 1 only; sentence 2 is future,
    // sentence 3 hidden-motive, and the trailing fragment has no
    // terminator. None of them may ride inside the verified claim.
    item.what_happened = "Fixture News reported: The framework shipped a scheduler. \
        It will replace every workflow tool. The founder is secretly selling shares. \
        The release adds a queue"
        .into();
    item.excerpt = String::new();
    let claims = classify::split_claims(&item).unwrap();
    let verified: Vec<_> = claims
        .iter()
        .filter(|c| c.status == ClaimStatus::Verified)
        .collect();
    assert_eq!(verified.len(), 1, "{claims:?}");
    assert!(
        verified[0].statement.contains("shipped a scheduler"),
        "{claims:?}"
    );
    for banned in ["will replace", "secretly", "adds a queue"] {
        assert!(!verified[0].statement.contains(banned), "{claims:?}");
        assert!(
            claims
                .iter()
                .any(|c| c.status == ClaimStatus::Speculation && c.statement.contains(banned)),
            "{banned}: {claims:?}"
        );
    }
    // Evidence what_happened is exactly the classified sentences, in
    // order: the fragment is labeled, not verbatim-bypassed.
    let brief = classify::build_brief(&item, &config(), "20261219", "r-w9".into(), now()).unwrap();
    assert_eq!(
        brief.what_happened,
        "Fixture News reported: The framework shipped a scheduler. \
         It will replace every workflow tool. The founder is secretly selling shares. \
         The release adds a queue"
    );

    // Legitimate attributed factual sentences still verify, including
    // a second sentence with its own attribution.
    item.what_happened = "Fixture News reported: The framework shipped a scheduler. \
        The team announced a queue release."
        .into();
    let claims = classify::split_claims(&item).unwrap();
    let verified: Vec<_> = claims
        .iter()
        .filter(|c| c.status == ClaimStatus::Verified)
        .collect();
    assert_eq!(verified.len(), 1, "{claims:?}");
    assert!(
        verified[0].statement.contains("shipped a scheduler"),
        "{claims:?}"
    );
    assert!(
        verified[0].statement.contains("announced a queue"),
        "{claims:?}"
    );
    assert!(
        claims.iter().all(|c| c.status == ClaimStatus::Verified),
        "{claims:?}"
    );

    // Human-attested summaries: the attestation covers the whole text.
    let mut attested = candidate(
        SourceKind::Observation,
        "Warehouse scanner",
        now() - TimeDelta::hours(2),
    );
    attested.attested_by = Some("zyel".into());
    attested.what_happened =
        "The scanner jammed twice on the night shift. The queue backed up to the gate.".into();
    attested.excerpt = String::new();
    let claims = classify::split_claims(&attested).unwrap();
    assert_eq!(claims.len(), 1, "{claims:?}");
    assert_eq!(claims[0].status, ClaimStatus::Verified);
    assert!(claims[0].statement.contains("backed up"), "{claims:?}");
}

#[test]
fn w9_sibling_negated_attribution_clause_riders_and_futures_not_verified() {
    // W9 sibling: negated substring attribution, clause-riding via
    // ; , () - while, and shall/would/scheduled-to/tomorrow futures
    // all entered the verified claim. None may now; a clean
    // attributed head clause still verifies.
    let verified_text = |what_happened: &str| {
        let mut item = candidate(
            SourceKind::News,
            "Agent framework release",
            now() - TimeDelta::hours(2),
        );
        item.what_happened = what_happened.into();
        item.excerpt = String::new();
        let claims = classify::split_claims(&item).unwrap();
        claims
            .iter()
            .filter(|c| c.status == ClaimStatus::Verified)
            .map(|c| c.statement.clone())
            .collect::<Vec<_>>()
            .join(" ")
    };
    // Negated attribution never anchors.
    for text in [
        "The launch was not confirmed by the team today.",
        "The team has not announced the launch yet today.",
        "The launch was never reported by any outlet today.",
        "An unpublished report describes the secret launch.",
        "The misstated release claims the queue shipped today.",
        "The disconfirmed rumor says the founder sold shares.",
        "The unsaid plan involves selling the whole treasury.",
        "The launch was reported by nobody at the event today.",
        "The team failed to confirm the launch happened today.",
        "No outlet confirmed the launch happened today at all.",
    ] {
        assert_eq!(verified_text(text), "", "{text}");
    }
    // Clause riders do not ride on the head clause's attribution.
    for (text, rider) in [
        (
            "Fixture News reported: The framework shipped a scheduler; the founder sold his shares.",
            "sold his shares",
        ),
        (
            "Fixture News reported: The framework shipped a scheduler, and the founder sold shares.",
            "sold shares",
        ),
        (
            "Fixture News reported: The framework shipped a scheduler (the founder sold shares).",
            "sold shares",
        ),
        (
            "Fixture News reported: The framework shipped a scheduler - the founder sold shares.",
            "sold shares",
        ),
        (
            "Fixture News reported: The framework shipped a scheduler while the founder sold shares.",
            "sold shares",
        ),
        (
            "Fixture News reported: The framework shipped a scheduler whereas insiders dumped tokens.",
            "dumped tokens",
        ),
    ] {
        let verified = verified_text(text);
        assert!(verified.contains("shipped a scheduler"), "{text}: {verified}");
        assert!(!verified.contains(rider), "{text}: {verified}");
    }
    // Shall/would/scheduled/tomorrow-class futures demote.
    for text in [
        "Fixture News reported: The framework shall replace every tool.",
        "Fixture News reported: The framework would replace every tool.",
        "Fixture News reported: The launch is scheduled to happen soon.",
        "Fixture News reported: The launch happens tomorrow morning.",
        "Fixture News reported: The upcoming launch changes everything.",
        "Fixture News reported: The team is about to ship the queue.",
    ] {
        assert_eq!(verified_text(text), "", "{text}");
    }
    // Controls: clean attribution verifies, including a second
    // clause with its own attribution and a negated object (the
    // attribution itself is not negated).
    let verified = verified_text(
        "Fixture News reported: The framework shipped a scheduler. The team confirmed no outage occurred.",
    );
    assert!(verified.contains("shipped a scheduler"), "{verified}");
    assert!(verified.contains("confirmed no outage"), "{verified}");
}
