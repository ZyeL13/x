use super::{
    backup, migrations,
    repository::{self, Command},
    sqlite::{self, CommitFault, Store, StoreError},
};
use crate::editorial::fixtures;
use rusqlite::Connection;
use serde_json::json;

fn setup() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("state"),
        fixtures::now().timestamp_millis(),
    )
    .unwrap();
    (dir, store)
}
#[test]
fn disk_schema_settings_checksums_permissions_and_append_only() {
    let (_dir, store) = setup();
    sqlite::verify_settings(store.read()).unwrap();
    assert_eq!(
        migrations::verify(store.read()).unwrap(),
        migrations::VERSION
    );
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM schema_migrations", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        migrations::VERSION
    );
    assert!(store
        .read()
        .execute("DELETE FROM audit_events", [])
        .is_err());
    assert!(store
        .read()
        .execute("UPDATE audit_events SET actor='other'", [])
        .is_err());
    sqlite::check_mode(store.directory(), 0o700).unwrap();
    sqlite::check_mode(&store.directory().join(sqlite::DATABASE), 0o600).unwrap();
    store
        .read()
        .execute(
            "UPDATE schema_migrations SET checksum='changed' WHERE version=1",
            [],
        )
        .unwrap();
    assert!(matches!(
        migrations::verify(store.read()),
        Err(StoreError::Schema)
    ));
}
#[test]
fn newer_schema_and_missing_migration_are_rejected() {
    for mutation in [
        "PRAGMA user_version=99",
        "DELETE FROM schema_migrations WHERE version=1",
    ] {
        let (_dir, store) = setup();
        store.read().execute_batch(mutation).unwrap();
        assert!(matches!(
            migrations::verify(store.read()),
            Err(StoreError::Schema)
        ));
    }
}
#[test]
fn aliases_hold_the_same_process_lock() {
    let (_dir, store) = setup();
    assert!(matches!(
        Store::open(&store.directory().join("."), 0),
        Err(StoreError::AlreadyRunning)
    ));
    #[cfg(unix)]
    {
        let alias = store.directory().parent().unwrap().join("alias");
        std::os::unix::fs::symlink(store.directory(), &alias).unwrap();
        assert!(matches!(
            Store::open(&alias, 0),
            Err(StoreError::AlreadyRunning)
        ));
    }
}

#[test]
fn busy_writer_retries_three_local_transactions_before_stopping_dispatch() {
    let (_dir, mut store) = setup();
    let other = sqlite::writer(&store.directory().join(sqlite::DATABASE)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    // The same busy/locked path is exercised without real five-second waits or backoff sleeps.
    store
        .connection
        .busy_timeout(std::time::Duration::ZERO)
        .unwrap();
    let result = store.write(123, "test_busy", None, json!({}), |tx| {
        tx.execute("UPDATE service_state SET generation_paused=1", [])?;
        Ok(())
    });
    assert!(
        matches!(result,Err(StoreError::Sql(rusqlite::Error::SqliteFailure(e,_))) if e.code==rusqlite::ErrorCode::DatabaseBusy)
    );
    assert_eq!(store.retry_waits, vec![100, 300]);
    other.execute_batch("ROLLBACK").unwrap();
    assert!(!store
        .read()
        .query_row("SELECT generation_paused FROM service_state", [], |r| r
            .get::<_, bool>(0))
        .unwrap());
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM audit_events WHERE event_type='test_busy'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn upgrading_the_scaffold_preserves_installation_and_creates_a_verified_pre_migration_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    sqlite::private_directory(&path).unwrap();
    let c = sqlite::writer(&path.join(sqlite::DATABASE)).unwrap();
    c.execute_batch("CREATE TABLE scaffold_metadata(id INTEGER PRIMARY KEY,installation_id TEXT,review_namespace TEXT); INSERT INTO scaffold_metadata VALUES(1,'0123456789abcdef0123456789abcdef','0011223344556677');").unwrap();
    drop(c);
    let store = Store::open(&path, fixtures::now().timestamp_millis()).unwrap();
    assert_eq!(
        store
            .read()
            .query_row("SELECT installation_id FROM service_state", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "0123456789abcdef0123456789abcdef"
    );
    let file = std::fs::read_dir(path.join("backups"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "sqlite3"))
        .unwrap();
    assert_eq!(backup::verify(&file).unwrap().schema_version, 0);
}

#[test]
fn backup_retention_keeps_seven_daily_and_one_pre_migration_snapshot() {
    let (_dir, store) = setup();
    for index in 0..9 {
        backup::create(store.directory(), "daily", 1000 + index).unwrap();
    }
    for index in 0..3 {
        backup::create(store.directory(), "pre-migration", 2000 + index).unwrap();
    }
    let names: Vec<_> = std::fs::read_dir(store.directory().join("backups"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".sqlite3"))
        .collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("daily-")).count(), 7);
    assert_eq!(
        names
            .iter()
            .filter(|n| n.starts_with("pre-migration-"))
            .count(),
        1
    );
}
#[test]
fn command_inbox_duplicate_ids_and_reprocessing_have_one_effect() {
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    let command = Command::Draft {
        format: "short".into(),
        lane: "market".into(),
        opportunity: None,
    };
    for _ in 0..10 {
        assert_eq!(
            repository::enqueue(store.directory(), "same-request", &command, now).unwrap(),
            1
        );
    }
    assert_eq!(store.process_commands(now, 100, 20).unwrap(), 1);
    assert_eq!(store.process_commands(now, 100, 20).unwrap(), 0);
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn concurrent_cli_writers_with_one_request_id_create_one_domain_effect() {
    let (_dir, mut store) = setup();
    let path = store.directory().to_path_buf();
    std::thread::scope(|scope| {
        let mut writers = Vec::new();
        for _ in 0..20 {
            let path = &path;
            writers.push(scope.spawn(move || {
                for _ in 0..5 {
                    assert_eq!(
                        repository::enqueue(
                            path,
                            "concurrent-request",
                            &Command::Draft {
                                format: "short".into(),
                                lane: "market".into(),
                                opportunity: None
                            },
                            fixtures::now().timestamp_millis()
                        )
                        .unwrap(),
                        1
                    );
                }
            }));
        }
        for writer in writers {
            writer.join().unwrap();
        }
    });
    store
        .process_commands(fixtures::now().timestamp_millis(), 100, 20)
        .unwrap();
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
#[test]
fn state_audit_and_counters_are_all_or_none_across_commit_faults() {
    for fault in [CommitFault::Before, CommitFault::After] {
        let (_dir, mut store) = setup();
        store.fault = fault;
        let before: i64 = store
            .read()
            .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
            .unwrap();
        let result = store.write(123, "generation_paused", None, json!({}), |tx| {
            tx.execute("UPDATE service_state SET generation_paused=1", [])?;
            Ok(())
        });
        assert!(result.is_err());
        let committed = matches!(fault, CommitFault::After);
        assert_eq!(
            store
                .read()
                .query_row("SELECT generation_paused FROM service_state", [], |r| r
                    .get::<_, bool>(0))
                .unwrap(),
            committed
        );
        assert_eq!(
            store
                .read()
                .query_row("SELECT count(*) FROM audit_events", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            before + i64::from(committed)
        );
    }
}
#[test]
fn online_backup_and_independent_restore_preserve_history_and_rotate_namespace() {
    let (_dir, mut store) = setup();
    let directory = store.directory().to_path_buf();
    let now = fixtures::now().timestamp_millis();
    repository::enqueue(
        &directory,
        "before-backup",
        &Command::Draft {
            format: "article".into(),
            lane: "market".into(),
            opportunity: None,
        },
        now,
    )
    .unwrap();
    let receipt = store.backup(now).unwrap();
    backup::verify(&receipt.file).unwrap();
    let namespace: String = store
        .read()
        .query_row("SELECT review_namespace FROM service_state", [], |r| {
            r.get(0)
        })
        .unwrap();
    store.process_commands(now, 100, 20).unwrap();
    drop(store);
    backup::restore(&directory, &receipt.file, now + 1000).unwrap();
    let restored = Store::open(&directory, now + 1000).unwrap();
    let (rotated, paused, epoch): (String, bool, i64) = restored
        .read()
        .query_row(
            "SELECT review_namespace,generation_paused,restore_epoch FROM service_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_ne!(namespace, rotated);
    assert_eq!(rotated.len(), 16);
    assert!(paused);
    assert_eq!(epoch, 1);
    assert_eq!(
        restored
            .read()
            .query_row(
                "SELECT count(*) FROM command_inbox WHERE status='pending'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    sqlite::integrity(restored.read()).unwrap();
    let incident = std::fs::read_dir(directory.join("backups"))
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.file_type().unwrap().is_dir())
        .unwrap();
    let incident = Connection::open(incident.path().join(sqlite::DATABASE)).unwrap();
    assert_eq!(
        incident
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

// Minimal schema-valid state isolates restore decisions from provider and Telegram I/O.
fn restore_fixture(store: &mut Store, now: i64) {
    store.write(now,"restore_fixture",None,json!({}),|tx| {
        let job=repository::admit(tx,now,"short","market",None,None,None)?;
        let snapshot=repository::insert_snapshot(tx,&fixtures::opportunity())?;
        tx.execute("INSERT INTO attempts(operation,job_id,expected_version,request_hash,request_json,started_at,outcome) VALUES('model',?1,1,'fixture','{}',?2,'received')",(job,now))?;
        let attempt=tx.last_insert_rowid();
        tx.execute("INSERT INTO drafts(format,lane,job_id,lifecycle,created_at,expires_at) VALUES('short','market',?1,'working',?2,?3)",(job,now,now+1_800_000))?;
        let draft=tx.last_insert_rowid();
        tx.execute("INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(?1,1,?2,?3,'{}','{}','stored copy','{}','fixture','fixture','fixture','fixture','fixture','model',1,?4)",rusqlite::params![draft,attempt,snapshot,now])?;
        tx.execute("INSERT INTO validation_reports(job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?2,'short',?3,1,1,'fixture',1,'{}',?4)",rusqlite::params![job,attempt,draft,now])?;
        tx.execute("UPDATE drafts SET current_revision=1,lifecycle='awaiting_delivery' WHERE id=?1",[draft])?;
        tx.execute("INSERT INTO outbox_deliveries(draft_id,revision,package_purpose,package_hash,destination_fingerprint,state,expires_at) VALUES(?1,1,'review','fixture','unconfigured','pending',?2)",(draft,now+1_800_000))?;
        let delivery=tx.last_insert_rowid();
        tx.execute("INSERT INTO outbox_parts(delivery_id,sequence,purpose,payload,payload_hash,state,not_before) VALUES(?1,0,'copy','stored copy','fixture','pending',?2)",(delivery,now))?;
        Ok(())
    }).unwrap();
}

#[test]
fn d10_restore_lists_explicit_decisions_and_unpauses_only_at_zero() {
    use crate::app::recovery::{resolve_restore, restore_items, RestoreDecision};
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    restore_fixture(&mut store, now);
    let directory = store.directory().to_path_buf();
    let receipt = store.backup(now).unwrap();
    drop(store);
    backup::restore(&directory, &receipt.file, now + 1000).unwrap();
    let mut store = Store::open(&directory, now + 1000).unwrap();
    let items = restore_items(store.read()).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(
        items
            .iter()
            .map(|i| i["entity_type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["part", "delivery", "draft"]
    );
    repository::enqueue(
        &directory,
        "resume-unresolved",
        &Command::Resume,
        now + 1000,
    )
    .unwrap();
    store.process_commands(now + 1000, 100, 20).unwrap();
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT status FROM command_inbox WHERE request_id='resume-unresolved'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "rejected"
    );
    for (index, item) in items.iter().enumerate() {
        let id = item["id"].as_i64().unwrap();
        assert_eq!(
            resolve_restore(&mut store, id, RestoreDecision::ConfirmSent, now + 2000).unwrap()
                ["status"],
            "resolved"
        );
        assert_eq!(
            store
                .read()
                .query_row("SELECT generation_paused FROM service_state", [], |r| r
                    .get::<_, bool>(0))
                .unwrap(),
            index + 1 != items.len()
        );
        assert_eq!(
            resolve_restore(&mut store, id, RestoreDecision::ConfirmSent, now + 2001).unwrap()
                ["status"],
            "already_resolved"
        );
    }
    assert!(restore_items(store.read()).unwrap().is_empty());
    assert_eq!(store.read().query_row("SELECT count(*) FROM audit_events WHERE event_type='restore_resolution' AND actor='cli' AND json_extract(details,'$.data.decision')='confirm_sent'",[],|r|r.get::<_,i64>(0)).unwrap(),3);
    sqlite::integrity(store.read()).unwrap();
}

#[test]
fn d09_post_backup_command_is_reconciled_not_lost() {
    use crate::app::recovery::{resolve_restore, restore_items, RestoreDecision};
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    let directory = store.directory().to_path_buf();
    let receipt = store.backup(now).unwrap();
    let command = Command::Draft {
        format: "short".into(),
        lane: "market".into(),
        opportunity: None,
    };
    repository::enqueue(&directory, "d09-draft", &command, now + 1000).unwrap();
    repository::enqueue(&directory, "d09-pause", &Command::Pause, now + 1000).unwrap();
    drop(store);
    backup::restore(&directory, &receipt.file, now + 2000).unwrap();
    let mut store = Store::open(&directory, now + 2000).unwrap();
    let items = restore_items(store.read()).unwrap();
    let commands: Vec<&serde_json::Value> = items
        .iter()
        .filter(|i| i["entity_type"] == "command")
        .collect();
    assert_eq!(commands.len(), 2);
    let held = |item: &serde_json::Value| {
        serde_json::from_str::<serde_json::Value>(item["incident_state"].as_str().unwrap()).unwrap()
    };
    assert!(commands
        .iter()
        .all(|i| i["reason"] == "post_backup_command" && held(i)["request_id"].as_str().is_some()));
    assert_eq!(held(commands[0])["payload"]["command"]["type"], "draft");
    // Nothing was silently applied: the inbox holds no copy until reconciliation.
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM command_inbox", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    // Resume stays refused while any reconciliation item is unresolved.
    repository::enqueue(&directory, "d09-resume", &Command::Resume, now + 2000).unwrap();
    store.process_commands(now + 2000, 100, 20).unwrap();
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT status FROM command_inbox WHERE request_id='d09-resume'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "rejected"
    );
    // Requeue the draft command: it enters the inbox exactly once...
    let draft_item = commands
        .iter()
        .find(|i| held(i)["request_id"] == "d09-draft")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        resolve_restore(&mut store, draft_item, RestoreDecision::Requeue, now + 3000).unwrap()
            ["status"],
        "resolved"
    );
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM command_inbox WHERE request_id='d09-draft'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    // ...and re-issuing the same request produces no second effect.
    assert_eq!(
        repository::enqueue(&directory, "d09-draft", &command, now + 3000).unwrap(),
        store
            .read()
            .query_row(
                "SELECT id FROM command_inbox WHERE request_id='d09-draft'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap()
    );
    store.process_commands(now + 3000, 100, 20).unwrap();
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(store.process_commands(now + 3000, 100, 20).unwrap(), 0);
    // Discard the pause command: it never enters the inbox.
    let pause_item = commands
        .iter()
        .find(|i| held(i)["request_id"] == "d09-pause")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        resolve_restore(&mut store, pause_item, RestoreDecision::Discard, now + 3000).unwrap()
            ["status"],
        "resolved"
    );
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM command_inbox WHERE request_id='d09-pause'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert!(restore_items(store.read()).unwrap().is_empty());
    assert!(!store
        .read()
        .query_row("SELECT generation_paused FROM service_state", [], |r| r
            .get::<_, bool>(0))
        .unwrap());
    sqlite::integrity(store.read()).unwrap();
}

#[test]
fn d08_restore_preserves_current_day_model_usage() {
    use crate::retry::Operation;
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    let day = repository::utc(now).unwrap().format("%Y-%m-%d").to_string();
    let directory = store.directory().to_path_buf();
    let receipt = store.backup(now).unwrap();
    // Spend 3 model POSTs after the backup, all on the current UTC day.
    for _ in 0..3 {
        store
            .write(now + 100, "test_spend", None, json!({}), |tx| {
                tx.execute("INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at,utc_day,outcome) VALUES('model',1,'test','{}',?1,?2,'complete')", rusqlite::params![now + 100, day])?;
                Ok(())
            })
            .unwrap();
    }
    drop(store);
    backup::restore(&directory, &receipt.file, now + 1000).unwrap();
    let mut store = Store::open(&directory, now + 1000).unwrap();
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",
                [&day],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        3
    );
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT json_extract(details,'$.data.preserved_daily_model_attempts') FROM audit_events WHERE event_type='restore'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        3
    );
    // Resume, then spend the 5 remaining reservations of the 8-POST day; the
    // 6th further attempt is refused by the daily cap, not by spacing.
    repository::enqueue(&directory, "d08-resume", &Command::Resume, now + 1000).unwrap();
    store.process_commands(now + 1000, 100, 20).unwrap();
    for i in 0..5 {
        let time = now + 10000 + i * 10000;
        store
            .reserve_operation(None, Operation::ModelPost, json!({}), time, 8, 6000)
            .unwrap();
        drop(store);
        store = Store::open(&directory, time).unwrap();
        crate::app::recovery::reconcile(&mut store, time).unwrap();
        store
            .service_outcome(Operation::ModelPost, None, time)
            .unwrap();
    }
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",
                [&day],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        8
    );
    assert!(matches!(
        store.reserve_operation(None, Operation::ModelPost, json!({}), now + 70000, 8, 6000),
        Err(StoreError::Blocked)
    ));
    sqlite::integrity(store.read()).unwrap();
}

#[test]
fn d08_previous_day_backup_starts_at_zero() {
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    let day = repository::utc(now).unwrap().format("%Y-%m-%d").to_string();
    let directory = store.directory().to_path_buf();
    let receipt = store.backup(now).unwrap();
    // Two model POSTs spent on the backup's day, after the backup.
    for _ in 0..2 {
        store
            .write(now + 100, "test_spend", None, json!({}), |tx| {
                tx.execute("INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at,utc_day,outcome) VALUES('model',1,'test','{}',?1,?2,'complete')", rusqlite::params![now + 100, day])?;
                Ok(())
            })
            .unwrap();
    }
    drop(store);
    let tomorrow = "2026-12-08T10:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap()
        .timestamp_millis();
    backup::restore(&directory, &receipt.file, tomorrow).unwrap();
    let store = Store::open(&directory, tomorrow).unwrap();
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='model'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    sqlite::integrity(store.read()).unwrap();
}

#[test]
fn d07_export_refuses_protected_destinations() {
    use crate::domain::errors::AppError;
    let (_dir, store) = setup();
    let directory = store.directory().to_path_buf();
    let db = directory.join(sqlite::DATABASE);
    drop(store);
    let before = std::fs::read(&db).unwrap();
    let inside = directory.join("evil.txt");
    let outside = _dir.path().join("export.json");
    // Live database path: refused with the typed error (exit code 2).
    let error = super::export::write(&directory, &db, b"truncate").unwrap_err();
    assert!(matches!(error, StoreError::Input));
    assert_eq!(AppError::from(error).exit_code(), 2);
    // A new file inside the state directory: refused before creation.
    assert!(matches!(
        super::export::write(&directory, &inside, b"truncate"),
        Err(StoreError::Input)
    ));
    assert!(!inside.exists());
    // Audit export to the live database: refused before truncation too.
    assert!(matches!(
        super::export::audit(&directory, &db),
        Err(StoreError::Input)
    ));
    #[cfg(unix)]
    {
        // Symlink alias pointing at the database.
        let link = _dir.path().join("link-to-db");
        std::os::unix::fs::symlink(&db, &link).unwrap();
        assert!(matches!(
            super::export::write(&directory, &link, b"truncate"),
            Err(StoreError::Input)
        ));
        // Hard-link alias outside the state directory.
        let hard = _dir.path().join("hard-to-db");
        std::fs::hard_link(&db, &hard).unwrap();
        assert!(matches!(
            super::export::write(&directory, &hard, b"truncate"),
            Err(StoreError::Input)
        ));
    }
    // A legitimate destination outside the state dir still works.
    super::export::write(&directory, &outside, b"{\"ok\":true}").unwrap();
    assert_eq!(std::fs::read(&outside).unwrap(), b"{\"ok\":true}");
    assert_eq!(std::fs::read(&db).unwrap(), before);
}

#[test]
fn d10_resolution_and_audit_roll_back_together() {
    use crate::app::recovery::{resolve_restore, RestoreDecision};
    let (_dir, mut store) = setup();
    store.write(1000,"test_item",None,json!({}),|tx| {
        tx.execute("INSERT INTO restore_reconciliation(restore_epoch,entity_type,entity_id,reason) VALUES(1,'part',999,'post_backup_entity')",[])?;
        Ok(())
    }).unwrap();
    store.fault = CommitFault::Before;
    assert!(resolve_restore(&mut store, 1, RestoreDecision::ConfirmUnsent, 2000).is_err());
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT resolved_at FROM restore_reconciliation WHERE id=1",
                [],
                |r| r.get::<_, Option<i64>>(0)
            )
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT count(*) FROM audit_events WHERE event_type='restore_resolution'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn market_snapshot_round_trip_survives_sub_millisecond_fetched_at() {
    use crate::{
        domain::evidence::EvidenceSnapshot,
        sources::{binance, market::Pair},
    };
    use chrono::TimeDelta;
    let (_dir, mut store) = setup();
    let now = fixtures::now();
    let raw = serde_json::to_vec(&json!([{
        "symbol":"BTCUSDT","lastPrice":"97000.1200","priceChangePercent":"-1.2500",
        "volume":"200.000","quoteVolume":"12000000.0000",
        "openTime":(now - TimeDelta::hours(24)).timestamp_millis(),
        "closeTime":now.timestamp_millis(),
        "highPrice":"100000","lowPrice":"1000","openPrice":"5000","count":200
    }]))
    .unwrap();
    let pairs = vec![Pair {
        symbol: "BTCUSDT".into(),
        label: "BTC/USDT".into(),
        quote: "USDT".into(),
    }];
    let observations = binance::decode(&raw, &pairs).unwrap();
    // A live fetch stamps fetched_at at full clock precision; only
    // milliseconds persist, so the content hash must not depend on the rest.
    let fetched = now + TimeDelta::milliseconds(1) + TimeDelta::nanoseconds(234_567);
    let snapshot =
        EvidenceSnapshot::market("round-trip-market", fetched, raw, observations).unwrap();
    let id = store
        .write(
            now.timestamp_millis(),
            "test_snapshot",
            None,
            json!({}),
            |tx| repository::insert_snapshot(tx, &snapshot),
        )
        .unwrap();
    let loaded = repository::load_snapshot(store.read(), id).unwrap();
    assert_eq!(loaded.hash(), snapshot.hash());
    assert_eq!(loaded.fetched_at(), snapshot.fetched_at());
}

#[test]
fn opportunity_snapshot_round_trip_survives_sub_millisecond_imported_at() {
    use crate::{domain::evidence::EvidenceSnapshot, sources::opportunities::parse_file};
    use chrono::TimeDelta;
    let (_dir, mut store) = setup();
    let now = fixtures::now();
    let bytes = serde_json::to_vec(&fixtures::opportunity_json()).unwrap();
    let catalog = parse_file(&bytes, now).unwrap();
    let imported = now + TimeDelta::milliseconds(2) + TimeDelta::nanoseconds(345_678);
    let snapshot = EvidenceSnapshot::opportunity(
        "round-trip-opportunity",
        imported,
        bytes,
        catalog.entries()[0].clone(),
    )
    .unwrap();
    let id = store
        .write(
            now.timestamp_millis(),
            "test_snapshot",
            None,
            json!({}),
            |tx| repository::insert_snapshot(tx, &snapshot),
        )
        .unwrap();
    let loaded = repository::load_snapshot(store.read(), id).unwrap();
    assert_eq!(loaded.hash(), snapshot.hash());
    assert_eq!(loaded.fetched_at(), snapshot.fetched_at());
}

#[test]
fn r3_corrupt_command_payload_is_quarantined_and_later_commands_process() {
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    // Valid JSON past serde_json's recursion limit: SQLite json_valid
    // accepts it, the payload parse does not. It must reject alone.
    let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
    store
        .read()
        .execute(
            "INSERT INTO command_inbox(request_id,schema_version,command_type,payload,submitted_at,actor_kind) VALUES('corrupt',1,'pause',?1,?2,'cli')",
            rusqlite::params![deep, now],
        )
        .unwrap();
    repository::enqueue(store.directory(), "after-corrupt", &Command::Pause, now).unwrap();
    assert_eq!(store.process_commands(now, 100, 20).unwrap(), 2);
    let rows: Vec<(String, String, Option<String>)> = store
        .read()
        .prepare("SELECT request_id,status,result FROM command_inbox ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows[0].1, "rejected");
    assert_eq!(rows[0].2.as_deref(), Some("INVALID_COMMAND_PAYLOAD"));
    assert_eq!(rows[1].1, "processed");
    // Restart-stable: nothing pending, nothing re-processed.
    assert_eq!(store.process_commands(now, 100, 20).unwrap(), 0);
}

#[test]
fn request_id_reuse_with_different_payload_conflicts() {
    let (_dir, store) = setup();
    let now = fixtures::now().timestamp_millis();
    let directory = store.directory().to_path_buf();
    repository::enqueue(&directory, "reuse", &Command::Pause, now).unwrap();
    // Same payload: idempotent replay returns the original id.
    assert_eq!(
        repository::enqueue(&directory, "reuse", &Command::Pause, now + 1).unwrap(),
        1
    );
    // Different payload under the same request_id: conflict, not the old result.
    assert!(matches!(
        repository::enqueue(&directory, "reuse", &Command::Resume, now + 2),
        Err(StoreError::Conflict)
    ));
    assert_eq!(
        store
            .read()
            .query_row(
                "SELECT command_type FROM command_inbox WHERE id=1",
                [],
                |r| { r.get::<_, String>(0) }
            )
            .unwrap(),
        "pause"
    );
}

#[test]
fn d09_maintenance_gate_blocks_enqueue_during_restore_window() {
    let (_dir, store) = setup();
    let now = fixtures::now().timestamp_millis();
    let directory = store.directory().to_path_buf();
    // While restore holds the exclusive side, enqueue is refused...
    let gate = sqlite::MaintenanceGate::exclusive(&directory).unwrap();
    assert!(matches!(
        repository::enqueue(&directory, "during-restore", &Command::Pause, now),
        Err(StoreError::Blocked)
    ));
    drop(gate);
    // ...and succeeds once it is released. Shared holders coexist.
    let shared_a = sqlite::MaintenanceGate::shared(&directory).unwrap();
    let shared_b = sqlite::MaintenanceGate::shared(&directory).unwrap();
    assert!(matches!(
        sqlite::MaintenanceGate::exclusive(&directory),
        Err(StoreError::Blocked)
    ));
    drop((shared_a, shared_b));
    repository::enqueue(&directory, "during-restore", &Command::Pause, now).unwrap();
}

fn downgrade_backup_to_v3(receipt: &backup::BackupReceipt) {
    // Simulate a schema-3 backup (pre-token-usage) with a valid receipt.
    let connection = Connection::open(&receipt.file).unwrap();
    connection
        .execute_batch(
            "DROP TABLE provider_token_usage; DELETE FROM schema_migrations WHERE version=4; UPDATE service_state SET schema_version=3; PRAGMA user_version=3;",
        )
        .unwrap();
    drop(connection);
    let bytes = std::fs::read(&receipt.file).unwrap();
    use sha2::{Digest, Sha256};
    let checksum = format!("{:x}", Sha256::digest(&bytes));
    let receipt_path = receipt.file.with_extension("json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt_path).unwrap()).unwrap();
    value["schema_version"] = json!(3);
    value["checksum"] = json!(checksum);
    std::fs::write(&receipt_path, serde_json::to_vec(&value).unwrap()).unwrap();
}

#[test]
fn n7_pre_migration_backup_restores_and_migrates_forward() {
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    let directory = store.directory().to_path_buf();
    repository::enqueue(&directory, "before-backup", &Command::Pause, now).unwrap();
    let receipt = store.backup(now).unwrap();
    downgrade_backup_to_v3(&receipt);
    assert_eq!(backup::verify(&receipt.file).unwrap().schema_version, 3);
    drop(store);
    backup::restore(&directory, &receipt.file, now + 1000).unwrap();
    let restored = Store::open(&directory, now + 1000).unwrap();
    assert_eq!(
        migrations::verify(restored.read()).unwrap(),
        migrations::VERSION
    );
    assert_eq!(
        restored
            .read()
            .query_row("SELECT schema_version FROM service_state", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap(),
        migrations::VERSION
    );
    // The backup file itself was not migrated in place.
    assert_eq!(backup::verify(&receipt.file).unwrap().schema_version, 3);
    sqlite::integrity(restored.read()).unwrap();
}

#[test]
fn n8_restore_does_not_refund_daily_token_budget() {
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    let day_wib = crate::clock::wib_day(now).unwrap();
    let directory = store.directory().to_path_buf();
    store
        .write(now, "test_tokens", None, json!({}), |tx| {
            tx.execute(
                "INSERT INTO provider_token_usage(day_wib,provider,tokens) VALUES(?1,'inferway',5000)",
                [&day_wib],
            )?;
            Ok(())
        })
        .unwrap();
    let receipt = store.backup(now).unwrap();
    // Spend far past the backup's count after the backup was taken.
    store
        .write(now + 100, "test_tokens", None, json!({}), |tx| {
            tx.execute(
                "UPDATE provider_token_usage SET tokens=80000 WHERE day_wib=?1 AND provider='inferway'",
                [&day_wib],
            )?;
            Ok(())
        })
        .unwrap();
    drop(store);
    backup::restore(&directory, &receipt.file, now + 1000).unwrap();
    let restored = Store::open(&directory, now + 1000).unwrap();
    assert_eq!(
        restored
            .provider_tokens_today("inferway", &day_wib)
            .unwrap(),
        80000
    );
}

#[test]
fn backup_retention_tolerates_orphan_halves() {
    let (_dir, store) = setup();
    // Orphan .sqlite3 whose receipt is already gone (crash between unlinks),
    // plus an orphan receipt whose database is gone.
    let backups = store.directory().join("backups");
    sqlite::private_directory(&backups).unwrap();
    for index in 0..8 {
        let path = backups.join(format!("daily-{}-orphan{index}.sqlite3", 100 + index));
        std::fs::write(&path, b"orphan").unwrap();
    }
    std::fs::write(backups.join("daily-50-orphan.json"), b"{}").unwrap();
    // Creating a new daily backup succeeds and retention prunes to seven.
    backup::create(store.directory(), "daily", 5000).unwrap();
    let names: Vec<String> = std::fs::read_dir(&backups)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names
            .iter()
            .filter(|n| n.starts_with("daily-") && n.ends_with(".sqlite3"))
            .count(),
        7
    );
    assert!(!names.iter().any(|n| n == "daily-50-orphan.json"));
}

#[test]
fn export_refuses_symlink_to_outside_file() {
    let (_dir, store) = setup();
    let directory = store.directory().to_path_buf();
    drop(store);
    let outside = _dir.path().join("victim.txt");
    std::fs::write(&outside, b"keep me").unwrap();
    #[cfg(unix)]
    {
        let link = _dir.path().join("export-link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(matches!(
            super::export::write(&directory, &link, b"truncate"),
            Err(StoreError::Input)
        ));
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep me");
    }
}

#[test]
fn n10_upgrade_retires_legacy_schedules_and_seeds_research_cycle() {
    use crate::config::{Settings, DEFAULT_SETTINGS};
    use crate::scheduler::ScheduleDefinition;
    let (_dir, mut store) = setup();
    let now = fixtures::now().timestamp_millis();
    // Pre-upgrade DB shape: only enabled legacy rows, no research cycle.
    store
        .write(now, "test_legacy", None, json!({}), |tx| {
            for (id, format, hour) in [
                ("market-short-1", "short", 9),
                ("market-short-2", "short", 17),
                ("market-article", "article", 10),
            ] {
                crate::scheduler::set(
                    tx,
                    &ScheduleDefinition {
                        id: id.into(),
                        kind: "legacy".into(),
                        format: format.into(),
                        lane: "market".into(),
                        opportunity: None,
                        hour,
                        minute: 0,
                        weekdays: 127,
                        offset_minutes: 420,
                    },
                    now,
                )?;
            }
            Ok(())
        })
        .unwrap();
    let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
    store.initialize_schedules(&settings, now).unwrap();
    let rows: Vec<(String, bool)> = store
        .read()
        .prepare("SELECT external_id,enabled FROM schedules ORDER BY external_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("market-article".to_string(), false),
            ("market-short-1".to_string(), false),
            ("market-short-2".to_string(), false),
            ("research-cycle".to_string(), true),
        ]
    );
    // Idempotent: a second initialize leaves operator state untouched,
    // including a deliberately re-enabled legacy schedule.
    store
        .read()
        .execute(
            "UPDATE schedules SET enabled=1 WHERE external_id='market-short-1'",
            [],
        )
        .unwrap();
    store.initialize_schedules(&settings, now + 1000).unwrap();
    assert!(store
        .read()
        .query_row(
            "SELECT enabled FROM schedules WHERE external_id='market-short-1'",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
}

#[test]
fn scheduler_tick_isolates_corrupt_definition() {
    use crate::scheduler::ScheduleDefinition;
    let (_dir, mut store) = setup();
    // 2026-12-07T01:00Z = 08:00 WIB.
    let init_at = "2026-12-07T01:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap()
        .timestamp_millis();
    store
        .write(init_at, "test_schedules", None, json!({}), |tx| {
            // Corrupt definition inserted first (lowest id, evaluated first):
            // valid JSON, invalid definition shape.
            tx.execute(
                "INSERT INTO schedules(external_id,enabled,version,format,lane,hour,minute,weekdays,offset_minutes,activation_at,cursor,definition_json) VALUES('corrupt',1,1,'short','market',9,0,127,420,?1,?1,'{\"schema_version\":1,\"definition\":{\"bogus\":true}}')",
                [init_at],
            )?;
            // Semantically invalid definition (hour 25 in JSON, row says 9).
            let invalid = ScheduleDefinition {
                id: "invalid-hour".into(),
                kind: "research_cycle".into(),
                format: "short".into(),
                lane: "market".into(),
                opportunity: None,
                hour: 25,
                minute: 0,
                weekdays: 127,
                offset_minutes: 420,
            };
            tx.execute(
                "INSERT INTO schedules(external_id,enabled,version,format,lane,hour,minute,weekdays,offset_minutes,activation_at,cursor,definition_json) VALUES('invalid-hour',1,1,'short','market',9,0,127,420,?1,?1,?2)",
                rusqlite::params![
                    init_at,
                    serde_json::to_string(&json!({"schema_version":1,"definition":invalid}))
                        .unwrap()
                ],
            )?;
            crate::scheduler::set(
                tx,
                &ScheduleDefinition {
                    id: "research-cycle".into(),
                    kind: "research_cycle".into(),
                    format: "short".into(),
                    lane: "market".into(),
                    opportunity: None,
                    hour: 9,
                    minute: 0,
                    weekdays: 127,
                    offset_minutes: 420,
                },
                init_at,
            )?;
            Ok(())
        })
        .unwrap();
    // 09:05 WIB: the healthy schedule still admits its cycle job.
    store
        .tick_schedules(init_at + 65 * 60_000, 100, 20, 8)
        .unwrap();
    assert_eq!(
        store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
