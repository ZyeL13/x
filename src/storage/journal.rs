//! Durable implementation of the Phase 4 editorial checkpoint contract.
use super::{
    repository::utc,
    sqlite::{Store, StoreError},
};
use crate::{
    clock::Clock,
    editorial::journal::{EditorialJournal, JournalError, JournalEvent},
    retry::Operation,
};
use rusqlite::OptionalExtension;
use serde_json::json;

pub struct SqliteJournal<'a> {
    pub store: &'a mut Store,
    pub clock: &'a dyn Clock,
}
impl SqliteJournal<'_> {
    fn persist(&mut self, event: JournalEvent) -> Result<(), StoreError> {
        let now = self.clock.now_utc().timestamp_millis();
        match event {
            JournalEvent::Admitted { job, format, lane } => {
                let id = job.id.parse::<i64>().map_err(|_| StoreError::Input)?;
                let existing: Option<i64> = self
                    .store
                    .read()
                    .query_row("SELECT state_version FROM jobs WHERE id=?1", [id], |r| {
                        r.get(0)
                    })
                    .optional()?;
                if let Some(version) = existing {
                    if version != i64::from(job.expected_version) {
                        return Err(StoreError::Conflict);
                    }
                } else {
                    self.store.write(now,"job_admitted",Some(id),json!({"format":format}),|tx|{tx.execute("INSERT INTO jobs(id,format,lane,stage,not_before,created_at,expires_at) VALUES(?1,?2,?3,'queued',?4,?4,?5)",rusqlite::params![id,format,if lane==crate::domain::evidence::Lane::Market{"market"}else{"opportunity"},now,job.expires_at.timestamp_millis()])?;Ok(())})?;
                }
            }
            JournalEvent::EvidenceBound {
                job_id,
                snapshot_hash,
                policy_hash,
            } => {
                let id = job_id.parse::<i64>().map_err(|_| StoreError::Input)?;
                self.store.write(now,"evidence_bound",Some(id),json!({"snapshot_hash":snapshot_hash,"policy_hash":policy_hash}),|tx|{
                    let snapshot:i64=tx.query_row("SELECT id FROM source_snapshots WHERE content_hash=?1 ORDER BY id LIMIT 1",[&snapshot_hash],|r|r.get(0))?;
                    tx.execute("UPDATE jobs SET snapshot_id=?1,stage='evidence_ready' WHERE id=?2",(snapshot,id))?;Ok(())
                })?;
            }
            JournalEvent::Intent { job_id, request } => {
                let job = self
                    .store
                    .job(job_id.parse().map_err(|_| StoreError::Input)?)?;
                self.store.reserve_operation(
                    Some(&job),
                    Operation::ModelPost,
                    serde_json::to_value(request)?,
                    now,
                    8,
                    6000,
                )?;
            }
            JournalEvent::CandidateSaved {
                job_id, received, ..
            } => {
                let job = self
                    .store
                    .job(job_id.parse().map_err(|_| StoreError::Input)?)?;
                self.store.save_candidate(
                    &job,
                    job.attempt.ok_or(StoreError::Input)?,
                    &received,
                    now,
                )?;
            }
            JournalEvent::Report { job_id, report, .. } => {
                let job = self
                    .store
                    .job(job_id.parse().map_err(|_| StoreError::Input)?)?;
                if report.passed {
                    // A passing report is checkpointed privately; its accepted row is committed with the revision/outbox.
                    self.store.write(now,"validation_checkpoint",Some(job.id),json!({"passed":true}),|tx|{tx.execute("UPDATE attempts SET response_json=json_set(response_json,'$.validation_checkpoint',json(?1)) WHERE id=?2",(serde_json::to_string(&report)?,job.attempt))?;Ok(())})?;
                } else {
                    self.store.save_failed_report(&job, &report, now)?;
                }
            }
            JournalEvent::RepairQueued { job_id, due } => {
                let job = self
                    .store
                    .job(job_id.parse().map_err(|_| StoreError::Input)?)?;
                self.store.transition(
                    &job,
                    "repair_queued",
                    "editorial_repair",
                    due.timestamp_millis(),
                    now,
                )?;
            }
            JournalEvent::Failed { job_id, reason } => {
                let job = self
                    .store
                    .job(job_id.parse().map_err(|_| StoreError::Input)?)?;
                self.store
                    .transition(&job, "quality_failed", &reason, now, now)?;
            }
            JournalEvent::Deduplicated {
                job_id,
                revision_id,
            } => {
                let job = self
                    .store
                    .job(job_id.parse().map_err(|_| StoreError::Input)?)?;
                self.store
                    .transition(&job, "deduplicated", &revision_id, now, now)?;
            }
            JournalEvent::Validated(mut record) => {
                let job = self
                    .store
                    .job(record.job_id.parse().map_err(|_| StoreError::Input)?)?;
                record.expected_version = job.version as u32;
                self.store.commit_revision(&job, &record, now)?;
            }
        }
        let _ = utc(now)?;
        Ok(())
    }
}
impl EditorialJournal for SqliteJournal<'_> {
    fn record(&mut self, event: JournalEvent) -> Result<(), JournalError> {
        self.persist(event).map_err(|_| JournalError)
    }
}
