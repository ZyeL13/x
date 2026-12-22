//! Article-only stage ordering and bounded repair. No short pipeline is called.
use super::{
    brief::{ArticleBrief, ARTICLE_POLICY},
    plan::ArticlePlan,
    prompt,
    render::{self, RenderedArticle, ARTICLE_RENDERER_VERSION},
    validate::ArticleValidator,
};
use crate::{
    domain::{
        draft::{
            AutomatedState, CurrentnessStage, ReviewChecklist, ValidationContext, ValidationReport,
        },
        evidence::{EvidenceData, EvidenceSnapshot, Lane},
    },
    editorial::journal::{
        self, EditorialRuntime, JobRequest, JournalError, JournalEvent, ReceivedAttempt,
        RevisionRecord,
    },
    retry::{self, Operation, RetryContext, RetryDecision},
};
use chrono::{DateTime, Utc};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct ArticleCandidate {
    pub received: ReceivedAttempt,
    pub report: ValidationReport,
    pub rendered: Option<RenderedArticle>,
    pub attempt_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArticleState {
    Preparing,
    RepairQueued(DateTime<Utc>),
    Validated,
    QualityFailed,
    InputFailed(String),
    Blocked(String),
    Deduplicated(String),
}
#[derive(Debug, Clone)]
pub struct ArticleJob {
    request: JobRequest,
    brief: Option<ArticleBrief>,
    pub candidates: Vec<ArticleCandidate>,
    pub state: ArticleState,
    pub revision: Option<RevisionRecord>,
    repairs_used: u32,
}
impl ArticleJob {
    pub fn brief(&self) -> Option<&ArticleBrief> {
        self.brief.as_ref()
    }
}
pub struct ArticlePipeline;
impl ArticlePipeline {
    /// Controller entry point after a raw response has been durably checkpointed.
    pub fn evaluate_saved(
        &self,
        received: ReceivedAttempt,
        attempt_id: String,
        brief: &ArticleBrief,
        context: &ValidationContext,
        selected_model: &str,
        expires_at: DateTime<Utc>,
    ) -> ArticleCandidate {
        let mut rendered = None;
        let mut report = if let Some(problem) = received.problem(selected_model) {
            ArticleValidator::schema_failure(received.raw(), brief, context, &problem)
        } else {
            match ArticlePlan::parse(received.content().unwrap_or_default().as_bytes()) {
                Err(error) => ArticleValidator::schema_failure(
                    received.content().unwrap_or_default().as_bytes(),
                    brief,
                    context,
                    &error,
                ),
                Ok(plan) => match render::render(&plan, brief) {
                    Err(error) => ArticleValidator::schema_failure(
                        received.content().unwrap_or_default().as_bytes(),
                        brief,
                        context,
                        &error,
                    ),
                    Ok(copy) => {
                        let report = ArticleValidator::validate(&plan, &copy, brief, context);
                        rendered = Some(copy);
                        report
                    }
                },
            }
        };
        if context.now >= expires_at {
            report.reject(
                "AR-CURRENT",
                "job",
                0..received.raw().len(),
                "The job expired before validation committed.",
            );
        }
        ArticleCandidate {
            received,
            report,
            rendered,
            attempt_id,
        }
    }
    pub fn run_market(
        &self,
        request: JobRequest,
        snapshot: Arc<EvidenceSnapshot>,
        context: &ValidationContext,
        runtime: &mut EditorialRuntime<'_>,
    ) -> Result<ArticleJob, JournalError> {
        self.start(request, snapshot, Lane::Market, context, runtime)
    }
    pub fn run_opportunity(
        &self,
        request: JobRequest,
        snapshot: Arc<EvidenceSnapshot>,
        context: &ValidationContext,
        runtime: &mut EditorialRuntime<'_>,
    ) -> Result<ArticleJob, JournalError> {
        self.start(request, snapshot, Lane::Opportunity, context, runtime)
    }
    fn start(
        &self,
        request: JobRequest,
        snapshot: Arc<EvidenceSnapshot>,
        lane: Lane,
        context: &ValidationContext,
        runtime: &mut EditorialRuntime<'_>,
    ) -> Result<ArticleJob, JournalError> {
        let mut job = ArticleJob {
            request,
            brief: None,
            candidates: Vec::new(),
            state: ArticleState::Preparing,
            revision: None,
            repairs_used: 0,
        };
        runtime.journal.record(JournalEvent::Admitted {
            job: job.request.clone(),
            format: "article",
            lane,
        })?;
        let admission = if runtime.admission.unstarted_jobs >= 100
            || runtime.admission.undecided_drafts >= 20
        {
            Err("QUEUE_FULL: article admission is at its configured bound.".into())
        } else if job.request.expected_version == 0
            || job.request.id.is_empty()
            || job.request.selected_model.is_empty()
        {
            Err("Invalid article job identity, expected version, or model.".into())
        } else {
            runtime.budget.ready(runtime.clock)
        };
        if let Err(reason) = admission {
            return self.stop(job, ArticleState::Blocked(reason.clone()), reason, runtime);
        }
        let brief = match lane {
            Lane::Market => ArticleBrief::market(snapshot),
            Lane::Opportunity => ArticleBrief::opportunity(snapshot),
        };
        match brief {
            Ok(brief) => job.brief = Some(brief),
            Err(reason) => {
                return self.stop(
                    job,
                    ArticleState::InputFailed(reason.clone()),
                    reason,
                    runtime,
                )
            }
        }
        let brief = job.brief.as_ref().expect("prepared article brief");
        runtime.journal.record(JournalEvent::EvidenceBound {
            job_id: job.request.id.clone(),
            snapshot_hash: brief.snapshot().hash().into(),
            policy_hash: journal::policy_hash(ARTICLE_POLICY),
        })?;
        self.advance(&mut job, context, runtime)?;
        Ok(job)
    }
    fn stop(
        &self,
        mut job: ArticleJob,
        state: ArticleState,
        reason: String,
        runtime: &mut EditorialRuntime<'_>,
    ) -> Result<ArticleJob, JournalError> {
        runtime.journal.record(JournalEvent::Failed {
            job_id: job.request.id.clone(),
            reason,
        })?;
        job.state = state;
        Ok(job)
    }
    pub fn resume_repair(
        &self,
        job: &mut ArticleJob,
        context: &ValidationContext,
        runtime: &mut EditorialRuntime<'_>,
    ) -> Result<(), JournalError> {
        if let ArticleState::RepairQueued(due) = job.state {
            if runtime.clock.now_utc() >= due && job.candidates.len() < 2 && job.repairs_used == 0 {
                job.repairs_used = 1;
                self.advance(job, context, runtime)?;
            }
        }
        Ok(())
    }
    fn advance(
        &self,
        job: &mut ArticleJob,
        context: &ValidationContext,
        runtime: &mut EditorialRuntime<'_>,
    ) -> Result<(), JournalError> {
        let brief = job.brief.as_ref().expect("prepared article brief");
        let mut current = context.clone();
        current.now = runtime.clock.now_utc();
        current.stage = CurrentnessStage::Generation;
        let mut source_errors = Vec::new();
        if current.now >= job.request.expires_at {
            source_errors.push("The article job expired before completion dispatch.".into());
        }
        match brief.snapshot().data() {
            EvidenceData::Market(observations) => {
                for o in observations {
                    if o.close_time() < current.now - chrono::TimeDelta::minutes(15)
                        || o.close_time() > current.now + chrono::TimeDelta::minutes(5)
                    {
                        source_errors
                            .push("Market article evidence is stale or future-dated.".into());
                    }
                }
            }
            EvidenceData::Opportunity(o) => source_errors.extend(
                o.current_errors(current.now, current.active_opportunity_version.as_deref()),
            ),
        }
        if !source_errors.is_empty() {
            let reason = source_errors.join(" ");
            runtime.journal.record(JournalEvent::Failed {
                job_id: job.request.id.clone(),
                reason: reason.clone(),
            })?;
            job.state = ArticleState::InputFailed(reason);
            return Ok(());
        }
        if let Err(reason) = runtime.budget.ready(runtime.clock) {
            runtime.journal.record(JournalEvent::Failed {
                job_id: job.request.id.clone(),
                reason: reason.clone(),
            })?;
            job.state = ArticleState::Blocked(reason);
            return Ok(());
        }
        let attempt_id = format!("{}-article-{}", job.request.id, job.candidates.len() + 1);
        let request = match prompt::build(
            brief,
            attempt_id.clone(),
            &job.request.selected_model,
            job.request.expires_at,
            job.candidates.last().map(|c| &c.report),
        ) {
            Ok(request) => request,
            Err(reason) => {
                runtime.journal.record(JournalEvent::Failed {
                    job_id: job.request.id.clone(),
                    reason: reason.clone(),
                })?;
                job.state = ArticleState::InputFailed(reason);
                return Ok(());
            }
        };
        runtime.journal.record(JournalEvent::Intent {
            job_id: job.request.id.clone(),
            request: request.clone(),
        })?;
        runtime
            .budget
            .reserve(runtime.clock)
            .map_err(|_| JournalError)?;
        let received = match runtime.provider.complete(&request) {
            Ok(r) => ReceivedAttempt::Response(Box::new(r)),
            Err(e) => ReceivedAttempt::Error(e),
        };
        runtime.journal.record(JournalEvent::CandidateSaved {
            job_id: job.request.id.clone(),
            attempt_id: attempt_id.clone(),
            received: received.clone(),
        })?;
        current.now = runtime.clock.now_utc();
        let problem = received.problem(&job.request.selected_model);
        let candidate = self.evaluate_saved(
            received.clone(),
            attempt_id.clone(),
            brief,
            &current,
            &job.request.selected_model,
            job.request.expires_at,
        );
        let rendered = candidate.rendered;
        let report = candidate.report;
        runtime.journal.record(JournalEvent::Report {
            job_id: job.request.id.clone(),
            attempt_id: attempt_id.clone(),
            report: report.clone(),
        })?;
        job.candidates.push(ArticleCandidate {
            received: received.clone(),
            report: report.clone(),
            rendered: rendered.clone(),
            attempt_id,
        });
        if report.passed {
            let copy = rendered.expect("validated article rendering");
            let revision = RevisionRecord {
                job_id: job.request.id.clone(),
                expected_version: job.request.expected_version,
                format: "article",
                lane: brief.lane(),
                snapshot_hash: brief.snapshot().hash().into(),
                copy: copy.text,
                segments: copy.segments,
                report,
                state: AutomatedState::Validated,
                checklist: ReviewChecklist::default(),
                prompt_hash: journal::prompt_hash(&request),
                renderer_version: ARTICLE_RENDERER_VERSION,
            };
            runtime
                .journal
                .record(JournalEvent::Validated(Box::new(revision.clone())))?;
            job.revision = Some(revision);
            job.state = ArticleState::Validated;
            return Ok(());
        }
        if report.has("AR-DUPLICATE") {
            let revision_id = current
                .delivered
                .iter()
                .find(|d| {
                    d.format == "article"
                        && d.lane == brief.lane()
                        && rendered.as_ref().is_some_and(|copy| {
                            crate::editorial::primitives::text::copy_matches_delivered_hash(
                                &copy.text, &d.hash,
                            )
                        })
                })
                .map(|d| d.revision_id.clone())
                .unwrap_or_default();
            runtime.journal.record(JournalEvent::Deduplicated {
                job_id: job.request.id.clone(),
                revision_id: revision_id.clone(),
            })?;
            job.state = ArticleState::Deduplicated(revision_id);
            return Ok(());
        }
        let repairable = problem.as_deref().map_or_else(
            || ArticleValidator::repairable(&report),
            |p| p == "LENGTH_FINISH" && received.repairable_length(),
        );
        if repairable {
            let retry_context = RetryContext {
                operation_id: &job.request.id,
                now: current.now,
                expires_at: job.request.expires_at,
                dispatched_attempts: job.candidates.len() as u32,
                candidate_responses: job.candidates.len() as u32,
                repairs_used: job.repairs_used,
                request_spacing_until: Some(journal::spacing_until(current.now, runtime.budget)),
                breaker_until: None,
            };
            if let RetryDecision::RepairAt(due) = retry::decide(
                Operation::ModelPost,
                journal::repair_failure(),
                &retry_context,
            ) {
                runtime.journal.record(JournalEvent::RepairQueued {
                    job_id: job.request.id.clone(),
                    due,
                })?;
                job.state = ArticleState::RepairQueued(due);
                return Ok(());
            }
        }
        if problem.as_deref() == Some("MODEL_SUBSTITUTED") {
            job.state = ArticleState::Blocked("MODEL_SUBSTITUTED".into());
        } else if let ReceivedAttempt::Error(error) = &received {
            let decision = retry::decide(
                Operation::ModelPost,
                retry::Failure::from(error),
                &RetryContext {
                    operation_id: &job.request.id,
                    now: current.now,
                    expires_at: job.request.expires_at,
                    dispatched_attempts: job.candidates.len() as u32,
                    candidate_responses: job.candidates.len() as u32,
                    repairs_used: job.repairs_used,
                    request_spacing_until: None,
                    breaker_until: None,
                },
            );
            job.state = ArticleState::Blocked(format!("{}: {decision:?}", error.code));
        } else {
            job.state = ArticleState::QualityFailed;
        }
        runtime.journal.record(JournalEvent::Failed {
            job_id: job.request.id.clone(),
            reason: format!("{:?}", job.state),
        })?;
        Ok(())
    }
}
