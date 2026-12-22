//! Private exports use a single consistent read transaction.
use super::sqlite::{private_file, reader, StoreError, DATABASE};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Resolve a destination to the path that would actually be opened, following
/// symlinks and normalizing `.`/`..` against the nearest existing ancestor.
fn resolve_destination(path: &Path) -> Result<PathBuf, StoreError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| StoreError::Input)?
            .join(path)
    };
    if let Ok(canonical) = fs::canonicalize(&absolute) {
        return Ok(canonical);
    }
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    while !existing.exists() {
        match existing.parent() {
            Some(parent) => {
                if let Some(name) = existing.file_name() {
                    rest.push(name.to_os_string());
                }
                existing = parent;
            }
            None => return Err(StoreError::Input),
        }
    }
    let mut resolved = fs::canonicalize(existing).map_err(|_| StoreError::Input)?;
    for component in rest.iter().rev() {
        resolved.push(component);
    }
    Ok(resolved)
}

#[cfg(unix)]
fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}
#[cfg(not(unix))]
fn file_identity(_path: &Path) -> Option<(u64, u64)> {
    None
}

fn refuse(destination: &Path, protected: &Path) -> StoreError {
    eprintln!(
        "Refused export destination {}: protected state path {}",
        destination.display(),
        protected.display()
    );
    StoreError::Input
}

/// Refuse any destination that resolves into the state directory or aliases a
/// protected state file through a symlink or hard link. Runs before any file
/// is opened for writing, so a refused export cannot truncate live state.
fn refuse_protected(directory: &Path, path: &Path) -> Result<(), StoreError> {
    // A symlink destination is refused outright, wherever it points:
    // following it would truncate the target under the export's name.
    // A hard-linked destination likewise truncates every other name.
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            return Err(refuse(path, path));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.is_file() && metadata.nlink() != 1 {
                return Err(refuse(path, path));
            }
        }
    }
    let state = fs::canonicalize(directory).map_err(|_| StoreError::Input)?;
    let resolved = resolve_destination(path)?;
    if resolved == state || resolved.starts_with(&state) {
        return Err(refuse(path, &state));
    }
    let mut protected: Vec<PathBuf> = vec![
        state.join(DATABASE),
        state.join(format!("{DATABASE}-wal")),
        state.join(format!("{DATABASE}-shm")),
        state.join("run.lock"),
    ];
    if let Ok(entries) = fs::read_dir(state.join("backups")) {
        for entry in entries.flatten() {
            let entry_path = entry.path();
            if entry_path.is_dir() {
                if let Ok(nested) = fs::read_dir(&entry_path) {
                    for nested_entry in nested.flatten() {
                        protected.push(nested_entry.path());
                    }
                }
            } else {
                protected.push(entry_path);
            }
        }
    }
    let target_identity = file_identity(&resolved);
    for candidate in &protected {
        let candidate = if candidate.exists() {
            fs::canonicalize(candidate).unwrap_or_else(|_| candidate.clone())
        } else {
            candidate.clone()
        };
        if resolved == candidate {
            return Err(refuse(path, &candidate));
        }
        if let (Some(target), Some(other)) = (target_identity, file_identity(&candidate)) {
            if target == other {
                return Err(refuse(path, &candidate));
            }
        }
    }
    Ok(())
}

pub fn audit(directory: &Path, path: &Path) -> Result<(), StoreError> {
    refuse_protected(directory, path)?;
    let mut c = reader(directory)?;
    let tx = c.transaction()?;
    let mut file = private_file(path)?;
    file.set_len(0)?;
    let mut statement=tx.prepare("SELECT id,at_utc,event_type,actor,entity_id,state_before,state_after,reason_code,snapshot_id,draft_id,revision,attempt_id,delivery_id,content_hash,prompt_hash,policy_hash,details FROM audit_events ORDER BY id")?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let details: String = r.get(16)?;
        let value = json!({"private":true,"schema_version":1,"id":r.get::<_,i64>(0)?,"at_utc":r.get::<_,i64>(1)?,"event_type":r.get::<_,String>(2)?,"actor":r.get::<_,String>(3)?,"entity_id":r.get::<_,Option<i64>>(4)?,"state_before":r.get::<_,Option<String>>(5)?,"state_after":r.get::<_,Option<String>>(6)?,"reason_code":r.get::<_,Option<String>>(7)?,"snapshot_id":r.get::<_,Option<i64>>(8)?,"draft_id":r.get::<_,Option<i64>>(9)?,"revision":r.get::<_,Option<i64>>(10)?,"attempt_id":r.get::<_,Option<i64>>(11)?,"delivery_id":r.get::<_,Option<i64>>(12)?,"content_hash":r.get::<_,Option<String>>(13)?,"prompt_hash":r.get::<_,Option<String>>(14)?,"policy_hash":r.get::<_,Option<String>>(15)?,"details":serde_json::from_str::<Value>(&details)?});
        serde_json::to_writer(&mut file, &value)?;
        file.write_all(b"\n")?;
    }
    file.sync_all()?;
    Ok(())
}
pub fn draft(directory: &Path, id: i64, revision: u32) -> Result<Value, StoreError> {
    let mut c = reader(directory)?;
    let tx = c.transaction()?;
    let format: String = tx
        .query_row("SELECT format FROM drafts WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or(StoreError::Input)?;
    let table = if format == "short" {
        "short_revisions"
    } else {
        "article_revisions"
    };
    let mut value=tx.query_row(&format!("SELECT copy,source_map,content_hash,snapshot_id,created_at,plan_json FROM {table} WHERE draft_id=?1 AND revision=?2 AND valid=1"),params![id,revision],|r| Ok(json!({"schema_version":1,"private":true,"draft_id":id,"revision":revision,"format":format,"copy":r.get::<_,String>(0)?,"source_map":r.get::<_,String>(1)?,"content_hash":r.get::<_,String>(2)?,"snapshot_id":r.get::<_,i64>(3)?,"created_at":r.get::<_,i64>(4)?,"plan":r.get::<_,String>(5)?}))).optional()?.ok_or(StoreError::Input)?;
    let snapshot = value["snapshot_id"].as_i64().ok_or(StoreError::Input)?;
    value["evidence"]=tx.query_row("SELECT source,parameters,fetched_at,source_open,source_close,content_hash,normalized_json,ledger_json FROM source_snapshots WHERE id=?1",[snapshot],|r|Ok(json!({"source":r.get::<_,String>(0)?,"parameters":r.get::<_,String>(1)?,"fetched_at":r.get::<_,i64>(2)?,"source_open":r.get::<_,Option<i64>>(3)?,"source_close":r.get::<_,Option<i64>>(4)?,"snapshot_hash":r.get::<_,String>(5)?,"normalized":r.get::<_,String>(6)?,"ledger":r.get::<_,String>(7)?})))?;
    for field in ["source_map", "plan"] {
        value[field] = serde_json::from_str(value[field].as_str().ok_or(StoreError::Input)?)?;
    }
    for field in ["normalized", "ledger"] {
        value["evidence"][field] =
            serde_json::from_str(value["evidence"][field].as_str().ok_or(StoreError::Input)?)?;
    }
    value["lifecycle"]=tx.query_row("SELECT lifecycle,expires_at,state_version,reconciliation_required FROM drafts WHERE id=?1",[id],|r|Ok(json!({"state":r.get::<_,String>(0)?,"expires_at":r.get::<_,i64>(1)?,"state_version":r.get::<_,i64>(2)?,"reconciliation_required":r.get::<_,bool>(3)?})))?;
    Ok(value)
}
pub fn write(directory: &Path, path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    refuse_protected(directory, path)?;
    let mut file = private_file(path)?;
    file.set_len(0)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub fn editable(directory: &Path, id: i64, revision: u32) -> Result<String, StoreError> {
    let value = draft(directory, id, revision)?;
    if value["format"] == "short" {
        return Ok(value["copy"].as_str().ok_or(StoreError::Input)?.into());
    }
    let c = reader(directory)?;
    let snapshot = std::sync::Arc::new(super::repository::load_snapshot(
        &c,
        value["snapshot_id"].as_i64().ok_or(StoreError::Input)?,
    )?);
    let brief = match snapshot.data() {
        crate::domain::evidence::EvidenceData::Market(_) => {
            crate::editorial::article::brief::ArticleBrief::market(snapshot)
        }
        _ => crate::editorial::article::brief::ArticleBrief::opportunity(snapshot),
    }
    .map_err(|_| StoreError::Input)?;
    let plan = serde_json::from_value(value["plan"].clone())?;
    crate::telegram::edit::editable(&plan, &brief).map_err(|_| StoreError::Input)
}
