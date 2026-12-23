//! Human-only, expected-revision transitions inside the controller transaction.
use super::{deliver, edit};
use crate::{
    app::two_engines,
    domain::{
        draft::{CurrentnessStage, ValidationContext},
        evidence::EvidenceData,
        ids::content_hash,
    },
    editorial::{
        article::{
            brief::ArticleBrief, plan::ArticlePlan, render as ar, validate::ArticleValidator,
        },
        persona::{render as pr, validate::PersonaValidator, PERSONA_RENDERER_VERSION},
        short::{brief::ShortBrief, plan::ShortPlan, render as sp, validate::ShortPostValidator},
    },
    storage::{
        repository::{admit, admit_cycle, capacity, load_snapshot, utc},
        sqlite::{counter, event, Store, StoreError},
    },
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Approve,
    Reject {
        reason: String,
    },
    Edit {
        text: String,
    },
    Regenerate,
    Shared {
        at: Option<i64>,
        /// Optional published-post URL (M4). `serde(default)` keeps
        /// already-queued shared commands parseable.
        #[serde(default)]
        url: Option<String>,
    },
    /// Promote a stored PersonaPlan alternate to the current revision.
    Promote {
        candidate_id: String,
    },
}
impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject { .. } => "reject",
            Self::Edit { .. } => "edit",
            Self::Regenerate => "regenerate",
            Self::Shared { .. } => "shared",
            Self::Promote { .. } => "promote",
        }
    }
}
pub struct ReviewRequest<'a> {
    pub namespace: &'a str,
    pub draft: i64,
    pub revision: u32,
    pub action: &'a Action,
    pub request_id: &'a str,
    pub actor: &'a str,
    pub job_cap: u32,
    pub draft_cap: u32,
    pub now: i64,
}

pub(crate) fn context(
    c: &Connection,
    snapshot: &crate::domain::evidence::EvidenceSnapshot,
    now: i64,
    exclude: Option<(i64, u32)>,
) -> Result<ValidationContext, StoreError> {
    let active = if let EvidenceData::Opportunity(o) = snapshot.data() {
        c.query_row(
            "SELECT version_hash FROM opportunities WHERE external_id=?1 AND active=1",
            [o.id()],
            |r| r.get(0),
        )
        .optional()?
    } else {
        None
    };
    Ok(ValidationContext {
        now: utc(now)?,
        stage: CurrentnessStage::Ready,
        active_opportunity_version: active,
        // SP/AR-DUPLICATE against delivered copies (normalized
        // hashes, bounded), excluding the revision under review so
        // it cannot duplicate-fail against itself.
        delivered: two_engines::delivered_copies(c, exclude)?,
    })
}

pub(crate) fn apply(
    tx: &Transaction<'_>,
    request: &ReviewRequest<'_>,
) -> Result<Value, StoreError> {
    let ReviewRequest {
        namespace,
        draft,
        revision,
        action,
        request_id,
        actor,
        job_cap,
        draft_cap,
        now,
    } = *request;
    if request_id.is_empty() || request_id.len() > 128 || revision == 0 {
        return Err(StoreError::Input);
    }
    let ns: String = tx.query_row("SELECT review_namespace FROM service_state", [], |r| {
        r.get(0)
    })?;
    if ns != namespace {
        return Ok(json!({"status":"rejected","reason":"UNKNOWN_NAMESPACE"}));
    }
    let existing:Option<String>=tx.query_row("SELECT result FROM review_actions WHERE namespace=?1 AND draft_id=?2 AND revision=?3 AND action=?4 AND request_id=?5",params![namespace,draft,revision,action.name(),request_id],|r|r.get(0)).optional()?;
    if let Some(existing) = existing {
        return Ok(
            json!({"status":"already_applied","result":serde_json::from_str::<Value>(&existing)?}),
        );
    }
    let row: Option<(String, u32, String, i64, i64)> = tx
        .query_row(
            "SELECT format,current_revision,lifecycle,state_version,job_id FROM drafts WHERE id=?1",
            [draft],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((format, current, lifecycle, version, job)) = row else {
        return Ok(json!({"status":"rejected","reason":"UNKNOWN_DRAFT"}));
    };
    if current != revision {
        return Ok(
            json!({"status":"conflict","reason":"VERSION_CONFLICT","current_revision":current}),
        );
    }
    // The 4-hour/lifecycle gate lives here, in apply itself (W5),
    // so every surface — Telegram callbacks, text replies, pending
    // prompts, and the CLI command inbox — is bound by it, not only
    // the interactive layer that used to pre-check it. Reject/edit/
    // regenerate/promote act only on an awaiting_review draft inside
    // its review window. Approve keeps its own awaiting_review +
    // currentness gate below; shared is the post-ready disposition
    // and stays ungated here. Idempotent replays (same request_id,
    // handled above) and a repeat reject of an already-rejected
    // draft still answer already_applied; terminal lifecycles keep
    // their REVIEW_TERMINAL reason.
    if matches!(
        action,
        Action::Reject { .. } | Action::Edit { .. } | Action::Regenerate | Action::Promote { .. }
    ) {
        // Preserve the arms' input-error contract before gating.
        match action {
            Action::Reject { reason } if reason.trim().is_empty() || reason.len() > 2048 => {
                return Err(StoreError::Input);
            }
            Action::Edit { text } if text.is_empty() || text.len() > 65536 => {
                return Err(StoreError::Input);
            }
            Action::Promote { candidate_id }
                if candidate_id.is_empty() || candidate_id.len() > 64 =>
            {
                return Err(StoreError::Input);
            }
            _ => {}
        }
        let gated = if matches!(action, Action::Reject { .. }) && lifecycle == "rejected" {
            Some(json!({"status":"already_applied","state":"rejected"}))
        } else if matches!(
            lifecycle.as_str(),
            "rejected" | "shared_reported" | "superseded" | "expired"
        ) {
            Some(json!({"status":"rejected","reason":"REVIEW_TERMINAL","state":lifecycle}))
        } else if lifecycle != "awaiting_review" {
            Some(json!({"status":"rejected","reason":"NOT_AWAITING_REVIEW","state":lifecycle}))
        } else if deliver::review_deadline(tx, draft, revision)?
            .is_some_and(|deadline| now >= deadline)
        {
            Some(json!({"status":"rejected","reason":"REVIEW_EXPIRED","state":lifecycle}))
        } else {
            None
        };
        if let Some(result) = gated {
            record_result(tx, request, &lifecycle, &result)?;
            return Ok(result);
        }
    }
    let table = if format == "short" {
        "short_revisions"
    } else {
        "article_revisions"
    };
    let (snapshot,attempt,old_plan,old_copy,created):(i64,i64,String,String,i64)=tx.query_row(&format!("SELECT snapshot_id,attempt_id,plan_json,copy,created_at FROM {table} WHERE draft_id=?1 AND revision=?2 AND valid=1"),params![draft,revision],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    // Two-engines drafts carry a research-cycle job context; persona
    // review paths (approve/edit/regenerate/promote) branch on it.
    // Resolve the persona revision BEFORE loading the anchor snapshot
    // (R6): persona_revision already tolerates a poisoned anchor, and
    // a persona draft with valid briefs must stay reviewable (and
    // rejectable) even when its cycle anchor no longer reloads.
    // Loading the anchor first with `?` stuck such drafts until the
    // 4-hour window ended, because deliver::current stayed true.
    let job_context: Value = tx
        .query_row("SELECT context_json FROM jobs WHERE id=?1", [job], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null);
    let research_job = format == "short" && two_engines::is_research_cycle(&job_context);
    let persona = if research_job {
        two_engines::persona_revision(tx, draft, revision)?
    } else {
        None
    };
    // Poisoned anchor: `None`, never a propagated error. Legacy arms
    // that genuinely need the evidence reject with a recorded reason;
    // persona/reject/shared arms do not need it.
    let evidence = match load_snapshot(tx, snapshot) {
        Ok(evidence) => Some(Arc::new(evidence)),
        Err(error) if error.is_stored_input() => None,
        Err(error) => return Err(error),
    };
    // Recorded anchor hash, available even when the anchor row no
    // longer reloads; persona edit reports bind to it as before.
    let anchor_hash: String = match &evidence {
        Some(evidence) => evidence.hash().to_string(),
        None => tx
            .query_row(
                "SELECT content_hash FROM source_snapshots WHERE id=?1",
                [snapshot],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default(),
    };
    let context = match &evidence {
        Some(evidence) => context(tx, evidence, now, Some((draft, revision)))?,
        None => ValidationContext {
            now: utc(now)?,
            stage: CurrentnessStage::Ready,
            active_opportunity_version: None,
            delivered: two_engines::delivered_copies(tx, Some((draft, revision)))?,
        },
    };
    let clock_blocked: bool =
        tx.query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))?;
    let result = match action {
        Action::Approve => {
            if lifecycle == "ready" {
                json!({"status":"already_applied","state":"ready"})
            } else if lifecycle != "awaiting_review"
                || !deliver::current(tx, draft, revision, now, true)?
            {
                json!({"status":"rejected","reason":"REVIEW_NOT_CURRENT_OR_INCOMPLETE"})
            } else {
                let passed = if research_job {
                    // PersonaPlan / human-edit: re-render the chosen
                    // candidate from the briefs in job context and PE
                    // validate at Ready stage (brief freshness for
                    // commentary, stage windows for market frames).
                    match &persona {
                        Some(persona) => {
                            let settings = two_engines::persona_settings(&job_context);
                            let persona_context = two_engines::persona_context(
                                tx,
                                &settings,
                                now,
                                CurrentnessStage::Ready,
                                Some((draft, revision)),
                            )?;
                            pr::render(&persona.candidate, &persona.brief)
                                .map(|copy| {
                                    copy.text == old_copy
                                        && PersonaValidator::validate(
                                            &persona.candidate,
                                            &copy,
                                            &persona.brief,
                                            &persona_context,
                                        )
                                        .passed
                                })
                                .unwrap_or(false)
                        }
                        None => false,
                    }
                } else if let Some(evidence) = &evidence {
                    if format == "short" {
                        // Parse the stored plan first and reconstruct
                        // its own frame; re-rotating at approve time
                        // could pick a different pair than the plan
                        // names and reject a valid draft.
                        let plan: ShortPlan = serde_json::from_str(&old_plan)?;
                        let brief = match evidence.data() {
                            EvidenceData::Market(_) => ShortBrief::market_with_frame(
                                evidence.clone(),
                                &plan.factual_frame_id,
                            ),
                            _ => ShortBrief::opportunity(evidence.clone()),
                        }
                        .map_err(|_| StoreError::Input)?;
                        let copy = sp::render(&plan, &brief).map_err(|_| StoreError::Input)?;
                        copy.text == old_copy
                            && ShortPostValidator::validate(&plan, &copy, &brief, &context).passed
                    } else {
                        let brief = match evidence.data() {
                            EvidenceData::Market(_) => ArticleBrief::market(evidence.clone()),
                            _ => ArticleBrief::opportunity(evidence.clone()),
                        }
                        .map_err(|_| StoreError::Input)?;
                        let plan: ArticlePlan = serde_json::from_str(&old_plan)?;
                        let copy = ar::render(&plan, &brief).map_err(|_| StoreError::Input)?;
                        copy.text == old_copy
                            && ArticleValidator::validate(&plan, &copy, &brief, &context).passed
                    }
                } else {
                    // Legacy draft, poisoned evidence: never approve.
                    false
                };
                if passed {
                    cas(tx, draft, revision, version, "ready")?;
                    // Copy window: ready drafts expire 4 hours after
                    // approval, not at the review deadline, so an
                    // approve just inside the review window does not
                    // expire before the copy can be taken.
                    tx.execute(
                        "UPDATE drafts SET expires_at=?2 WHERE id=?1",
                        params![
                            draft,
                            now.saturating_add(crate::domain::draft::REVIEW_WINDOW_MS)
                        ],
                    )?;
                    status(tx,draft,revision,"Ready: human checklist asserted. Manually copy the text. Sudah gue bagikan: reply shared after sharing it yourself.",now)?;
                    json!({"status":"applied","state":"ready","checklist_asserted":true})
                } else {
                    json!({"status":"rejected","reason":"VALIDATION_FAILED"})
                }
            }
        }
        Action::Reject { reason } => {
            if reason.trim().is_empty() || reason.len() > 2048 {
                return Err(StoreError::Input);
            }
            if lifecycle == "rejected" {
                json!({"status":"already_applied","state":"rejected"})
            } else if matches!(
                lifecycle.as_str(),
                "shared_reported" | "superseded" | "expired"
            ) {
                json!({"status":"rejected","reason":"REVIEW_TERMINAL"})
            } else {
                cas(tx, draft, revision, version, "rejected")?;
                cancel(tx, draft, revision)?;
                status(tx, draft, revision, "Rejected by human review.", now)?;
                json!({"status":"applied","state":"rejected","reason":reason})
            }
        }
        Action::Edit { text } => {
            if text.is_empty() || text.len() > 65536 {
                return Err(StoreError::Input);
            }
            if matches!(
                lifecycle.as_str(),
                "rejected" | "shared_reported" | "superseded" | "expired"
            ) {
                json!({"status":"rejected","reason":"REVIEW_TERMINAL"})
            } else if !research_job && evidence.is_none() {
                // Legacy edit validates against the evidence itself;
                // a poisoned snapshot rejects this edit only.
                json!({"status":"rejected","reason":"STORED_INPUT_INVALID"})
            } else {
                let mut edit_context = context.clone();
                edit_context.stage = CurrentnessStage::Delivery;
                let mut evaluated = if research_job {
                    let Some(persona) = &persona else {
                        return Ok(
                            json!({"status":"rejected","reason":"PERSONA_PLAN_UNRESOLVABLE"}),
                        );
                    };
                    let settings = two_engines::persona_settings(&job_context);
                    let persona_context = two_engines::persona_context(
                        tx,
                        &settings,
                        now,
                        CurrentnessStage::Delivery,
                        Some((draft, revision)),
                    )?;
                    edit::persona(
                        text,
                        &persona.candidate,
                        &persona.brief,
                        &persona_context,
                        &anchor_hash,
                    )
                } else if format == "short" {
                    let original_frame_id = serde_json::from_str::<ShortPlan>(&old_plan)
                        .ok()
                        .map(|plan| plan.factual_frame_id);
                    edit::short(
                        text,
                        evidence.clone().expect("legacy evidence checked above"),
                        &edit_context,
                        original_frame_id.as_deref(),
                    )
                    .map_err(|_| StoreError::Input)?
                } else {
                    edit::article(
                        text,
                        evidence.clone().expect("legacy evidence checked above"),
                        &edit_context,
                    )
                    .map_err(|_| StoreError::Input)?
                };
                let current_rule = if research_job {
                    "PE-CURRENT"
                } else if format == "short" {
                    "SP-CURRENT"
                } else {
                    "AR-CURRENT"
                };
                if clock_blocked {
                    evaluated.report.reject(current_rule,"clock",0..text.len(),"Resolve the persisted clock blocker before asserting this edit is current.");
                }
                let expired: bool = tx.query_row(
                    "SELECT expires_at<=?1 FROM drafts WHERE id=?2",
                    params![now, draft],
                    |r| r.get(0),
                )?;
                if expired {
                    evaluated.report.reject(current_rule,"deadline",0..text.len(),"The generation deadline expired; request fresh generation before editing for delivery.");
                }
                if evaluated.report.passed && evaluated.copy == old_copy {
                    json!({"status":"already_applied","revision":revision,"reason":"UNCHANGED_COPY"})
                } else {
                    let next:u32=tx.query_row("SELECT max(revision)+1 FROM (SELECT revision FROM short_revisions WHERE draft_id=?1 UNION ALL SELECT revision FROM article_revisions WHERE draft_id=?1 UNION ALL SELECT revision FROM human_submissions WHERE draft_id=?1)",[draft],|r|r.get(0))?;
                    if next > 2147483647 {
                        return Err(StoreError::Input);
                    }
                    tx.execute("INSERT INTO human_submissions(draft_id,revision,parent_revision,actor,raw,created_at) VALUES(?1,?2,?3,?4,?5,?6)",params![draft,next,revision,actor,text,now])?;
                    let submission = tx.last_insert_rowid();
                    tx.execute("INSERT INTO validation_reports(job_id,submission_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?2,?3,?4,?5,1,?6,?7,?8,?9)",params![job,submission,format,draft,next,evaluated.report.policy_hash,evaluated.report.passed,serde_json::to_string(&evaluated.report)?,now])?;
                    let values = params![
                        draft,
                        next,
                        attempt,
                        snapshot,
                        text,
                        evaluated.plan.to_string(),
                        evaluated.copy,
                        json!({"schema_version":1,"segments":evaluated.segments}).to_string(),
                        evaluated.renderer,
                        evaluated.report.validator_version,
                        evaluated.report.policy_hash,
                        evaluated.report.candidate_hash,
                        evaluated.report.passed,
                        now
                    ];
                    if format == "short" {
                        tx.execute("INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'human-edit',?9,?10,?11,?12,'human',?13,?14)",values)?;
                    } else {
                        tx.execute("INSERT INTO article_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at,word_count,references_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'human-edit',?9,?10,?11,?12,'human',?13,?14,coalesce((SELECT json_extract(report_json,'$.measured.main_words') FROM validation_reports WHERE draft_id=?1 AND revision=?2),0),(SELECT references_json FROM article_revisions WHERE draft_id=?1 AND valid=1 ORDER BY revision LIMIT 1))",values)?;
                    }
                    if evaluated.report.passed {
                        cancel(tx, draft, revision)?;
                        if tx.execute("UPDATE drafts SET current_revision=?1,lifecycle='awaiting_delivery',state_version=state_version+1 WHERE id=?2 AND state_version=?3 AND current_revision=?4",params![next,draft,version,revision])?!=1{return Err(StoreError::Conflict);}
                        deliver::enqueue_package(tx, draft, next, now)?;
                        status(tx,draft,next,&format!("Revision {revision} superseded by human edit revision {next}. Review the new package."),now)?;
                        json!({"status":"applied","revision":next,"state":"awaiting_delivery","report":evaluated.report})
                    } else {
                        json!({"status":"rejected","reason":if expired {"GENERATION_DEADLINE_EXPIRED"} else {"VALIDATION_FAILED"},"proposed_revision":next,"report":evaluated.report})
                    }
                }
            }
        }
        Action::Regenerate => {
            // Lifecycle check lives here, not only in the callback
            // path (N18): text/CLI regenerate of a terminal draft
            // must not admit a fresh job (provider spend path).
            if matches!(
                lifecycle.as_str(),
                "rejected" | "shared_reported" | "superseded" | "expired"
            ) {
                json!({"status":"rejected","reason":"REVIEW_TERMINAL"})
            } else if !capacity(tx, job_cap, draft_cap)? {
                return Err(StoreError::QueueFull);
            } else if clock_blocked {
                json!({"status":"rejected","reason":"CLOCK_BLOCKED"})
            } else if research_job {
                // Persona draft: regenerate means a fresh research cycle
                // (new briefs, new candidates), never a legacy market job.
                let cycle_id = format!("cycle-{now}");
                let replacement =
                    admit_cycle(tx, now, &cycle_id, None, None, Some((draft, revision)))?;
                tx.execute(
                    "UPDATE jobs SET parent_job=?1 WHERE id=?2",
                    params![job, replacement],
                )?;
                json!({"status":"applied","job_id":replacement,"cycle_id":cycle_id,"approval_inherited":false})
            } else {
                let opportunity: Option<String> =
                    tx.query_row("SELECT opportunity_id FROM jobs WHERE id=?1", [job], |r| {
                        r.get(0)
                    })?;
                let fresh = match &evidence {
                    Some(evidence) => match evidence.data() {
                        EvidenceData::Market(rows) => {
                            crate::sources::binance::fresh(rows, utc(now)?)
                        }
                        EvidenceData::Opportunity(o) => o
                            .current_errors(
                                utc(now)?,
                                context.active_opportunity_version.as_deref(),
                            )
                            .is_empty(),
                    },
                    // Poisoned legacy evidence cannot seed a fresh job.
                    None => false,
                };
                if !fresh {
                    json!({"status":"rejected","reason":"EVIDENCE_NOT_CURRENT"})
                } else {
                    let replacement = admit(
                        tx,
                        now,
                        &format,
                        if opportunity.is_some() {
                            "opportunity"
                        } else {
                            "market"
                        },
                        opportunity.as_deref(),
                        None,
                        None,
                    )?;
                    tx.execute("UPDATE jobs SET parent_job=?1,snapshot_id=?2,stage='evidence_ready',context_json=?3 WHERE id=?4",params![job,snapshot,json!({"schema_version":1,"parent_draft":draft,"parent_revision":revision}).to_string(),replacement])?;
                    json!({"status":"applied","job_id":replacement,"approval_inherited":false})
                }
            }
        }
        Action::Shared { at, url } => {
            if url
                .as_deref()
                .is_some_and(|url| !two_engines::valid_shared_url(url))
            {
                json!({"status":"rejected","reason":"INVALID_SHARED_URL"})
            } else if lifecycle == "shared_reported" {
                json!({"status":"already_applied","state":"shared_reported"})
            } else if at.is_some_and(|at| at < created || at > now)
                || at.is_none() && lifecycle != "ready"
            {
                json!({"status":"rejected","reason":"SHARED_REQUIRES_READY_OR_VALID_HISTORICAL_TIME"})
            } else {
                cas(tx, draft, revision, version, "shared_reported")?;
                let mut result = json!({"status":"applied","state":"shared_reported","historical":at.is_some(),"asserted_at":at.unwrap_or(now),"received_at":now,"prior_ready":lifecycle=="ready"});
                if let Some(url) = url {
                    result["url"] = json!(url);
                }
                result
            }
        }
        Action::Promote { candidate_id } => {
            if candidate_id.is_empty() || candidate_id.len() > 64 {
                return Err(StoreError::Input);
            }
            if matches!(
                lifecycle.as_str(),
                "rejected" | "shared_reported" | "superseded" | "expired"
            ) {
                json!({"status":"rejected","reason":"REVIEW_TERMINAL"})
            } else if !research_job {
                json!({"status":"rejected","reason":"PROMOTE_REQUIRES_PERSONA_PLAN"})
            } else {
                promote(
                    tx,
                    draft,
                    revision,
                    version,
                    job,
                    attempt,
                    snapshot,
                    &old_plan,
                    &old_copy,
                    &job_context,
                    candidate_id,
                    actor,
                    now,
                )?
            }
        }
    };
    record_result(tx, request, &lifecycle, &result)?;
    Ok(result)
}

/// Persist one review-action result with its audit event and
/// counter, identically for applied actions and gate rejections.
fn record_result(
    tx: &Transaction<'_>,
    request: &ReviewRequest<'_>,
    lifecycle: &str,
    result: &Value,
) -> Result<(), StoreError> {
    let ReviewRequest {
        namespace,
        draft,
        revision,
        action,
        request_id,
        actor,
        now,
        ..
    } = *request;
    tx.execute("INSERT INTO review_actions(namespace,draft_id,revision,action,request_id,actor,result,at_utc) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![namespace,draft,revision,action.name(),request_id,actor,result.to_string(),now])?;
    event(
        tx,
        now,
        "human_review",
        Some(draft),
        &json!({"draft":draft,"revision":revision,"actor":actor,"action":action.name(),"before":lifecycle,"result":result}),
    )?;
    counter(
        tx,
        "x_alpha_review_actions_total",
        &format!("action=\"{}\"", action.name()),
        1,
    )
}
/// Promote a stored PersonaPlan alternate: validate it on its own
/// against the briefs in job context (Delivery stage); on success it
/// becomes the current revision with a fresh package, on failure the
/// proposed revision is recorded invalid and the current revision is
/// left intact.
#[allow(clippy::too_many_arguments)]
fn promote(
    tx: &Transaction<'_>,
    draft: i64,
    revision: u32,
    version: i64,
    job: i64,
    attempt: i64,
    snapshot: i64,
    old_plan: &str,
    old_copy: &str,
    job_context: &Value,
    candidate_id: &str,
    actor: &str,
    now: i64,
) -> Result<Value, StoreError> {
    let Some(plan) = two_engines::persona_plan(old_plan) else {
        return Ok(json!({"status":"rejected","reason":"PROMOTE_REQUIRES_PERSONA_PLAN"}));
    };
    let Some(candidate) = plan
        .candidates
        .iter()
        .find(|candidate| candidate.candidate_id == candidate_id)
    else {
        return Ok(
            json!({"status":"rejected","reason":"UNKNOWN_CANDIDATE","candidate_id":candidate_id}),
        );
    };
    // Poisoned anchor (R6): commentary briefs resolve without it;
    // a market-frame candidate that needs it fails render/validation
    // below as a recorded rejection, not a propagated error.
    let anchor = match load_snapshot(tx, snapshot) {
        Ok(anchor) => Some(Arc::new(anchor)),
        Err(error) if error.is_stored_input() => None,
        Err(error) => return Err(error),
    };
    // Corrupt stored briefs reject this promote, not the controller.
    let briefs = match two_engines::briefs_from_context(job_context, anchor.clone()) {
        Ok(briefs) => briefs,
        Err(error) if error.is_stored_input() => {
            return Ok(
                json!({"status":"rejected","reason":"PERSONA_PLAN_UNRESOLVABLE","candidate_id":candidate_id}),
            );
        }
        Err(error) => return Err(error),
    };
    let Some(brief) = briefs
        .iter()
        .find(|brief| brief.brief_id == candidate.brief_id)
    else {
        return Ok(
            json!({"status":"rejected","reason":"UNKNOWN_BRIEF","candidate_id":candidate_id}),
        );
    };
    let rendered = match pr::render(candidate, brief) {
        Ok(rendered) => rendered,
        Err(_) => {
            return Ok(
                json!({"status":"rejected","reason":"VALIDATION_FAILED","candidate_id":candidate_id}),
            );
        }
    };
    if rendered.text == old_copy {
        return Ok(
            json!({"status":"already_applied","revision":revision,"candidate_id":candidate_id,"reason":"ALREADY_CURRENT"}),
        );
    }
    let settings = two_engines::persona_settings(job_context);
    let persona_context = two_engines::persona_context(
        tx,
        &settings,
        now,
        CurrentnessStage::Delivery,
        Some((draft, revision)),
    )?;
    let mut report = PersonaValidator::validate(candidate, &rendered, brief, &persona_context);
    report.snapshot_hash = match &anchor {
        Some(anchor) => anchor.hash().to_string(),
        None => tx
            .query_row(
                "SELECT content_hash FROM source_snapshots WHERE id=?1",
                [snapshot],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default(),
    };
    report.candidate_hash = content_hash(rendered.text.as_bytes());
    let next: u32 = tx.query_row("SELECT max(revision)+1 FROM (SELECT revision FROM short_revisions WHERE draft_id=?1 UNION ALL SELECT revision FROM article_revisions WHERE draft_id=?1 UNION ALL SELECT revision FROM human_submissions WHERE draft_id=?1)", [draft], |r| r.get(0))?;
    if next > 2147483647 {
        return Err(StoreError::Input);
    }
    tx.execute(
        "INSERT INTO human_submissions(draft_id,revision,parent_revision,actor,raw,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![draft, next, revision, actor, format!("promote:{candidate_id}"), now],
    )?;
    let submission = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO validation_reports(job_id,submission_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) VALUES(?1,?2,'short',?3,?4,1,?5,?6,?7,?8)",
        params![job, submission, draft, next, report.policy_hash, report.passed, serde_json::to_string(&report)?, now],
    )?;
    tx.execute(
        "INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'human-promote',?9,?10,?11,?12,'human',?13,?14)",
        params![
            draft,
            next,
            attempt,
            snapshot,
            serde_json::to_string(candidate)?,
            old_plan,
            rendered.text,
            json!({"schema_version":1,"segments":rendered.segments}).to_string(),
            PERSONA_RENDERER_VERSION,
            report.validator_version,
            report.policy_hash,
            report.candidate_hash,
            report.passed,
            now
        ],
    )?;
    if report.passed {
        cancel(tx, draft, revision)?;
        if tx.execute("UPDATE drafts SET current_revision=?1,lifecycle='awaiting_delivery',state_version=state_version+1 WHERE id=?2 AND state_version=?3 AND current_revision=?4", params![next, draft, version, revision])? != 1 {
            return Err(StoreError::Conflict);
        }
        deliver::enqueue_package(tx, draft, next, now)?;
        status(
            tx,
            draft,
            next,
            &format!(
                "Candidate {candidate_id} promoted to revision {next}. Review the new package."
            ),
            now,
        )?;
        Ok(
            json!({"status":"applied","revision":next,"candidate_id":candidate_id,"state":"awaiting_delivery","report":report}),
        )
    } else {
        Ok(
            json!({"status":"rejected","reason":"VALIDATION_FAILED","proposed_revision":next,"candidate_id":candidate_id,"report":report}),
        )
    }
}
fn cas(
    tx: &Transaction<'_>,
    draft: i64,
    revision: u32,
    version: i64,
    state: &str,
) -> Result<(), StoreError> {
    if tx.execute("UPDATE drafts SET lifecycle=?1,state_version=state_version+1 WHERE id=?2 AND current_revision=?3 AND state_version=?4",params![state,draft,revision,version])?!=1{return Err(StoreError::Conflict);}
    Ok(())
}
pub(crate) fn cancel(tx: &Transaction<'_>, draft: i64, revision: u32) -> Result<(), StoreError> {
    tx.execute("UPDATE outbox_parts SET state='canceled' WHERE state IN('pending','failed') AND delivery_id IN(SELECT id FROM outbox_deliveries WHERE draft_id=?1 AND revision=?2 AND package_purpose='review')",params![draft,revision])?;
    tx.execute("UPDATE outbox_deliveries SET state='canceled',state_version=state_version+1 WHERE draft_id=?1 AND revision=?2 AND package_purpose='review' AND state!='delivered'",params![draft,revision])?;
    Ok(())
}
pub(crate) fn status(
    tx: &Transaction<'_>,
    draft: i64,
    revision: u32,
    text: &str,
    now: i64,
) -> Result<(), StoreError> {
    let tg = deliver::state(tx)?;
    let Some(identity) = tg.identity else {
        return Ok(());
    };
    let ns: String = tx.query_row("SELECT review_namespace FROM service_state", [], |r| {
        r.get(0)
    })?;
    let payload = format!(
        "{}{}",
        super::package::header(&ns, draft, revision, 1, 1),
        text
    );
    if !super::package::bounded(&payload) {
        return Err(StoreError::Input);
    }
    let generation:i64=tx.query_row("SELECT coalesce(max(resend_generation),-1)+1 FROM outbox_deliveries WHERE draft_id=?1 AND revision=?2 AND package_purpose='status'",params![draft,revision],|r|r.get(0))?;
    let card:Option<i64>=tx.query_row("SELECT p.telegram_message_id FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.draft_id=?1 AND p.purpose='review_card' AND p.state='sent' ORDER BY p.id DESC LIMIT 1",[draft],|r|r.get(0)).optional()?;
    tx.execute("INSERT INTO outbox_deliveries(draft_id,revision,package_purpose,resend_generation,package_hash,destination_fingerprint,state,expires_at) VALUES(?1,?2,'status',?3,?4,?5,'pending',?6)",params![draft,revision,generation,content_hash(payload.as_bytes()),identity.destination,now+86400000])?;
    let delivery = tx.last_insert_rowid();
    tx.execute("INSERT INTO outbox_parts(delivery_id,sequence,purpose,payload,payload_hash,state,not_before,edit_message_id) VALUES(?1,0,'status',?2,?3,'pending',?4,?5)",params![delivery,payload,content_hash(payload.as_bytes()),now,card])?;
    Ok(())
}

pub(crate) fn resend(
    tx: &Transaction<'_>,
    part: i64,
    actor: &str,
    now: i64,
) -> Result<Value, StoreError> {
    let row:Option<(i64,i64,u32,String,String)>=tx.query_row("SELECT d.id,d.draft_id,d.revision,p.state,d.state FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE p.id=?1",[part],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let Some((delivery, draft, revision, state, delivery_state)) = row else {
        return Err(StoreError::Input);
    };
    let tg = deliver::state(tx)?;
    let destination: String = tx.query_row(
        "SELECT destination_fingerprint FROM outbox_deliveries WHERE id=?1",
        [delivery],
        |r| r.get(0),
    )?;
    if delivery_state == "blocked_destination"
        || tg
            .identity
            .as_ref()
            .is_some_and(|identity| identity.destination != destination)
    {
        if !deliver::current(tx, draft, revision, now, false)?
            || deliver::state(tx)?.identity.is_none()
        {
            return Err(StoreError::Blocked);
        }
        let generation:i64=tx.query_row("SELECT max(resend_generation)+1 FROM outbox_deliveries WHERE draft_id=?1 AND revision=?2 AND package_purpose='review'",params![draft,revision],|r|r.get(0))?;
        cancel(tx, draft, revision)?;
        let replacement =
            deliver::enqueue_new_package(tx, draft, revision, now, generation, Some(actor))?;
        tx.execute("UPDATE drafts SET lifecycle='awaiting_delivery',state_version=state_version+1 WHERE id=?1 AND current_revision=?2",params![draft,revision])?;
        event(
            tx,
            now,
            "human_new_destination",
            Some(draft),
            &json!({"actor":actor,"delivery":replacement,"previous_delivery":delivery,"duplicate_possible":true}),
        )?;
        return Ok(
            json!({"status":"applied","delivery":replacement,"warning":"New destination explicitly requested; a duplicate Telegram message may appear."}),
        );
    }
    if state == "sent" {
        return Ok(json!({"status":"already_applied","reason":"PART_CONFIRMED"}));
    }
    if !matches!(state.as_str(), "uncertain" | "failed")
        || !deliver::current(tx, draft, revision, now, false)?
    {
        return Err(StoreError::Blocked);
    }
    let identity = tg.identity.ok_or(StoreError::Blocked)?;
    if destination != identity.destination {
        return Err(StoreError::Blocked);
    }
    tx.execute("UPDATE outbox_parts SET state='pending',attempts=0,resend_generation=resend_generation+1,not_before=?1 WHERE id=?2",params![now,part])?;
    tx.execute("UPDATE outbox_deliveries SET state='pending',actor_ref=?1,state_version=state_version+1 WHERE id=?2",params![actor,delivery])?;
    tx.execute("UPDATE drafts SET lifecycle='awaiting_delivery',state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle='delivery_uncertain'",params![draft,revision])?;
    event(
        tx,
        now,
        "human_resend",
        Some(part),
        &json!({"actor":actor,"delivery":delivery,"duplicate_possible":true}),
    )?;
    Ok(json!({"status":"applied","warning":"A duplicate Telegram message may appear.","part":part}))
}

impl Store {
    /// Legacy entry point (tests, CLI-shaped callers): process inbox
    /// rows with a default bot context and drop interactive feedback.
    /// The controller uses `process_telegram_ctx` so callback answers,
    /// replies, and card edits reach the sender worker.
    pub fn process_telegram(
        &mut self,
        authorized: Option<i64>,
        chat: Option<i64>,
        now: i64,
        job_cap: u32,
        draft_cap: u32,
    ) -> Result<usize, StoreError> {
        let ctx = super::interactive::BotContext {
            job_cap,
            draft_cap,
            ..Default::default()
        };
        Ok(self
            .process_telegram_ctx(authorized, chat, now, &ctx)?
            .handled)
    }

    pub fn process_telegram_ctx(
        &mut self,
        authorized: Option<i64>,
        chat: Option<i64>,
        now: i64,
        ctx: &super::interactive::BotContext,
    ) -> Result<super::interactive::ProcessOutcome, StoreError> {
        super::interactive::process_inbox(self, authorized, chat, now, ctx)
    }
}
pub(crate) fn found(
    tx: &Transaction<'_>,
    part: i64,
    message: Option<i64>,
    now: i64,
) -> Result<Value, StoreError> {
    let message = message.filter(|id| *id > 0).ok_or(StoreError::Input)?;
    let (delivery,draft,revision,state):(i64,i64,u32,String)=tx.query_row("SELECT d.id,d.draft_id,d.revision,p.state FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE p.id=?1",[part],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    if state == "sent" {
        return Ok(json!({"status":"already_applied","part":part}));
    }
    if state != "uncertain" {
        return Ok(json!({"status":"rejected","reason":"PART_NOT_UNCERTAIN"}));
    }
    tx.execute("UPDATE outbox_parts SET state='sent',telegram_message_id=?1,acknowledgment_source='human_found' WHERE id=?2",params![message,part])?;
    let remaining: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM outbox_parts WHERE delivery_id=?1 AND state!='sent')",
        [delivery],
        |r| r.get(0),
    )?;
    tx.execute("UPDATE outbox_deliveries SET state=?1,state_version=state_version+1 WHERE id=?2 AND state='uncertain'",params![if remaining{"pending"}else{"delivered"},delivery])?;
    if remaining {
        tx.execute("UPDATE drafts SET lifecycle='awaiting_delivery',state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle='delivery_uncertain'",params![draft,revision])?;
    } else {
        // Delivery completed by human confirmation: the 4-hour
        // review window starts now.
        tx.execute("UPDATE drafts SET lifecycle='awaiting_review',expires_at=?3,state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle='delivery_uncertain'",params![draft,revision,now.saturating_add(crate::domain::draft::REVIEW_WINDOW_MS)])?;
    }
    event(
        tx,
        now,
        "human_found",
        Some(part),
        &json!({"delivery":delivery,"draft":draft,"revision":revision,"actor":"telegram","positive_acknowledgment":true}),
    )?;
    Ok(json!({"status":"applied","part":part,"message_id":message}))
}
pub(crate) fn parse_action(text: &str, draft: i64, revision: u32) -> Result<Action, &'static str> {
    let (verb, rest) = text
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((text.trim(), ""));
    let rest = rest.trim_start();
    let verb = verb.trim_start_matches('/').to_ascii_lowercase();
    let rest = if text.starts_with('/') {
        let mut fields = rest.splitn(3, char::is_whitespace);
        if fields.next().and_then(|v| v.parse::<i64>().ok()) != Some(draft)
            || fields.next().and_then(|v| v.parse::<u32>().ok()) != Some(revision)
        {
            return Err("UNKNOWN_DRAFT_OR_REVISION");
        }
        fields.next().unwrap_or("").trim_start()
    } else {
        rest
    };
    match verb.as_str() {
        "approve" | "ready" if rest.is_empty() => Ok(Action::Approve),
        "reject" if !rest.is_empty() => Ok(Action::Reject {
            reason: rest.into(),
        }),
        "edit" if !rest.is_empty() => Ok(Action::Edit { text: rest.into() }),
        "regenerate" if rest.is_empty() => Ok(Action::Regenerate),
        "promote" if !rest.is_empty() && !rest.contains(char::is_whitespace) => {
            Ok(Action::Promote {
                candidate_id: rest.into(),
            })
        }
        // shared [RFC3339] [https://url] — either part optional, in
        // either order when both are present the time comes first.
        "shared" => {
            let mut at = None;
            let mut url = None;
            for field in rest.split_whitespace() {
                if field.starts_with("https://") {
                    if url.is_some() || !two_engines::valid_shared_url(field) {
                        return Err("INVALID_SHARED_URL");
                    }
                    url = Some(field.to_string());
                } else if at.is_none() {
                    at = Some(
                        chrono::DateTime::parse_from_rfc3339(field)
                            .map_err(|_| "INVALID_SHARED_TIME")?
                            .timestamp_millis(),
                    );
                } else {
                    return Err("INVALID_REVIEW_COMMAND");
                }
            }
            Ok(Action::Shared { at, url })
        }
        _ => Err("INVALID_REVIEW_COMMAND"),
    }
}

#[cfg(test)]
pub(crate) mod medium_tests {
    use super::*;
    use crate::{app::phase5_tests as p5, clock::TestClock, editorial::fixtures};
    use std::sync::atomic::AtomicUsize;

    pub(crate) fn ready_store() -> (tempfile::TempDir, Store, Arc<TestClock>) {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let store = p5::prepared_store(&root.path().join("state"), "short", true);
        let mut controller = p5::controller(
            store,
            "short",
            true,
            clock.clone(),
            Arc::new(AtomicUsize::new(0)),
        );
        p5::healthy(&mut controller);
        for _ in 0..8 {
            p5::step(&mut controller);
            if controller.store.job(1).unwrap().stage == "complete" {
                break;
            }
        }
        assert_eq!(controller.store.job(1).unwrap().stage, "complete");
        (root, p5::into_store(controller), clock)
    }
    pub(crate) fn apply_edit(store: &mut Store, text: String, now: i64) -> Value {
        let namespace: String = store
            .read()
            .query_row("SELECT review_namespace FROM service_state", [], |r| {
                r.get(0)
            })
            .unwrap();
        store
            .write(now, "test_edit", None, json!({}), |tx| {
                apply(
                    tx,
                    &ReviewRequest {
                        namespace: &namespace,
                        draft: 1,
                        revision: 1,
                        action: &Action::Edit { text: text.clone() },
                        request_id: "medium-edit",
                        actor: "cli",
                        job_cap: 100,
                        draft_cap: 20,
                        now,
                    },
                )
            })
            .unwrap()
    }
    #[test]
    fn d17_expired_generation_deadline_rejects_a_still_current_human_edit() {
        let (_root, mut store, _clock) = ready_store();
        // Simulate completed delivery (W5 gate: awaiting_review).
        store
            .read()
            .execute(
                "UPDATE drafts SET lifecycle='awaiting_review' WHERE id=1",
                [],
            )
            .unwrap();
        let expires: i64 = store
            .read()
            .query_row("SELECT expires_at FROM drafts WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert!(deliver::current(store.read(), 1, 1, expires + 1, false).unwrap());
        let text: String = store
            .read()
            .query_row(
                "SELECT copy FROM short_revisions WHERE draft_id=1 AND revision=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let text = text.replace("Gue", "Buat gue");
        let result = apply_edit(&mut store, text, expires + 1);
        assert_eq!(result["status"], "rejected");
        // W5: expires_at is past the 4h review deadline here, so
        // apply's gate fires first (REVIEW_EXPIRED) before the edit
        // arm's generation-deadline check.
        assert_eq!(result["reason"], "REVIEW_EXPIRED");
        let current: u32 = store
            .read()
            .query_row("SELECT current_revision FROM drafts WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(current, 1);
    }
    #[test]
    fn d18_unchanged_edit_is_an_idempotent_no_op() {
        let (_root, mut store, _clock) = ready_store();
        store
            .read()
            .execute(
                "UPDATE drafts SET lifecycle='awaiting_review' WHERE id=1",
                [],
            )
            .unwrap();
        let text: String = store
            .read()
            .query_row(
                "SELECT copy FROM short_revisions WHERE draft_id=1 AND revision=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let result = apply_edit(&mut store, text, fixtures::now().timestamp_millis());
        assert_eq!(result["status"], "already_applied");
        for table in ["short_revisions", "outbox_deliveries"] {
            let count: i64 = store
                .read()
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1, "{table}");
        }
    }

    fn apply_action(
        store: &mut Store,
        draft: i64,
        action: &Action,
        request_id: &str,
        now: i64,
    ) -> Value {
        let namespace: String = store
            .read()
            .query_row("SELECT review_namespace FROM service_state", [], |r| {
                r.get(0)
            })
            .unwrap();
        store
            .write(now, "test_action", None, json!({}), |tx| {
                apply(
                    tx,
                    &ReviewRequest {
                        namespace: &namespace,
                        draft,
                        revision: 1,
                        action,
                        request_id,
                        actor: "cli",
                        job_cap: 100,
                        draft_cap: 20,
                        now,
                    },
                )
            })
            .unwrap()
    }

    #[test]
    fn terminal_drafts_reject_regenerate_edit_promote_in_apply() {
        // N18: lifecycle checks lived in the callback path, so
        // text/CLI regenerate of a rejected/shared draft admitted a
        // fresh job and edit/promote of an expired draft renewed it.
        let now = fixtures::now().timestamp_millis();
        for terminal in ["rejected", "shared_reported", "superseded", "expired"] {
            let (_root, mut store, _clock) = ready_store();
            store
                .read()
                .execute("UPDATE drafts SET lifecycle=?1 WHERE id=1", [terminal])
                .unwrap();
            let jobs: i64 = store
                .read()
                .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
                .unwrap();
            for (index, action) in [
                Action::Regenerate,
                Action::Edit {
                    text: "replacement".into(),
                },
                Action::Promote {
                    candidate_id: "c1".into(),
                },
            ]
            .iter()
            .enumerate()
            {
                let result = apply_action(&mut store, 1, action, &format!("terminal-{index}"), now);
                assert_eq!(result["status"], "rejected", "{terminal} {action:?}");
                assert_eq!(result["reason"], "REVIEW_TERMINAL", "{terminal} {action:?}");
            }
            let after: i64 = store
                .read()
                .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
                .unwrap();
            assert_eq!(jobs, after, "no job admitted for {terminal}");
            let lifecycle: String = store
                .read()
                .query_row("SELECT lifecycle FROM drafts WHERE id=1", [], |r| r.get(0))
                .unwrap();
            assert_eq!(lifecycle, terminal);
        }
    }

    #[test]
    fn apply_gate_rejects_past_deadline_and_non_review_lifecycles() {
        // W5: the 4h/lifecycle gate lives in apply itself, so the
        // CLI path (this direct apply, actor=cli) cannot bypass it
        // the way it could when only interactive.rs pre-checked.
        let now = fixtures::now().timestamp_millis();
        let gated_actions = [
            Action::Reject {
                reason: "too late".into(),
            },
            Action::Edit {
                text: "replacement".into(),
            },
            Action::Regenerate,
            Action::Promote {
                candidate_id: "c1".into(),
            },
        ];
        // Past the review deadline while still awaiting_review
        // (expiry sweep has not run): every gated action expires.
        let (_root, mut store, _clock) = ready_store();
        store
            .read()
            .execute(
                "UPDATE drafts SET lifecycle='awaiting_review' WHERE id=1",
                [],
            )
            .unwrap();
        let deadline = deliver::review_deadline(store.read(), 1, 1)
            .unwrap()
            .unwrap();
        let jobs: i64 = store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
            .unwrap();
        for (index, action) in gated_actions.iter().enumerate() {
            let result = apply_action(
                &mut store,
                1,
                action,
                &format!("expired-{index}"),
                deadline + 1,
            );
            assert_eq!(result["status"], "rejected", "{action:?}");
            assert_eq!(result["reason"], "REVIEW_EXPIRED", "{action:?}");
        }
        let after: i64 = store
            .read()
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(jobs, after, "no job admitted past the deadline");
        // Inside the window the same reject applies (control).
        let result = apply_action(
            &mut store,
            1,
            &Action::Reject {
                reason: "inside window".into(),
            },
            "inside-window",
            now,
        );
        assert_eq!(result["status"], "applied");
        // Non-review lifecycles: ready and awaiting_delivery reject
        // every gated action; ready -> shared still passes.
        for lifecycle in [
            "ready",
            "awaiting_delivery",
            "delivery_uncertain",
            "working",
        ] {
            let (_root, mut store, _clock) = ready_store();
            store
                .read()
                .execute("UPDATE drafts SET lifecycle=?1 WHERE id=1", [lifecycle])
                .unwrap();
            for (index, action) in gated_actions.iter().enumerate() {
                let result = apply_action(&mut store, 1, action, &format!("gate-{index}"), now);
                assert_eq!(result["status"], "rejected", "{lifecycle} {action:?}");
                assert_eq!(
                    result["reason"], "NOT_AWAITING_REVIEW",
                    "{lifecycle} {action:?}"
                );
            }
            if lifecycle == "ready" {
                let shared = apply_action(
                    &mut store,
                    1,
                    &Action::Shared {
                        at: None,
                        url: None,
                    },
                    "ready-shared",
                    now,
                );
                assert_eq!(shared["status"], "applied", "ready->shared passes");
                assert_eq!(shared["state"], "shared_reported");
            }
        }
    }

    #[test]
    fn poisoned_legacy_evidence_rejects_recorded_and_still_allows_reject() {
        // R6: the anchor/evidence load propagated Input before the
        // action match, so even Reject failed on a poisoned snapshot.
        let now = fixtures::now().timestamp_millis();
        let (_root, mut store, _clock) = ready_store();
        let snapshot: i64 = store
            .read()
            .query_row(
                "SELECT snapshot_id FROM short_revisions WHERE draft_id=1 AND revision=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        store
            .read()
            .execute(
                "INSERT INTO source_snapshots(snapshot_key,schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,content_hash,normalized_hash) SELECT 'poisoned-legacy',schema_version,normalization_version,lane,source,parameters,fetched_at,source_open,source_close,normalized_json,ledger_json,raw,raw_hash,'poisoned',normalized_hash FROM source_snapshots WHERE id=?1",
                [snapshot],
            )
            .unwrap();
        let poisoned = store.read().last_insert_rowid();
        // Revisions are trigger-immutable: insert a clone draft whose
        // revision points at the poisoned snapshot from creation.
        let c = store.read();
        c.execute(
            "INSERT INTO jobs(id,format,lane,stage,not_before,expires_at,created_at,context_json) SELECT 27,j.format,j.lane,'complete',j.not_before,j.expires_at,j.created_at,j.context_json FROM drafts d JOIN jobs j ON j.id=d.job_id WHERE d.id=1",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO drafts(id,format,lane,job_id,lifecycle,created_at,expires_at) SELECT 2,format,lane,27,'awaiting_review',created_at,expires_at FROM drafts WHERE id=1",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO short_revisions(draft_id,revision,attempt_id,snapshot_id,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at) SELECT 2,revision,attempt_id,?1,candidate,plan_json,copy,source_map,prompt_hash,renderer_version,validator_version,policy_hash,content_hash,author_kind,valid,created_at FROM short_revisions WHERE draft_id=1 AND revision=1",
            [poisoned],
        )
        .unwrap();
        c.execute(
            "INSERT INTO attempts(id,operation,job_id,expected_version,request_hash,request_json,started_at) VALUES(28,'model',27,1,'hash','{}',?1)",
            [now],
        )
        .unwrap();
        c.execute(
            "INSERT INTO validation_reports(job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at) SELECT 27,28,format,2,revision,schema_version,policy_hash,passed,report_json,checked_at FROM validation_reports WHERE draft_id=1 AND revision=1 ORDER BY id DESC LIMIT 1",
            [],
        )
        .unwrap();
        c.execute("UPDATE drafts SET current_revision=1 WHERE id=2", [])
            .unwrap();
        let edit = apply_action(
            &mut store,
            2,
            &Action::Edit {
                text: "replacement".into(),
            },
            "poisoned-edit",
            now,
        );
        assert_eq!(edit["status"], "rejected");
        assert_eq!(edit["reason"], "STORED_INPUT_INVALID");
        let approve = apply_action(&mut store, 2, &Action::Approve, "poisoned-approve", now);
        assert_eq!(approve["status"], "rejected");
        let reject = apply_action(
            &mut store,
            2,
            &Action::Reject {
                reason: "evidence corrupt".into(),
            },
            "poisoned-reject",
            now,
        );
        assert_eq!(reject["status"], "applied");
        let lifecycle: String = store
            .read()
            .query_row("SELECT lifecycle FROM drafts WHERE id=2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(lifecycle, "rejected");
    }
}
