use crate::{
    domain::evidence::{EvidenceData, EvidenceSnapshot},
    editorial::fixtures::*,
    sources::{
        facts::{render_frame, ExactDecimal},
        market::MarketObservation,
    },
};
use chrono::TimeDelta;

#[test]
fn snapshots_and_fact_ledger_are_stable_across_pair_order() {
    let first = market();
    let EvidenceData::Market(observations) = first.data() else {
        unreachable!()
    };
    let mut reverse = observations.clone();
    reverse.reverse();
    let second = EvidenceSnapshot::market(
        first.id(),
        first.fetched_at(),
        first.raw().as_bytes().to_vec(),
        reverse,
    )
    .unwrap();
    assert_eq!(first.hash(), second.hash());
    assert_eq!(first.ledger(), second.ledger());
    assert_eq!(first.schema_version(), 1);
    assert_eq!(first.normalization_version(), "normalization-v1");
    assert_eq!(first.raw_hash().len(), 64);
    assert!(first.parameters().contains("BTCUSDT,ETHUSDT"));
}
#[test]
fn market_observation_rejects_inconsistent_or_missing_values() {
    let s = market();
    let EvidenceData::Market(observations) = s.data() else {
        unreachable!()
    };
    let o = &observations[0];
    for change in 0..6 {
        let mut f = o.fields().clone();
        match change {
            0 => f.last_price = ExactDecimal::parse("0").unwrap(),
            1 => f.volume = ExactDecimal::parse("-1").unwrap(),
            2 => f.quote_volume = ExactDecimal::parse("-0.1").unwrap(),
            3 => f.count = 0,
            4 => f.high_price = ExactDecimal::parse("1").unwrap(),
            _ => f.low_price = ExactDecimal::parse("99999").unwrap(),
        };
        assert!(
            MarketObservation::new(o.pair().clone(), f, o.open_time(), o.close_time()).is_err()
        );
    }
    let mut p = o.pair().clone();
    p.quote = "USD".into();
    assert!(MarketObservation::new(p, o.fields().clone(), o.open_time(), o.close_time()).is_err());
    assert!(MarketObservation::new(
        o.pair().clone(),
        o.fields().clone(),
        o.close_time(),
        o.open_time()
    )
    .is_err());
    for delta in [-600_001, 600_001] {
        assert!(MarketObservation::new(
            o.pair().clone(),
            o.fields().clone(),
            o.open_time() + TimeDelta::milliseconds(delta),
            o.close_time()
        )
        .is_err());
    }
    for delta in [-600_000, 600_000] {
        assert!(MarketObservation::new(
            o.pair().clone(),
            o.fields().clone(),
            o.open_time() + TimeDelta::milliseconds(delta),
            o.close_time()
        )
        .is_ok());
    }
    assert!(EvidenceSnapshot::market("empty", now(), vec![], vec![]).is_err());
    assert!(
        EvidenceSnapshot::market("duplicate", now(), vec![], vec![o.clone(), o.clone()]).is_err()
    );
}
#[test]
fn all_market_frames_have_golden_subject_unit_sign_and_endpoint_window() {
    let s = market();
    assert_eq!(render_frame(&s,"BTCUSDT.change").unwrap(),"Perubahan BTC/USDT di Binance -1.25% dalam jendela 24 jam dari 2026-12-06 10:00 UTC sampai 2026-12-07 10:00 UTC.");
    assert_eq!(render_frame(&s,"ETHUSDT.volume").unwrap(),"Volume ETH/USDT di Binance 12000000 USDT dalam jendela 24 jam dari 2026-12-06 10:00 UTC sampai 2026-12-07 10:00 UTC.");
    assert!(render_frame(&s, "other.price").is_none());
    for frame in s.ledger().frames.values() {
        for id in &frame.fact_ids {
            let f = &s.ledger().facts[id];
            assert!(f.permitted_frames.contains(&frame.id));
            assert!(f.evidence_url.is_some());
            assert!(!f.source_path.is_empty());
        }
    }
}
#[test]
fn opportunity_snapshot_must_match_validated_raw_file_and_explicit_unknown_facts() {
    let s = opportunity();
    let EvidenceData::Opportunity(o) = s.data() else {
        unreachable!()
    };
    let mut raw = opportunity_json();
    raw["opportunities"][0]["costs"] = serde_json::json!("fully_free");
    assert!(EvidenceSnapshot::opportunity(
        "mismatch",
        now(),
        serde_json::to_vec(&raw).unwrap(),
        o.as_ref().clone()
    )
    .is_err());
    assert!(matches!(
        s.ledger().facts["op.supply"].value,
        crate::sources::facts::FactValue::Unknown
    ));
    assert!(matches!(
        s.ledger().facts["op.deadline"].value,
        crate::sources::facts::FactValue::Unknown
    ));
    assert!(render_frame(&s, "op.note0")
        .unwrap()
        .contains("pemeriksaan kelayakan"));
}
