//! Verified SQLite online copies; replacement is offline under the process lock.
use super::{
    migrations,
    sqlite::{
        self, open_untrusted, private_directory, private_file, random_hex, MaintenanceGate,
        StateLock, Store, StoreError, DATABASE,
    },
};
use crate::domain::ids::content_hash;
use rusqlite::backup::{Backup, StepResult};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupReceipt {
    pub schema_version: i64,
    pub checksum: String,
    pub started_at: i64,
    pub completed_at: i64,
    pub file: PathBuf,
}
fn checksum(path: &Path) -> Result<String, StoreError> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        hash.update(&buffer[..size]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn copy(source: &Path, destination: &Path) -> Result<i64, StoreError> {
    private_file(destination)?;
    let source = open_untrusted(source, true)?;
    let version = migrations::verify(&source)?;
    sqlite::integrity(&source)?;
    let mut target = open_untrusted(destination, false)?;
    target.execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE;")?;
    let started = Instant::now();
    {
        let backup = Backup::new(&source, &mut target)?;
        loop {
            if started.elapsed() > Duration::from_secs(300) {
                return Err(StoreError::Blocked);
            }
            let step = backup.step(128)?;
            #[cfg(test)]
            if std::env::var("SQ_ALPHA_TEST_BACKUP_STOP").is_ok() {
                sqlite::test_checkpoint();
            }
            match step {
                StepResult::Done => break,
                StepResult::More => {}
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => return Err(StoreError::Blocked),
            }
        }
    }
    sqlite::integrity(&target)?;
    migrations::verify(&target)?;
    target.execute_batch("PRAGMA journal_mode=DELETE;")?;
    drop(target);
    private_file(destination)?.sync_all()?;
    Ok(version)
}
pub fn create(directory: &Path, kind: &str, now: i64) -> Result<BackupReceipt, StoreError> {
    if !matches!(kind, "daily" | "manual" | "pre-migration" | "incident") {
        return Err(StoreError::Input);
    }
    let backups = directory.join("backups");
    private_directory(&backups)?;
    let basename = format!("{kind}-{now}-{}", random_hex(4)?);
    let temporary = backups.join(format!("{basename}.partial"));
    let path = backups.join(format!("{basename}.sqlite3"));
    let version = copy(&directory.join(DATABASE), &temporary)?;
    let receipt = BackupReceipt {
        schema_version: version,
        checksum: checksum(&temporary)?,
        started_at: now,
        completed_at: chrono::Utc::now().timestamp_millis(),
        file: path.clone(),
    };
    let metadata = backups.join(format!("{basename}.json"));
    let mut file = private_file(&metadata)?;
    file.write_all(&serde_json::to_vec(&receipt)?)?;
    file.sync_all()?;
    fs::rename(&temporary, &path)?;
    fs::File::open(&backups)?.sync_all()?;
    if matches!(kind, "daily" | "pre-migration") {
        // Retention is housekeeping after a durable backup: its failure
        // (e.g. an orphan left by a crash between the two unlinks) must
        // not report the successful backup itself as failed.
        let _ = retain(&backups, kind, if kind == "daily" { 7 } else { 1 });
    }
    Ok(receipt)
}
fn retain(directory: &Path, kind: &str, count: usize) -> Result<(), StoreError> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|s| s == "sqlite3")
            && path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with(&format!("{kind}-")))
        {
            paths.push(path.clone());
        }
        // Prune orphan receipts whose database file is already gone (a
        // crash between the two unlinks below, in either order).
        if path.extension().is_some_and(|s| s == "json")
            && path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with(&format!("{kind}-")))
            && !path.with_extension("sqlite3").exists()
        {
            let _ = fs::remove_file(&path);
        }
    }
    paths.sort();
    let remove = paths.len().saturating_sub(count);
    for path in paths.into_iter().take(remove) {
        // Tolerate either half already missing; one orphan must not stop
        // retention of the rest.
        for candidate in [path.with_extension("json"), path] {
            match fs::remove_file(&candidate) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}
pub fn verify(path: &Path) -> Result<BackupReceipt, StoreError> {
    sqlite::check_mode(path, 0o600)?;
    let receipt: BackupReceipt =
        serde_json::from_reader(fs::File::open(path.with_extension("json"))?)?;
    if receipt.checksum != checksum(path)? {
        return Err(StoreError::Schema);
    }
    // Cross-check the receipt against itself: the recorded file basename
    // embeds the start instant (`{kind}-{started_at}-{random}.sqlite3`),
    // and completion cannot precede the start. A receipt edited to claim
    // a different snapshot time fails here even though the database
    // checksum still matches.
    let recorded = receipt
        .file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = recorded.strip_suffix(".sqlite3").unwrap_or_default();
    let mut parts = stem.rsplit('-');
    let _random = parts.next();
    let embedded_start = parts.next().and_then(|part| part.parse::<i64>().ok());
    if embedded_start != Some(receipt.started_at)
        || receipt.completed_at < receipt.started_at
        || receipt.started_at <= 0
    {
        return Err(StoreError::Schema);
    }
    let connection = open_untrusted(path, true)?;
    if migrations::verify(&connection)? != receipt.schema_version {
        return Err(StoreError::Schema);
    }
    sqlite::integrity(&connection)?;
    Ok(receipt)
}
pub fn restore(directory: &Path, path: &Path, now: i64) -> Result<(), StoreError> {
    let lock = StateLock::lock(directory)?;
    let directory = &lock.directory;
    // Exclusive maintenance gate across copy + inventory + rename (D09):
    // no inbox writer can commit inside that window, so the inventory
    // below is complete by construction, not by a second pass alone.
    let _gate = MaintenanceGate::exclusive(directory)?;
    let receipt = verify(path)?;
    // Older backups restore by migrating the staged copy forward (N7):
    // every pre-migration backup, including the one taken by the upgrade
    // itself, stays restorable, and future migrations inherit this.
    // Version 0 (pre-schema scaffold) and newer-than-binary stay refused.
    if !(1..=migrations::VERSION).contains(&receipt.schema_version) {
        return Err(StoreError::Schema);
    }
    let staged = directory.join("restore.partial");
    if staged.exists() || directory.join("restore.pending").exists() {
        return Err(StoreError::Blocked);
    }
    // The exclusion marker stays in its original position, after the staging
    // commit: a process killed during staging must leave no marker behind, so
    // the live state stays openable (failure-sim pins this). Commands
    // committed before the final inventory below are still inventoried.
    let day = chrono::DateTime::from_timestamp_millis(now)
        .ok_or(StoreError::Input)?
        .format("%Y-%m-%d")
        .to_string();
    copy(path, &staged)?;
    if receipt.schema_version < migrations::VERSION {
        // Migrate the staged copy, never the backup file itself. The
        // original stays byte-identical for a retry if this fails.
        let mut staged_connection = open_untrusted(&staged, false)?;
        staged_connection.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        let migrated = migrations::apply(&mut staged_connection, now).and_then(|()| {
            if migrations::verify(&staged_connection)? != migrations::VERSION {
                return Err(StoreError::Schema);
            }
            sqlite::integrity(&staged_connection)
        });
        drop(staged_connection);
        if let Err(error) = migrated {
            // Leave no staged residue blocking a retry with another backup.
            let _ = fs::remove_file(&staged);
            return Err(error);
        }
        private_file(&staged)?.sync_all()?;
    }
    let incident = directory
        .join("backups")
        .join(format!("incident-{now}-{}", random_hex(4)?));
    private_directory(&incident)?;
    let mut outcomes = Vec::<(String, i64, Option<String>, String)>::new();
    let mut commands = Vec::<(i64, String, String, String, Option<i64>)>::new();
    let mut preserved = Vec::<(i64, String)>::new();
    let mut preserved_tokens = Vec::<(String, i64)>::new();
    if directory.join(DATABASE).exists() {
        let current = sqlite::reader(directory)?;
        let saved = open_untrusted(path, true)?;
        for (kind, table, state) in [
            ("draft", "drafts", "lifecycle"),
            ("delivery", "outbox_deliveries", "state"),
            ("part", "outbox_parts", "state"),
        ] {
            let mut statement =
                current.prepare(&format!("SELECT id,{state} FROM {table} ORDER BY id"))?;
            for row in
                statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            {
                let (id, live) = row?;
                let backed = saved
                    .query_row(
                        &format!("SELECT {state} FROM {table} WHERE id=?1"),
                        [id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?;
                outcomes.push((kind.into(), id, backed, live));
            }
        }
        // Acknowledged commands that postdate the backup survive as explicit
        // reconciliation items; they are never silently dropped or auto-applied.
        let saved_requests: std::collections::HashSet<String> = saved
            .prepare("SELECT request_id FROM command_inbox")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        {
            let mut statement = current.prepare("SELECT id,request_id,command_type,payload,expected_revision FROM command_inbox WHERE status='pending' ORDER BY id")?;
            for row in statement.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })? {
                let row = row?;
                if !saved_requests.contains(&row.1) {
                    commands.push(row);
                }
            }
        }
        // Spent model reservations for the current UTC day carry forward, so a
        // restore cannot refund the eight-POST daily cap. Rows already in the
        // backup are not copied twice; a previous-day backup starts at zero.
        let saved_attempts: std::collections::HashSet<i64> = saved
            .prepare("SELECT id FROM attempts WHERE operation='model' AND utc_day=?1")?
            .query_map([&day], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        {
            let mut statement = current.prepare(
                "SELECT id,started_at,outcome FROM attempts WHERE operation='model' AND utc_day=?1 ORDER BY id",
            )?;
            for row in statement.query_map([&day], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (id, started, outcome) = row?;
                if !saved_attempts.contains(&id) {
                    preserved.push((started, outcome));
                }
            }
        }
        // Same-day counted provider tokens carry forward as max(live,
        // backup), exactly like the attempts cap above: a restore must
        // not refund the local daily token budget (N8). The live database
        // may predate migration 4, so the table's absence means zero.
        if let Some(day_wib) = crate::clock::wib_day(now) {
            let has_usage: bool = current.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='provider_token_usage')",
                [],
                |r| r.get(0),
            )?;
            if has_usage {
                let mut statement = current.prepare(
                    "SELECT provider,tokens FROM provider_token_usage WHERE day_wib=?1 ORDER BY provider",
                )?;
                for row in statement.query_map([&day_wib], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })? {
                    preserved_tokens.push(row?);
                }
            }
        }
    }
    {
        let mut c = open_untrusted(&staged, false)?;
        c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        let tx = c.transaction()?;
        tx.execute("UPDATE service_state SET review_namespace=?1,restore_epoch=restore_epoch+1,generation_paused=1,pause_reason='restore_reconciliation',stopping=0",[random_hex(8)?])?;
        tx.execute("UPDATE drafts SET reconciliation_required=1,lifecycle=CASE WHEN lifecycle='shared_reported' THEN lifecycle ELSE 'blocked' END,state_version=state_version+1",[])?;
        tx.execute(
            "UPDATE outbox_deliveries SET reconciliation_required=1,state='uncertain'",
            [],
        )?;
        tx.execute("UPDATE outbox_parts SET state=CASE WHEN state='sent' THEN 'sent' ELSE 'uncertain' END WHERE state NOT IN('canceled','failed')",[])?;
        let epoch: i64 =
            tx.query_row("SELECT restore_epoch FROM service_state", [], |r| r.get(0))?;
        for (kind, id, backed, live) in &outcomes {
            tx.execute("INSERT INTO restore_reconciliation(restore_epoch,entity_type,entity_id,backup_state,incident_state,reason) VALUES(?1,?2,?3,?4,?5,?6)",rusqlite::params![epoch,kind,id,backed,live,if backed.is_none(){"post_backup_entity"}else{"post_backup_outcome_unknown"}])?;
        }
        // Inventory backup-only entities too, including restores into a fresh directory.
        for (kind, table, state) in [
            ("draft", "drafts", "lifecycle"),
            ("delivery", "outbox_deliveries", "state"),
            ("part", "outbox_parts", "state"),
        ] {
            tx.execute(
                &format!("INSERT OR IGNORE INTO restore_reconciliation(restore_epoch,entity_type,entity_id,backup_state,reason) SELECT ?1,?2,id,{state},'restored_outcome_unknown' FROM {table}"),
                rusqlite::params![epoch, kind],
            )?;
        }
        for (id, request_id, command_type, payload, expected_revision) in &commands {
            // A corrupt pending payload is held as raw text for the
            // operator's decision; it must not fail the whole restore.
            let held_payload = serde_json::from_str::<serde_json::Value>(payload)
                .unwrap_or_else(|_| serde_json::Value::String(payload.clone()));
            let held = serde_json::json!({"request_id":request_id,"command_type":command_type,"expected_revision":expected_revision,"payload":held_payload});
            tx.execute("INSERT INTO restore_reconciliation(restore_epoch,entity_type,entity_id,backup_state,incident_state,reason) VALUES(?1,'command',?2,NULL,?3,'post_backup_command')",rusqlite::params![epoch,id,held.to_string()])?;
        }
        if let Some(day_wib) = crate::clock::wib_day(now) {
            for (provider, tokens) in &preserved_tokens {
                tx.execute(
                    "INSERT INTO provider_token_usage(day_wib,provider,tokens) VALUES(?1,?2,?3) ON CONFLICT(day_wib,provider) DO UPDATE SET tokens=max(tokens,excluded.tokens)",
                    rusqlite::params![day_wib, provider, tokens],
                )?;
            }
        }
        for (started, outcome) in &preserved {
            let outcome = if outcome == "in_flight" {
                "outcome_unknown"
            } else {
                outcome.as_str()
            };
            tx.execute("INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at,utc_day,outcome,certainty) VALUES('model',1,'restore-preserved','{\"schema_version\":1,\"restored\":\"preserved_daily_usage\"}',?1,?2,?3,'outcome_unknown')",rusqlite::params![started,day,outcome])?;
        }
        sqlite::event(
            &tx,
            now,
            "restore",
            None,
            &serde_json::json!({"backup_checksum":receipt.checksum,"snapshot_at":receipt.started_at,"unknown_interval_end":now,"incident":incident.file_name().and_then(|s|s.to_str()),"preserved_daily_model_attempts":preserved.len(),"preserved_utc_day":day}),
        )?;
        tx.commit()?;
        sqlite::integrity(&c)?;
    }
    private_file(&staged)?.sync_all()?;
    let marker = directory.join("restore.pending");
    {
        let mut pending = private_file(&marker)?;
        pending.write_all(content_hash(&serde_json::to_vec(&receipt)?).as_bytes())?;
        pending.sync_all()?;
    }
    fs::File::open(directory)?.sync_all()?;
    // Second pass, under the marker and the exclusive maintenance gate:
    // no inbox writer can commit anywhere in this window (shared side is
    // refused), so this pass is defense in depth against a writer that
    // bypassed the gate, not the mechanism that closes the race.
    if directory.join(DATABASE).exists() {
        let live = sqlite::reader(directory)?;
        let mut staged_c = open_untrusted(&staged, false)?;
        let staged_requests: std::collections::HashSet<String> = staged_c
            .prepare("SELECT request_id FROM command_inbox")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let epoch: i64 =
            staged_c.query_row("SELECT restore_epoch FROM service_state", [], |r| r.get(0))?;
        let mut statement = live.prepare("SELECT id,request_id,command_type,payload,expected_revision FROM command_inbox WHERE status='pending' ORDER BY id")?;
        let rows = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let tx = staged_c.transaction()?;
        for (id, request_id, command_type, payload, expected_revision) in &rows {
            if staged_requests.contains(request_id) {
                continue;
            }
            let held_payload = serde_json::from_str::<serde_json::Value>(payload)
                .unwrap_or_else(|_| serde_json::Value::String(payload.clone()));
            let held = serde_json::json!({"request_id":request_id,"command_type":command_type,"expected_revision":expected_revision,"payload":held_payload});
            tx.execute("INSERT OR IGNORE INTO restore_reconciliation(restore_epoch,entity_type,entity_id,backup_state,incident_state,reason) VALUES(?1,'command',?2,NULL,?3,'post_backup_command')",rusqlite::params![epoch,id,held.to_string()])?;
        }
        tx.commit()?;
        drop(staged_c);
        private_file(&staged)?.sync_all()?;
    }
    // Preserve recovery files under their original names; never unlink a live WAL.
    for name in [
        DATABASE.to_string(),
        format!("{DATABASE}-wal"),
        format!("{DATABASE}-shm"),
    ] {
        let current = directory.join(&name);
        if current.exists() {
            fs::rename(current, incident.join(&name))?;
        }
    }
    fs::File::open(&incident)?.sync_all()?;
    fs::rename(&staged, directory.join(DATABASE))?;
    fs::File::open(directory)?.sync_all()?;
    fs::remove_file(marker)?;
    fs::File::open(directory)?.sync_all()?;
    Ok(())
}
use rusqlite::OptionalExtension;
impl Store {
    pub fn backup(&mut self, now: i64) -> Result<BackupReceipt, StoreError> {
        let attempt=self.write(now,"backup_intent",None,serde_json::json!({}),|tx| {
            tx.execute("INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at) VALUES('backup',1,'','{\"schema_version\":1}',?1)",[now])?; Ok(tx.last_insert_rowid())
        })?;
        let receipt = create(self.directory(), "manual", now)?;
        self.write(now,"backup_result",Some(attempt),serde_json::to_value(&receipt)?,|tx| {tx.execute("UPDATE attempts SET outcome='complete',finished_at=?1,certainty='response_received' WHERE id=?2",(now,attempt))?;Ok(())})?;
        Ok(receipt)
    }
}
