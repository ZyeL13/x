use serde_json::json;
use std::{
    process::{Command as Process, Output},
    sync::Arc,
    time::Duration,
};
use x_alpha::{
    domain::{
        draft::{AutomatedState, CurrentnessStage, ReviewChecklist, ValidationContext},
        ids::content_hash,
    },
    editorial::{
        journal::{ReceivedAttempt, RevisionRecord},
        short::{brief::ShortBrief, plan::ShortPlan, render, validate::ShortPostValidator},
    },
    providers::{CompletionResponse, FinishCategory, PrivateBytes, ResponseMetadata, TokenUsage},
    retry::Operation,
    storage::{
        repository::{self, Command},
        sqlite::Store,
    },
    telegram::{
        client::{Identity, SentMessage},
        deliver::SendEvent,
    },
};

fn invoke(project: &std::path::Path, args: &[&str]) -> Output {
    Process::new(env!("CARGO_BIN_EXE_x-alpha"))
        .arg("--project-dir")
        .arg(project)
        .args(["--env-file", "absent.fixture"])
        .args(args)
        .env_remove("COARENA_API_KEY")
        .env_remove("TELEGRAM_BOT_TOKEN")
        .env_remove("TELEGRAM_CHAT_ID")
        .output()
        .unwrap()
}
fn succeeds(project: &std::path::Path, args: &[&str]) -> String {
    let output = invoke(project, args);
    assert!(
        output.status.success(),
        "{}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
fn fixture(project: &std::path::Path) -> String {
    succeeds(project, &["init"]);
    let now = chrono::Utc::now();
    let path = project.join("state");
    let mut store = Store::open(&path, now.timestamp_millis()).unwrap();
    let raw=json!({"schema_version":1,"opportunities":[{"id":"synthetic","project":"Example","kind":"free_mint","what_is_free":"biaya mint","deadline":null,"supply":null,"costs":"gas_only","official_url":"https://example.org/","verification_url":"https://example.org/source","verified_at":now.to_rfc3339(),"verified_by":"test reviewer"}]}).to_string();
    repository::enqueue(
        &path,
        "import-fixture",
        &Command::Import { raw },
        now.timestamp_millis(),
    )
    .unwrap();
    repository::enqueue(
        &path,
        "draft-fixture",
        &Command::Draft {
            format: "short".into(),
            lane: "opportunity".into(),
            opportunity: Some("synthetic".into()),
        },
        now.timestamp_millis(),
    )
    .unwrap();
    store
        .process_commands(now.timestamp_millis(), 100, 20)
        .unwrap();
    let snapshot: i64 = store
        .read()
        .query_row("SELECT snapshot_id FROM opportunities", [], |r| r.get(0))
        .unwrap();
    let evidence = Arc::new(repository::load_snapshot(store.read(), snapshot).unwrap());
    store
        .bind_evidence(&store.job(1).unwrap(), &evidence, now.timestamp_millis())
        .unwrap();
    let brief = ShortBrief::opportunity(evidence.clone()).unwrap();
    let plan = ShortPlan {
        schema_version: 1,
        factual_frame_id: brief.frame_id().into(),
        commentary: vec!["Gue nyimak catatan ini pelan-pelan.".into()],
        emoji: None,
    };
    let copy = render::render(&plan, &brief).unwrap();
    let context = ValidationContext {
        now,
        stage: CurrentnessStage::Generation,
        active_opportunity_version: if let x_alpha::domain::evidence::EvidenceData::Opportunity(o) =
            evidence.data()
        {
            Some(o.version_hash().into())
        } else {
            None
        },
        delivered: Vec::new(),
    };
    let report = ShortPostValidator::validate(&plan, &copy, &brief, &context);
    assert!(report.passed);
    let attempt = store
        .reserve_operation(
            Some(&store.job(1).unwrap()),
            Operation::ModelPost,
            json!({}),
            now.timestamp_millis(),
            8,
            6000,
        )
        .unwrap();
    let raw = serde_json::to_string(&plan).unwrap();
    let response = CompletionResponse {
        raw_response: PrivateBytes::new(raw.as_bytes().to_vec()),
        assistant_content: raw,
        returned_model: "gpt-6-luna".into(),
        provider_request_id: None,
        finish: FinishCategory::Complete,
        usage: TokenUsage::default(),
        reported_cost_usd: None,
        estimated_cost_usd: None,
        elapsed: Duration::ZERO,
        effective_output_tokens: 4096,
        allowance_reduced: false,
        metadata: ResponseMetadata::default(),
    };
    store
        .save_candidate(
            &store.job(1).unwrap(),
            attempt,
            &ReceivedAttempt::Response(Box::new(response)),
            now.timestamp_millis(),
        )
        .unwrap();
    let job = store.job(1).unwrap();
    let record = RevisionRecord {
        job_id: "1".into(),
        expected_version: job.version as u32,
        format: "short",
        lane: brief.lane(),
        snapshot_hash: evidence.hash().into(),
        copy: copy.text.clone(),
        segments: copy.segments,
        report,
        state: AutomatedState::Validated,
        checklist: ReviewChecklist::default(),
        prompt_hash: "synthetic-prompt".into(),
        renderer_version: render::SHORT_RENDERER_VERSION,
    };
    store
        .commit_revision(&job, &record, now.timestamp_millis())
        .unwrap();
    store
        .telegram_setup(
            &Identity {
                bot_id: 99,
                destination: "synthetic-destination".into(),
            },
            now.timestamp_millis(),
        )
        .unwrap();
    for index in 0..3 {
        let at = now.timestamp_millis() + index * 1000;
        let task = store
            .reserve_send("synthetic-destination", at)
            .unwrap()
            .unwrap();
        let message = SentMessage {
            message_id: 100 + index,
            date: now.timestamp(),
            payload_hash: content_hash(task.payload.as_bytes()),
        };
        store
            .finish_send(
                &SendEvent {
                    task,
                    result: Ok(message),
                    panicked: false,
                },
                at,
            )
            .unwrap();
    }
    copy.text
}

/// W5: edit/regenerate return the draft to awaiting_delivery; review
/// actions only apply again once the new package is fully delivered
/// (awaiting_review). Complete pending sends the way the fixture does.
fn process_and_deliver(project: &std::path::Path) {
    let now = chrono::Utc::now();
    let mut store = Store::open(&project.join("state"), now.timestamp_millis()).unwrap();
    store
        .process_commands(now.timestamp_millis(), 100, 20)
        .unwrap();
    for index in 0..200 {
        let pending: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM outbox_parts WHERE state='pending'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if pending == 0 {
            break;
        }
        // Advance past send pacing instead of stopping at the first
        // not-yet-due reserve.
        let at = now.timestamp_millis() + 60_000 + index * 10_000;
        let Some(task) = store.reserve_send("synthetic-destination", at).unwrap() else {
            continue;
        };
        let message = SentMessage {
            message_id: 500 + index,
            date: now.timestamp(),
            payload_hash: content_hash(task.payload.as_bytes()),
        };
        store
            .finish_send(
                &SendEvent {
                    task,
                    result: Ok(message),
                    panicked: false,
                },
                at,
            )
            .unwrap();
    }
}

#[test]
fn review_edit_regenerate_resend_retry_and_editable_export_use_cli_inbox() {
    // W5: edit/regenerate/reject only apply while awaiting_review, so the
    // approve/replay leg runs on its own fixture draft; the main draft
    // stays in review for edit/regenerate/reject below.
    let approve_project = tempfile::tempdir().unwrap();
    fixture(approve_project.path());
    let approve_path = approve_project.path();
    succeeds(
        approve_path,
        &[
            "--request-id",
            "approve",
            "review",
            "1",
            "--revision",
            "1",
            "--ready",
        ],
    );
    succeeds(approve_path, &["run", "--once"]);
    assert!(succeeds(
        approve_path,
        &[
            "--request-id",
            "approve",
            "review",
            "1",
            "--revision",
            "1",
            "--ready"
        ]
    )
    .contains("Already applied"));
    let project = tempfile::tempdir().unwrap();
    let copy = fixture(project.path());
    let path = project.path();
    let replacement = copy.replace(
        "Gue nyimak catatan ini pelan-pelan.",
        "Gue membaca catatan ini dengan tenang.",
    );
    succeeds(path, &["edit", "1", "--text", &replacement]);
    process_and_deliver(path);
    let exported = succeeds(path, &["export", "--editable", "1"]);
    assert_eq!(exported.trim_end(), replacement);
    let invalid = copy.replace("Gue nyimak catatan ini pelan-pelan.", "Gue beli sekarang.");
    succeeds(
        path,
        &[
            "--request-id",
            "invalid-edit",
            "review",
            "1",
            "--revision",
            "2",
            "--edit",
            &invalid,
        ],
    );
    process_and_deliver(path);
    assert_eq!(
        invoke(
            path,
            &[
                "--request-id",
                "invalid-edit",
                "review",
                "1",
                "--revision",
                "2",
                "--edit",
                &invalid
            ]
        )
        .status
        .code(),
        Some(3)
    );
    let replacement = replacement.replace("membaca", "melihat");
    succeeds(
        path,
        &["review", "1", "--revision", "2", "--edit", &replacement],
    );
    process_and_deliver(path);
    succeeds(
        path,
        &[
            "--request-id",
            "stale",
            "review",
            "1",
            "--revision",
            "1",
            "--ready",
        ],
    );
    process_and_deliver(path);
    assert_eq!(
        invoke(
            path,
            &[
                "--request-id",
                "stale",
                "review",
                "1",
                "--revision",
                "1",
                "--ready"
            ]
        )
        .status
        .code(),
        Some(4)
    );
    // Regenerate before rejecting: a rejected draft is terminal and
    // regenerate must not admit a fresh provider-spend job for it
    // (N18), so the replacement is requested while still in review.
    succeeds(path, &["regenerate", "1"]);
    process_and_deliver(path);
    succeeds(
        path,
        &[
            "review",
            "1",
            "--revision",
            "4",
            "--reject",
            "--reason",
            "Revise the angle.",
        ],
    );
    succeeds(path, &["delivery", "--resend", "1"]);
    succeeds(path, &["run", "--once"]);
    let mut store =
        Store::open(&path.join("state"), chrono::Utc::now().timestamp_millis()).unwrap();
    assert_eq!(store.job(2).unwrap().stage, "evidence_ready");
    let job = store.job(2).unwrap();
    store
        .transition(
            &job,
            "input_failed",
            "synthetic terminal failure",
            job.not_before,
            chrono::Utc::now().timestamp_millis(),
        )
        .unwrap();
    drop(store);
    succeeds(path, &["retry", "2"]);
    succeeds(path, &["run", "--once"]);
    let c = rusqlite::Connection::open(path.join("state/x-alpha.sqlite3")).unwrap();
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM jobs WHERE parent_job IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        c.query_row("SELECT current_revision FROM drafts WHERE id=1", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        4
    );
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM attempts WHERE operation='model'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM human_submissions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        3
    );
    assert_eq!(
        invoke(
            path,
            &["review", "1", "--revision", "4", "--ready", "--reject"]
        )
        .status
        .code(),
        Some(2)
    );
}
