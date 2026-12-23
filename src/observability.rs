//! Offline read models. Pass `Store::read()` or a `storage::sqlite::reader()` connection.
//! Each read owns one deferred transaction; the supplied UTC time is the observation time.
use crate::{
    domain::errors::{AppError, ErrorCode},
    retry::{BreakerState, Services},
    storage::sqlite::StoreError,
};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tracing_subscriber::util::SubscriberInitExt;

/// Static INFO level; callers emit reviewed fields, never request/error displays.
pub fn init_json() -> Result<(), AppError> {
    tracing_subscriber::fmt()
        .json()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .finish()
        .try_init()
        .map_err(|_| {
            AppError::new(
                ErrorCode::ObservabilityFailed,
                "Cannot initialize structured logging.",
            )
        })
}
pub fn fingerprint(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))[..12].to_owned()
}

pub const DAILY_MODEL_POST_CAP: u64 = 8;

/// Outcomes are independent: one job can validate, deliver, and receive approval.
/// Validation counts jobs with a passing report, failure counts terminal quality/input
/// failures, and delivery counts jobs with a fully delivered review package. Review
/// counts require an applied human action and survive subsequent revision changes.
/// Expired and blocked counts describe current job/draft/review-package state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentCounts {
    pub lane: &'static str,
    pub format: &'static str,
    pub validated: u64,
    pub failed: u64,
    pub rejected: u64,
    pub delivered: u64,
    pub approved: u64,
    pub expired: u64,
    pub blocked: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyPostUsage {
    pub utc_day: NaiveDate,
    /// Every reservation counts, including failed, in-flight, and unknown attempts.
    pub used: u64,
    pub cap: u64,
}
impl DailyPostUsage {
    pub fn remaining(&self) -> u64 {
        self.cap.saturating_sub(self.used)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueDepths {
    /// Only jobs at the initial queued stage.
    pub queued_jobs: u64,
    /// The same unresolved stages used by repository admission capacity checks.
    pub pending_jobs: u64,
    pub due_jobs: u64,
    pub blocked_jobs: u64,
    /// Includes ready drafts, matching the repository's undecided-draft bound.
    pub undecided_drafts: u64,
    pub pending_outbox_parts: u64,
    pub uncertain_outbox_parts: u64,
    pub oldest_due_job_age_millis: Option<u64>,
    pub oldest_review_age_millis: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetryCounts {
    pub decisions: u64,
    pub scheduled: u64,
    pub exhausted: u64,
    pub repairs_requested: u64,
    /// Transitions into a new open interval, including failed half-open probes.
    pub breaker_openings: u64,
}

/// An existing durable counter or bucket, with its original stored labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricTotal {
    pub name: String,
    pub labels: String,
    pub value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsSnapshot {
    pub at: DateTime<Utc>,
    /// Always contains the four bounded lane/format combinations, including zeros.
    pub content: Vec<ContentCounts>,
    pub daily_model_posts: DailyPostUsage,
    pub retries: RetryCounts,
    pub queues: QueueDepths,
    pub totals: Vec<MetricTotal>,
}
impl MetricsSnapshot {
    /// The connection must not already have an active transaction.
    pub fn read(connection: &Connection, at: DateTime<Utc>) -> Result<Self, StoreError> {
        read_snapshot(connection, |tx| Self::from_snapshot(tx, at))
    }

    fn from_snapshot(tx: &Transaction<'_>, at: DateTime<Utc>) -> Result<Self, StoreError> {
        let mut content = Vec::with_capacity(4);
        for lane in ["market", "opportunity"] {
            for format in ["short", "article"] {
                let counts = tx.query_row(
                    "SELECT
                       coalesce(sum(EXISTS(SELECT 1 FROM validation_reports v WHERE v.job_id=j.id AND v.passed=1)),0),
                       coalesce(sum(j.stage IN('quality_failed','input_failed')),0),
                       coalesce(sum(EXISTS(SELECT 1 FROM audit_events a WHERE a.draft_id=d.id AND a.event_type='human_review' AND json_extract(a.details,'$.data.action')='reject' AND json_extract(a.details,'$.data.result.status')='applied')),0),
                       coalesce(sum(EXISTS(SELECT 1 FROM outbox_deliveries o WHERE o.draft_id=d.id AND o.package_purpose='review' AND o.state='delivered')),0),
                       coalesce(sum(EXISTS(SELECT 1 FROM audit_events a WHERE a.draft_id=d.id AND a.event_type='human_review' AND json_extract(a.details,'$.data.action')='approve' AND json_extract(a.details,'$.data.result.status')='applied')),0),
                       coalesce(sum(j.stage='expired' OR coalesce(d.lifecycle='expired',0)),0),
                       coalesce(sum(j.stage='blocked' OR coalesce(d.lifecycle='blocked',0) OR EXISTS(SELECT 1 FROM outbox_deliveries o WHERE o.draft_id=d.id AND o.revision=d.current_revision AND o.package_purpose='review' AND o.state IN('blocked_package','blocked_destination'))),0)
                     FROM jobs j LEFT JOIN drafts d ON d.job_id=j.id WHERE j.lane=?1 AND j.format=?2",
                    (lane, format),
                    |r| Ok(ContentCounts {
                        lane, format, validated:read_count(r,0)?, failed:read_count(r,1)?, rejected:read_count(r,2)?,
                        delivered:read_count(r,3)?, approved:read_count(r,4)?, expired:read_count(r,5)?, blocked:read_count(r,6)?,
                    }),
                )?;
                content.push(counts);
            }
        }
        let utc_day = at.date_naive();
        let used = tx.query_row(
            "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",
            [utc_day.to_string()],
            |r| read_count(r, 0),
        )?;
        let retries = tx.query_row(
            "SELECT
               coalesce(sum(event_type IN('retry_decision','send_retry_decision','telegram_read_retry','source_retry_reconciled')),0),
               coalesce(sum((event_type IN('retry_decision','send_retry_decision','source_retry_reconciled','operation_unknown') AND (json_extract(details,'$.data.decision') LIKE 'RetryAt(%' OR json_extract(details,'$.data.decision') LIKE 'QuotaAt(%')) OR (event_type='telegram_read_retry' AND json_extract(details,'$.data.blocked')=0)),0),
               coalesce(sum(event_type IN('retry_decision','send_retry_decision','source_retry_reconciled') AND json_extract(details,'$.data.decision')='Exhausted'),0),
               coalesce(sum(event_type='job_transition' AND json_extract(details,'$.data.after')='repair_queued' AND json_extract(details,'$.data.reason')='editorial_repair'),0),
               coalesce(sum(event_type='service_outcome' AND json_type(details,'$.data.after.breaker.state.Open')='object' AND (json_extract(details,'$.data.before.breaker.state.Open.until') IS NOT json_extract(details,'$.data.after.breaker.state.Open.until'))),0)
             FROM audit_events",
            [],
            |r| Ok(RetryCounts { decisions:read_count(r,0)?, scheduled:read_count(r,1)?, exhausted:read_count(r,2)?, repairs_requested:read_count(r,3)?, breaker_openings:read_count(r,4)? }),
        )?;
        let queues = tx.query_row(
            "SELECT
               (SELECT count(*) FROM jobs WHERE stage='queued'),
               (SELECT count(*) FROM jobs WHERE stage IN('queued','preparing','fetching','evidence_ready','generating','candidate_saved','validating','repair_queued','retry_wait','blocked')),
               (SELECT count(*) FROM jobs WHERE stage IN('queued','preparing','evidence_ready','candidate_saved','validating','repair_queued','retry_wait') AND not_before<=?1 AND (expires_at>?1 OR stage IN('candidate_saved','validating'))),
               (SELECT count(*) FROM jobs WHERE stage='blocked'),
               (SELECT count(*) FROM drafts WHERE lifecycle IN('awaiting_delivery','delivery_uncertain','awaiting_review','ready')),
               (SELECT count(*) FROM outbox_parts WHERE state='pending'),
               (SELECT count(*) FROM outbox_parts WHERE state='uncertain'),
               (SELECT min(created_at) FROM jobs WHERE stage IN('queued','preparing','evidence_ready','candidate_saved','validating','repair_queued','retry_wait') AND not_before<=?1 AND (expires_at>?1 OR stage IN('candidate_saved','validating'))),
               (SELECT min(created_at) FROM drafts WHERE lifecycle IN('awaiting_delivery','delivery_uncertain','awaiting_review','ready'))",
            [at.timestamp_millis()],
            |r| Ok(QueueDepths {
                queued_jobs:read_count(r,0)?, pending_jobs:read_count(r,1)?, due_jobs:read_count(r,2)?, blocked_jobs:read_count(r,3)?,
                undecided_drafts:read_count(r,4)?, pending_outbox_parts:read_count(r,5)?, uncertain_outbox_parts:read_count(r,6)?,
                oldest_due_job_age_millis:age_millis(at,r.get(7)?), oldest_review_age_millis:age_millis(at,r.get(8)?),
            }),
        )?;
        let totals = tx
            .prepare("SELECT name,labels,value FROM metric_totals ORDER BY name,labels")?
            .query_map([], |r| {
                Ok(MetricTotal {
                    name: r.get(0)?,
                    labels: r.get(1)?,
                    value: read_count(r, 2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(Self {
            at,
            content,
            daily_model_posts: DailyPostUsage {
                utc_day,
                used,
                cap: DAILY_MODEL_POST_CAP,
            },
            retries,
            queues,
            totals,
        })
    }
}

/// Canonical stored history, including its versioned details. Treat these values
/// as private audit data; the short rendering prints references rather than bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub schema_version: u32,
    pub event_type: String,
    pub actor: String,
    pub entity_id: Option<i64>,
    pub state_before: Option<String>,
    pub state_after: Option<String>,
    pub reason_code: Option<String>,
    pub snapshot_id: Option<i64>,
    pub draft_id: Option<i64>,
    pub revision: Option<u32>,
    pub attempt_id: Option<i64>,
    pub delivery_id: Option<i64>,
    pub content_hash: Option<String>,
    pub prompt_hash: Option<String>,
    pub policy_hash: Option<String>,
    pub details: Value,
}
impl AuditEvent {
    fn from_row(row: &Row<'_>) -> Result<Self, StoreError> {
        let raw: String = row.get(17)?;
        Ok(Self {
            id: row.get(0)?,
            at: crate::storage::repository::utc(row.get(1)?)?,
            schema_version: row.get(2)?,
            event_type: row.get(3)?,
            actor: row.get(4)?,
            entity_id: row.get(5)?,
            state_before: row.get(6)?,
            state_after: row.get(7)?,
            reason_code: row.get(8)?,
            snapshot_id: row.get(9)?,
            draft_id: row.get(10)?,
            revision: row.get(11)?,
            attempt_id: row.get(12)?,
            delivery_id: row.get(13)?,
            content_hash: row.get(14)?,
            prompt_hash: row.get(15)?,
            policy_hash: row.get(16)?,
            details: serde_json::from_str(&raw)?,
        })
    }
}

/// Filters combine with AND. The UTC range is half-open: `from <= time < until`.
/// A draft filter includes its originating job, attempts, deliveries, and commands,
/// so evidence/validation events before the draft existed remain in its history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditQuery {
    pub draft_id: Option<i64>,
    pub event_type: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditSnapshot {
    pub at: DateTime<Utc>,
    pub events: Vec<AuditEvent>,
}

impl AuditQuery {
    pub fn execute(
        &self,
        connection: &Connection,
        at: DateTime<Utc>,
    ) -> Result<AuditSnapshot, StoreError> {
        self.validate()?;
        read_snapshot(connection, |tx| {
            Ok(AuditSnapshot {
                at,
                events: self.events(tx)?,
            })
        })
    }

    fn validate(&self) -> Result<(), StoreError> {
        if self.draft_id.is_some_and(|id| id <= 0)
            || self
                .from
                .zip(self.until)
                .is_some_and(|(from, until)| from > until)
            || self.event_type.as_ref().is_some_and(|kind| {
                kind.is_empty() || kind.len() > 128 || kind.chars().any(char::is_control)
            })
        {
            return Err(StoreError::Input);
        }
        Ok(())
    }

    fn events(&self, tx: &Transaction<'_>) -> Result<Vec<AuditEvent>, StoreError> {
        // entity_id is polymorphic. Only interpret it using the event's known
        // owner type; equal numeric IDs in different tables are unrelated.
        let mut statement = tx.prepare(
            "WITH target_draft AS (SELECT id,job_id FROM drafts WHERE id=?1),
             target_job AS (SELECT j.* FROM jobs j JOIN target_draft d ON d.job_id=j.id),
             target_delivery AS (SELECT id FROM outbox_deliveries WHERE draft_id=?1),
             target_part AS (SELECT id FROM outbox_parts WHERE delivery_id IN(SELECT id FROM target_delivery)),
             target_attempt AS (SELECT id FROM attempts WHERE job_id IN(SELECT id FROM target_job) OR part_id IN(SELECT id FROM target_part)),
             target_command AS (SELECT id FROM command_inbox WHERE id IN(SELECT command_id FROM target_job)
                 OR json_extract(payload,'$.command.draft')=?1
                 OR json_extract(payload,'$.command.part') IN(SELECT id FROM target_part)
                 OR json_extract(payload,'$.command.job') IN(SELECT id FROM target_job))
             SELECT a.id,a.at_utc,a.schema_version,a.event_type,a.actor,a.entity_id,
                    a.state_before,a.state_after,a.reason_code,a.snapshot_id,a.draft_id,
                    a.revision,a.attempt_id,a.delivery_id,a.content_hash,a.prompt_hash,a.policy_hash,
                    a.details
             FROM audit_events a
             WHERE (?1 IS NULL OR
                 a.draft_id=?1 OR a.delivery_id IN(SELECT id FROM target_delivery)
                 OR a.attempt_id IN(SELECT id FROM target_attempt)
                 OR (a.event_type IN('job_admitted','job_transition','evidence_bound','operation_started',
                     'request_persisted','candidate_saved','validation_started','validation_failed',
                     'validation_passed','revision_current','draft_deduplicated','repair_started',
                     'retry_decision','source_result','source_failed','operation_unknown','source_retry_reconciled',
                     'research.cycle_completed','research.brief_emitted',
                     'persona.evaluated','persona.verdict_corrected')
                     AND a.entity_id IN(SELECT id FROM target_job))
                 OR (a.event_type IN('draft_expired','legacy_package_prepared','replacement_review_conflict',
                     'human_review','human_new_destination','outbox_enqueued','telegram_review_outcome') AND a.entity_id=?1)
                 OR (a.event_type IN('send_started','send_result','send_retry_decision','human_found','human_resend')
                     AND a.entity_id IN(SELECT id FROM target_part))
                 OR (a.event_type IN('delivery_expired','delivery_destination_blocked')
                     AND a.entity_id IN(SELECT id FROM target_delivery))
                 OR (a.event_type IN('command_processed','command_rejected')
                     AND a.entity_id IN(SELECT id FROM target_command))
                 OR (a.event_type='telegram_inbox_handled' AND a.entity_id IN(SELECT id FROM telegram_inbox WHERE draft_id=?1)))
               AND (?2 IS NULL OR a.event_type=?2)
               AND (?3 IS NULL OR a.at_utc>=?3)
               AND (?4 IS NULL OR a.at_utc<?4)
             ORDER BY a.at_utc,a.id LIMIT 10000",
        )?;
        let mut rows = statement.query(params![
            self.draft_id,
            self.event_type.as_deref(),
            self.from.map(|time| time.timestamp_millis()),
            self.until.map(|time| time.timestamp_millis()),
        ])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(AuditEvent::from_row(row)?);
        }
        Ok(events)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftFate {
    pub at: DateTime<Utc>,
    pub draft_id: i64,
    /// None means this draft is absent, rather than an inferred terminal fate.
    pub lifecycle: Option<String>,
    pub current_revision: Option<u32>,
    /// History without event-type/time filters, ordered by UTC then
    /// ID, bounded at the oldest 10,000 matching events (a memory
    /// guard; a single draft's fate is far below that bound).
    pub events: Vec<AuditEvent>,
}
impl DraftFate {
    pub fn read(
        connection: &Connection,
        draft_id: i64,
        at: DateTime<Utc>,
    ) -> Result<Self, StoreError> {
        let query = AuditQuery {
            draft_id: Some(draft_id),
            ..AuditQuery::default()
        };
        query.validate()?;
        read_snapshot(connection, |tx| {
            let state: Option<(String, Option<u32>)> = tx
                .query_row(
                    "SELECT lifecycle,current_revision FROM drafts WHERE id=?1",
                    [draft_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (lifecycle, current_revision) =
                state.map_or((None, None), |(state, revision)| (Some(state), revision));
            Ok(Self {
                at,
                draft_id,
                lifecycle,
                current_revision,
                events: query.events(tx)?,
            })
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceHealth {
    pub generation_paused: bool,
    pub pause_reason: Option<String>,
    pub clock_blocked: bool,
    pub stopping: bool,
    pub last_healthy_tick: DateTime<Utc>,
    pub restore_epoch: u64,
    pub backup_due: Option<DateTime<Utc>>,
    pub backup_attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakerHealth {
    pub service: &'static str,
    /// Model POSTs and metadata GETs share the persisted provider breaker.
    pub operations: &'static [&'static str],
    /// Recorded state, including an elapsed open interval awaiting a probe.
    pub state: BreakerState,
    pub consecutive_transient_failures: u32,
    pub failed_probes: u32,
    pub not_before: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistentBlocker {
    pub service: &'static str,
    pub reason: Option<String>,
    pub until: Option<DateTime<Utc>>,
    /// A recorded quota blocker may be awaiting reevaluation after its reset.
    pub active: bool,
}

/// Persisted activity is evidence of past progress or an unresolved intent. It
/// cannot establish that a thread/process is currently alive. Receiver dispatch
/// and individual worker heartbeats are not persisted by the existing controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerActivity {
    pub role: &'static str,
    pub in_flight: Option<u64>,
    pub oldest_in_flight_at: Option<DateTime<Utc>>,
    pub last_started_at: Option<DateTime<Utc>>,
    pub last_result_at: Option<DateTime<Utc>>,
    pub last_outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthSnapshot {
    pub at: DateTime<Utc>,
    pub service_state: ServiceHealth,
    pub last_successful_backup: Option<DateTime<Utc>>,
    pub pending_commands: u64,
    pub pending_telegram_updates: u64,
    /// Includes both the CLI command inbox and the Telegram inbox.
    pub oldest_unprocessed_inbox_at: Option<DateTime<Utc>>,
    pub oldest_unprocessed_inbox_age_millis: Option<u64>,
    pub last_controller_heartbeat_at: Option<DateTime<Utc>>,
    pub breakers: Vec<BreakerHealth>,
    pub workers: Vec<WorkerActivity>,
    pub blockers: Vec<PersistentBlocker>,
}
impl HealthSnapshot {
    pub fn read(connection: &Connection, at: DateTime<Utc>) -> Result<Self, StoreError> {
        read_snapshot(connection, |tx| {
            let service_state = tx.query_row(
                "SELECT generation_paused,pause_reason,clock_blocked,stopping,last_healthy_tick,restore_epoch,backup_due,backup_attempts FROM service_state",
                [],
                |r| Ok(ServiceHealth {
                    generation_paused:r.get(0)?, pause_reason:r.get(1)?, clock_blocked:r.get(2)?, stopping:r.get(3)?,
                    last_healthy_tick:stored_instant(r,4)?, restore_epoch:read_count(r,5)?, backup_due:optional_instant(r,6)?, backup_attempts:r.get(7)?,
                }),
            )?;
            // Manual and worker backups have different existing audit envelopes.
            // Read their verified completion receipts, never backup-file mtimes.
            let last_successful_backup = tx.query_row(
                "SELECT max(coalesce(json_extract(details,'$.data.receipt.completed_at'),json_extract(details,'$.data.completed_at'),at_utc))
                 FROM audit_events WHERE event_type='backup_result'
                 AND (json_extract(details,'$.data.success')=1 OR json_type(details,'$.data.checksum')='text')",
                [], |r| optional_instant(r,0),
            )?;
            let (pending_commands,pending_telegram_updates,oldest_unprocessed_inbox_at) = tx.query_row(
                "SELECT (SELECT count(*) FROM command_inbox WHERE status='pending'),
                 (SELECT count(*) FROM telegram_inbox WHERE handled_at IS NULL),
                 (SELECT min(at) FROM (SELECT submitted_at AS at FROM command_inbox WHERE status='pending'
                    UNION ALL SELECT received_at AS at FROM telegram_inbox WHERE handled_at IS NULL))",
                [], |r| Ok((read_count(r,0)?,read_count(r,1)?,optional_instant(r,2)?)),
            )?;
            let last_controller_heartbeat_at = tx.query_row(
                "SELECT max(at_utc) FROM audit_events WHERE event_type='heartbeat'",
                [],
                |r| optional_instant(r, 0),
            )?;
            let raw: String =
                tx.query_row("SELECT breakers_json FROM service_state", [], |r| r.get(0))?;
            // Match Store::services(): corrupt persisted state reads
            // as blocked/quota-unknown, never as healthy or an error.
            let services: Services = Services::parse_persisted(&raw);
            let mut breakers = Vec::with_capacity(2);
            let mut blockers = Vec::new();
            for (name, operations, service) in [
                ("market", &["market_get"][..], services.market),
                (
                    "provider",
                    &["model_post", "metadata_get"][..],
                    services.provider,
                ),
            ] {
                breakers.push(BreakerHealth {
                    service: name,
                    operations,
                    state: service.breaker.state,
                    consecutive_transient_failures: service.breaker.consecutive_transient_failures,
                    failed_probes: service.breaker.failed_probes,
                    not_before: service.not_before,
                });
                if let Some(reason) = service.blocker {
                    blockers.push(PersistentBlocker {
                        service: name,
                        reason: Some(reason),
                        until: service.blocked_until,
                        active: service.blocked_until.is_none_or(|until| at < until),
                    });
                }
            }
            let telegram = crate::telegram::deliver::state(tx)?;
            for (name, blocked, operation) in [
                ("telegram_setup", telegram.setup_blocked, "setup"),
                ("telegram_receive", telegram.poll_blocked, "getUpdates"),
                ("telegram_send", telegram.send_blocked, "send"),
            ] {
                if blocked {
                    let reason = if operation == "send" {
                        tx.query_row("SELECT json_extract(details,'$.data.code') FROM audit_events WHERE event_type='send_result' AND json_type(details,'$.data.code')='text' ORDER BY at_utc DESC,id DESC LIMIT 1", [], |r| r.get(0)).optional()?
                    } else {
                        tx.query_row("SELECT code FROM telegram_read_failures WHERE operation=?1 ORDER BY at_utc DESC,id DESC LIMIT 1", [operation], |r| r.get(0)).optional()?
                    };
                    blockers.push(PersistentBlocker {
                        service: name,
                        reason,
                        until: None,
                        active: true,
                    });
                }
            }
            let workers = vec![
                worker_activity(tx, "content")?,
                worker_activity(tx, "telegram_send")?,
                WorkerActivity {
                    role: "telegram_receive",
                    in_flight: None,
                    oldest_in_flight_at: None,
                    last_started_at: None,
                    last_result_at: telegram
                        .last_poll_at
                        .map(crate::storage::repository::utc)
                        .transpose()?,
                    last_outcome: telegram.last_poll,
                },
            ];
            Ok(Self {
                at,
                service_state,
                last_successful_backup,
                pending_commands,
                pending_telegram_updates,
                oldest_unprocessed_inbox_at,
                oldest_unprocessed_inbox_age_millis: age_millis(
                    at,
                    oldest_unprocessed_inbox_at.map(|time| time.timestamp_millis()),
                ),
                last_controller_heartbeat_at,
                breakers,
                workers,
                blockers,
            })
        })
    }
}

impl MetricsSnapshot {
    pub fn render_text(&self) -> String {
        let mut lines = vec![format!("Metrics at {}", self.at.to_rfc3339())];
        for count in &self.content {
            lines.push(format!(
                "{}/{}: validated={} failed={} rejected={} delivered={} approved={} expired={} blocked={}",
                count.lane, count.format, count.validated, count.failed, count.rejected,
                count.delivered, count.approved, count.expired, count.blocked,
            ));
        }
        lines.push(format!(
            "Model POSTs {} UTC: {}/{} used, {} remaining",
            self.daily_model_posts.utc_day,
            self.daily_model_posts.used,
            self.daily_model_posts.cap,
            self.daily_model_posts.remaining(),
        ));
        lines.push(format!(
            "Retries: decisions={} scheduled={} exhausted={} repairs_requested={} breaker_openings={}",
            self.retries.decisions, self.retries.scheduled, self.retries.exhausted,
            self.retries.repairs_requested, self.retries.breaker_openings,
        ));
        for (name, value) in [
            ("Queued jobs", self.queues.queued_jobs),
            ("Pending jobs", self.queues.pending_jobs),
            ("Due jobs", self.queues.due_jobs),
            ("Blocked jobs", self.queues.blocked_jobs),
            ("Undecided drafts", self.queues.undecided_drafts),
            ("Pending outbox parts", self.queues.pending_outbox_parts),
            ("Uncertain outbox parts", self.queues.uncertain_outbox_parts),
        ] {
            lines.push(format!("{name}: {value}"));
        }
        lines.push(format!(
            "Oldest due job age: {}",
            render_age(self.queues.oldest_due_job_age_millis)
        ));
        lines.push(format!(
            "Oldest review age: {}",
            render_age(self.queues.oldest_review_age_millis)
        ));
        for total in &self.totals {
            let labels = if total.labels.is_empty() {
                String::new()
            } else {
                format!("{{{}}}", one_line(&total.labels))
            };
            lines.push(format!(
                "{}{} {}",
                one_line(&total.name),
                labels,
                total.value
            ));
        }
        text_lines(lines)
    }
}

impl AuditSnapshot {
    /// A compact timeline; full private details remain available in `events`.
    pub fn render_text(&self) -> String {
        let mut lines = vec![format!(
            "Audit at {}: {} events",
            self.at.to_rfc3339(),
            self.events.len()
        )];
        render_events(&mut lines, &self.events);
        text_lines(lines)
    }
}

impl DraftFate {
    pub fn render_text(&self) -> String {
        let mut lines = vec![format!(
            "Draft {} at {}: state={} revision={}",
            self.draft_id,
            self.at.to_rfc3339(),
            self.lifecycle
                .as_deref()
                .map(one_line)
                .unwrap_or_else(|| "absent".into()),
            self.current_revision
                .map_or_else(|| "none".into(), |revision| revision.to_string()),
        )];
        render_events(&mut lines, &self.events);
        text_lines(lines)
    }
}

impl HealthSnapshot {
    pub fn render_text(&self) -> String {
        let mut lines = vec![format!("Health at {}", self.at.to_rfc3339())];
        lines.push(format!(
            "Generation: {} (reason={})",
            if self.service_state.generation_paused {
                "paused"
            } else {
                "running"
            },
            self.service_state
                .pause_reason
                .as_deref()
                .map(one_line)
                .unwrap_or_else(|| "none".into()),
        ));
        lines.push(format!(
            "Clock blocked: {}",
            self.service_state.clock_blocked
        ));
        lines.push(format!("Stopping: {}", self.service_state.stopping));
        lines.push(format!(
            "Last healthy tick: {}",
            self.service_state.last_healthy_tick.to_rfc3339()
        ));
        lines.push(format!(
            "Last controller heartbeat: {}",
            render_time(self.last_controller_heartbeat_at)
        ));
        lines.push(format!(
            "Last successful backup: {}",
            self.last_successful_backup
                .map_or_else(|| "never recorded".into(), |at| at.to_rfc3339())
        ));
        lines.push(format!(
            "Backup due: {} (attempts={})",
            render_time(self.service_state.backup_due),
            self.service_state.backup_attempts
        ));
        lines.push(format!("Pending command inbox: {}", self.pending_commands));
        lines.push(format!(
            "Pending Telegram inbox: {}",
            self.pending_telegram_updates
        ));
        lines.push(format!(
            "Oldest unprocessed inbox age: {}",
            render_age(self.oldest_unprocessed_inbox_age_millis)
        ));
        for breaker in &self.breakers {
            let state = match breaker.state {
                BreakerState::Closed => "closed".into(),
                BreakerState::HalfOpen => "half-open probe reserved".into(),
                BreakerState::Open { until } => format!("open until {}", until.to_rfc3339()),
            };
            lines.push(format!(
                "Breaker {} ({}): {} (transient_failures={} failed_probes={} not_before={})",
                breaker.service,
                breaker.operations.join(", "),
                state,
                breaker.consecutive_transient_failures,
                breaker.failed_probes,
                render_time(breaker.not_before),
            ));
        }
        lines.push(
            "Worker liveness: individual alive flags are not recorded; persisted activity follows"
                .into(),
        );
        for worker in &self.workers {
            lines.push(format!(
                "Worker {}: in_flight={} oldest_intent={} last_start={} last_result={} outcome={}",
                worker.role,
                worker
                    .in_flight
                    .map_or_else(|| "unknown".into(), |count| count.to_string()),
                render_time(worker.oldest_in_flight_at),
                render_time(worker.last_started_at),
                render_time(worker.last_result_at),
                worker
                    .last_outcome
                    .as_deref()
                    .map(one_line)
                    .unwrap_or_else(|| "none".into()),
            ));
        }
        if self.blockers.is_empty() {
            lines.push("Persistent blockers: none".into());
        }
        for blocker in &self.blockers {
            lines.push(format!(
                "Blocker {}: reason={} until={} active={}",
                blocker.service,
                blocker
                    .reason
                    .as_deref()
                    .map(one_line)
                    .unwrap_or_else(|| "not recorded".into()),
                render_time(blocker.until),
                blocker.active,
            ));
        }
        text_lines(lines)
    }
}

fn render_events(lines: &mut Vec<String>, events: &[AuditEvent]) {
    if events.is_empty() {
        lines.push("No recorded events.".into());
    }
    for event in events {
        let mut line = format!(
            "{} #{} {}",
            event.at.to_rfc3339(),
            event.id,
            one_line(&event.event_type)
        );
        for (name, id) in [
            ("entity", event.entity_id),
            ("draft", event.draft_id),
            ("attempt", event.attempt_id),
            ("delivery", event.delivery_id),
        ] {
            if let Some(id) = id {
                line.push_str(&format!(" {name}={id}"));
            }
        }
        if let Some(revision) = event.revision {
            line.push_str(&format!(" revision={revision}"));
        }
        let data = &event.details["data"];
        if let Some(action @ ("approve" | "reject" | "edit" | "regenerate" | "shared")) =
            data["action"].as_str()
        {
            line.push_str(&format!(" action={action}"));
        }
        if let Some(
            status @ ("applied" | "already_applied" | "rejected" | "conflict" | "ignored"),
        ) = data["result"]["status"].as_str()
        {
            line.push_str(&format!(" result={status}"));
        }
        lines.push(line);
    }
}

fn render_time(at: Option<DateTime<Utc>>) -> String {
    at.map_or_else(|| "not recorded".into(), |time| time.to_rfc3339())
}

fn render_age(age: Option<u64>) -> String {
    age.map_or_else(|| "none".into(), |millis| format!("{millis} ms"))
}

fn one_line(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn text_lines(lines: Vec<String>) -> String {
    lines.join("\n") + "\n"
}

fn worker_activity(tx: &Transaction<'_>, role: &'static str) -> Result<WorkerActivity, StoreError> {
    Ok(tx.query_row(
        "WITH work AS (SELECT * FROM attempts WHERE (?1='content' AND operation IN('market','model','metadata','backup')) OR (?1='telegram_send' AND operation='send'))
         SELECT (SELECT count(*) FROM work WHERE outcome='in_flight'),
           (SELECT min(started_at) FROM work WHERE outcome='in_flight'),
           (SELECT max(started_at) FROM work), (SELECT max(finished_at) FROM work),
           (SELECT outcome FROM work WHERE finished_at IS NOT NULL ORDER BY finished_at DESC,id DESC LIMIT 1)",
        [role], |r| Ok(WorkerActivity {
            role, in_flight:Some(read_count(r,0)?), oldest_in_flight_at:optional_instant(r,1)?, last_started_at:optional_instant(r,2)?,
            last_result_at:optional_instant(r,3)?, last_outcome:r.get(4)?,
        }),
    )?)
}

fn read_count(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

fn stored_instant(row: &Row<'_>, index: usize) -> rusqlite::Result<DateTime<Utc>> {
    let millis: i64 = row.get(index)?;
    DateTime::from_timestamp_millis(millis)
        .ok_or(rusqlite::Error::IntegralValueOutOfRange(index, millis))
}

fn optional_instant(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<DateTime<Utc>>> {
    if row.get::<_, Option<i64>>(index)?.is_some() {
        stored_instant(row, index).map(Some)
    } else {
        Ok(None)
    }
}

fn read_snapshot<T>(
    connection: &Connection,
    read: impl FnOnce(&Transaction<'_>) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let tx = connection.unchecked_transaction()?;
    let result = read(&tx)?;
    tx.commit()?;
    Ok(result)
}

fn age_millis(at: DateTime<Utc>, since: Option<i64>) -> Option<u64> {
    since.map(|since| at.timestamp_millis().saturating_sub(since).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::phase5_tests as p5,
        clock::{Clock, TestClock},
        domain::ids::content_hash,
        editorial::fixtures,
        editorial::journal::ReceivedAttempt,
        providers::{DeliveryCertainty, ProviderCategory, ProviderCode, ProviderError},
        retry::{Failure, FailureKind, Operation},
        storage::{
            repository::{self, Command},
            sqlite::{self, Store},
        },
        telegram::{
            client::{Identity, SentMessage, TelegramError, UpdateBatch},
            deliver::SendEvent,
            review::Action,
        },
    };
    use std::{
        sync::{atomic::AtomicUsize, Arc},
        time::Duration,
    };

    fn setup() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("state"),
            fixtures::now().timestamp_millis(),
        )
        .unwrap();
        (dir, store)
    }

    fn ready_store(
        format: &'static str,
        opportunity: bool,
    ) -> (tempfile::TempDir, Store, Arc<TestClock>) {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let store = p5::prepared_store(&dir.path().join("state"), format, opportunity);
        let mut controller = p5::controller(
            store,
            format,
            opportunity,
            clock.clone(),
            Arc::new(AtomicUsize::new(0)),
        );
        p5::healthy(&mut controller);
        for _ in 0..8 {
            p5::step(&mut controller);
            clock.advance(Duration::from_secs(1));
            if controller.store.job(1).unwrap().stage == "complete" {
                break;
            }
        }
        assert_eq!(controller.store.job(1).unwrap().stage, "complete");
        (dir, p5::into_store(controller), clock)
    }

    fn command(store: &mut Store, id: &str, command: &Command, now: DateTime<Utc>) {
        repository::enqueue(store.directory(), id, command, now.timestamp_millis()).unwrap();
        store
            .process_commands(now.timestamp_millis(), 100, 20)
            .unwrap();
    }

    fn configure_telegram(store: &mut Store, now: DateTime<Utc>) {
        store
            .telegram_setup(
                &Identity {
                    bot_id: 7,
                    destination: fingerprint("offline fixture destination"),
                },
                now.timestamp_millis(),
            )
            .unwrap();
    }

    fn deliver_review(store: &mut Store, clock: &TestClock) {
        let destination = fingerprint("offline fixture destination");
        loop {
            let now = clock.now_utc();
            let task = store
                .reserve_send(&destination, now.timestamp_millis())
                .unwrap();
            let Some(task) = task else {
                break;
            };
            let response = SentMessage {
                message_id: task.part + 100,
                date: now.timestamp(),
                payload_hash: content_hash(task.payload.as_bytes()),
            };
            store
                .finish_send(
                    &SendEvent {
                        task,
                        result: Ok(response),
                        panicked: false,
                    },
                    now.timestamp_millis(),
                )
                .unwrap();
            clock.advance(Duration::from_secs(1));
        }
    }

    fn review(store: &mut Store, action: Action, now: DateTime<Utc>, id: &str) {
        let namespace = store
            .read()
            .query_row("SELECT review_namespace FROM service_state", [], |r| {
                r.get(0)
            })
            .unwrap();
        command(
            store,
            id,
            &Command::Review {
                namespace,
                draft: 1,
                revision: 1,
                action,
            },
            now,
        );
    }

    fn failure(kind: FailureKind) -> Failure {
        Failure {
            kind,
            certainty: DeliveryCertainty::ResponseReceived,
            retry_after: None,
            reset_at: None,
        }
    }

    #[test]
    fn health_reports_persisted_pause_clock_blockers_breakers_and_missing_backup() {
        let (_dir, mut store) = setup();
        let now = fixtures::now();
        crate::app::recovery::reconcile(
            &mut store,
            (now - chrono::TimeDelta::minutes(6)).timestamp_millis(),
        )
        .unwrap();
        command(&mut store, "pause", &Command::Pause, now);
        for _ in 0..3 {
            store
                .service_outcome(
                    Operation::MarketGet,
                    Some(failure(FailureKind::Transport)),
                    now.timestamp_millis(),
                )
                .unwrap();
        }
        store
            .service_outcome(
                Operation::ModelPost,
                Some(failure(FailureKind::Authentication)),
                now.timestamp_millis(),
            )
            .unwrap();
        configure_telegram(&mut store, now);
        store
            .telegram_batch(
                7,
                &UpdateBatch {
                    updates: vec![serde_json::json!({"update_id":11})],
                },
                (now - chrono::TimeDelta::seconds(5)).timestamp_millis(),
            )
            .unwrap();
        let telegram_failure = TelegramError::new(
            "AUTHENTICATION",
            FailureKind::Authentication,
            DeliveryCertainty::ResponseReceived,
        );
        store
            .telegram_read_failed(&telegram_failure, false, now.timestamp_millis())
            .unwrap();
        repository::enqueue(
            store.directory(),
            "waiting-command",
            &Command::Backup,
            (now - chrono::TimeDelta::seconds(10)).timestamp_millis(),
        )
        .unwrap();
        let health = HealthSnapshot::read(store.read(), now).unwrap();
        assert_eq!(health.at, now);
        assert!(health.service_state.generation_paused);
        assert_eq!(
            health.service_state.pause_reason.as_deref(),
            Some("operator")
        );
        assert!(health.service_state.clock_blocked);
        assert!(health.last_successful_backup.is_none());
        assert_eq!(health.pending_commands, 1);
        assert_eq!(health.pending_telegram_updates, 1);
        assert_eq!(health.oldest_unprocessed_inbox_age_millis, Some(10_000));
        let breaker = health
            .breakers
            .iter()
            .find(|breaker| breaker.service == "market")
            .unwrap();
        assert_eq!(
            breaker.state,
            BreakerState::Open {
                until: now + chrono::TimeDelta::minutes(5)
            }
        );
        assert_eq!(breaker.consecutive_transient_failures, 3);
        assert_eq!(breaker.operations, &["market_get"]);
        assert!(health
            .blockers
            .iter()
            .any(|blocker| blocker.service == "provider"
                && blocker.reason.as_deref() == Some("Authentication")
                && blocker.until.is_none()
                && blocker.active));
        assert!(health
            .blockers
            .iter()
            .any(|blocker| blocker.service == "telegram_receive"
                && blocker.reason.as_deref() == Some("AUTHENTICATION")));
        assert_eq!(
            health
                .workers
                .iter()
                .find(|worker| worker.role == "telegram_receive")
                .unwrap()
                .in_flight,
            None
        );
        assert_eq!(
            health
                .workers
                .iter()
                .find(|worker| worker.role == "telegram_receive")
                .unwrap()
                .last_result_at,
            Some(now)
        );
        let metrics = MetricsSnapshot::read(store.read(), now).unwrap();
        assert_eq!(metrics.retries.breaker_openings, 1);
        let rendering = health.render_text();
        for text in [
            "Generation: paused",
            "Clock blocked: true",
            "Last successful backup: never recorded",
            "open until",
            "Authentication",
            "10000 ms",
        ] {
            assert!(rendering.contains(text), "missing {text}");
        }

        let until = now + chrono::TimeDelta::hours(1);
        let mut quota = failure(FailureKind::DailyQuota);
        quota.reset_at = Some(until);
        store
            .service_outcome(Operation::ModelPost, Some(quota), now.timestamp_millis())
            .unwrap();
        let blocked = HealthSnapshot::read(store.read(), now).unwrap();
        assert!(blocked
            .blockers
            .iter()
            .any(|blocker| blocker.service == "provider"
                && blocker.reason.as_deref() == Some("daily_quota")
                && blocker.until == Some(until)
                && blocker.active));
        let elapsed = HealthSnapshot::read(store.read(), until).unwrap();
        assert!(elapsed
            .blockers
            .iter()
            .any(|blocker| blocker.service == "provider" && !blocker.active));
        assert!(store.services().unwrap().provider.blocker.is_some());
    }

    #[test]
    fn empty_store_reads_render_and_remain_read_only_with_unknown_worker_liveness() {
        let (_dir, store) = setup();
        let connection = sqlite::reader(store.directory()).unwrap();
        let before: i64 = store
            .read()
            .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
            .unwrap();
        let metrics = MetricsSnapshot::read(&connection, fixtures::now()).unwrap();
        let audit = AuditQuery {
            draft_id: Some(1),
            ..AuditQuery::default()
        }
        .execute(&connection, fixtures::now())
        .unwrap();
        let fate = DraftFate::read(&connection, 1, fixtures::now()).unwrap();
        let health = HealthSnapshot::read(&connection, fixtures::now()).unwrap();
        assert_eq!(metrics.daily_model_posts.used, 0);
        assert!(audit.events.is_empty());
        assert!(fate.events.is_empty() && fate.lifecycle.is_none());
        assert!(!health.service_state.generation_paused);
        assert!(!health.service_state.clock_blocked);
        assert!(health.last_controller_heartbeat_at.is_none());
        assert!(health.last_successful_backup.is_none());
        assert!(health.oldest_unprocessed_inbox_age_millis.is_none());
        assert!(health.blockers.is_empty());
        assert!(health
            .breakers
            .iter()
            .all(|breaker| breaker.state == BreakerState::Closed));
        for rendered in [
            metrics.render_text(),
            audit.render_text(),
            fate.render_text(),
            health.render_text(),
        ] {
            assert!(!rendered.is_empty());
            assert!(rendered.ends_with('\n'));
            assert!(!rendered.starts_with('{'));
        }
        let after: i64 = store
            .read()
            .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after, before);
        assert!(connection.is_autocommit());
        let backwards =
            HealthSnapshot::read(&connection, fixtures::now() - chrono::TimeDelta::minutes(1))
                .unwrap();
        assert_eq!(backwards.service_state.last_healthy_tick, fixtures::now());
    }

    #[test]
    fn health_uses_successful_backup_receipts_and_unresolved_intents_without_claiming_liveness() {
        let (_dir, mut store) = setup();
        let now = fixtures::now();
        let receipt = store.backup(now.timestamp_millis()).unwrap();
        let health = HealthSnapshot::read(store.read(), now).unwrap();
        assert_eq!(
            health.last_successful_backup.unwrap().timestamp_millis(),
            receipt.completed_at
        );
        let attempt = store
            .reserve_operation(
                None,
                Operation::MetadataGet,
                serde_json::json!({}),
                now.timestamp_millis(),
                8,
                6000,
            )
            .unwrap();
        assert!(attempt > 0);
        let health = HealthSnapshot::read(store.read(), now).unwrap();
        let content = health
            .workers
            .iter()
            .find(|worker| worker.role == "content")
            .unwrap();
        assert_eq!(content.in_flight, Some(1));
        assert_eq!(content.oldest_in_flight_at, Some(now));
        assert_eq!(content.last_started_at, Some(now));
        assert!(health
            .render_text()
            .contains("individual alive flags are not recorded"));
    }

    #[test]
    fn one_read_transaction_keeps_metrics_consistent_while_repository_writes_commit() {
        let (_dir, mut store) = setup();
        let connection = sqlite::reader(store.directory()).unwrap();
        let now = fixtures::now();
        read_snapshot(&connection, |tx| {
            let before = MetricsSnapshot::from_snapshot(tx, now)?;
            command(
                &mut store,
                "concurrent-command",
                &Command::Draft {
                    format: "short".into(),
                    lane: "market".into(),
                    opportunity: None,
                },
                now,
            );
            let during = MetricsSnapshot::from_snapshot(tx, now)?;
            assert_eq!(during, before);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            MetricsSnapshot::read(&connection, now)
                .unwrap()
                .queues
                .queued_jobs,
            1
        );
    }

    #[test]
    fn retry_counts_follow_persisted_decisions_and_uncertain_delivery_stays_unapproved() {
        let (_dir, mut store, clock) = ready_store("short", true);
        configure_telegram(&mut store, clock.now_utc());
        let destination = fingerprint("offline fixture destination");
        for index in 0..5 {
            let now = clock.now_utc();
            let task = store
                .reserve_send(&destination, now.timestamp_millis())
                .unwrap()
                .unwrap();
            let mut error = TelegramError::new(
                "FLOOD_CONTROL",
                FailureKind::FloodControl,
                DeliveryCertainty::ResponseReceived,
            );
            error.failure.retry_after = Some(now + chrono::TimeDelta::seconds(30));
            store
                .finish_send(
                    &SendEvent {
                        task,
                        result: Err(error),
                        panicked: false,
                    },
                    now.timestamp_millis(),
                )
                .unwrap();
            let snapshot = MetricsSnapshot::read(store.read(), now).unwrap();
            assert_eq!(snapshot.retries.decisions, index + 1);
            assert_eq!(snapshot.retries.scheduled, (index + 1).min(4));
            assert_eq!(snapshot.retries.exhausted, u64::from(index == 4));
            clock.advance(Duration::from_secs(40));
        }
        command(
            &mut store,
            "repair-job",
            &Command::Draft {
                format: "short".into(),
                lane: "market".into(),
                opportunity: None,
            },
            clock.now_utc(),
        );
        let job = store.job(2).unwrap();
        store
            .transition(
                &job,
                "repair_queued",
                "editorial_repair",
                clock.now_utc().timestamp_millis(),
                clock.now_utc().timestamp_millis(),
            )
            .unwrap();
        assert_eq!(
            MetricsSnapshot::read(store.read(), clock.now_utc())
                .unwrap()
                .retries
                .repairs_requested,
            1
        );

        let (_other_dir, mut other, other_clock) = ready_store("short", true);
        configure_telegram(&mut other, other_clock.now_utc());
        let initial = MetricsSnapshot::read(other.read(), other_clock.now_utc()).unwrap();
        let task = other
            .reserve_send(&destination, other_clock.now_utc().timestamp_millis())
            .unwrap()
            .unwrap();
        let error = TelegramError::new(
            "TIMEOUT",
            FailureKind::Timeout,
            DeliveryCertainty::OutcomeUnknown,
        );
        other
            .finish_send(
                &SendEvent {
                    task,
                    result: Err(error),
                    panicked: false,
                },
                other_clock.now_utc().timestamp_millis(),
            )
            .unwrap();
        let snapshot = MetricsSnapshot::read(other.read(), other_clock.now_utc()).unwrap();
        assert_eq!(snapshot.queues.uncertain_outbox_parts, 1);
        assert_eq!(
            snapshot.queues.pending_outbox_parts,
            initial.queues.pending_outbox_parts - 1
        );
        assert_eq!(snapshot.retries.scheduled, 0);
        let counts = snapshot
            .content
            .iter()
            .find(|count| count.lane == "opportunity" && count.format == "short")
            .unwrap();
        assert_eq!((counts.delivered, counts.approved), (0, 0));
        let health = HealthSnapshot::read(other.read(), other_clock.now_utc()).unwrap();
        let sender = health
            .workers
            .iter()
            .find(|worker| worker.role == "telegram_send")
            .unwrap();
        assert_eq!(sender.in_flight, Some(0));
        assert_eq!(sender.last_outcome.as_deref(), Some("uncertain"));
    }

    #[test]
    fn metrics_count_each_outcome_for_all_four_paths_without_merging_review_and_delivery() {
        for lane in ["market", "opportunity"] {
            for format in ["short", "article"] {
                let (_dir, mut store, clock) = ready_store(format, lane == "opportunity");
                configure_telegram(&mut store, clock.now_utc());
                let initial = MetricsSnapshot::read(store.read(), clock.now_utc()).unwrap();
                let counts = initial
                    .content
                    .iter()
                    .find(|count| count.lane == lane && count.format == format)
                    .unwrap();
                assert_eq!(
                    (
                        counts.validated,
                        counts.delivered,
                        counts.approved,
                        counts.rejected,
                        counts.blocked
                    ),
                    (1, 0, 0, 0, 0)
                );
                assert_eq!(initial.queues.undecided_drafts, 1);
                assert!(initial.queues.pending_outbox_parts >= 3);
                let expected_parts: u64 = store
                    .read()
                    .query_row(
                        "SELECT count(*) FROM outbox_parts WHERE state='pending'",
                        [],
                        |r| read_count(r, 0),
                    )
                    .unwrap();
                assert_eq!(initial.queues.pending_outbox_parts, expected_parts);
                deliver_review(&mut store, &clock);
                let delivered = MetricsSnapshot::read(store.read(), clock.now_utc()).unwrap();
                let counts = delivered
                    .content
                    .iter()
                    .find(|count| count.lane == lane && count.format == format)
                    .unwrap();
                assert_eq!((counts.delivered, counts.approved), (1, 0));
                review(&mut store, Action::Approve, clock.now_utc(), "approve");
                review(&mut store, Action::Approve, clock.now_utc(), "approve");
                let approved = MetricsSnapshot::read(store.read(), clock.now_utc()).unwrap();
                assert_eq!(
                    approved
                        .content
                        .iter()
                        .find(|count| count.lane == lane && count.format == format)
                        .unwrap()
                        .approved,
                    1
                );
                // W5: reject after approve (ready) is gate-rejected inside
                // apply, so it must not count as a rejected outcome.
                review(
                    &mut store,
                    Action::Reject {
                        reason: "Needs another review".into(),
                    },
                    clock.now_utc(),
                    "reject",
                );

                for (index, stage) in [
                    "quality_failed",
                    "input_failed",
                    "expired",
                    "blocked",
                    "queued",
                ]
                .into_iter()
                .enumerate()
                {
                    let before: i64 = store
                        .read()
                        .query_row("SELECT max(id) FROM jobs", [], |r| r.get(0))
                        .unwrap();
                    command(
                        &mut store,
                        &format!("outcome-{index}"),
                        &Command::Draft {
                            format: format.into(),
                            lane: lane.into(),
                            opportunity: (lane == "opportunity").then(|| "sample".into()),
                        },
                        clock.now_utc(),
                    );
                    let job = store.job(before + 1).unwrap();
                    if stage != "queued" {
                        store
                            .transition(
                                &job,
                                stage,
                                "offline_fixture",
                                clock.now_utc().timestamp_millis(),
                                clock.now_utc().timestamp_millis(),
                            )
                            .unwrap();
                    }
                }
                let snapshot = MetricsSnapshot::read(store.read(), clock.now_utc()).unwrap();
                for counts in &snapshot.content {
                    if counts.lane == lane && counts.format == format {
                        assert_eq!(
                            (
                                counts.validated,
                                counts.failed,
                                counts.rejected,
                                counts.delivered,
                                counts.approved,
                                counts.expired,
                                counts.blocked
                            ),
                            (1, 2, 0, 1, 1, 1, 1)
                        );
                    } else {
                        assert_eq!(
                            (
                                counts.validated,
                                counts.failed,
                                counts.rejected,
                                counts.delivered,
                                counts.approved,
                                counts.expired,
                                counts.blocked
                            ),
                            (0, 0, 0, 0, 0, 0, 0)
                        );
                    }
                }
                assert_eq!(snapshot.queues.queued_jobs, 1);
                assert_eq!(snapshot.queues.pending_jobs, 2);
                assert_eq!(snapshot.queues.due_jobs, 1);
                assert_eq!(snapshot.queues.blocked_jobs, 1);
                // W5: the ready draft stays ready (reject gate-rejected),
                // so it remains undecided until shared/expired.
                assert_eq!(snapshot.queues.undecided_drafts, 1);
                let pending = store
                    .read()
                    .query_row(
                        "SELECT count(*) FROM outbox_parts WHERE state='pending'",
                        [],
                        |r| read_count(r, 0),
                    )
                    .unwrap();
                assert_eq!(snapshot.queues.pending_outbox_parts, pending);
                assert_eq!(snapshot.daily_model_posts.used, 1);
                assert_eq!(snapshot.daily_model_posts.cap, 8);

                let fate = DraftFate::read(store.read(), 1, clock.now_utc()).unwrap();
                assert_eq!(fate.lifecycle.as_deref(), Some("ready"));
                let first_send = fate
                    .events
                    .iter()
                    .position(|event| event.event_type == "send_started")
                    .unwrap();
                let first_review = fate
                    .events
                    .iter()
                    .position(|event| event.event_type == "human_review")
                    .unwrap();
                assert!(first_send < first_review);
                let audit_send_count = store
                    .read()
                    .query_row(
                        "SELECT count(*) FROM audit_events WHERE event_type='send_result'",
                        [],
                        |r| read_count(r, 0),
                    )
                    .unwrap();
                assert_eq!(
                    fate.events
                        .iter()
                        .filter(|event| event.event_type == "send_result")
                        .count() as u64,
                    audit_send_count
                );
            }
        }
    }

    #[test]
    fn daily_post_usage_counts_failed_unknown_and_in_flight_reservations_and_resets_at_utc_midnight(
    ) {
        let (_dir, mut store) = setup();
        let clock = TestClock::new("2026-12-07T23:58:00Z".parse().unwrap());
        for index in 0..8 {
            let now = clock.now_utc();
            command(
                &mut store,
                &format!("post-{index}"),
                &Command::Draft {
                    format: "short".into(),
                    lane: "market".into(),
                    opportunity: None,
                },
                now,
            );
            let job = store.job(index + 1).unwrap();
            let attempt = store
                .reserve_operation(
                    Some(&job),
                    Operation::ModelPost,
                    serde_json::json!({}),
                    now.timestamp_millis(),
                    8,
                    6000,
                )
                .unwrap();
            if index == 1 {
                crate::app::recovery::reconcile(&mut store, now.timestamp_millis()).unwrap();
            } else if index < 7 {
                let error = ProviderError::new(
                    ProviderCategory::TransientService,
                    ProviderCode::TransientService,
                    DeliveryCertainty::ResponseReceived,
                );
                let current = store.job(job.id).unwrap();
                store
                    .save_candidate(
                        &current,
                        attempt,
                        &ReceivedAttempt::Error(error),
                        now.timestamp_millis(),
                    )
                    .unwrap();
                let current = store.job(job.id).unwrap();
                store
                    .transition(
                        &current,
                        "input_failed",
                        "offline_fixture",
                        now.timestamp_millis(),
                        now.timestamp_millis(),
                    )
                    .unwrap();
            }
            assert_eq!(
                MetricsSnapshot::read(store.read(), now)
                    .unwrap()
                    .daily_model_posts
                    .used,
                (index + 1) as u64
            );
            clock.advance(Duration::from_secs(6));
        }
        let snapshot = MetricsSnapshot::read(store.read(), clock.now_utc()).unwrap();
        assert_eq!(snapshot.daily_model_posts.used, 8);
        assert_eq!(snapshot.daily_model_posts.remaining(), 0);
        assert!(matches!(
            store.reserve_operation(
                None,
                Operation::ModelPost,
                serde_json::json!({}),
                clock.now_utc().timestamp_millis(),
                8,
                6000
            ),
            Err(StoreError::Blocked)
        ));
        clock.shift_utc(chrono::TimeDelta::minutes(3));
        let next = MetricsSnapshot::read(store.read(), clock.now_utc()).unwrap();
        assert_eq!(next.daily_model_posts.utc_day.to_string(), "2026-12-08");
        assert_eq!(next.daily_model_posts.used, 0);
        assert_eq!(next.daily_model_posts.remaining(), 8);
        assert_eq!(
            next.totals
                .iter()
                .find(|total| total.name == "x_alpha_model_reservations_total")
                .unwrap()
                .value,
            8
        );
    }

    #[test]
    fn audit_filters_and_fate_keep_the_complete_typed_history_in_time_order() {
        let (_dir, mut store, clock) = ready_store("short", true);
        let now = clock.now_utc();
        repository::enqueue(
            store.directory(),
            "unrelated-job",
            &Command::Draft {
                format: "article".into(),
                lane: "market".into(),
                opportunity: None,
            },
            now.timestamp_millis(),
        )
        .unwrap();
        store
            .process_commands(now.timestamp_millis(), 100, 20)
            .unwrap();
        let unrelated = store.job(2).unwrap();
        store
            .transition(
                &unrelated,
                "input_failed",
                "offline_fixture",
                now.timestamp_millis(),
                now.timestamp_millis(),
            )
            .unwrap();

        let query = AuditQuery {
            draft_id: Some(1),
            ..AuditQuery::default()
        };
        let history = query.execute(store.read(), now).unwrap();
        assert!(history
            .events
            .windows(2)
            .all(|pair| (pair[0].at, pair[0].id) < (pair[1].at, pair[1].id)));
        for kind in [
            "job_admitted",
            "command_processed",
            "evidence_bound",
            "operation_started",
            "request_persisted",
            "candidate_saved",
            "validation_started",
            "validation_passed",
            "revision_current",
            "outbox_enqueued",
        ] {
            assert!(
                history.events.iter().any(|event| event.event_type == kind),
                "missing {kind}"
            );
        }
        assert!(!history
            .events
            .iter()
            .any(|event| event.event_type == "catalog_import"
                || event.event_type == "job_transition"
                || event.details["data"]["command"] == "import"));
        let passed = history
            .events
            .iter()
            .find(|event| event.event_type == "validation_passed")
            .unwrap();
        assert_eq!(passed.draft_id, Some(1));
        assert_eq!(passed.details["schema_version"], 1);
        assert_eq!(passed.details["data"]["draft"], 1);
        assert!(passed.attempt_id.is_some());

        let filtered = AuditQuery {
            draft_id: Some(1),
            event_type: Some("validation_passed".into()),
            from: Some(passed.at),
            until: Some(passed.at + chrono::TimeDelta::milliseconds(1)),
        }
        .execute(store.read(), now)
        .unwrap();
        assert_eq!(filtered.events, vec![passed.clone()]);
        let excluded = AuditQuery {
            until: Some(passed.at),
            ..AuditQuery {
                event_type: Some("validation_passed".into()),
                ..query.clone()
            }
        }
        .execute(store.read(), now)
        .unwrap();
        assert!(excluded.events.is_empty());
        let range = AuditQuery {
            from: Some(now),
            until: Some(now),
            ..AuditQuery::default()
        }
        .execute(store.read(), now)
        .unwrap();
        assert!(range.events.is_empty());

        let fate = DraftFate::read(store.read(), 1, now).unwrap();
        assert_eq!(fate.lifecycle.as_deref(), Some("awaiting_delivery"));
        assert_eq!(fate.current_revision, Some(1));
        assert_eq!(fate.events, history.events);
        let absent = DraftFate::read(store.read(), i64::MAX, now).unwrap();
        assert!(absent.lifecycle.is_none() && absent.events.is_empty());
        for invalid in [
            AuditQuery {
                draft_id: Some(0),
                ..AuditQuery::default()
            },
            AuditQuery {
                from: Some(now),
                until: Some(fixtures::now()),
                ..AuditQuery::default()
            },
            AuditQuery {
                event_type: Some("line\nbreak".into()),
                ..AuditQuery::default()
            },
        ] {
            assert!(matches!(
                invalid.execute(store.read(), now),
                Err(StoreError::Input)
            ));
        }
        assert!(AuditQuery::default().execute(store.read(), now).is_ok());
    }

    #[test]
    fn empty_metrics_are_zero_and_queued_paths_match_repository_capacity() {
        let (_dir, mut store) = setup();
        let empty = MetricsSnapshot::read(store.read(), fixtures::now()).unwrap();
        assert_eq!(empty.content.len(), 4);
        assert!(empty.content.iter().all(|c| c.validated == 0
            && c.failed == 0
            && c.rejected == 0
            && c.delivered == 0
            && c.approved == 0
            && c.expired == 0
            && c.blocked == 0));
        assert_eq!(empty.daily_model_posts.used, 0);
        assert_eq!(empty.daily_model_posts.remaining(), 8);
        assert_eq!(empty.queues, QueueDepths::default());
        assert_eq!(empty.retries, RetryCounts::default());
        let now = fixtures::now().timestamp_millis();
        repository::enqueue(
            store.directory(),
            "import",
            &Command::Import {
                raw: fixtures::opportunity_json().to_string(),
            },
            now,
        )
        .unwrap();
        for lane in ["market", "opportunity"] {
            for format in ["short", "article"] {
                repository::enqueue(
                    store.directory(),
                    &format!("{lane}-{format}"),
                    &Command::Draft {
                        format: format.into(),
                        lane: lane.into(),
                        opportunity: (lane == "opportunity").then(|| "sample".into()),
                    },
                    now,
                )
                .unwrap();
            }
        }
        store.process_commands(now, 100, 20).unwrap();
        let snapshot = MetricsSnapshot::read(store.read(), fixtures::now()).unwrap();
        assert_eq!(snapshot.at, fixtures::now());
        assert_eq!(snapshot.queues.queued_jobs, 4);
        assert_eq!(snapshot.queues.pending_jobs, 4);
        assert_eq!(snapshot.queues.due_jobs, 4);
        assert_eq!(snapshot.queues.oldest_due_job_age_millis, Some(0));
    }
}
