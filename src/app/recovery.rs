//! Startup preserves unknown external outcomes and resumes saved deterministic work.
use crate::{
    domain::evidence::EvidenceData,
    providers::DeliveryCertainty,
    retry::{self, Failure, FailureKind, Operation, RetryContext, RetryDecision},
    storage::{
        repository::{load_snapshot, utc},
        sqlite::{counter, event, Store, StoreError},
    },
};
use rusqlite::params;
use serde_json::json;

fn record_unknown_outcome(store: &mut Store, operation: &str, now: i64) -> Result<(), StoreError> {
    if matches!(operation, "model" | "market") {
        store.service_outcome(
            if operation == "model" {
                Operation::ModelPost
            } else {
                Operation::MarketGet
            },
            Some(Failure {
                kind: FailureKind::Transport,
                certainty: DeliveryCertainty::OutcomeUnknown,
                retry_after: None,
                reset_at: None,
            }),
            now,
        )?;
    }
    Ok(())
}

pub fn reconcile(store: &mut Store, now: i64) -> Result<(), StoreError> {
    // A controller clock outside the representable range is systemic,
    // not one job's stored input: fail before containing anything.
    utc(now)?;
    let pending: Vec<(i64, Option<i64>, String)> = store
        .read()
        .prepare("SELECT id,job_id,operation FROM attempts WHERE outcome='in_flight' ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (attempt, job, operation) in pending {
        let retry = if let Some(id) = job {
            // Per-job containment (R1 sibling): a job whose stored
            // context/deadline no longer parses fails only itself; its
            // in-flight attempt is still recorded outcome-unknown so
            // restart does not re-enter this row forever.
            let loaded = store.job(id).and_then(|job| {
                let expires_at = utc(job.expires)?;
                Ok((job, expires_at))
            });
            let (job, expires_at) = match loaded {
                Ok(loaded) => loaded,
                Err(error) if error.is_stored_input() => {
                    store.write(now,"operation_unknown",Some(id),json!({"attempt":attempt,"operation":operation,"budget_spent":operation=="model","stored_input_invalid":true}),|tx|{
                        tx.execute("UPDATE attempts SET outcome='outcome_unknown',certainty='outcome_unknown',finished_at=?1 WHERE id=?2",(now,attempt))?;
                        tx.execute("UPDATE jobs SET stage='input_failed',terminal_reason='stored_input_invalid',not_before=?1,state_version=state_version+1 WHERE id=?2 AND stage NOT IN('complete','input_failed','quality_failed','expired','deduplicated','canceled')",params![now,id])?;
                        counter(tx,"x_alpha_recovered_unknown_total","",1)?;Ok(())
                    })?;
                    record_unknown_outcome(store, &operation, now)?;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let op = if operation == "model" {
                Operation::ModelPost
            } else {
                Operation::MarketGet
            };
            let key = format!("{}-{operation}", job.id);
            let decision = retry::decide(
                op,
                Failure {
                    kind: FailureKind::Transport,
                    certainty: DeliveryCertainty::OutcomeUnknown,
                    retry_after: None,
                    reset_at: None,
                },
                &RetryContext {
                    operation_id: &key,
                    now: utc(now)?,
                    expires_at,
                    dispatched_attempts: if op == Operation::ModelPost {
                        job.attempts
                    } else {
                        job.market_attempts
                    },
                    candidate_responses: job.candidates,
                    repairs_used: job.repairs,
                    request_spacing_until: None,
                    breaker_until: None,
                },
            );
            Some((job, decision))
        } else {
            None
        };
        store.write(now,"operation_unknown",job,json!({"attempt":attempt,"operation":operation,"budget_spent":operation=="model"}),|tx|{
            tx.execute("UPDATE attempts SET outcome='outcome_unknown',certainty='outcome_unknown',finished_at=?1 WHERE id=?2",(now,attempt))?;
            if let Some((job,decision))=&retry {
                let (stage,due)=match decision {RetryDecision::RetryAt(due)=>("retry_wait",due.timestamp_millis()),RetryDecision::Expired=>("expired",now),_=>("input_failed",now)};
                tx.execute("UPDATE jobs SET stage=?1,resume_stage=?2,not_before=?3,state_version=state_version+1,terminal_reason='recovered_unknown' WHERE id=?4 AND current_attempt=?5",params![stage,if operation=="model"{if job.repairs>0{"repair_queued"}else{"evidence_ready"}}else{"preparing"},due,job.id,attempt])?;
            }
            counter(tx,"x_alpha_recovered_unknown_total","",1)?;Ok(())
        })?;
        record_unknown_outcome(store, &operation, now)?;
    }
    // A failed read may have been checkpointed immediately before its retry transition.
    let reads:Vec<(i64,String)>=store.read().prepare("SELECT j.id,a.response_json FROM jobs j JOIN attempts a ON a.id=j.current_attempt WHERE j.stage='fetching' AND a.outcome='failed' AND a.response_json IS NOT NULL")?.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<Result<_,_>>()?;
    for (id, payload) in reads {
        // Per-job containment (R1): a checkpointed failed read whose
        // stored payload no longer parses (valid JSON, wrong shape)
        // fails only that job. Propagating here crash-looped startup:
        // Controller::new failed on every restart until DB surgery.
        let loaded = (|| -> Result<(Failure, crate::storage::repository::Job, chrono::DateTime<chrono::Utc>), StoreError> {
            let value: serde_json::Value = serde_json::from_str(&payload)?;
            let failure: Failure = serde_json::from_value(value["failure"].clone())?;
            let job = store.job(id)?;
            let expires_at = utc(job.expires)?;
            Ok((failure, job, expires_at))
        })();
        let (failure, job, expires_at) = match loaded {
            Ok(loaded) => loaded,
            Err(error) if error.is_stored_input() => {
                fail_job_input(store, id, "input_failed", "stored_input_invalid", now)?;
                continue;
            }
            Err(error) => return Err(error),
        };
        let key = format!("{id}-market");
        let decision = retry::decide(
            Operation::MarketGet,
            failure,
            &RetryContext {
                operation_id: &key,
                now: utc(now)?,
                expires_at,
                dispatched_attempts: job.market_attempts,
                candidate_responses: 0,
                repairs_used: 0,
                request_spacing_until: None,
                breaker_until: None,
            },
        );
        let (stage, due) = match decision {
            RetryDecision::RetryAt(at) => ("retry_wait", at.timestamp_millis()),
            RetryDecision::Expired => ("expired", now),
            RetryDecision::Blocked => ("blocked", now),
            _ => ("input_failed", now),
        };
        store.write(now,"source_retry_reconciled",Some(id),json!({"decision":format!("{decision:?}")}),|tx|{tx.execute("UPDATE jobs SET stage=?1,resume_stage='preparing',not_before=?2,state_version=state_version+1 WHERE id=?3 AND stage='fetching'",params![stage,due,id])?;Ok(())})?;
    }
    store.write(now,"startup_reconciliation",None,json!({}),|tx|{
        tx.execute("UPDATE jobs SET stage='candidate_saved' WHERE stage IN('generating','validating') AND current_attempt IN(SELECT id FROM attempts WHERE response_json IS NOT NULL AND outcome='received')",[])?;
        tx.execute("UPDATE outbox_parts SET state='uncertain' WHERE state='sending'",[])?;
        let unknown=tx.changes();
        if unknown>0 {event(tx,now,"send_unknown",None,&json!({"parts":unknown}))?;counter(tx,"x_alpha_send_unknown_total","",unknown as i64)?;}
        tx.execute("UPDATE outbox_deliveries SET state='uncertain' WHERE id IN(SELECT delivery_id FROM outbox_parts WHERE state='uncertain')",[])?;
        tx.execute("UPDATE drafts SET lifecycle='delivery_uncertain',state_version=state_version+1 WHERE EXISTS(SELECT 1 FROM outbox_deliveries d WHERE d.state='uncertain' AND d.draft_id=drafts.id AND d.revision=drafts.current_revision AND d.package_purpose='review') AND lifecycle IN('awaiting_delivery','delivery_uncertain')",[])?;
        tx.execute("UPDATE service_state SET clock_blocked=CASE WHEN last_healthy_tick>?1+300000 THEN 1 ELSE clock_blocked END,stopping=0",[now])?;
        // A half-open reservation whose process died must allow one new persisted probe.
        // A corrupt record must not crash-loop startup: persist the
        // fail-closed blocked state and record it, never clear a
        // possible daily-quota blocker silently.
        let raw:String=tx.query_row("SELECT breakers_json FROM service_state",[],|r|r.get(0))?;
        // W2 sibling: only the exact schema-only payload or the full
        // production shape is valid. Any other object (missing
        // market, unknown version, unexpected/missing fields) is
        // corrupt: persist the fail-closed replacement and audit it,
        // never leave it in place dropping a possible blocker.
        match retry::Services::parse_persisted_checked(&raw) {
            Some(mut services) => {
                let mut changed = false;
                for service in [&mut services.market, &mut services.provider] {
                    for breaker in [&mut service.breaker, &mut service.metadata_breaker] {
                        if breaker.state == retry::BreakerState::HalfOpen {
                            breaker.state =
                                retry::BreakerState::Open { until: utc(now)? };
                            changed = true;
                        }
                    }
                }
                if changed {
                    tx.execute(
                        "UPDATE service_state SET breakers_json=?1",
                        [serde_json::to_string(&services)?],
                    )?;
                }
            }
            None => {
                let blocked = serde_json::to_string(&retry::Services::corrupt_blocked())?;
                tx.execute("UPDATE service_state SET breakers_json=?1",[blocked])?;
                event(tx,now,"breakers_corrupt",None,&json!({"blocker":retry::BREAKERS_CORRUPT_BLOCKER}))?;
            }
        }
        Ok(())
    })?;
    reevaluate(store, now)
}
pub fn reevaluate(store: &mut Store, now: i64) -> Result<(), StoreError> {
    let clock_blocked: bool =
        store
            .read()
            .query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))?;
    if clock_blocked {
        return Ok(());
    }
    let expired:Vec<i64>=store.read().prepare("SELECT id FROM jobs WHERE expires_at<=?1 AND stage IN('queued','preparing','fetching','evidence_ready','generating','repair_queued','retry_wait','blocked')")?.query_map([now],|r|r.get(0))?.collect::<Result<_,_>>()?;
    for id in expired {
        // Per-job containment: a corrupt stored context must not stop
        // expiry of every other job (or crash-loop restart).
        match store.job(id) {
            Ok(job) => store.transition(&job, "expired", "job_deadline", now, now)?,
            Err(error) if error.is_stored_input() => {
                fail_job_input(store, id, "expired", "stored_input_invalid", now)?;
            }
            Err(error) => return Err(error),
        }
    }
    let drafts:Vec<(i64,String,Option<u32>,i64,bool)>=store.read().prepare("SELECT d.id,d.lifecycle,d.current_revision,d.expires_at,d.reconciliation_required FROM drafts d WHERE d.lifecycle IN('awaiting_delivery','delivery_uncertain','awaiting_review','ready')")?.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?.collect::<Result<_,_>>()?;
    for (draft, state, revision, expires_at, reconcile) in drafts {
        if reconcile {
            continue;
        }
        let Some(revision) = revision else {
            continue;
        };
        // One currentness definition per lifecycle, shared with the
        // approve/dispatch paths (deliver::current): awaiting_delivery
        // uses delivery-stage bounds, awaiting_review uses the 4-hour
        // review window from delivery. Persona commentary is bound by
        // its brief, never by the cycle anchor snapshot's market age
        // (that anchor window expired a commentary draft ~2h after
        // delivery on 2026-12-22). Ready keeps a copy window stamped
        // at approve time (drafts.expires_at), never shorter than the
        // review deadline, with opportunity expiry still hard.
        let valid = (|| -> Result<bool, StoreError> {
            Ok(match state.as_str() {
                "awaiting_review" => {
                    crate::telegram::deliver::current(store.read(), draft, revision, now, true)?
                }
                "ready" => {
                    let review =
                        crate::telegram::deliver::review_deadline(store.read(), draft, revision)?
                            .unwrap_or(0);
                    now < expires_at.max(review)
                        && opportunity_still_current(store, draft, revision, now)?
                }
                _ => crate::telegram::deliver::current(store.read(), draft, revision, now, false)?,
            })
        })();
        // Per-draft containment (H3): one draft's poisoned snapshot or
        // corrupt stored briefs expire only that draft; the controller
        // keeps serving and restart proceeds. Systemic errors
        // (Sql/Io/Conflict/...) still propagate.
        let (valid, stored_input) = match valid {
            Ok(valid) => (valid, false),
            Err(error) if error.is_stored_input() => (false, true),
            Err(error) => return Err(error),
        };
        if !valid {
            let reason = if stored_input {
                "stored_input_invalid"
            } else if state == "awaiting_review" {
                "review_window"
            } else {
                "source_currentness"
            };
            expire_draft(store, draft, reason, now)?;
        }
    }
    Ok(())
}

/// Terminally fail one non-terminal job by ID, without loading its
/// stored context (which may itself be the corrupt payload). Already
/// terminal jobs (including `canceled`, R7) are left untouched and
/// produce no audit row. Returns true when a transition happened.
///
/// Callers gate this on `StoreError::is_stored_input()`
/// (`Schema|Input|Payload`). `Schema` is contained deliberately
/// (R7): its only producers today are open/migration, which fail
/// before any per-job path runs, so containing it here is dead weight
/// unless a future per-job source appears — in which case failing
/// that one job terminally, with the reason recorded, is the intended
/// containment rather than a controller crash loop. Systemic errors
/// are never routed here.
pub(crate) fn fail_job_input(
    store: &mut Store,
    job: i64,
    stage: &str,
    reason: &str,
    now: i64,
) -> Result<bool, StoreError> {
    // Pre-check so a guarded no-op writes no spurious audit row (R7).
    // The UPDATE keeps its own guard; this is one controller, so the
    // stage cannot move between the check and the write.
    let current: Option<String> = store
        .read()
        .query_row("SELECT stage FROM jobs WHERE id=?1", [job], |r| r.get(0))
        .optional()?;
    match current.as_deref() {
        None
        | Some(
            "complete" | "input_failed" | "quality_failed" | "expired" | "deduplicated"
            | "canceled",
        ) => return Ok(false),
        Some(_) => {}
    }
    store.write(
        now,
        "job_transition",
        Some(job),
        json!({"after":stage,"reason":reason,"not_before":now}),
        |tx| {
            let changed = tx.execute(
                "UPDATE jobs SET stage=?1,terminal_reason=?2,not_before=?3,state_version=state_version+1 \
                 WHERE id=?4 AND stage NOT IN('complete','input_failed','quality_failed','expired','deduplicated','canceled')",
                rusqlite::params![stage, reason, now, job],
            )?;
            Ok(changed > 0)
        },
    )
}

/// Expire one draft and cancel its pending review package. Guarded to
/// the live lifecycles so an already-terminal draft is never moved.
fn expire_draft(store: &mut Store, draft: i64, reason: &str, now: i64) -> Result<(), StoreError> {
    store.write(now,"draft_expired",Some(draft),json!({"reason":reason}),|tx|{
        let changed = tx.execute("UPDATE drafts SET lifecycle='expired',state_version=state_version+1 WHERE id=?1 AND lifecycle IN('awaiting_delivery','delivery_uncertain','awaiting_review','ready')",[draft])?;
        if changed == 0 {
            return Ok(());
        }
        tx.execute("UPDATE outbox_parts SET state='canceled' WHERE state='pending' AND delivery_id IN(SELECT id FROM outbox_deliveries WHERE draft_id=?1)",[draft])?;
        tx.execute("UPDATE outbox_deliveries SET state='expired',state_version=state_version+1 WHERE draft_id=?1 AND package_purpose='review' AND state NOT IN('delivered','canceled','expired')",[draft])?;
        let revision:Option<u32>=tx.query_row("SELECT current_revision FROM drafts WHERE id=?1",[draft],|r|r.get(0)).optional()?;
        if let Some(revision) = revision {
            // Status card is best-effort: a stored-input failure there
            // (e.g. an unbounded stored namespace) must not roll back
            // the expiry and re-poison every later turn.
            match crate::telegram::review::status(tx,draft,revision,"Expired or revoked: this package is incomplete or no longer current. Do not approve the old copy.",now) {
                Ok(()) => {}
                Err(error) if error.is_stored_input() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    })
}

/// Opportunity evidence expiry stays hard even inside the review/copy
/// windows: the external deadline and verification age are facts, not
/// freshness preferences. Non-opportunity drafts return true.
fn opportunity_still_current(
    store: &Store,
    draft: i64,
    revision: u32,
    now: i64,
) -> Result<bool, StoreError> {
    if let Some(persona) = crate::app::two_engines::persona_revision(store.read(), draft, revision)?
    {
        if persona.brief.source_kind == crate::research::brief::SourceKind::Opportunity {
            // Ready persona opportunity drafts re-check the bound
            // catalog version too: revocation/version-change expires
            // the draft even inside the copy window.
            return Ok(now <= crate::app::two_engines::persona_deadline(&persona)
                && crate::app::two_engines::opportunity_binding_current(
                    store.read(),
                    &persona.brief,
                )?);
        }
        return Ok(true);
    }
    if crate::app::two_engines::is_research_draft(store.read(), draft)? {
        // Unresolvable persona revision (corrupt stored briefs): not
        // current, never legacy-checked against the anchor snapshot.
        return Ok(false);
    }
    let snapshot: Option<i64> = store
        .read()
        .query_row(
            "SELECT snapshot_id FROM (SELECT snapshot_id FROM short_revisions \
             WHERE draft_id=?1 AND revision=?2 UNION ALL \
             SELECT snapshot_id FROM article_revisions \
             WHERE draft_id=?1 AND revision=?2) LIMIT 1",
            rusqlite::params![draft, revision],
            |r| r.get(0),
        )
        .optional()?;
    let Some(snapshot) = snapshot else {
        return Ok(true);
    };
    // Poisoned/pre-canonicalization snapshot: this draft expires,
    // the controller does not.
    let snapshot = match load_snapshot(store.read(), snapshot) {
        Ok(snapshot) => snapshot,
        Err(error) if error.is_stored_input() => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(match snapshot.data() {
        EvidenceData::Opportunity(o) => {
            let version: Option<String> = store
                .read()
                .query_row(
                    "SELECT version_hash FROM opportunities WHERE external_id=?1 AND active=1",
                    [o.id()],
                    |r| r.get(0),
                )
                .optional()?;
            o.current_errors(utc(now)?, version.as_deref()).is_empty()
        }
        EvidenceData::Market(_) => true,
    })
}
use rusqlite::OptionalExtension;

/// These are operator decisions, never startup recovery heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreDecision {
    ConfirmSent,
    ConfirmUnsent,
    Requeue,
    Discard,
}

pub fn restore_items(c: &rusqlite::Connection) -> Result<Vec<serde_json::Value>, StoreError> {
    Ok(c.prepare("SELECT id,restore_epoch,entity_type,entity_id,backup_state,incident_state,reason FROM restore_reconciliation WHERE resolved_at IS NULL ORDER BY CASE entity_type WHEN 'part' THEN 0 WHEN 'delivery' THEN 1 WHEN 'draft' THEN 2 ELSE 3 END,id")?
        .query_map([], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"restore_epoch":r.get::<_,i64>(1)?,"entity_type":r.get::<_,String>(2)?,"entity_id":r.get::<_,i64>(3)?,"backup_state":r.get::<_,Option<String>>(4)?,"incident_state":r.get::<_,Option<String>>(5)?,"reason":r.get::<_,String>(6)?})))?
        .collect::<Result<_,_>>()?)
}

fn restore_remaining(c: &rusqlite::Connection) -> Result<i64, StoreError> {
    Ok(c.query_row("SELECT (SELECT count(*) FROM restore_reconciliation WHERE resolved_at IS NULL)+(SELECT count(*) FROM drafts WHERE reconciliation_required=1)+(SELECT count(*) FROM outbox_deliveries WHERE reconciliation_required=1)", [], |r| r.get(0))?)
}

/// Store owns the offline controller lock; decision, audit and pause state commit together.
pub fn resolve_restore(
    store: &mut Store,
    item: i64,
    decision: RestoreDecision,
    now: i64,
) -> Result<serde_json::Value, StoreError> {
    let (kind, entity, resolved, incident): (String, i64, Option<i64>, Option<String>) = store.read().query_row(
        "SELECT entity_type,entity_id,resolved_at,incident_state FROM restore_reconciliation WHERE id=?1",
        [item], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).optional()?.ok_or(StoreError::Input)?;
    if resolved.is_some() {
        return Ok(
            json!({"item":item,"status":"already_resolved","remaining":restore_remaining(store.read())?}),
        );
    }
    store.write(now, "restore_resolution", Some(item), json!({"actor":"cli","item":item,"entity_type":kind,"entity_id":entity,"decision":decision}), |tx| {
        match kind.as_str() {
            "part" => {
                if !matches!(decision, RestoreDecision::ConfirmSent | RestoreDecision::ConfirmUnsent) { return Err(StoreError::Input); }
                let state: Option<String> = tx.query_row("SELECT state FROM outbox_parts WHERE id=?1",[entity],|r|r.get(0)).optional()?;
                if let Some(state) = state {
                    if state == "sent" && decision == RestoreDecision::ConfirmUnsent { return Err(StoreError::Conflict); }
                    tx.execute("UPDATE outbox_parts SET state=?1,acknowledgment_source='cli_restore' WHERE id=?2",params![if decision==RestoreDecision::ConfirmSent {"sent"}else{"canceled"},entity])?;
                }
            }
            "command" => {
                match decision {
                    RestoreDecision::Requeue => {
                        // The held payload is the original inbox row; re-admit it
                        // under its original request ID so a re-issue has one effect.
                        let held: serde_json::Value = serde_json::from_str(
                            incident.as_deref().ok_or(StoreError::Input)?,
                        )?;
                        let request_id =
                            held["request_id"].as_str().ok_or(StoreError::Input)?;
                        let command_type =
                            held["command_type"].as_str().ok_or(StoreError::Input)?;
                        let payload = held["payload"].to_string();
                        let expected = held["expected_revision"].as_i64();
                        tx.execute("INSERT INTO command_inbox(request_id,schema_version,command_type,payload,submitted_at,expected_revision,actor_kind) VALUES(?1,1,?2,?3,?4,?5,'cli') ON CONFLICT(request_id) DO NOTHING", rusqlite::params![request_id, command_type, payload, now, expected])?;
                    }
                    RestoreDecision::Discard => {}
                    _ => return Err(StoreError::Input),
                }
            }
            "delivery" | "draft" => {
                if decision == RestoreDecision::Discard { return Err(StoreError::Input); }
                // A parent decision cannot silently decide the fate of its children.
                let children: bool = if kind == "delivery" {
                    tx.query_row("SELECT EXISTS(SELECT 1 FROM restore_reconciliation r JOIN outbox_parts p ON p.id=r.entity_id WHERE r.entity_type='part' AND r.resolved_at IS NULL AND p.delivery_id=?1)",[entity],|r|r.get(0))?
                } else {
                    tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox_deliveries WHERE draft_id=?1 AND reconciliation_required=1) OR EXISTS(SELECT 1 FROM restore_reconciliation r JOIN outbox_deliveries d ON d.id=r.entity_id WHERE r.entity_type='delivery' AND r.resolved_at IS NULL AND d.draft_id=?1)",[entity],|r|r.get(0))?
                };
                if children { return Err(StoreError::Blocked); }
                let table = if kind=="draft" {"drafts"}else{"outbox_deliveries"};
                let exists: bool = tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),[entity],|r|r.get(0))?;
                if exists {
                    if kind=="delivery" {
                        if decision==RestoreDecision::ConfirmSent {
                            let incomplete: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox_parts WHERE delivery_id=?1 AND state!='sent')",[entity],|r|r.get(0))?;
                            if incomplete {return Err(StoreError::Blocked);}
                        }
                        tx.execute("UPDATE outbox_deliveries SET state=?1,reconciliation_required=0,state_version=state_version+1 WHERE id=?2",params![if decision==RestoreDecision::ConfirmSent{"delivered"}else{"canceled"},entity])?;
                    } else {
                        tx.execute("UPDATE drafts SET lifecycle=CASE WHEN lifecycle='shared_reported' THEN lifecycle ELSE ?1 END,reconciliation_required=0,state_version=state_version+1 WHERE id=?2",params![if decision==RestoreDecision::ConfirmSent{"awaiting_review"}else if decision==RestoreDecision::Requeue{"awaiting_delivery"}else{"rejected"},entity])?;
                    }
                    if decision==RestoreDecision::Requeue {
                        let (draft, revision): (i64,u32) = if kind=="draft" {
                            tx.query_row("SELECT id,current_revision FROM drafts WHERE id=?1",[entity],|r|Ok((r.get(0)?,r.get(1)?)))?
                        } else {
                            tx.query_row("SELECT draft_id,revision FROM outbox_deliveries WHERE id=?1",[entity],|r|Ok((r.get(0)?,r.get(1)?)))?
                        };
                        let sent:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.draft_id=?1 AND d.revision=?2 AND p.state='sent')",params![draft,revision],|r|r.get(0))?;
                        if sent {return Err(StoreError::Blocked);}
                        let generation:i64=tx.query_row("SELECT coalesce(max(resend_generation),0)+1 FROM outbox_deliveries WHERE draft_id=?1 AND revision=?2",params![draft,revision],|r|r.get(0))?;
                        crate::telegram::deliver::enqueue_new_package(tx,draft,revision,now,generation,Some("cli_restore"))?;
                    }
                } else if decision==RestoreDecision::Requeue { return Err(StoreError::Blocked); }
            }
            _ => return Err(StoreError::Input),
        }
        tx.execute("UPDATE restore_reconciliation SET resolved_at=?1 WHERE id=?2 AND resolved_at IS NULL",params![now,item])?;
        let remaining=restore_remaining(tx)?;
        if remaining==0 {
            // Preserve an independently requested operator/storage pause and clock blockers.
            tx.execute("UPDATE service_state SET generation_paused=0,pause_reason=NULL WHERE pause_reason='restore_reconciliation'",[])?;
        }
        Ok(json!({"item":item,"status":"resolved","decision":decision,"remaining":remaining}))
    })
}

#[cfg(test)]
mod containment_tests {
    use super::*;
    use crate::{app::phase5_tests as p5, editorial::fixtures};

    fn now() -> i64 {
        fixtures::now().timestamp_millis()
    }
    fn stage(store: &Store, job: i64) -> String {
        store
            .read()
            .query_row("SELECT stage FROM jobs WHERE id=?1", [job], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn reconcile_fetching_wrong_shape_failure_payload_fails_only_that_job() {
        // R1: valid-JSON wrong-shape response_json.failure on a
        // fetching job propagated Payload out of reconcile and
        // crash-looped Controller::new on every restart.
        let root = tempfile::tempdir().unwrap();
        let mut store = p5::prepared_store(&root.path().join("state"), "short", false);
        let c = store.read();
        c.execute(
            "INSERT INTO attempts(id,operation,job_id,expected_version,request_hash,request_json,started_at,outcome,response_json) VALUES(900,'market',1,1,'hash','{}',?1,'failed',?2)",
            rusqlite::params![now(), json!({"failure": {"kind": "not-a-failure"}}).to_string()],
        )
        .unwrap();
        c.execute(
            "UPDATE jobs SET stage='fetching',current_attempt=900,market_attempts=1 WHERE id=1",
            [],
        )
        .unwrap();
        reconcile(&mut store, now()).unwrap();
        assert_eq!(stage(&store, 1), "input_failed");
        let reason: String = store
            .read()
            .query_row("SELECT terminal_reason FROM jobs WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(reason, "stored_input_invalid");
        // Repeat restart is stable: no re-entry, no error.
        reconcile(&mut store, now()).unwrap();
        assert_eq!(stage(&store, 1), "input_failed");
    }

    #[test]
    fn reconcile_in_flight_unparseable_job_deadline_fails_only_that_job() {
        // R1 sibling: the in-flight loop loaded the job with `?`; an
        // out-of-range stored deadline (Input) crash-looped startup.
        let root = tempfile::tempdir().unwrap();
        let mut store = p5::prepared_store(&root.path().join("state"), "short", false);
        let c = store.read();
        c.execute(
            "INSERT INTO attempts(id,operation,job_id,expected_version,request_hash,request_json,started_at,outcome) VALUES(900,'market',1,1,'hash','{}',?1,'in_flight')",
            [now()],
        )
        .unwrap();
        c.execute(
            "UPDATE jobs SET stage='fetching',current_attempt=900,expires_at=?1 WHERE id=1",
            [i64::MAX],
        )
        .unwrap();
        reconcile(&mut store, now()).unwrap();
        assert_eq!(stage(&store, 1), "input_failed");
        let outcome: String = store
            .read()
            .query_row("SELECT outcome FROM attempts WHERE id=900", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(outcome, "outcome_unknown");
        reconcile(&mut store, now()).unwrap();
        assert_eq!(stage(&store, 1), "input_failed");
    }

    #[test]
    fn fail_job_input_leaves_canceled_and_terminal_jobs_without_audit_rows() {
        // R7: the guard omitted 'canceled', and a guarded no-op still
        // wrote a spurious job_transition audit row.
        let root = tempfile::tempdir().unwrap();
        let mut store = p5::prepared_store(&root.path().join("state"), "short", false);
        for terminal in ["canceled", "complete", "expired"] {
            store
                .read()
                .execute("UPDATE jobs SET stage=?1 WHERE id=1", [terminal])
                .unwrap();
            let audits: i64 = store
                .read()
                .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
                .unwrap();
            assert!(
                !fail_job_input(&mut store, 1, "input_failed", "stored_input_invalid", now())
                    .unwrap(),
                "{terminal} must not transition"
            );
            assert_eq!(stage(&store, 1), terminal);
            let after: i64 = store
                .read()
                .query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))
                .unwrap();
            assert_eq!(audits, after, "no spurious audit row for {terminal}");
        }
        assert!(!fail_job_input(&mut store, 9999, "input_failed", "x", now()).unwrap());
    }

    #[test]
    fn w2_reconcile_persists_and_audits_corrupt_breakers_object() {
        // W2 sibling: a corrupt breakers object (missing market, or an
        // unknown schema_version) was left unpersisted with no audit,
        // silently dropping any blocker it carried.
        for raw in [
            // Provider-only daily_quota, no market field.
            {
                let mut value = serde_json::to_value(retry::Services::default()).unwrap();
                value.as_object_mut().unwrap().remove("market");
                value["provider"]["blocker"] = json!("daily_quota");
                value.to_string()
            },
            // Full shape, unknown version.
            {
                let mut value = serde_json::to_value(retry::Services::default()).unwrap();
                value["schema_version"] = json!(999);
                value.to_string()
            },
            "{\"schema_version\":1,\"extra\":true}".to_owned(),
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut store = p5::prepared_store(&root.path().join("state"), "short", false);
            store
                .read()
                .execute("UPDATE service_state SET breakers_json=?1", [&raw])
                .unwrap();
            reconcile(&mut store, now()).unwrap();
            let persisted: String = store
                .read()
                .query_row("SELECT breakers_json FROM service_state", [], |r| r.get(0))
                .unwrap();
            let services = retry::Services::parse_persisted(&persisted);
            assert_eq!(
                services.market.blocker.as_deref(),
                Some(retry::BREAKERS_CORRUPT_BLOCKER),
                "{raw} -> {persisted}"
            );
            assert_eq!(
                services.provider.blocker.as_deref(),
                Some(retry::BREAKERS_CORRUPT_BLOCKER),
                "{raw} -> {persisted}"
            );
            let audits: i64 = store
                .read()
                .query_row(
                    "SELECT count(*) FROM audit_events WHERE event_type='breakers_corrupt'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(audits, 1, "{raw}");
            // Repeat restart is stable: the persisted corrupt_blocked
            // shape is valid, so no second audit row.
            reconcile(&mut store, now()).unwrap();
            let audits: i64 = store
                .read()
                .query_row(
                    "SELECT count(*) FROM audit_events WHERE event_type='breakers_corrupt'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(audits, 1, "repeat reconcile for {raw}");
        }
        // Control: the exact schema-only initial payload is valid and
        // produces no corrupt audit.
        let root = tempfile::tempdir().unwrap();
        let mut store = p5::prepared_store(&root.path().join("state"), "short", false);
        store
            .read()
            .execute(
                "UPDATE service_state SET breakers_json='{\"schema_version\":1}'",
                [],
            )
            .unwrap();
        reconcile(&mut store, now()).unwrap();
        let persisted: String = store
            .read()
            .query_row("SELECT breakers_json FROM service_state", [], |r| r.get(0))
            .unwrap();
        let services = retry::Services::parse_persisted(&persisted);
        assert!(services.market.blocker.is_none() && services.provider.blocker.is_none());
        let audits: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM audit_events WHERE event_type='breakers_corrupt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audits, 0);
    }
}
