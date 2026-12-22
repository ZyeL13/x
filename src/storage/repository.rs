//! Repository operations used by the controller and the narrow CLI inbox writer.
use super::sqlite::{self, counter, event, MaintenanceGate, Store, StoreError};
use crate::{
    domain::{
        draft::ValidationReport,
        evidence::{EvidenceData, EvidenceSnapshot},
        ids::content_hash,
    },
    editorial::{
        journal::{ReceivedAttempt, RevisionRecord},
        memory::SharedCopy,
    },
    scheduler::ScheduleDefinition,
    sources::{binance, market::Pair, opportunities},
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Draft {
        format: String,
        lane: String,
        opportunity: Option<String>,
    },
    /// Admit one two-engines research cycle job (short/market storage
    /// shape, `kind: research_cycle` in the job context).
    ResearchCycle {
        cycle_id: String,
    },
    Import {
        raw: String,
    },
    Pause,
    Resume,
    ScheduleSet {
        definition: ScheduleDefinition,
    },
    ScheduleDisable {
        id: String,
    },
    Backup,
    Review {
        namespace: String,
        draft: i64,
        revision: u32,
        action: crate::telegram::review::Action,
    },
    Resend {
        part: i64,
    },
    Retry {
        job: i64,
    },
}
/// This connection exposes only command insertion. Domain mutations remain in Store.
pub fn enqueue(
    directory: &Path,
    request_id: &str,
    command: &Command,
    now: i64,
) -> Result<i64, StoreError> {
    // Hold the shared maintenance gate across the marker check and the
    // commit (D09): restore's exclusive side cannot interleave between
    // them, so an acknowledged command is always either inventoried by
    // the restore or rejected here, never silently lost.
    let _gate = MaintenanceGate::shared(directory)?;
    if directory.join("restore.pending").exists() {
        return Err(StoreError::Blocked);
    }
    if request_id.is_empty() || request_id.len() > 128 || request_id.chars().any(char::is_control) {
        return Err(StoreError::Input);
    }
    let payload = serde_json::to_string(&json!({"schema_version":1,"command":command}))?;
    if payload.len() > 524288 {
        return Err(StoreError::Input);
    }
    let mut c = sqlite::writer(&directory.join(sqlite::DATABASE))?;
    super::migrations::verify(&c)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let expected = match command {
        Command::Review { revision, .. } => Some(*revision),
        _ => None,
    };
    tx.execute("INSERT INTO command_inbox(request_id,schema_version,command_type,payload,submitted_at,actor_kind,expected_revision) VALUES(?1,1,?2,?3,?4,'cli',?5) ON CONFLICT(request_id) DO NOTHING",params![request_id,command_name(command),payload,now,expected])?;
    let (id, existing_payload): (i64, String) = tx.query_row(
        "SELECT id,payload FROM command_inbox WHERE request_id=?1",
        [request_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if existing_payload != payload {
        // A request_id is an idempotency key for one exact command.
        // Reusing it for a different payload must not silently report the
        // original command's result as if this one had applied.
        return Err(StoreError::Conflict);
    }
    tx.commit()?;
    Ok(id)
}
fn command_name(command: &Command) -> &'static str {
    match command {
        Command::Draft { .. } => "draft",
        Command::ResearchCycle { .. } => "research_cycle",
        Command::Import { .. } => "import",
        Command::Pause => "pause",
        Command::Resume => "resume",
        Command::ScheduleSet { .. } => "schedule_set",
        Command::ScheduleDisable { .. } => "schedule_disable",
        Command::Backup => "backup",
        Command::Review { .. } => "review",
        Command::Resend { .. } => "resend",
        Command::Retry { .. } => "retry",
    }
}
pub fn utc(millis: i64) -> Result<DateTime<Utc>, StoreError> {
    DateTime::from_timestamp_millis(millis).ok_or(StoreError::Input)
}
pub(crate) fn capacity(c: &Connection, job_cap: u32, draft_cap: u32) -> Result<bool, StoreError> {
    let queued:i64=c.query_row("SELECT count(*) FROM jobs WHERE stage IN('queued','preparing','fetching','evidence_ready','generating','candidate_saved','validating','repair_queued','retry_wait','blocked')",[],|r|r.get(0))?;
    let drafts:i64=c.query_row("SELECT count(*) FROM drafts WHERE lifecycle IN('awaiting_delivery','delivery_uncertain','awaiting_review','ready')",[],|r|r.get(0))?;
    Ok(queued < i64::from(job_cap) && drafts < i64::from(draft_cap))
}
pub(crate) fn admit(
    tx: &Transaction<'_>,
    now: i64,
    format: &str,
    lane: &str,
    opportunity: Option<&str>,
    command: Option<i64>,
    slot: Option<i64>,
) -> Result<i64, StoreError> {
    if !matches!(format, "short" | "article")
        || !matches!(lane, "market" | "opportunity")
        || (lane == "opportunity") != opportunity.is_some()
    {
        return Err(StoreError::Input);
    }
    let mut expires = now
        + if format == "short" && lane == "market" {
            1_800_000
        } else {
            21_600_000
        };
    if let Some(id) = opportunity {
        let snapshot: i64 = tx
            .query_row(
                "SELECT snapshot_id FROM opportunities WHERE external_id=?1 AND active=1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(StoreError::Input)?;
        let snapshot = load_snapshot(tx, snapshot)?;
        let EvidenceData::Opportunity(o) = snapshot.data() else {
            return Err(StoreError::Input);
        };
        if !o
            .current_errors(utc(now)?, Some(o.version_hash()))
            .is_empty()
        {
            return Err(StoreError::Input);
        }
        expires = expires.min((o.verified_at() + chrono::TimeDelta::hours(24)).timestamp_millis());
        if let Some(deadline) = o.deadline() {
            expires = expires.min(deadline.timestamp_millis());
        }
    }
    tx.execute("INSERT INTO jobs(format,lane,opportunity_id,command_id,slot_id,stage,not_before,expires_at,created_at) VALUES(?1,?2,?3,?4,?5,'queued',?6,?7,?6)",params![format,lane,opportunity,command,slot,now,expires])?;
    let job = tx.last_insert_rowid();
    event(
        tx,
        now,
        "job_admitted",
        Some(job),
        &json!({"format":format,"lane":lane,"command":command,"slot":slot,"expires_at":expires}),
    )?;
    Ok(job)
}
/// Admit a two-engines research cycle job. Storage shape is
/// format='short', lane='market' (the schema CHECKs forbid new values
/// without a migration); the cycle identity lives in `context_json`.
/// Expiry is now + 24h: briefs, the Persona call, delivery, and human
/// review all share that cycle window.
pub(crate) fn admit_cycle(
    tx: &Transaction<'_>,
    now: i64,
    cycle_id: &str,
    command: Option<i64>,
    slot: Option<i64>,
    parent: Option<(i64, u32)>,
) -> Result<i64, StoreError> {
    if cycle_id.is_empty() || cycle_id.len() > 128 || cycle_id.chars().any(char::is_control) {
        return Err(StoreError::Input);
    }
    let expires = now.saturating_add(86_400_000);
    let mut context = json!({
        "schema_version": 1,
        "kind": "research_cycle",
        "cycle_id": cycle_id,
    });
    if let Some((draft, revision)) = parent {
        context["parent_draft"] = json!(draft);
        context["parent_revision"] = json!(revision);
    }
    tx.execute(
        "INSERT INTO jobs(format,lane,opportunity_id,command_id,slot_id,stage,not_before,expires_at,created_at,context_json) VALUES('short','market',NULL,?1,?2,'queued',?3,?4,?3,?5)",
        params![command, slot, now, expires, context.to_string()],
    )?;
    let job = tx.last_insert_rowid();
    event(
        tx,
        now,
        "job_admitted",
        Some(job),
        &json!({"format":"short","lane":"market","kind":"research_cycle","cycle_id":cycle_id,"command":command,"slot":slot,"expires_at":expires}),
    )?;
    Ok(job)
}
pub(crate) fn insert_snapshot(
    tx: &Transaction<'_>,
    snapshot: &EvidenceSnapshot,
) -> Result<i64, StoreError> {
    if let Some(id) = tx
        .query_row(
            "SELECT id FROM source_snapshots WHERE snapshot_key=?1",
            [snapshot.id()],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let (normalized, open, close) = match snapshot.data() {
        EvidenceData::Market(observations) => (
            json!({"schema_version":1,"pairs":observations.iter().map(|o|o.pair()).collect::<Vec<_>>(),"observations":observations}),
            observations
                .iter()
                .map(|o| o.open_time().timestamp_millis())
                .min(),
            observations
                .iter()
                .map(|o| o.close_time().timestamp_millis())
                .min(),
        ),
        EvidenceData::Opportunity(o) => (
            json!({"schema_version":1,"opportunity_id":o.id(),"version_hash":o.version_hash()}),
            None,
            Some(o.verified_at().timestamp_millis()),
        ),
    };
    let normalized_hash = content_hash(serde_json::to_string(&normalized)?.as_bytes());
    let equivalent: Option<i64> = tx
        .query_row(
            "SELECT id FROM source_snapshots WHERE normalized_hash=?1 ORDER BY id LIMIT 1",
            [&normalized_hash],
            |r| r.get(0),
        )
        .optional()?;
    tx.execute("INSERT INTO source_snapshots(snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash,equivalent_to) VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",params![snapshot.id(),snapshot.normalization_version(),if matches!(snapshot.data(),EvidenceData::Market(_)){"market"}else{"opportunity"},snapshot.source(),snapshot.parameters(),snapshot.fetched_at().timestamp_millis(),open,close,serde_json::to_string(&normalized)?,serde_json::to_string(&json!({"schema_version":1,"ledger":snapshot.ledger()}))?,snapshot.raw().as_bytes(),snapshot.raw_hash(),snapshot.hash(),normalized_hash,equivalent])?;
    Ok(tx.last_insert_rowid())
}
pub fn load_snapshot(c: &Connection, id: i64) -> Result<EvidenceSnapshot, StoreError> {
    let (key,lane,fetched,raw,normalized,hash):(String,String,i64,Vec<u8>,String,String)=c.query_row("SELECT snapshot_key,lane,fetched_at,raw,normalized_json,content_hash FROM source_snapshots WHERE id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    let data: Value = serde_json::from_str(&normalized)?;
    let snapshot = if lane == "market" {
        let pairs: Vec<Pair> = serde_json::from_value(data["pairs"].clone())?;
        let observations = binance::decode(&raw, &pairs).map_err(|_| StoreError::Input)?;
        EvidenceSnapshot::market(&key, utc(fetched)?, raw, observations)
    } else {
        let catalog =
            opportunities::parse_file(&raw, utc(fetched)?).map_err(|_| StoreError::Input)?;
        let entry = catalog
            .entries()
            .iter()
            .find(|o| {
                Some(o.id()) == data["opportunity_id"].as_str()
                    && Some(o.version_hash()) == data["version_hash"].as_str()
            })
            .ok_or(StoreError::Input)?
            .clone();
        EvidenceSnapshot::opportunity(&key, utc(fetched)?, raw, entry)
    }
    .map_err(|_| StoreError::Input)?;
    if snapshot.hash() != hash {
        // Stored content no longer matches its recorded hash (corruption or a
        // pre-canonicalization row). That is invalid stored input, not a
        // schema-version problem, and must fail the job, not the controller.
        return Err(StoreError::Input);
    }
    Ok(snapshot)
}
pub(crate) fn import_catalog(tx: &Transaction<'_>, raw: &[u8], now: i64) -> Result<(), StoreError> {
    let catalog = opportunities::parse_file(raw, utc(now)?).map_err(|_| StoreError::Input)?;
    let key = format!("catalog-{now}-{}", catalog.file_hash);
    tx.execute("INSERT OR IGNORE INTO source_snapshots(snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash) VALUES(?1,1,'normalization-v1','catalog','human-verified-file',?2,?3,?4,'{\"schema_version\":1}',?5,?2,?6,?6)",params![key,catalog.file_hash,now,serde_json::to_string(&json!({"schema_version":1,"catalog_hash":catalog.normalized_hash}))?,raw,catalog.normalized_hash])?;
    let catalog_id: i64 = tx.query_row(
        "SELECT id FROM source_snapshots WHERE snapshot_key=?1",
        [key],
        |r| r.get(0),
    )?;
    tx.execute("UPDATE opportunities SET active=0", [])?;
    for o in catalog.entries() {
        let old: Option<(i64, String)> = tx
            .query_row(
                "SELECT snapshot_id,version_hash FROM opportunities WHERE external_id=?1",
                [o.id()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let snapshot_id = if let Some((id, hash)) = old.filter(|(_, hash)| hash == o.version_hash())
        {
            let _ = hash;
            id
        } else {
            let snapshot = EvidenceSnapshot::opportunity(
                &format!("op-{now}-{}", o.version_hash()),
                utc(now)?,
                raw.to_vec(),
                o.clone(),
            )
            .map_err(|_| StoreError::Input)?;
            insert_snapshot(tx, &snapshot)?
        };
        tx.execute("INSERT INTO opportunities(external_id,snapshot_id,active,catalog_snapshot,version_hash) VALUES(?1,?2,1,?3,?4) ON CONFLICT(external_id) DO UPDATE SET snapshot_id=excluded.snapshot_id,active=1,catalog_snapshot=excluded.catalog_snapshot,version_hash=excluded.version_hash",params![o.id(),snapshot_id,catalog_id,o.version_hash()])?;
    }
    tx.execute(
        "UPDATE service_state SET active_catalog_snapshot=?1",
        [catalog_id],
    )?;
    event(
        tx,
        now,
        "catalog_import",
        Some(catalog_id),
        &json!({"entries":catalog.entries().len(),"hash":catalog.normalized_hash}),
    )?;
    let revoked: i64 = tx.query_row(
        "SELECT count(*) FROM opportunities WHERE active=0",
        [],
        |r| r.get(0),
    )?;
    if revoked > 0 {
        event(
            tx,
            now,
            "catalog_revocation",
            Some(catalog_id),
            &json!({"count":revoked}),
        )?;
    }
    Ok(())
}
#[derive(Debug, Clone)]
pub struct Job {
    pub id: i64,
    pub format: String,
    pub lane: String,
    pub opportunity: Option<String>,
    pub snapshot: Option<i64>,
    pub stage: String,
    pub version: i64,
    pub attempts: u32,
    pub market_attempts: u32,
    pub candidates: u32,
    pub repairs: u32,
    pub not_before: i64,
    pub expires: i64,
    pub attempt: Option<i64>,
    pub context: Value,
}
impl Store {
    pub fn process_commands(
        &mut self,
        now: i64,
        job_cap: u32,
        draft_cap: u32,
    ) -> Result<usize, StoreError> {
        let rows: Vec<(i64, String)> = self
            .connection
            .prepare(
                "SELECT id,payload FROM command_inbox WHERE status='pending' ORDER BY CASE WHEN command_type IN('pause','resume') THEN 0 ELSE 1 END,id LIMIT 100",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut processed = 0;
        for (id, payload) in &rows {
            // Quarantine a corrupt inbox payload per-command (R3): an
            // unparseable row (e.g. nesting past serde_json's recursion
            // limit, which SQLite's json_valid still accepts) rejects
            // only itself; later commands still process and a restart
            // does not crash-loop on the same row.
            let parsed: Value = match serde_json::from_str(payload) {
                Ok(parsed) => parsed,
                Err(_) => {
                    self.write(now,"command_rejected",Some(*id),json!({"reason":"invalid_command_payload"}),|tx|{tx.execute("UPDATE command_inbox SET status='rejected',processed_at=?1,result='INVALID_COMMAND_PAYLOAD' WHERE id=?2",(now,id))?;Ok(())})?;
                    processed += 1;
                    continue;
                }
            };
            let command = if parsed["schema_version"] == 1 {
                serde_json::from_value::<Command>(parsed["command"].clone()).ok()
            } else {
                None
            };
            let Some(command) = command else {
                self.write(now,"command_rejected",Some(*id),json!({"reason":"invalid_command_schema"}),|tx|{tx.execute("UPDATE command_inbox SET status='rejected',processed_at=?1,result='INVALID_COMMAND_SCHEMA' WHERE id=?2",(now,id))?;Ok(())})?;
                processed += 1;
                continue;
            };
            let clock_blocked: bool =
                self.read()
                    .query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))?;
            if clock_blocked
                && matches!(
                    command,
                    Command::Draft { .. } | Command::ResearchCycle { .. } | Command::Import { .. }
                )
            {
                continue;
            }
            let result=self.write(now,"command_processed",Some(*id),json!({"command":command_name(&command)}),|tx| {
                let result=match &command {
                    Command::Draft{format,lane,opportunity}=>{
                        if !capacity(tx,job_cap,draft_cap)? {return Err(StoreError::QueueFull);}
                        json!({"job_id":admit(tx,now,format,lane,opportunity.as_deref(),Some(*id),None)?})
                    },
                    Command::ResearchCycle{cycle_id}=>{
                        if !capacity(tx,job_cap,draft_cap)? {return Err(StoreError::QueueFull);}
                        json!({"job_id":admit_cycle(tx,now,cycle_id,Some(*id),None,None)?,"cycle_id":cycle_id})
                    },
                    Command::Import{raw}=>{import_catalog(tx,raw.as_bytes(),now)?;json!({"catalog":"replaced"})},
                    Command::Pause=>{tx.execute("UPDATE service_state SET generation_paused=1,pause_reason='operator'",[])?;json!({"paused":true})},
                    Command::Resume=>{
                        let unresolved:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM drafts WHERE reconciliation_required=1) OR EXISTS(SELECT 1 FROM restore_reconciliation WHERE resolved_at IS NULL)",[],|r|r.get(0))?;
                        if unresolved {return Err(StoreError::Blocked);}
                        tx.execute("UPDATE service_state SET generation_paused=0,pause_reason=NULL,clock_blocked=0,last_healthy_tick=?1",[now])?;
                        // Service blockers remain independent prerequisites.
                        json!({"paused":false})
                    },
                    Command::ScheduleSet{definition}=>{crate::scheduler::set(tx,definition,now)?;json!({"schedule":definition.id})},
                    Command::ScheduleDisable{id}=>{if tx.execute("UPDATE schedules SET enabled=0,version=version+1 WHERE external_id=?1",[id])?==0{return Err(StoreError::Input);}event(tx,now,"schedule_disabled",None,&json!({"id":id}))?;json!({"disabled":id})},
                    Command::Backup=>{tx.execute("UPDATE service_state SET backup_due=coalesce(backup_due,?1),backup_attempts=0",[now])?;json!({"backup":"queued"})},
                    Command::Review{namespace,draft,revision,action}=>{
                        let request_id:String=tx.query_row("SELECT request_id FROM command_inbox WHERE id=?1",[id],|r|r.get(0))?;
                        crate::telegram::review::apply(tx,&crate::telegram::review::ReviewRequest{namespace,draft:*draft,revision:*revision,action,request_id:&request_id,actor:"cli",job_cap,draft_cap,now})?
                    },
                    Command::Resend{part}=>crate::telegram::review::resend(tx,*part,"cli",now)?,
                    Command::Retry{job}=>{
                        if !capacity(tx,job_cap,draft_cap)?{return Err(StoreError::QueueFull);}
                        let previous:Option<(String,String,Option<String>,String,String)>=tx.query_row("SELECT format,lane,opportunity_id,stage,context_json FROM jobs WHERE id=?1",[job],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
                        let (format,lane,opportunity,stage,context)=previous.ok_or(StoreError::Input)?;
                        if !matches!(stage.as_str(),"quality_failed"|"input_failed"|"expired"|"canceled"|"blocked"){return Err(StoreError::Blocked);}
                        let context:Value=serde_json::from_str(&context)?;
                        let replacement=if context["kind"]=="research_cycle"{
                            // A retried cycle is a fresh cycle (new research),
                            // never a legacy market job.
                            let parent=match (context["parent_draft"].as_i64(),context["parent_revision"].as_u64()){(Some(d),Some(r))=>Some((d,r as u32)),_=>None};
                            admit_cycle(tx,now,&format!("cycle-{now}"),Some(*id),None,parent)?
                        }else{
                            admit(tx,now,&format,&lane,opportunity.as_deref(),Some(*id),None)?
                        };
                        tx.execute("UPDATE jobs SET parent_job=?1 WHERE id=?2",params![job,replacement])?;
                        json!({"job_id":replacement,"parent_job":job})
                    },
                };
                let status=match result["status"].as_str(){Some("conflict")=>"conflict",Some("rejected")=>"rejected",_=>"processed"};
                tx.execute("UPDATE command_inbox SET status=?1,processed_at=?2,result=?3 WHERE id=?4 AND status='pending'",params![status,now,result.to_string(),id])?; Ok(())
            });
            match result {
                Ok(()) => {}
                Err(
                    error @ (StoreError::Input
                    | StoreError::Payload(_)
                    | StoreError::Blocked
                    | StoreError::Conflict
                    | StoreError::QueueFull),
                ) => {
                    // Payload: one command's corrupt stored payload
                    // (e.g. briefs in a job context) rejects that
                    // command only, never the controller.
                    let reason = match error {
                        StoreError::QueueFull => "QUEUE_FULL",
                        StoreError::Input | StoreError::Payload(_) => "INVALID_INPUT",
                        StoreError::Conflict => "VERSION_CONFLICT",
                        _ => "PREREQUISITE_BLOCKED",
                    };
                    self.write(now,"command_rejected",Some(*id),json!({"reason":reason}),|tx|{tx.execute("UPDATE command_inbox SET status=?1,processed_at=?2,result=?3 WHERE id=?4",params![if reason=="VERSION_CONFLICT"{"conflict"}else{"rejected"},now,reason,id])?;Ok(())})?;
                }
                Err(e) => return Err(e),
            }
            processed += 1;
        }
        Ok(processed)
    }
    pub fn job(&self, id: i64) -> Result<Job, StoreError> {
        let job=self.connection.query_row("SELECT id,format,lane,opportunity_id,snapshot_id,stage,state_version,attempts_used,market_attempts,candidates_used,repairs_used,not_before,expires_at,current_attempt,context_json FROM jobs WHERE id=?1",[id],|r|Ok((Job{id:r.get(0)?,format:r.get(1)?,lane:r.get(2)?,opportunity:r.get(3)?,snapshot:r.get(4)?,stage:r.get(5)?,version:r.get(6)?,attempts:r.get(7)?,market_attempts:r.get(8)?,candidates:r.get(9)?,repairs:r.get(10)?,not_before:r.get(11)?,expires:r.get(12)?,attempt:r.get(13)?,context:Value::Null},r.get::<_,String>(14)?)))?;
        Ok(Job {
            context: serde_json::from_str(&job.1)?,
            ..job.0
        })
    }
    pub fn due_jobs(&self, now: i64) -> Result<Vec<i64>, StoreError> {
        Ok(self.connection.prepare("SELECT id FROM jobs WHERE stage IN('queued','preparing','evidence_ready','candidate_saved','validating','repair_queued','retry_wait') AND not_before<=?1 AND (expires_at>?1 OR stage IN('candidate_saved','validating')) ORDER BY not_before,id LIMIT 100")?.query_map([now],|r|r.get(0))?.collect::<Result<_,_>>()?)
    }
    pub fn transition(
        &mut self,
        job: &Job,
        stage: &str,
        reason: &str,
        due: i64,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(now,"job_transition",Some(job.id),json!({"before":job.stage,"after":stage,"reason":reason,"not_before":due}),|tx|{
            if tx.execute("UPDATE jobs SET stage=?1,terminal_reason=?2,not_before=?3,state_version=state_version+1 WHERE id=?4 AND state_version=?5",params![stage,reason,due,job.id,job.version])?!=1{return Err(StoreError::Conflict);}Ok(())
        })
    }
    pub fn bind_evidence(
        &mut self,
        job: &Job,
        snapshot: &EvidenceSnapshot,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(now,"evidence_bound",Some(job.id),json!({"snapshot_hash":snapshot.hash()}),|tx|{
            let id=insert_snapshot(tx,snapshot)?;
            if tx.execute("UPDATE jobs SET snapshot_id=?1,stage='evidence_ready',state_version=state_version+1 WHERE id=?2 AND state_version=?3",params![id,job.id,job.version])?!=1{return Err(StoreError::Conflict);}Ok(())
        })
    }
    pub fn received(&self, attempt: i64) -> Result<ReceivedAttempt, StoreError> {
        let payload: String = self.connection.query_row(
            "SELECT response_json FROM attempts WHERE id=?1",
            [attempt],
            |r| r.get(0),
        )?;
        let value: Value = serde_json::from_str(&payload)?;
        Ok(serde_json::from_value(value["received"].clone())?)
    }
    pub fn save_candidate(
        &mut self,
        job: &Job,
        attempt: i64,
        received: &ReceivedAttempt,
        now: i64,
    ) -> Result<bool, StoreError> {
        if received.raw().len() > 2097152 || received.content().is_some_and(|c| c.len() > 65536) {
            return Err(StoreError::Input);
        }
        self.write(now,"candidate_saved",Some(job.id),json!({"attempt":attempt,"raw_hash":content_hash(received.raw())}),|tx|{
            let expected:i64=tx.query_row("SELECT expected_version FROM attempts WHERE id=?1",[attempt],|r|r.get(0))?;
            let current:i64=tx.query_row("SELECT state_version FROM jobs WHERE id=?1",[job.id],|r|r.get(0))?;
            let response=received.response();
            let counted=response.is_some()||matches!(received,ReceivedAttempt::Error(e) if matches!(e.code,crate::providers::ProviderCode::NullContent|crate::providers::ProviderCode::EmptyContent|crate::providers::ProviderCode::MalformedResponse|crate::providers::ProviderCode::LengthFinish));
            tx.execute("UPDATE attempts SET finished_at=?1,outcome='received',certainty=?2,raw=?3,candidate=?4,response_json=?5,returned_model=?6,finish_category=?7,effective_limits=?8,provider_request_id=?9,candidate_counted=?10 WHERE id=?11 AND outcome='in_flight'",params![now,if matches!(received,ReceivedAttempt::Error(e) if e.certainty==crate::providers::DeliveryCertainty::OutcomeUnknown){"outcome_unknown"}else{"response_received"},received.raw(),received.content(),serde_json::to_string(&json!({"schema_version":1,"received":received}))?,response.map(|r|r.returned_model.as_str()),response.map(|r|format!("{:?}",r.finish)),response.map(|r|r.effective_output_tokens.to_string()),response.and_then(|r|r.provider_request_id.as_deref()),counted,attempt])?;
            let updated=tx.changes()==1;
            if updated {if let ReceivedAttempt::Error(error)=received {
                tx.execute("UPDATE attempts SET http_status=?1,retry_classification=?2 WHERE id=?3",params![error.http_status,format!("{:?}",crate::retry::classify(crate::retry::Operation::ModelPost,crate::retry::Failure::from(error))),attempt])?;
            }}
            if updated {if let Some(response)=response {
                for (label,value) in [("input",response.usage.input_tokens),("output",response.usage.output_tokens),("reasoning",response.usage.reasoning_tokens)] {if let Some(value)=value {counter(tx,"x_alpha_provider_tokens_total",&format!("kind=\"{label}\""),value.min(i64::MAX as u64) as i64)?;}}
                if response.reported_cost_usd.is_none(){counter(tx,"x_alpha_provider_unknown_cost_total","",1)?;}
                let elapsed=response.elapsed.as_millis();for bound in [1000_u128,5000,15000,60000,180000] {if elapsed<=bound {counter(tx,"x_alpha_provider_duration_milliseconds_bucket",&format!("le=\"{bound}\""),1)?;}}
                counter(tx,"x_alpha_provider_duration_milliseconds_bucket","le=\"+Inf\"",1)?;
            }}
            let active=updated&&current==expected&&job.version==expected&&job.expires>now&&job.stage=="generating";
            if active {
                tx.execute("UPDATE jobs SET stage='candidate_saved',candidates_used=candidates_used+?1 WHERE id=?2",params![counted,job.id])?;
            }
            counter(tx,"x_alpha_model_results_total",if active{"outcome=\"received\""}else{"outcome=\"late\""},1)?;Ok(active)
        })
    }
    pub fn save_failed_report(
        &mut self,
        job: &Job,
        report: &ValidationReport,
        now: i64,
    ) -> Result<(), StoreError> {
        let attempt = job.attempt.ok_or(StoreError::Input)?;
        self.write(now,"validation_failed",Some(job.id),json!({"attempt":attempt,"validator":report.validator_name}),|tx|{
            tx.execute("INSERT OR IGNORE INTO validation_reports(job_id,attempt_id,format,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?2,?3,1,?4,0,?5,?6)",params![job.id,attempt,job.format,report.policy_hash,serde_json::to_string(report)?,now])?;Ok(())
        })
    }
    pub fn commit_revision(
        &mut self,
        job: &Job,
        record: &RevisionRecord,
        now: i64,
    ) -> Result<i64, StoreError> {
        if !record.report.passed
            || record.format != job.format
            || record.expected_version != job.version as u32
        {
            return Err(StoreError::Conflict);
        }
        let attempt = job.attempt.ok_or(StoreError::Input)?;
        let snapshot = job.snapshot.ok_or(StoreError::Input)?;
        let received = self.received(attempt)?;
        let candidate = received.content().ok_or(StoreError::Input)?;
        let plan: Value = serde_json::from_str(candidate)?;
        let hash = content_hash(record.copy.as_bytes());
        if record.report.candidate_hash != hash
            || record.report.snapshot_hash != record.snapshot_hash
            || load_snapshot(self.read(), snapshot)?.hash() != record.snapshot_hash
        {
            return Err(StoreError::Input);
        }
        self.write(now,"revision_current",Some(job.id),json!({"snapshot":snapshot,"attempt":attempt,"content_hash":hash,"policy_hash":record.report.policy_hash}),|tx|{
            let current:i64=tx.query_row("SELECT state_version FROM jobs WHERE id=?1 AND stage IN('candidate_saved','validating')",[job.id],|r|r.get(0))?;
            if current!=job.version {return Err(StoreError::Conflict);}
            let delivered:Option<i64>=tx.query_row("SELECT d.id FROM drafts d JOIN (SELECT draft_id,revision,content_hash FROM short_revisions UNION ALL SELECT draft_id,revision,content_hash FROM article_revisions) r ON r.draft_id=d.id JOIN outbox_deliveries o ON o.draft_id=d.id AND o.revision=r.revision WHERE d.format=?1 AND d.lane=?2 AND r.content_hash=?3 AND o.package_purpose='review' AND o.state='delivered' ORDER BY d.id LIMIT 1",params![job.format,job.lane,hash],|r|r.get(0)).optional()?;
            if let Some(delivered)=delivered{
                tx.execute("INSERT OR IGNORE INTO validation_reports(job_id,attempt_id,format,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?2,?3,1,?4,1,?5,?6)",params![job.id,attempt,job.format,record.report.policy_hash,serde_json::to_string(&record.report)?,now])?;
                tx.execute("UPDATE jobs SET stage='deduplicated',state_version=state_version+1,terminal_reason='copy_already_delivered' WHERE id=?1",[job.id])?;
                event(tx,now,"draft_deduplicated",Some(job.id),&json!({"draft":delivered,"content_hash":hash}))?;
                return Ok(delivered);
            }
            tx.execute("INSERT INTO drafts(format,lane,job_id,lifecycle,created_at,expires_at) VALUES(?1,?2,?3,'working',?4,?5)",params![job.format,job.lane,job.id,now,job.expires])?;
            let draft=tx.last_insert_rowid();
            let common=params![draft,attempt,snapshot,candidate,plan.to_string(),record.copy,serde_json::to_string(&json!({"schema_version":1,"segments":record.segments}))?,record.prompt_hash,record.renderer_version,record.report.validator_version,record.report.policy_hash,hash,now];
            if job.format=="short" {
                tx.execute("INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'model',1,?13)",common)?;
            }else{
                tx.execute("INSERT INTO article_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at,word_count,references_json) VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'model',1,?13,?14,?15)",params![draft,attempt,snapshot,candidate,plan.to_string(),record.copy,serde_json::to_string(&json!({"schema_version":1,"segments":record.segments}))?,record.prompt_hash,record.renderer_version,record.report.validator_version,record.report.policy_hash,hash,now,record.report.measured.get("main_words").copied().unwrap_or(0) as i64,serde_json::to_string(&json!({"schema_version":1,"references":crate::sources::facts::source_references(&load_snapshot(tx,snapshot)?)}))?])?;
            }
            tx.execute("INSERT INTO validation_reports(job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?2,?3,?4,1,1,?5,1,?6,?7)",params![job.id,attempt,job.format,draft,record.report.policy_hash,serde_json::to_string(&record.report)?,now])?;
            tx.execute("UPDATE drafts SET current_revision=1,lifecycle='awaiting_delivery',state_version=state_version+1 WHERE id=?1",[draft])?;
            crate::telegram::deliver::enqueue_package(tx,draft,1,now)?;
            if let (Some(parent),Some(revision))=(job.context["parent_draft"].as_i64(),job.context["parent_revision"].as_u64()){
                let old:Option<(u32,String)>=tx.query_row("SELECT current_revision,lifecycle FROM drafts WHERE id=?1",[parent],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                tx.execute("UPDATE drafts SET parent_draft=?1 WHERE id=?2",params![parent,draft])?;
                if old.as_ref().is_some_and(|(current,state)|u64::from(*current)==revision&&matches!(state.as_str(),"awaiting_delivery"|"awaiting_review"|"delivery_uncertain")){
                    crate::telegram::review::cancel(tx,parent,revision as u32)?;
                    tx.execute("UPDATE drafts SET lifecycle='superseded',replacement_draft=?1,state_version=state_version+1 WHERE id=?2",params![draft,parent])?;
                    crate::telegram::review::status(tx,parent,revision as u32,"Superseded after the requested replacement validated.",now)?;
                }else{event(tx,now,"replacement_review_conflict",Some(parent),&json!({"replacement":draft,"prior_approval_preserved":true}))?;}
            }
            event(tx,now,"validation_passed",Some(job.id),&json!({"draft":draft,"attempt":attempt}))?;
            tx.execute("UPDATE jobs SET stage='complete',state_version=state_version+1 WHERE id=?1",[job.id])?;
            counter(tx,"x_alpha_jobs_completed_total","",1)?;Ok(draft)
        })
    }

    /// Editorial-memory read path (two-engines design section 8.3): the
    /// most recent shared copies, newest first, from existing tables only.
    /// `copy` is the exact approved text of the current revision;
    /// `shared_asserted_at` comes from the shared review action's result.
    pub fn recent_shared_copies(&self, limit: usize) -> Result<Vec<SharedCopy>, StoreError> {
        shared_copies(&self.connection, limit)
    }
}

/// Connection-level editorial-memory read, usable inside a review
/// transaction as well as from the controller.
pub(crate) fn shared_copies(
    connection: &Connection,
    limit: usize,
) -> Result<Vec<SharedCopy>, StoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let limit = limit.min(200) as i64;
    let rows: Vec<(i64, String, String, String, Option<String>)> = connection
        .prepare(
            "SELECT d.id, r.copy, r.plan_json, r.content_hash, \
                 (SELECT ra.result FROM review_actions ra WHERE ra.draft_id = d.id \
                  AND ra.action = 'shared' ORDER BY ra.id DESC LIMIT 1) \
                 FROM drafts d \
                 JOIN short_revisions r ON r.draft_id = d.id AND r.revision = d.current_revision \
                 WHERE d.lifecycle = 'shared_reported' \
                 ORDER BY d.created_at DESC, d.id DESC LIMIT ?1",
        )?
        .query_map([limit], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(draft_id, copy, plan_json, content_hash, result)| {
            let shared_asserted_at = result
                .as_deref()
                .and_then(|result| serde_json::from_str::<Value>(result).ok())
                .and_then(|value| value["asserted_at"].as_i64())
                .and_then(DateTime::from_timestamp_millis);
            SharedCopy {
                draft_id,
                copy,
                plan_json,
                content_hash,
                shared_asserted_at,
            }
        })
        .collect())
}
