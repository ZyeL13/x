//! Integration tests for the interactive bot surface: callbacks,
//! carousel, pending prompts, and slash commands against a real store.
//! Fixture IDs only; no network except loopback client-shape checks.
use super::{
    client::{Identity, TelegramClient},
    interactive::{encode_callback, BotContext, CallbackAction, Outbound, PENDING_INPUT_TTL_MS},
    review::medium_tests::ready_store,
};
use crate::{
    clock::TestClock,
    config::{Settings, TelegramSecrets, DEFAULT_SETTINGS},
    editorial::{
        fixtures,
        persona::{
            plan::{Candidate, PersonaPlan, Scores, Verdict, WritingPattern},
            render,
        },
    },
    research::brief::{
        Category, Claim, ContradictionNote, ResearchBrief, Saturation, SourceKind,
        VerificationMethod,
    },
    storage::sqlite::Store,
};
use chrono::TimeDelta;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    sync::Arc,
};

fn now() -> i64 {
    fixtures::now().timestamp_millis()
}
fn ctx() -> BotContext {
    BotContext {
        provider_name: "inferway".into(),
        provider_model: "fixture-model".into(),
        provider_available: true,
        metadata_ready: true,
        daily_token_cap: 100_000,
        daily_attempt_cap: 8,
        job_cap: 100,
        draft_cap: 20,
    }
}
fn namespace(store: &Store) -> String {
    store
        .read()
        .query_row("SELECT review_namespace FROM service_state", [], |r| {
            r.get(0)
        })
        .unwrap()
}
fn lifecycle(store: &Store, draft: i64) -> String {
    store
        .read()
        .query_row("SELECT lifecycle FROM drafts WHERE id=?1", [draft], |r| {
            r.get(0)
        })
        .unwrap()
}
fn scalar(store: &Store, query: &str) -> i64 {
    store.read().query_row(query, [], |r| r.get(0)).unwrap()
}

/// Legacy draft 1 from the shared fixture, with its package marked
/// delivered and controls message id 102, ready for button taps.
fn awaiting_legacy() -> (tempfile::TempDir, Store) {
    let (root, mut store, _clock) = ready_store();
    store
        .telegram_setup(
            &Identity {
                bot_id: 99,
                destination: "fixture-destination".into(),
            },
            now(),
        )
        .unwrap();
    let c = store.read();
    c.execute("UPDATE outbox_deliveries SET state='delivered'", [])
        .unwrap();
    c.execute(
        "UPDATE outbox_parts SET state='sent',telegram_message_id=100+sequence",
        [],
    )
    .unwrap();
    c.execute(
        "UPDATE drafts SET lifecycle='awaiting_review' WHERE id=1",
        [],
    )
    .unwrap();
    (root, store)
}

fn brief() -> ResearchBrief {
    let at = fixtures::now();
    ResearchBrief {
        brief_id: "brief-1".into(),
        cycle_id: "cycle-fixture".into(),
        created_at_utc: at,
        topic: "Fixture topic".into(),
        category_hint: Some(Category::B),
        source_kind: SourceKind::News,
        source_url: Some("https://example.org/fixture".into()),
        source_name: "Fixture News".into(),
        source_published_at: Some(at - TimeDelta::hours(2)),
        source_fetched_at: at,
        observed_at: None,
        verification_method: VerificationMethod::Fetched,
        attested_by: None,
        what_happened: "A fixture thing happened.".into(),
        why_it_matters: "It matters for the fixture.".into(),
        contradiction: ContradictionNote::none(),
        facts: Vec::new(),
        claims: vec![Claim::speculation("A fixture claim.")],
        saturation: Saturation::fresh(),
        freshness_deadline: at + TimeDelta::hours(24),
        research_rules_version: "fixture".into(),
        frame_ids: Vec::new(),
        official_url: None,
        opportunity_id: None,
        opportunity_version_hash: None,
        snapshot_hash: None,
        market_close_at: None,
        market_snapshot: None,
    }
}

fn candidate(id: &str, category: Category, commentary: &str, context: i32) -> Candidate {
    Candidate {
        candidate_id: id.into(),
        brief_id: "brief-1".into(),
        category,
        factual_frame_id: None,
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

/// Persona draft 900 with three candidates (c1 current/verdict),
/// delivered package, controls message id 502.
fn awaiting_persona() -> (tempfile::TempDir, Store) {
    let (root, store) = awaiting_legacy();
    let brief = brief();
    let candidates = vec![
        candidate(
            "c1",
            Category::B,
            "The mortals argue about the mountain while the mountain quietly leaves.",
            8,
        ),
        candidate(
            "c2",
            Category::B,
            "A disciple asked for certainty, so I handed him a chair.",
            8,
        ),
        candidate(
            "c3",
            Category::A,
            "The Dao does not hurry, and neither do I.",
            7,
        ),
    ];
    let plan = PersonaPlan {
        schema_version: 1,
        cycle_id: "cycle-fixture".into(),
        candidates: candidates.clone(),
        verdict: Verdict {
            best_candidate_id: "c1".into(),
            reason: "The punchline is dry.".into(),
            rejected: Vec::new(),
        },
    };
    let copy = render::render(&candidates[0], &brief).unwrap().text;
    let snapshot: i64 = store
        .read()
        .query_row(
            "SELECT snapshot_id FROM short_revisions WHERE draft_id=1 AND revision=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let context = json!({
        "schema_version": 1,
        "kind": "research_cycle",
        "cycle_id": "cycle-fixture",
        "briefs": [serde_json::to_value(&brief).unwrap()],
    });
    let at = now();
    let c = store.read();
    c.execute(
        "INSERT INTO jobs(id,format,lane,stage,not_before,expires_at,created_at,context_json) VALUES(900,'short','market','complete',?1,?2,?1,?3)",
        rusqlite::params![at, at + 86_400_000, context.to_string()],
    )
    .unwrap();
    c.execute(
        "INSERT INTO attempts(id,operation,job_id,expected_version,request_hash,request_json,started_at) VALUES(900,'model',900,1,'hash','{}',?1)",
        [at],
    )
    .unwrap();
    c.execute(
        "INSERT INTO drafts(id,format,lane,job_id,lifecycle,created_at,expires_at) VALUES(900,'short','market',900,'awaiting_review',?1,?2)",
        rusqlite::params![at, at + 86_400_000],
    )
    .unwrap();
    c.execute(
        "INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(900,1,900,?1,'{}',?2,?3,'{}','p','persona-renderer-v1','1','policy','persona-hash','model',1,?4)",
        rusqlite::params![
            snapshot,
            serde_json::to_value(&plan).unwrap().to_string(),
            copy,
            at
        ],
    )
    .unwrap();
    c.execute(
        "INSERT INTO validation_reports(job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(900,900,'short',900,1,1,'policy',1,'{}',?1)",
        [at],
    )
    .unwrap();
    c.execute("UPDATE drafts SET current_revision=1 WHERE id=900", [])
        .unwrap();
    c.execute(
        "INSERT INTO outbox_deliveries(id,draft_id,revision,package_purpose,package_hash,destination_fingerprint,state,expires_at) VALUES(900,900,1,'review','hash','fixture-destination','delivered',?1)",
        [at + 86_400_000],
    )
    .unwrap();
    for (sequence, purpose, message_id) in [
        (0, "review_card", 500),
        (1, "copy", 501),
        (2, "controls", 502),
    ] {
        c.execute(
            "INSERT INTO outbox_parts(delivery_id,sequence,purpose,payload,payload_hash,state,not_before,telegram_message_id) VALUES(900,?1,?2,'fixture payload','hash','sent',?3,?4)",
            rusqlite::params![sequence, purpose, at, message_id],
        )
        .unwrap();
    }
    (root, store)
}

fn insert(store: &Store, update: Value) {
    store
        .read()
        .execute(
            "INSERT INTO telegram_inbox(bot_id,update_id,raw,received_at) VALUES(99,?1,?2,?3)",
            rusqlite::params![
                update["update_id"].as_i64().unwrap(),
                serde_json::to_vec(&update).unwrap(),
                now()
            ],
        )
        .unwrap();
}

fn tap(
    store: &mut Store,
    update_id: i64,
    data: String,
    message_id: i64,
    user: i64,
    chat: i64,
) -> Vec<Outbound> {
    insert(
        store,
        json!({"update_id": update_id, "callback_query": {
            "id": format!("cb-{update_id}"),
            "from": {"id": user, "is_bot": false},
            "message": {"message_id": message_id, "chat": {"id": chat, "type": "private"}},
            "data": data,
        }}),
    );
    process(store, now())
}

fn tap_ok(
    store: &mut Store,
    update_id: i64,
    action: CallbackAction,
    index: usize,
    draft: i64,
    revision: u32,
    message_id: i64,
) -> Vec<Outbound> {
    let data = encode_callback(&namespace(store), draft, revision, action, index);
    insert(
        store,
        json!({"update_id": update_id, "callback_query": {
            "id": format!("cb-{update_id}"),
            "from": {"id": 12345, "is_bot": false},
            "message": {"message_id": message_id, "chat": {"id": 12345, "type": "private"}},
            "data": data,
        }}),
    );
    process(store, now())
}

fn message(store: &mut Store, update_id: i64, text: &str, at: i64) -> Vec<Outbound> {
    insert(
        store,
        json!({"update_id": update_id, "message": {
            "from": {"id": 12345, "is_bot": false},
            "chat": {"id": 12345, "type": "private"},
            "text": text,
        }}),
    );
    process(store, at)
}

fn process(store: &mut Store, at: i64) -> Vec<Outbound> {
    process_ctx(store, at, &ctx())
}
fn process_ctx(store: &mut Store, at: i64, ctx: &BotContext) -> Vec<Outbound> {
    store
        .process_telegram_ctx(Some(12345), Some(12345), at, ctx)
        .unwrap()
        .outbound
}

fn answers(outbound: &[Outbound]) -> Vec<Option<String>> {
    outbound
        .iter()
        .filter_map(|item| match item {
            Outbound::Answer { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}
fn replies(outbound: &[Outbound]) -> Vec<String> {
    outbound
        .iter()
        .filter_map(|item| match item {
            Outbound::Reply { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}
fn edit_texts(outbound: &[Outbound]) -> Vec<(i64, String, Option<Value>)> {
    outbound
        .iter()
        .filter_map(|item| match item {
            Outbound::EditText {
                message_id,
                text,
                markup,
            } => Some((*message_id, text.clone(), markup.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn callback_approve_applies_once_and_stale_or_unauthorized_taps_fail_closed() {
    let (_root, mut store) = awaiting_legacy();
    // Malformed data: answered with a toast, nothing changes.
    let outbound = tap(&mut store, 1, "approve".into(), 102, 12345, 12345);
    assert_eq!(answers(&outbound).len(), 1);
    assert_eq!(lifecycle(&store, 1), "awaiting_review");
    // Unauthorized user and wrong chat: silent answer, no state leak.
    let data = encode_callback(&namespace(&store), 1, 1, CallbackAction::Approve, 0);
    let outbound = tap(&mut store, 2, data.clone(), 102, 777, 777);
    assert_eq!(answers(&outbound), vec![None]);
    assert_eq!(lifecycle(&store, 1), "awaiting_review");
    // Wrong namespace (old installation) and wrong card message.
    let old = encode_callback("0000000000000000", 1, 1, CallbackAction::Approve, 0);
    let outbound = tap(&mut store, 3, old, 102, 12345, 12345);
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("previous installation"));
    let outbound = tap(&mut store, 4, data, 999, 12345, 12345);
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("not confirmed"));
    assert_eq!(lifecycle(&store, 1), "awaiting_review");
    // The real tap approves and strips the buttons in place.
    let outbound = tap_ok(&mut store, 5, CallbackAction::Approve, 0, 1, 1, 102);
    assert_eq!(lifecycle(&store, 1), "ready");
    let edits = edit_texts(&outbound);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].0, 102);
    assert!(edits[0].1.contains("Ready: human checklist asserted"));
    assert_eq!(edits[0].2.as_ref().unwrap()["inline_keyboard"], json!([]));
    // Double-tap: fail-closed toast, exactly one approve transition.
    let outbound = tap_ok(&mut store, 6, CallbackAction::Approve, 0, 1, 1, 102);
    assert!(answers(&outbound)[0].as_deref().unwrap().contains("ready"));
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM review_actions WHERE action='approve'"
        ),
        1
    );
    assert_eq!(lifecycle(&store, 1), "ready");
}

fn tap_at(
    store: &mut Store,
    update_id: i64,
    action: CallbackAction,
    draft: i64,
    revision: u32,
    message_id: i64,
    at: i64,
) -> Vec<Outbound> {
    let data = encode_callback(&namespace(store), draft, revision, action, 0);
    insert(
        store,
        json!({"update_id": update_id, "callback_query": {
            "id": format!("cb-{update_id}"),
            "from": {"id": 12345, "is_bot": false},
            "message": {"message_id": message_id, "chat": {"id": 12345, "type": "private"}},
            "data": data,
        }}),
    );
    process(store, at)
}

#[test]
fn review_window_four_hours_from_delivery_boundary() {
    const HOUR: i64 = 3_600_000;
    // Commentary draft: the cycle anchor's market age must not kill it
    // at the old ~2h window; sweep at 2h30m and 3h59m keeps it, the
    // approve button still works at 3h59m.
    let (_root, mut store) = awaiting_persona();
    crate::app::recovery::reevaluate(&mut store, now() + 2 * HOUR + 30 * 60_000).unwrap();
    assert_eq!(lifecycle(&store, 900), "awaiting_review");
    let outbound = message(&mut store, 1, "/queue", now() + 3 * HOUR);
    assert!(
        replies(&outbound)[0].contains("expires in 1h00m"),
        "{:?}",
        replies(&outbound)
    );
    crate::app::recovery::reevaluate(&mut store, now() + 4 * HOUR - 60_000).unwrap();
    assert_eq!(lifecycle(&store, 900), "awaiting_review");
    tap_at(
        &mut store,
        2,
        CallbackAction::Approve,
        900,
        1,
        502,
        now() + 4 * HOUR - 60_000,
    );
    assert_eq!(lifecycle(&store, 900), "ready");

    // At exactly delivery + 4h the button fails closed and strips,
    // even before the sweep runs; the sweep then expires the draft
    // and stale_controls reports the card for button removal.
    let (_root, mut store) = awaiting_persona();
    let outbound = tap_at(
        &mut store,
        1,
        CallbackAction::Approve,
        900,
        1,
        502,
        now() + 4 * HOUR,
    );
    assert_eq!(lifecycle(&store, 900), "awaiting_review");
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("Review window expired"));
    assert!(outbound.iter().any(|item| matches!(
        item,
        Outbound::EditMarkup {
            message_id: 502,
            ..
        }
    )));
    crate::app::recovery::reevaluate(&mut store, now() + 4 * HOUR).unwrap();
    assert_eq!(lifecycle(&store, 900), "expired");
    assert!(super::interactive::stale_controls(store.read(), 50)
        .unwrap()
        .iter()
        .any(|(draft, revision, message)| *draft == 900 && *revision == 1 && *message == 502));
}

#[test]
fn reject_prompt_cancel_then_reason_and_regenerate_double_tap() {
    let (_root, mut store) = awaiting_legacy();
    // Regenerate twice via button: one fresh job, second tap replays.
    let jobs_before = scalar(&store, "SELECT count(*) FROM jobs");
    tap_ok(&mut store, 1, CallbackAction::Regenerate, 0, 1, 1, 102);
    let outbound = tap_ok(&mut store, 2, CallbackAction::Regenerate, 0, 1, 1, 102);
    assert_eq!(scalar(&store, "SELECT count(*) FROM jobs"), jobs_before + 1);
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("Already done"));
    assert_eq!(lifecycle(&store, 1), "awaiting_review");
    // Reject prompt, then /cancel: still awaiting, prompt cleared.
    let outbound = tap_ok(&mut store, 3, CallbackAction::Reject, 0, 1, 1, 102);
    let prompt = replies(&outbound);
    assert_eq!(prompt.len(), 1);
    assert!(prompt[0].contains("send the reason"));
    let outbound = message(&mut store, 4, "/cancel", now());
    assert!(replies(&outbound)[0].contains("cancelled"));
    assert_eq!(lifecycle(&store, 1), "awaiting_review");
    // Reject again and send the reason: rejected, buttons stripped.
    tap_ok(&mut store, 5, CallbackAction::Reject, 0, 1, 1, 102);
    let outbound = message(&mut store, 6, "Sudah tidak relevan", now());
    assert_eq!(lifecycle(&store, 1), "rejected");
    assert!(replies(&outbound)[0].contains("Rejected"));
    assert_eq!(edit_texts(&outbound)[0].0, 102);
    // A late edit tap on the closed draft fails closed.
    let outbound = tap_ok(&mut store, 7, CallbackAction::Edit, 0, 1, 1, 102);
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("rejected"));
    assert_eq!(lifecycle(&store, 1), "rejected");
}

#[test]
fn edit_flow_validation_failure_command_escape_and_expiry() {
    let (_root, mut store) = awaiting_persona();
    // Invalid replacement: draft stays awaiting, prompt stays open.
    tap_ok(&mut store, 1, CallbackAction::Edit, 0, 900, 1, 502);
    let outbound = message(
        &mut store,
        2,
        "BTC will moonshot 100x tomorrow, guaranteed profit for everyone.",
        now(),
    );
    assert_eq!(lifecycle(&store, 900), "awaiting_review");
    assert!(replies(&outbound)[0].contains("still awaiting review"));
    // Corrected text applies as a new revision.
    let outbound = message(
        &mut store,
        3,
        "A disciple asked for certainty, so I handed him a chair and left.",
        now(),
    );
    let current: u32 = store
        .read()
        .query_row(
            "SELECT current_revision FROM drafts WHERE id=900",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        current,
        3,
        "failed edit took revision 2; replies: {:?}",
        replies(&outbound)
    );
    assert!(replies(&outbound)[0].contains("revision 3"));
    // Prompt on the new revision, escaped by a command instead of text.
    // (New package controls are not sent in this fixture, so seed the
    // pending prompt through the stored state the button would write.)
    let mut state = super::deliver::state(store.read()).unwrap();
    state.pending_input = Some(super::interactive::PendingInput {
        kind: "edit".into(),
        draft: 900,
        revision: 3,
        namespace: namespace(&store),
        expires_at: now() + PENDING_INPUT_TTL_MS,
    });
    store
        .write(now(), "test_pending", None, json!({}), |tx| {
            super::deliver::save_state(tx, &state)
        })
        .unwrap();
    let outbound = message(&mut store, 4, "/queue", now());
    assert!(replies(&outbound)[0].contains("prompt cancelled"));
    assert!(super::deliver::state(store.read())
        .unwrap()
        .pending_input
        .is_none());
    // Expired prompt: plain text is not consumed as an edit.
    let mut state = super::deliver::state(store.read()).unwrap();
    state.pending_input = Some(super::interactive::PendingInput {
        kind: "edit".into(),
        draft: 900,
        revision: 3,
        namespace: namespace(&store),
        expires_at: now() + 1000,
    });
    store
        .write(now(), "test_pending", None, json!({}), |tx| {
            super::deliver::save_state(tx, &state)
        })
        .unwrap();
    let outbound = message(
        &mut store,
        5,
        "The Dao does not hurry, and neither do I.",
        now() + PENDING_INPUT_TTL_MS + 2000,
    );
    assert!(replies(&outbound)[0].contains("expired"));
    let current: u32 = store
        .read()
        .query_row(
            "SELECT current_revision FROM drafts WHERE id=900",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(current, 3);
}

#[test]
fn carousel_view_promote_bounds_and_stale_revision() {
    let (_root, mut store) = awaiting_persona();
    // View alternate c2: text + scores shown, Promote offered, no change.
    let outbound = tap_ok(&mut store, 1, CallbackAction::View, 1, 900, 1, 502);
    let edits = edit_texts(&outbound);
    assert_eq!(edits.len(), 1);
    assert!(edits[0].1.contains("Candidate 2/3 (c2)"));
    assert!(edits[0].1.contains("handed him a chair"));
    assert!(edits[0].1.contains("alternate, viewing only"));
    let keyboard = edits[0].2.as_ref().unwrap();
    assert_eq!(keyboard["inline_keyboard"][0][0]["text"], "Promote c2");
    assert_eq!(keyboard["inline_keyboard"][2][1]["text"], "2/3 · c2");
    assert_eq!(lifecycle(&store, 900), "awaiting_review");
    // Out-of-range index fails closed.
    let outbound = tap_ok(&mut store, 2, CallbackAction::View, 99, 900, 1, 502);
    assert!(edit_texts(&outbound).is_empty());
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("no longer exists"));
    // Promoting the current candidate is a no-op toast.
    let outbound = tap_ok(&mut store, 3, CallbackAction::Promote, 0, 900, 1, 502);
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("already the current copy"));
    // Promote c2 through the existing promotion machinery.
    let outbound = tap_ok(&mut store, 4, CallbackAction::Promote, 1, 900, 1, 502);
    let (current, copy): (u32, String) = store
        .read()
        .query_row(
            "SELECT d.current_revision,r.copy FROM drafts d JOIN short_revisions r ON r.draft_id=d.id AND r.revision=d.current_revision WHERE d.id=900",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(current, 2, "answers: {:?}", answers(&outbound));
    assert!(copy.contains("handed him a chair"));
    assert!(edit_texts(&outbound)[0].1.contains("promoted"));
    // Old-revision tap: conflict toast plus button removal.
    let outbound = tap_ok(&mut store, 5, CallbackAction::View, 0, 900, 1, 502);
    assert!(answers(&outbound)[0]
        .as_deref()
        .unwrap()
        .contains("newer revision"));
    assert!(outbound.iter().any(|item| matches!(
        item,
        Outbound::EditMarkup {
            message_id: 502,
            ..
        }
    )));
}

#[test]
fn commands_status_queue_and_cycle_gates() {
    let (_root, mut store) = awaiting_legacy();
    let outbound = message(&mut store, 1, "/status", now());
    let status = replies(&outbound)[0].clone();
    assert!(
        status.contains("inferway (fixture-model) ready"),
        "{status}"
    );
    assert!(status.contains("0/100000 counted tokens"), "{status}");
    assert!(status.contains("1 draft(s) awaiting review"), "{status}");
    assert!(status.contains("Next scheduled cycle:"), "{status}");
    let outbound = message(&mut store, 2, "/queue", now());
    assert!(replies(&outbound)[0].contains("Draft 1 revision 1"));
    // Readiness blocks /cycle with a plain reason; nothing admitted.
    let mut not_ready = ctx();
    not_ready.metadata_ready = false;
    insert(
        &store,
        json!({"update_id": 3, "message": {
            "from": {"id": 12345, "is_bot": false},
            "chat": {"id": 12345, "type": "private"},
            "text": "/cycle",
        }}),
    );
    let outbound = process_ctx(&mut store, now(), &not_ready);
    assert!(replies(&outbound)[0].contains("readiness"));
    assert_eq!(
        scalar(
            &store,
            "SELECT count(*) FROM jobs WHERE json_extract(context_json,'$.kind')='research_cycle'"
        ),
        0
    );
    // Ready: one cycle admitted; a second is blocked as already active.
    let outbound = message(&mut store, 4, "/cycle", now());
    assert!(
        replies(&outbound)[0].contains("Cycle queued"),
        "{:?}",
        replies(&outbound)
    );
    let outbound = message(&mut store, 5, "/cycle", now());
    assert!(replies(&outbound)[0].contains("already queued"));
    // Unauthorized command: ignored, no reply at all.
    insert(
        &store,
        json!({"update_id": 6, "message": {
            "from": {"id": 777, "is_bot": false},
            "chat": {"id": 777, "type": "private"},
            "text": "/status",
        }}),
    );
    let outbound = process(&mut store, now());
    assert!(outbound.is_empty());
}

#[test]
fn cycle_budget_block_is_plain() {
    let (_root, mut store) = awaiting_legacy();
    let mut broke = ctx();
    broke.daily_attempt_cap = 0;
    insert(
        &store,
        json!({"update_id": 1, "message": {
            "from": {"id": 12345, "is_bot": false},
            "chat": {"id": 12345, "type": "private"},
            "text": "/cycle",
        }}),
    );
    let outbound = process_ctx(&mut store, now(), &broke);
    assert!(
        replies(&outbound)[0].contains("budget"),
        "{:?}",
        replies(&outbound)
    );
}

#[test]
fn text_reply_still_anchors_after_controls_text_was_edited() {
    let (_root, mut store) = awaiting_legacy();
    // Reply to the controls message after a carousel/final edit changed
    // its text: anchor falls back to the confirmed message ID.
    let edited = format!(
        "Review {} draft 1 revision 1 part 1/1\nCandidate view text.",
        namespace(&store)
    );
    insert(
        &store,
        json!({"update_id": 1, "message": {
            "from": {"id": 12345, "is_bot": false},
            "chat": {"id": 12345, "type": "private"},
            "text": "approve",
            "reply_to_message": {
                "from": {"id": 99, "is_bot": true},
                "message_id": 102,
                "text": edited,
            },
        }}),
    );
    process(&mut store, now());
    assert_eq!(lifecycle(&store, 1), "ready");
}

#[test]
fn reserve_send_derives_controls_keyboard_only() {
    let (_root, mut store, _clock) = ready_store();
    store
        .telegram_setup(
            &Identity {
                bot_id: 99,
                destination: "fixture-destination".into(),
            },
            now(),
        )
        .unwrap();
    // Copy part pending, everything before it sent: no keyboard.
    store
        .read()
        .execute(
            "UPDATE outbox_parts SET state='sent',telegram_message_id=100+sequence WHERE sequence=0",
            [],
        )
        .unwrap();
    let task = store
        .reserve_send("fixture-destination", now())
        .unwrap()
        .unwrap();
    assert!(task.markup.is_none());
    store
        .finish_send(
            &super::deliver::SendEvent {
                task,
                result: Ok(super::client::SentMessage {
                    message_id: 101,
                    date: now() / 1000,
                    payload_hash: "fixture".into(),
                }),
                panicked: false,
            },
            now(),
        )
        .unwrap();
    // Controls part: keyboard with approve/reject/edit/regenerate.
    let task = store
        .reserve_send("fixture-destination", now() + 2000)
        .unwrap()
        .unwrap();
    let markup = task.markup.expect("controls carry a keyboard");
    let rows = markup["inline_keyboard"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0]["text"], "Approve (Siap disalin)");
    assert_eq!(rows[1][1]["text"], "Regenerate");
    for row in rows {
        for button in row.as_array().unwrap() {
            let data = button["callback_data"].as_str().unwrap();
            assert!(data.len() <= 64);
            assert!(super::interactive::decode_callback(data).is_some());
        }
    }
}

#[test]
fn client_sends_markup_answers_and_polls_callbacks() {
    // Loopback Bot API capturing request shapes.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = captured.clone();
    let handle = std::thread::spawn(move || {
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap().to_owned();
            let mut length = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("content-length:") {
                    length = line
                        .split_once(':')
                        .unwrap()
                        .1
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                }
            }
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            sink.lock().unwrap().push((path.clone(), body.clone()));
            let result = if path.ends_with("answerCallbackQuery")
                || path.ends_with("editMessageReplyMarkup")
            {
                json!(true)
            } else if path.ends_with("getUpdates") {
                json!([])
            } else {
                json!({"message_id": 42, "date": 1796637600_i64, "chat": {"id": 12345}, "text": body["text"]})
            };
            let raw = json!({"ok": true, "result": result}).to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{raw}",
                raw.len()
            )
            .unwrap();
        }
    });
    let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
    let secrets = TelegramSecrets {
        token: crate::config::SecretString::new("TEST_TOKEN".into()).unwrap(),
        chat: 12345,
    };
    let clock = Arc::new(TestClock::new(fixtures::now()));
    let client = TelegramClient::loopback(&settings, secrets, clock, base);
    let markup = super::interactive::review_keyboard("0123456789abcdef", 1, 1, None);
    client.send_with_markup("card", Some(&markup)).unwrap();
    client
        .edit_reply_markup(42, &super::interactive::empty_keyboard())
        .unwrap();
    client.answer_callback("cb-1", Some("Done")).unwrap();
    client.poll(None, true).unwrap();
    handle.join().unwrap();
    let requests = captured.lock().unwrap();
    assert!(requests[0].0.ends_with("sendMessage"));
    assert_eq!(requests[0].1["reply_markup"], markup);
    assert!(requests[1].0.ends_with("editMessageReplyMarkup"));
    assert_eq!(requests[1].1["reply_markup"]["inline_keyboard"], json!([]));
    assert!(requests[2].0.ends_with("answerCallbackQuery"));
    assert_eq!(requests[2].1["callback_query_id"], "cb-1");
    assert_eq!(requests[2].1["text"], "Done");
    assert_eq!(
        requests[3].1["allowed_updates"],
        json!(["message", "callback_query"])
    );
}
