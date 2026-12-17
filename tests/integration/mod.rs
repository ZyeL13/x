//! Offline integration scenarios for the implemented phases.

mod telegram_cli;

use std::process::Command;

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_x-alpha"))
}

#[test]
fn init_is_idempotent_and_once_processes_without_recurring_slots() {
    let directory = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let output = binary()
            .arg("--project-dir")
            .arg(directory.path())
            .arg("init")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(!directory.path().join(".env").exists());
    let output = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .args(["run", "--once"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let connection =
        rusqlite::Connection::open(directory.path().join("state/x-alpha.sqlite3")).unwrap();
    let ids: (String, String, i64) = connection
        .query_row(
            "SELECT installation_id, review_namespace, schema_version FROM service_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((ids.0.len(), ids.1.len(), ids.2), (32, 16, 4));
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM schedule_slots", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn all_commands_expose_help_and_review_is_durably_admitted() {
    for command in [
        "init",
        "doctor",
        "run",
        "draft",
        "opportunities",
        "queue",
        "show",
        "edit",
        "regenerate",
        "review",
        "delivery",
        "retry",
        "metrics",
        "audit",
        "export",
        "backup",
        "restore",
        "generation",
        "schedule",
    ] {
        let output = binary().args([command, "--help"]).output().unwrap();
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let directory = tempfile::tempdir().unwrap();
    assert!(binary()
        .arg("--project-dir")
        .arg(directory.path())
        .arg("init")
        .output()
        .unwrap()
        .status
        .success());
    let output = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .args(["review", "1", "--revision", "1", "--ready"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("pending"));
    let connection =
        rusqlite::Connection::open(directory.path().join("state/x-alpha.sqlite3")).unwrap();
    assert_eq!(connection.query_row("SELECT count(*) FROM command_inbox WHERE command_type='review' AND status='pending'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn offline_doctor_reports_blockers_and_redacts_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let initialized = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .arg("init")
        .output()
        .unwrap();
    assert!(initialized.status.success());
    let output = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .args(["--env-file", "absent.fixture", "doctor"])
        .env("COARENA_API_KEY", "coarena-key-sentinel")
        .env("TELEGRAM_BOT_TOKEN", "bot-token-sentinel")
        .env("TELEGRAM_CHAT_ID", "987654321")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.contains("Settings: valid"));
    assert!(stdout.contains("credentials: configured"));
    assert!(stdout.contains("quota unverified"));
    assert!(stdout.contains("Generation: paused"));
    assert!(stderr.contains("NOT_READY"));
    let logs = format!(
        "{} {stdout} {stderr}",
        String::from_utf8(initialized.stderr).unwrap()
    );
    for sentinel in ["coarena-key-sentinel", "bot-token-sentinel", "987654321"] {
        assert!(!logs.contains(sentinel));
    }
    assert!(!directory.path().join(".env").exists());
}

#[test]
fn offline_doctor_reports_inferway_local_budget_honestly() {
    let directory = tempfile::tempdir().unwrap();
    assert!(binary()
        .arg("--project-dir")
        .arg(directory.path())
        .arg("init")
        .output()
        .unwrap()
        .status
        .success());
    // Flip the initialized settings to Inferway, as the deploy step will.
    let settings_path = directory.path().join("config/settings.json");
    let mut settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
    settings["provider"]["name"] = serde_json::json!("inferway");
    settings["provider"]["model"] = serde_json::json!("qwen/qwen4-35b-a3b-uncensored");
    std::fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();
    let output = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .args(["--env-file", "absent.fixture", "doctor"])
        .env("INFERWAY_API_KEY", "inferway-key-sentinel")
        .env("TELEGRAM_BOT_TOKEN", "bot-token-sentinel")
        .env("TELEGRAM_CHAT_ID", "987654321")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stdout.contains("Inferway qwen/qwen4-35b-a3b-uncensored"),
        "{stdout}"
    );
    assert!(stdout.contains("credentials: configured"), "{stdout}");
    assert!(
        stdout.contains("local token budget: 0 counted today (WIB) of 100000 cap"),
        "{stdout}"
    );
    assert!(stdout.contains("not API-provable"), "{stdout}");
    // Doctor must never claim provider-verified quota for Inferway.
    assert!(!stdout.contains("quota checks passed"), "{stdout}");
    assert!(stderr.contains("NOT_READY"));
    for sentinel in ["inferway-key-sentinel", "bot-token-sentinel", "987654321"] {
        assert!(!stdout.contains(sentinel));
        assert!(!stderr.contains(sentinel));
    }
}

#[test]
fn state_lock_prevents_a_second_initializer() {
    let directory = tempfile::tempdir().unwrap();
    let initialized = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .arg("init")
        .output()
        .unwrap();
    assert!(initialized.status.success());
    let _lock =
        x_alpha::storage::sqlite::StateLock::acquire(&directory.path().join("state")).unwrap();
    let output = binary()
        .arg("--project-dir")
        .arg(directory.path())
        .arg("init")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("ALREADY_RUNNING"));
}

#[test]
fn queued_cli_work_schedule_pause_backup_metrics_and_audit_use_the_real_store() {
    let directory = tempfile::tempdir().unwrap();
    let invoke = |args: &[&str]| {
        let output = binary()
            .arg("--project-dir")
            .arg(directory.path())
            .args(["--env-file", "absent.fixture"])
            .args(args)
            .env_remove("COARENA_API_KEY")
            .env_remove("TELEGRAM_BOT_TOKEN")
            .env_remove("TELEGRAM_CHAT_ID")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    invoke(&["init"]);
    for _ in 0..2 {
        invoke(&[
            "--request-id",
            "one-market-request",
            "draft",
            "--format",
            "short",
            "--lane",
            "market",
        ]);
    }
    invoke(&["generation", "pause"]);
    invoke(&[
        "schedule",
        "set",
        "manual-schedule",
        "--format",
        "article",
        "--lane",
        "market",
        "--hour",
        "9",
        "--minute",
        "15",
        "--weekdays",
        "monday,saturday",
    ]);
    assert!(invoke(&["run", "--once"]).contains("No immediately executable work"));
    assert!(invoke(&["queue"]).contains("Job 1: short/market queued"));
    assert!(invoke(&["schedule", "list"]).contains("manual-schedule"));
    assert!(invoke(&["metrics"]).contains("x_alpha_pending_jobs 1"));
    invoke(&["schedule", "disable", "manual-schedule"]);
    invoke(&["run", "--once"]);
    assert!(invoke(&["backup"]).contains("Backup verified"));
    invoke(&["audit", "export", "--file", "audit.jsonl"]);
    let connection =
        rusqlite::Connection::open(directory.path().join("state/x-alpha.sqlite3")).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM schedule_slots", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(connection
        .query_row("SELECT generation_paused FROM service_state", [], |r| r
            .get::<_, bool>(0))
        .unwrap());
    assert_eq!(
        connection
            .query_row(
                "SELECT version FROM schedules WHERE external_id='manual-schedule'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let audit = std::fs::read_to_string(directory.path().join("audit.jsonl")).unwrap();
    for line in audit.lines() {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(event["private"], true);
    }
}
