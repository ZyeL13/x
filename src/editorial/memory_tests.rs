//! Editorial-memory suite (design section 9.3).
use super::memory::{
    cultivation_counts, declared_elements, memory_summary, opening_shingle, punchline, similarity,
    warnings_for, MemoryWarningKind, SharedCopy,
};
use crate::{editorial::fixtures, storage::sqlite::Store};
use chrono::TimeDelta;

fn shared(draft_id: i64, copy: &str, plan_json: &str) -> SharedCopy {
    SharedCopy {
        draft_id,
        copy: copy.into(),
        plan_json: plan_json.into(),
        content_hash: format!("hash-{draft_id}"),
        shared_asserted_at: Some(fixtures::now() - TimeDelta::days(draft_id)),
    }
}

#[test]
fn extractors_return_expected_elements() {
    let copy = "The sect argues about the mountain. The mountain quietly leaves.";
    assert_eq!(punchline(copy), "the mountain quietly leaves");
    assert_eq!(opening_shingle(copy), "the sect argues");
    let counts = cultivation_counts("The Heavenly Dao watches the Dao and every disciple.");
    assert_eq!(counts.get("heavenly dao"), Some(&1));
    assert_eq!(counts.get("dao"), Some(&1));
    assert_eq!(counts.get("disciple"), Some(&1));
    // The standalone official-URL line is not the punchline.
    assert_eq!(
        punchline("A free mint appears.\nhttps://example.org/"),
        "a free mint appears"
    );
}

#[test]
fn declared_elements_from_persona_and_legacy_plans() {
    let plan = serde_json::json!({
        "schema_version": 1, "cycle_id": "x",
        "candidates": [
            {"candidate_id":"c1","commentary":["The mountain quietly leaves."],"metaphor":"the mountain","writing_pattern":"DeadpanObservation"},
            {"candidate_id":"c2","commentary":["Other words entirely."],"metaphor":"the river","writing_pattern":"Aphorism"}
        ],
        "verdict": {"best_candidate_id":"c2","reason":"r","rejected":[]}
    })
    .to_string();
    // The candidate whose commentary is in the copy wins over the verdict.
    let (metaphor, pattern) = declared_elements(&plan, "Noise. The mountain quietly leaves.");
    assert_eq!(metaphor.as_deref(), Some("the mountain"));
    assert_eq!(pattern.as_deref(), Some("DeadpanObservation"));
    // Legacy ShortPlan JSON has neither field.
    let legacy = serde_json::json!({
        "schema_version":1,"factual_frame_id":"BTCUSDT.price",
        "commentary":["Gue nyimak."],"emoji":null
    })
    .to_string();
    assert_eq!(declared_elements(&legacy, "Gue nyimak."), (None, None));
    assert_eq!(declared_elements("not json", "copy"), (None, None));
}

#[test]
fn repeated_wording_warns_same_topic_different_wording_does_not() {
    let window = vec![shared(
        1,
        "The mortals argue about the mountain while the mountain quietly leaves.",
        "{}",
    )];
    let repeated = warnings_for(
        "The mortals argue about the mountain while the mountain quietly leaves.",
        None,
        None,
        &window,
        0.80,
    );
    assert!(repeated
        .iter()
        .any(|w| w.kind == MemoryWarningKind::SimilarWording));
    assert!(repeated
        .iter()
        .any(|w| w.kind == MemoryWarningKind::SamePunchline));
    assert!(repeated.iter().all(|w| w.matched_draft_id == 1));

    // Same topic (the mountain), genuinely different observation/wording:
    // no warning, by construction wording is the only input.
    let different = warnings_for(
        "I meditated through the landslide and woke up owning the valley.",
        None,
        None,
        &window,
        0.80,
    );
    assert!(different.is_empty(), "{different:?}");
    assert!(similarity("the mountain quietly leaves", "the mountain quietly leaves") > 0.99);
    assert!(
        similarity(
            "the mountain quietly leaves",
            "agents deleted the staging database again"
        ) < 0.2
    );

    // Declared metaphor/pattern matches warn on their own.
    let window = vec![shared(
        2,
        "Some older post about rivers.",
        &serde_json::json!({"metaphor":"the river","writing_pattern":"Aphorism"}).to_string(),
    )];
    let warnings = warnings_for(
        "Entirely new words about servers.",
        Some("The River"),
        Some("Aphorism"),
        &window,
        0.80,
    );
    assert!(warnings
        .iter()
        .any(|w| w.kind == MemoryWarningKind::SameMetaphor));
    assert!(warnings
        .iter()
        .any(|w| w.kind == MemoryWarningKind::SamePattern));
}

#[test]
fn memory_summary_is_bounded() {
    let window: Vec<SharedCopy> = (0..15)
        .map(|i| shared(i, &format!("Post number {i} ends here."), "{}"))
        .collect();
    let summary = memory_summary(&window, 10);
    assert_eq!(summary["recent_punchlines"].as_array().unwrap().len(), 10);
}

#[test]
fn recent_shared_copies_returns_only_shared_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("state"),
        fixtures::now().timestamp_millis(),
    )
    .unwrap();
    let c = &store.connection;
    let base = fixtures::now().timestamp_millis();
    c.execute(
        "INSERT INTO source_snapshots(id,snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash) VALUES(1,'fixture',1,'normalization-v1','market','Binance','symbols=BTCUSDT',?1,'{}','{}',x'00','raw','content','normalized')",
        [base],
    )
    .unwrap();
    // 3 shared + 2 non-shared drafts, created in order.
    for (index, lifecycle) in [
        "shared_reported",
        "ready",
        "shared_reported",
        "rejected",
        "shared_reported",
    ]
    .iter()
    .enumerate()
    {
        let n = index as i64 + 1;
        let created = base + n * 60_000;
        c.execute(
            "INSERT INTO jobs(id,format,lane,stage,not_before,expires_at,created_at) VALUES(?1,'short','market','complete',?2,?2,?2)",
            rusqlite::params![n, created],
        )
        .unwrap();
        c.execute(
            "INSERT INTO attempts(id,operation,job_id,expected_version,request_hash,request_json,started_at) VALUES(?1,'model',?1,1,'hash','{}',?2)",
            rusqlite::params![n, created],
        )
        .unwrap();
        c.execute(
            "INSERT INTO drafts(id,format,lane,job_id,lifecycle,created_at,expires_at) VALUES(?1,'short','market',?1,?2,?3,?3)",
            rusqlite::params![n, lifecycle, created],
        )
        .unwrap();
        c.execute(
            "INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(?1,1,?1,1,'{}',?2,?3,'{}','p','r','1','policy',?4,'model',1,?5)",
            rusqlite::params![
                n,
                format!("{{\"metaphor\":\"metaphor-{n}\"}}"),
                format!("Copy number {n} from the mountain."),
                format!("hash-{n}"),
                created
            ],
        )
        .unwrap();
        c.execute(
            "INSERT INTO validation_reports(job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?1,'short',?1,1,1,'policy',1,'{}',?2)",
            rusqlite::params![n, created],
        )
        .unwrap();
        c.execute("UPDATE drafts SET current_revision=1 WHERE id=?1", [n])
            .unwrap();
        if *lifecycle == "shared_reported" {
            let asserted = created + 3_600_000;
            c.execute(
                "INSERT INTO review_actions(namespace,draft_id,revision,action,request_id,actor,result,at_utc) VALUES('fixture-namespace',?1,1,'shared',?2,'human',?3,?4)",
                rusqlite::params![
                    n,
                    format!("req-{n}"),
                    serde_json::json!({"status":"applied","state":"shared_reported","asserted_at":asserted,"received_at":asserted,"prior_ready":true,"historical":false}).to_string(),
                    asserted
                ],
            )
            .unwrap();
        }
    }
    let copies = store.recent_shared_copies(10).unwrap();
    assert_eq!(copies.len(), 3);
    assert_eq!(
        copies.iter().map(|c| c.draft_id).collect::<Vec<_>>(),
        vec![5, 3, 1],
        "newest first, shared only"
    );
    assert_eq!(copies[0].copy, "Copy number 5 from the mountain.");
    assert!(copies[0].plan_json.contains("metaphor-5"));
    assert_eq!(copies[0].content_hash, "hash-5");
    assert_eq!(
        copies[0].shared_asserted_at.unwrap().timestamp_millis(),
        base + 5 * 60_000 + 3_600_000
    );
    assert_eq!(store.recent_shared_copies(2).unwrap().len(), 2);
    assert!(store.recent_shared_copies(0).unwrap().is_empty());
}

#[test]
fn advisory_warnings_are_capped_and_similarity_first() {
    // Many pattern-only matches must not crowd out the genuine
    // similar-wording warning, and the total is capped.
    let candidate = "The mortals argue about the mountain while the mountain quietly leaves.";
    let mut window: Vec<SharedCopy> = (0..30)
        .map(|i| {
            shared(
                100 + i,
                &format!("Completely different shared post number {i} about scanners."),
                r#"{"candidates":[{"candidate_id":"c1","commentary":["x"],"metaphor":null,"writing_pattern":"DeadpanObservation"}],"verdict":{"best_candidate_id":"c1"}}"#,
            )
        })
        .collect();
    window.push(shared(1, candidate, "{}"));
    let warnings = warnings_for(candidate, None, Some("DeadpanObservation"), &window, 0.80);
    assert!(
        warnings.len() <= super::memory::MAX_MEMORY_WARNINGS,
        "{} warnings",
        warnings.len()
    );
    assert_eq!(warnings[0].kind, MemoryWarningKind::SimilarWording);
    assert_eq!(warnings[0].matched_draft_id, 1);
}
