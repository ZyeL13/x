//! One domain writer, deterministic editorial stages, and bounded I/O dispatch.
use super::{
    recovery, two_engines,
    workers::{
        ContentEvent, ContentOperation, ContentWorker, Dispatch, Outcome, ResearchOutcome,
        ResearchRequest,
    },
};
use crate::{
    clock::Clock,
    config::Settings,
    domain::{
        draft::{
            AutomatedState, CurrentnessStage, ReviewChecklist, ValidationContext, ValidationReport,
        },
        errors::{AppError, ErrorCode},
        evidence::{EvidenceData, EvidenceSnapshot, Lane},
        ids::content_hash,
    },
    editorial::{
        article::{
            brief::ArticleBrief, pipeline::ArticlePipeline, prompt as article_prompt,
            render::ARTICLE_RENDERER_VERSION, validate::ArticleValidator,
        },
        journal::{prompt_hash, ReceivedAttempt, RevisionRecord},
        persona::{
            self, prompt as persona_prompt, validate::PersonaValidator, PersonaEvaluation,
            PERSONA_RENDERER_VERSION,
        },
        short::{
            brief::ShortBrief, pipeline::ShortPostPipeline, prompt as short_prompt,
            render::SHORT_RENDERER_VERSION, validate::ShortPostValidator,
        },
    },
    providers::{CompletionRequest, ModelProvider, ProviderCapabilities, QuotaStatus},
    retry::{self, BreakerState, Failure, FailureKind, Operation, RetryContext, RetryDecision},
    scheduler::ClockWatch,
    sources::market::{MarketSource, Pair},
    storage::{
        repository::{insert_snapshot, load_snapshot, utc, Job},
        sqlite::{counter, Store, StoreError},
    },
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Metadata {
    pub(super) capabilities: Option<ProviderCapabilities>,
    pub(super) quota: Option<QuotaStatus>,
    pub(super) checked_at: Option<i64>,
    #[serde(default)]
    pub(super) quota_reads: u32,
}
impl Metadata {
    pub(super) fn ready(&self, now: i64) -> bool {
        self.checked_at
            .is_some_and(|at| now >= at && now - at < 900000)
            && self
                .capabilities
                .as_ref()
                .is_some_and(|c| c.available == Some(true))
            && self
                .quota
                .as_ref()
                .is_some_and(QuotaStatus::generation_ready)
    }
}
pub struct Controller {
    pub store: Store,
    settings: Settings,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) worker: Option<ContentWorker>,
    provider_available: bool,
    pub(super) metadata: Metadata,
    flight: Option<(i64, Option<i64>)>,
    watch: ClockWatch,
    shutdown: Arc<AtomicBool>,
    stopping: bool,
    last_maintenance: i64,
    telegram: Option<crate::telegram::runtime::TelegramRoles>,
}
#[derive(Debug, Default)]
pub struct Turn {
    pub progress: bool,
    pub in_flight: bool,
}
impl Controller {
    pub fn new(
        mut store: Store,
        settings: Settings,
        clock: Arc<dyn Clock>,
        market: Box<dyn MarketSource>,
        provider: Option<Box<dyn ModelProvider>>,
        shutdown: Arc<AtomicBool>,
    ) -> Result<Self, AppError> {
        let now = clock.now_utc().timestamp_millis();
        recovery::reconcile(&mut store, now)?;
        store.package_legacy_deliveries(now)?;
        store.initialize_schedules(&settings, now)?;
        let prior: String = store
            .read()
            .query_row("SELECT metadata_json FROM service_state", [], |r| r.get(0))
            .map_err(StoreError::from)?;
        let prior: Value = serde_json::from_str(&prior).map_err(StoreError::from)?;
        let was_ready = serde_json::from_value::<Metadata>(prior["metadata"].clone())
            .is_ok_and(|metadata| metadata.ready(now));
        // Adapter caches are process local: each new worker establishes its live contract.
        store.write(now, "provider_preflight_required", None, json!({}), |tx| {
            tx.execute("UPDATE service_state SET metadata_json='{\"schema_version\":1}',metadata_due=CASE WHEN ?1 THEN max(?2,coalesce(last_metadata_start,0)+10000) ELSE metadata_due END",(was_ready,now))?;
            Ok(())
        })?;
        let provider_available = provider.is_some();
        let worker = ContentWorker::start(market, provider)?;
        Ok(Self {
            store,
            settings,
            clock,
            worker: Some(worker),
            provider_available,
            metadata: Metadata::default(),
            flight: None,
            watch: ClockWatch::default(),
            shutdown,
            stopping: false,
            last_maintenance: now - 60000,
            telegram: None,
        })
    }
    pub fn with_telegram(
        mut self,
        client: crate::telegram::client::TelegramClient,
        authorized: i64,
    ) -> Result<Self, AppError> {
        self.store.configure_telegram_ingress(
            authorized,
            client.chat(),
            self.clock.now_utc().timestamp_millis(),
        )?;
        self.telegram = Some(crate::telegram::runtime::TelegramRoles::start(
            client,
            authorized,
            &mut self.store,
            self.clock.now_utc().timestamp_millis(),
        )?);
        Ok(self)
    }
    fn in_flight(&self) -> bool {
        self.flight.is_some()
            || self
                .telegram
                .as_ref()
                .is_some_and(|roles| roles.in_flight())
    }
    #[cfg(test)]
    pub(crate) fn phase6_step(&mut self, once: bool) -> Result<(), AppError> {
        self.turn(once)?;
        if self.flight.is_some() {
            let event = self
                .worker
                .as_ref()
                .unwrap()
                .events
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| StoreError::Blocked)?;
            self.handle(event, self.clock.now_utc().timestamp_millis())?;
        }
        if let Some(roles) = self.telegram.as_mut() {
            roles.wait_for_test(&mut self.store, self.clock.now_utc().timestamp_millis())?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn into_store_for_test(mut self) -> Result<Store, AppError> {
        self.worker.take().unwrap().join()?;
        if let Some(roles) = self.telegram.take() {
            roles.join()?;
        }
        Ok(self.store)
    }
    pub fn turn(&mut self, once: bool) -> Result<Turn, AppError> {
        let now = self.clock.now_utc().timestamp_millis();
        let mut progress = false;
        // Persist every available result before considering another dispatch.
        while let Some(event) = self.worker.as_ref().expect("worker exists").try_event()? {
            self.handle(event, now)?;
            progress = true;
        }
        if !self.watch.observe(self.clock.as_ref()) {
            self.store.write(
                now,
                "clock_jump",
                None,
                json!({"admission_paused":true}),
                |tx| {
                    tx.execute("UPDATE service_state SET clock_blocked=1", [])?;
                    Ok(())
                },
            )?;
        }
        if let Some(roles) = self.telegram.as_mut() {
            let bot_ctx = crate::telegram::interactive::BotContext {
                provider_name: self.settings.provider.name.as_str().to_string(),
                provider_model: self.settings.provider.model.clone(),
                provider_available: self.provider_available,
                metadata_ready: self.metadata.ready(now),
                daily_token_cap: self.settings.provider.daily_token_cap(),
                daily_attempt_cap: self.settings.generation.daily_attempt_cap,
                job_cap: self.settings.generation.unstarted_job_cap,
                draft_cap: self.settings.generation.undecided_draft_cap,
            };
            progress |= roles.drain(&mut self.store, now, &bot_ctx)?;
        }
        if self.shutdown.load(Ordering::Relaxed) {
            if !self.stopping {
                self.store.write(now, "stopping", None, json!({}), |tx| {
                    tx.execute(
                        "UPDATE service_state SET stopping=1,last_healthy_tick=?1",
                        [now],
                    )?;
                    Ok(())
                })?;
                self.stopping = true;
            }
            return Ok(Turn {
                progress,
                in_flight: self.in_flight(),
            });
        }
        progress |= self.store.process_commands(
            now,
            self.settings.generation.unstarted_job_cap,
            self.settings.generation.undecided_draft_cap,
        )? > 0;
        recovery::reevaluate(&mut self.store, now)?;
        self.store.expire_telegram_deliveries(now)?;
        if let Some(roles) = self.telegram.as_mut() {
            progress |= roles.dispatch(
                &mut self.store,
                self.clock.now_utc().timestamp_millis(),
                once,
            )?;
        }
        if now.saturating_sub(self.last_maintenance) >= 60000 {
            self.maintenance(now, !once)?;
            self.last_maintenance = now;
        }
        if !once {
            self.store.tick_schedules(
                now,
                self.settings.generation.unstarted_job_cap,
                self.settings.generation.undecided_draft_cap,
                self.settings.generation.daily_attempt_cap,
            )?;
        }
        if self.flight.is_none() {
            if self.dispatch_backup(now)? {
                progress = true;
            } else {
                let clock_blocked: bool = self
                    .store
                    .read()
                    .query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))
                    .map_err(StoreError::from)?;
                if !clock_blocked {
                    // Saved candidates are evaluated even if provider diagnostics are blocked.
                    for id in self.store.due_jobs(now)? {
                        let job = match self.store.job(id) {
                            Ok(job) => job,
                            Err(error) if error.is_stored_input() => {
                                // Corrupt stored context: fail only
                                // this job, keep serving the rest.
                                recovery::fail_job_input(
                                    &mut self.store,
                                    id,
                                    "input_failed",
                                    "evaluate_input_invalid",
                                    now,
                                )?;
                                progress = true;
                                continue;
                            }
                            Err(error) => return Err(error.into()),
                        };
                        if matches!(job.stage.as_str(), "candidate_saved" | "validating") {
                            match self.evaluate(&job, now) {
                                Ok(()) => progress = true,
                                Err(error) if error.is_stored_input() => {
                                    // One job's stored evidence (e.g. a
                                    // poisoned snapshot in
                                    // candidate_saved/validating) must
                                    // not kill the controller or
                                    // crash-loop on restart: fail that
                                    // job terminally (already-terminal
                                    // jobs are untouched) and continue.
                                    recovery::fail_job_input(
                                        &mut self.store,
                                        id,
                                        "input_failed",
                                        "evaluate_input_invalid",
                                        now,
                                    )?;
                                    progress = true;
                                }
                                Err(error) => return Err(error.into()),
                            }
                        }
                    }
                    if self.provider_available
                        && !self.metadata.ready(now)
                        && (!once || !self.store.due_jobs(now)?.is_empty())
                    {
                        progress |= self.dispatch_metadata(now)?;
                    }
                    if self.flight.is_none() && self.provider_available && self.metadata.ready(now)
                    {
                        let paused: bool = self
                            .store
                            .read()
                            .query_row("SELECT generation_paused FROM service_state", [], |r| {
                                r.get(0)
                            })
                            .map_err(StoreError::from)?;
                        if !paused {
                            for id in self.store.due_jobs(now)? {
                                match self.advance(id, now) {
                                    Ok(true) => {
                                        progress = true;
                                        if self.flight.is_some() {
                                            break;
                                        }
                                    }
                                    Ok(false) => {}
                                    Err(error) if error.is_stored_input() => {
                                        // One job's stored evidence must not kill
                                        // the controller: fail that job and keep
                                        // serving the rest. By ID, so a corrupt
                                        // stored context cannot re-poison the
                                        // containment itself, and already-
                                        // terminal jobs are untouched.
                                        recovery::fail_job_input(
                                            &mut self.store,
                                            id,
                                            "input_failed",
                                            "advance_input_invalid",
                                            now,
                                        )?;
                                        progress = true;
                                    }
                                    Err(error) => return Err(error.into()),
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(Turn {
            progress,
            in_flight: self.in_flight(),
        })
    }
    pub fn run(mut self, once: bool) -> Result<(), AppError> {
        let outcome = (|| {
            loop {
                let turn = self.turn(once)?;
                if (self.stopping || once && !turn.progress) && !turn.in_flight {
                    break;
                }
                if turn.in_flight {
                    match self
                        .worker
                        .as_ref()
                        .unwrap()
                        .events
                        .recv_timeout(Duration::from_secs(1))
                    {
                        Ok(event) => {
                            let now = self.clock.now_utc().timestamp_millis();
                            self.handle(event, now)?;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(_) => {
                            return Err(AppError::new(
                                ErrorCode::NotReady,
                                "Content worker disconnected; admission stopped.",
                            ))
                        }
                    }
                } else if !once {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Ok(())
        })();
        let joined = self.worker.take().unwrap().join();
        let telegram = self
            .telegram
            .take()
            .map_or(Ok(()), |roles| roles.join().map_err(AppError::from));
        outcome.and(joined).and(telegram)
    }
    fn dispatch(&mut self, task: Dispatch) -> Result<(), StoreError> {
        let flight = (task.attempt, task.job);
        self.worker
            .as_ref()
            .unwrap()
            .try_dispatch(task)
            .map_err(|_| StoreError::Blocked)?;
        self.flight = Some(flight);
        Ok(())
    }
    fn maintenance(&mut self, now: i64, recurring: bool) -> Result<(), StoreError> {
        let main = std::fs::metadata(self.store.directory().join("x-alpha.sqlite3"))?.len();
        let wal = std::fs::metadata(self.store.directory().join("x-alpha.sqlite3-wal"))
            .map_or(0, |m| m.len());
        let pressure = main.saturating_add(wal)
            >= self.settings.storage.soft_max_bytes
                * u64::from(self.settings.storage.pause_percent)
                / 100;
        let utc_today = utc(now)?
            .date_naive()
            .and_hms_opt(0, 15, 0)
            .ok_or(StoreError::Input)?
            .and_utc()
            .timestamp_millis();
        let latest_due = if now >= utc_today {
            utc_today
        } else {
            utc_today - 86400000
        };
        let day = utc(latest_due)?.format("%Y-%m-%d").to_string();
        self.store.write(now,"heartbeat",None,json!({"database_bytes":main,"wal_bytes":wal,"storage_pressure":pressure}),|tx|{
            tx.execute("UPDATE service_state SET last_healthy_tick=CASE WHEN clock_blocked=0 THEN ?1 ELSE last_healthy_tick END,generation_paused=CASE WHEN ?2 THEN 1 ELSE generation_paused END,pause_reason=CASE WHEN ?2 THEN 'storage_pressure' ELSE pause_reason END",(now,pressure))?;
            if recurring {tx.execute("UPDATE service_state SET backup_due=?1,backup_day=?2,backup_attempts=0 WHERE (daily_backup_day IS NULL OR daily_backup_day<?2) AND (backup_due IS NULL OR (backup_attempts>=2 AND backup_due<?3))",params![now,day,latest_due])?;}
            Ok(())
        })
    }
    fn dispatch_backup(&mut self, now: i64) -> Result<bool, StoreError> {
        let state: (Option<i64>, u32) = self.store.read().query_row(
            "SELECT backup_due,backup_attempts FROM service_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if state.0.is_none_or(|due| due > now) || state.1 >= 2 {
            return Ok(false);
        }
        let day: Option<String> =
            self.store
                .read()
                .query_row("SELECT backup_day FROM service_state", [], |r| r.get(0))?;
        let attempt=self.store.write(now,"backup_intent",None,json!({}),|tx|{
            tx.execute("INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at) VALUES('backup',1,'','{\"schema_version\":1}',?1)",[now])?;
            let attempt=tx.last_insert_rowid();tx.execute("UPDATE service_state SET backup_attempts=backup_attempts+1",[])?;Ok(attempt)
        })?;
        self.dispatch(Dispatch {
            job: None,
            attempt,
            expected_version: 1,
            operation: ContentOperation::Backup {
                directory: self.store.directory().to_path_buf(),
                kind: if day.is_some() { "daily" } else { "manual" },
                now,
            },
        })?;
        Ok(true)
    }
    fn dispatch_metadata(&mut self, now: i64) -> Result<bool, StoreError> {
        let due: i64 =
            self.store
                .read()
                .query_row("SELECT metadata_due FROM service_state", [], |r| r.get(0))?;
        if now < due {
            return Ok(false);
        }
        if self
            .metadata
            .checked_at
            .is_some_and(|at| now - at >= 900000)
        {
            self.metadata = Metadata::default();
        }
        let operation = if self.metadata.capabilities.is_none() {
            ContentOperation::Capabilities(self.settings.provider.model.clone())
        } else {
            ContentOperation::Quota
        };
        let request = json!({"metadata":if self.metadata.capabilities.is_none(){"capabilities"}else{"quota"}});
        match self.store.reserve_operation(
            None,
            Operation::MetadataGet,
            request,
            now,
            self.settings.generation.daily_attempt_cap,
            6000,
        ) {
            Ok(attempt) => {
                self.dispatch(Dispatch {
                    job: None,
                    attempt,
                    expected_version: 1,
                    operation,
                })?;
                Ok(true)
            }
            Err(StoreError::Blocked) => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn context(
        &self,
        snapshot: &EvidenceSnapshot,
        now: i64,
    ) -> Result<ValidationContext, StoreError> {
        let active = if let EvidenceData::Opportunity(o) = snapshot.data() {
            self.store
                .read()
                .query_row(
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
            stage: CurrentnessStage::Generation,
            active_opportunity_version: active,
            // SP/AR-DUPLICATE against delivered copies (normalized
            // hashes, bounded); an empty set would let generation
            // re-emit an already-delivered copy.
            delivered: two_engines::delivered_copies(self.store.read(), None)?,
        })
    }
    fn source_current(&self, snapshot: &EvidenceSnapshot, now: i64) -> Result<bool, StoreError> {
        Ok(match snapshot.data() {
            EvidenceData::Market(observations) => {
                crate::sources::binance::fresh(observations, utc(now)?)
            }
            EvidenceData::Opportunity(o) => o
                .current_errors(
                    utc(now)?,
                    self.context(snapshot, now)?
                        .active_opportunity_version
                        .as_deref(),
                )
                .is_empty(),
        })
    }
    /// Dispatch one research collection for a cycle job. Prior briefs
    /// (saturation) and active opportunities are database reads done here;
    /// all fetching happens in the worker under the MarketGet attempt.
    fn dispatch_research(&mut self, job: &Job, now: i64) -> Result<bool, StoreError> {
        let cycle_id =
            two_engines::cycle_id(&job.context).unwrap_or_else(|| format!("cycle-{now}"));
        let pairs: Vec<Pair> = self
            .settings
            .market
            .symbols
            .iter()
            .map(|symbol| Pair {
                symbol: symbol.clone(),
                label: symbol.clone(),
                quote: "USDT".into(),
            })
            .collect();
        let prior_briefs = two_engines::prior_briefs(
            self.store.read(),
            now,
            self.settings.research.saturation_days,
            &cycle_id,
        )?;
        let opportunities = two_engines::active_opportunities(self.store.read())?;
        match self.store.reserve_operation(
            Some(job),
            Operation::MarketGet,
            json!({"kind":"research_cycle","cycle_id":cycle_id,"pairs":pairs}),
            now,
            self.settings.generation.daily_attempt_cap,
            6000,
        ) {
            Ok(attempt) => {
                let current = self.store.job(job.id)?;
                tracing::info!(engine = "research", cycle_id = %cycle_id, job = job.id, "research cycle dispatched");
                self.dispatch(Dispatch {
                    job: Some(job.id),
                    attempt,
                    expected_version: current.version,
                    operation: ContentOperation::Research(Box::new(ResearchRequest {
                        config: self.settings.research_config(),
                        cycle_id,
                        pairs,
                        prior_briefs,
                        opportunities,
                        now,
                    })),
                })?;
                Ok(true)
            }
            Err(StoreError::Blocked) => Ok(false),
            Err(e) => Err(e),
        }
    }
    /// Persona settings for a cycle job: the snapshot stored in its
    /// context at brief emission, else current operator settings.
    fn job_persona_settings(&self, job: &Job) -> crate::config::PersonaSettings {
        if job.context["persona"].is_object() {
            two_engines::persona_settings(&job.context)
        } else {
            self.settings.persona.clone()
        }
    }
    /// Evaluate a received PersonaPlan response for a cycle job. Pure
    /// apart from database reads (delivered hashes, memory window,
    /// category distribution).
    fn persona_evaluation(
        &self,
        job: &Job,
        snapshot: Arc<EvidenceSnapshot>,
        received: &ReceivedAttempt,
        now: i64,
    ) -> Result<
        (
            PersonaEvaluation,
            Vec<crate::research::brief::ResearchBrief>,
            crate::config::PersonaSettings,
        ),
        StoreError,
    > {
        let briefs = two_engines::briefs_from_context(&job.context, Some(snapshot))?;
        let settings = self.job_persona_settings(job);
        let context = two_engines::persona_context(
            self.store.read(),
            &settings,
            now,
            CurrentnessStage::Generation,
            None,
        )?;
        let distribution = two_engines::category_distribution(self.store.read())?;
        let raw: &[u8] = received.content().map(str::as_bytes).unwrap_or(&[]);
        let evaluation = persona::evaluate(raw, &briefs, &context, &distribution);
        Ok((evaluation, briefs, settings))
    }
    /// Wiring-level plan checks Phase A cannot know: the plan must name
    /// this cycle and respect the configured candidate bounds.
    fn persona_plan_errors(
        &self,
        job: &Job,
        evaluation: &PersonaEvaluation,
        settings: &crate::config::PersonaSettings,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(plan) = &evaluation.plan {
            if let Some(cycle_id) = two_engines::cycle_id(&job.context) {
                if plan.cycle_id != cycle_id {
                    errors.push(format!(
                        "PE-SCHEMA: cycle_id {:?} does not name this research cycle.",
                        plan.cycle_id
                    ));
                }
            }
            if !(settings.candidates_min..=settings.candidates_max).contains(&plan.candidates.len())
            {
                errors.push(format!(
                    "PE-SCHEMA: PersonaPlan needs {} to {} candidates, got {}.",
                    settings.candidates_min,
                    settings.candidates_max,
                    plan.candidates.len()
                ));
            }
        }
        errors
    }
    /// Build the Persona completion request for a cycle job. Briefs past
    /// their freshness deadline are dropped; when none remain the job
    /// ends `input_failed`/`briefs_stale` and this returns `None`.
    /// Persona is never invoked on an empty brief set.
    fn persona_request(
        &mut self,
        job: &Job,
        snapshot: Arc<EvidenceSnapshot>,
        now: i64,
    ) -> Result<Option<CompletionRequest>, StoreError> {
        let mut briefs = two_engines::briefs_from_context(&job.context, Some(snapshot))?;
        let at = utc(now)?;
        briefs.retain(|brief| brief.freshness_deadline > at);
        if briefs.is_empty() {
            tracing::info!(
                engine = "persona",
                job = job.id,
                "all briefs stale; Persona not invoked"
            );
            self.store
                .transition(job, "input_failed", "briefs_stale", now, now)?;
            return Ok(None);
        }
        let settings = self.job_persona_settings(job);
        let memory = if settings.memory_enabled {
            self.store.recent_shared_copies(settings.memory_posts)?
        } else {
            Vec::new()
        };
        let repair_errors = if job.stage == "repair_queued" {
            let attempt = job.context["repair_attempt"]
                .as_i64()
                .or(job.attempt)
                .ok_or(StoreError::Input)?;
            let received = self.store.received(attempt)?;
            let snapshot = Arc::new(load_snapshot(
                self.store.read(),
                job.snapshot.ok_or(StoreError::Input)?,
            )?);
            let (evaluation, _, _) = self.persona_evaluation(job, snapshot, &received, now)?;
            let mut errors = evaluation.repair_errors.clone();
            errors.extend(self.persona_plan_errors(job, &evaluation, &settings));
            Some(errors)
        } else {
            None
        };
        let cycle_id =
            two_engines::cycle_id(&job.context).unwrap_or_else(|| format!("cycle-{now}"));
        match persona_prompt::build_bounded(
            &cycle_id,
            &briefs,
            &memory,
            repair_errors.as_deref(),
            job.id.to_string(),
            &self.settings.provider.model,
            utc(job.expires)?,
            settings.candidates_min,
            settings.candidates_max,
        ) {
            Ok(request) => Ok(Some(request)),
            Err(_) => {
                self.store
                    .transition(job, "input_failed", "brief_or_prompt_invalid", now, now)?;
                Ok(None)
            }
        }
    }
    fn advance(&mut self, id: i64, now: i64) -> Result<bool, StoreError> {
        let job = self.store.job(id)?;
        let undecided:u32=self.store.read().query_row("SELECT count(*) FROM drafts WHERE lifecycle IN('awaiting_delivery','delivery_uncertain','awaiting_review','ready')",[],|r|r.get(0))?;
        if undecided >= self.settings.generation.undecided_draft_cap {
            return Ok(false);
        }
        if matches!(job.stage.as_str(), "candidate_saved" | "validating") {
            return Ok(false);
        }
        if job.stage == "retry_wait" {
            let resume: String = self.store.read().query_row(
                "SELECT resume_stage FROM jobs WHERE id=?1",
                [id],
                |r| r.get(0),
            )?;
            self.store
                .transition(&job, &resume, "retry_due", now, now)?;
            return Ok(true);
        }
        if job.snapshot.is_none() {
            if two_engines::is_research_cycle(&job.context) {
                return self.dispatch_research(&job, now);
            }
            if job.lane == "opportunity" {
                let snapshot: Option<i64> = self
                    .store
                    .read()
                    .query_row(
                        "SELECT snapshot_id FROM opportunities WHERE external_id=?1 AND active=1",
                        [job.opportunity.as_deref()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(snapshot) = snapshot {
                    let snapshot = load_snapshot(self.store.read(), snapshot)?;
                    self.store.bind_evidence(&job, &snapshot, now)?;
                } else {
                    self.store.transition(
                        &job,
                        "input_failed",
                        "opportunity_inactive",
                        now,
                        now,
                    )?;
                }
                return Ok(true);
            }
            let pairs: Vec<Pair> = self
                .settings
                .market
                .symbols
                .iter()
                .map(|symbol| Pair {
                    symbol: symbol.clone(),
                    label: symbol.clone(),
                    quote: "USDT".into(),
                })
                .collect();
            // A validated snapshot can serve another identical request within its cache lifetime.
            let cached:Option<i64>=self.store.read().query_row("SELECT id FROM source_snapshots WHERE lane='market' AND fetched_at>?1 ORDER BY id DESC LIMIT 1",[now-60000],|r|r.get(0)).optional()?;
            if let Some(snapshot) = cached {
                let snapshot = load_snapshot(self.store.read(), snapshot)?;
                if let EvidenceData::Market(observations) = snapshot.data() {
                    if observations
                        .iter()
                        .map(|o| &o.pair().symbol)
                        .collect::<std::collections::BTreeSet<_>>()
                        == pairs.iter().map(|p| &p.symbol).collect()
                        && self.source_current(&snapshot, now)?
                    {
                        self.store.bind_evidence(&job, &snapshot, now)?;
                        return Ok(true);
                    }
                }
            }
            match self.store.reserve_operation(
                Some(&job),
                Operation::MarketGet,
                json!({"pairs":pairs}),
                now,
                self.settings.generation.daily_attempt_cap,
                6000,
            ) {
                Ok(attempt) => {
                    let current = self.store.job(id)?;
                    self.dispatch(Dispatch {
                        job: Some(id),
                        attempt,
                        expected_version: current.version,
                        operation: ContentOperation::Market(pairs),
                    })?;
                    return Ok(true);
                }
                Err(StoreError::Blocked) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        let snapshot = Arc::new(load_snapshot(self.store.read(), job.snapshot.unwrap())?);
        let research = two_engines::is_research_cycle(&job.context);
        // A cycle job's anchor snapshot may be the latest stored market
        // snapshot (market fetch failed); legacy market currentness does
        // not gate it. Brief freshness gates the Persona prompt below.
        if !research && !self.source_current(&snapshot, now)? {
            self.store
                .transition(&job, "input_failed", "evidence_not_current", now, now)?;
            return Ok(true);
        }
        let repair = if job.stage == "repair_queued" {
            Some(self.evaluate_report(&job, snapshot.clone(), now)?.0)
        } else {
            None
        };
        let request = if research {
            match self.persona_request(&job, snapshot.clone(), now)? {
                Some(request) => Ok(request),
                // persona_request already transitioned the job terminally.
                None => return Ok(true),
            }
        } else if job.format == "short" {
            let brief = if job.lane == "market" {
                // Least-recently-delivered pair rotation: generation is
                // the one site that rotates; an empty map would pin
                // the lexical-first pair forever. A map read failure
                // takes the existing brief-error path below.
                match two_engines::delivered_market_pairs(self.store.read()) {
                    Ok(pairs) => ShortBrief::market(snapshot, &pairs),
                    Err(_) => Err("Delivered-pair rotation read failed.".into()),
                }
            } else {
                ShortBrief::opportunity(snapshot)
            };
            brief.and_then(|brief| {
                short_prompt::build(
                    &brief,
                    format!("{}", job.id),
                    &self.settings.provider.model,
                    utc(job.expires).map_err(|e| e.to_string())?,
                    repair.as_ref(),
                )
            })
        } else {
            let brief = if job.lane == "market" {
                ArticleBrief::market(snapshot)
            } else {
                ArticleBrief::opportunity(snapshot)
            };
            brief.and_then(|brief| {
                article_prompt::build(
                    &brief,
                    format!("{}", job.id),
                    &self.settings.provider.model,
                    utc(job.expires).map_err(|e| e.to_string())?,
                    repair.as_ref(),
                )
            })
        };
        let mut request = match request {
            Ok(request) => request,
            Err(_) => {
                self.store
                    .transition(&job, "input_failed", "brief_or_prompt_invalid", now, now)?;
                return Ok(true);
            }
        };
        // A reserved completion may only start within its charged UTC day.
        // Crossing midnight returns a definite local rejection for re-admission.
        request.deadline = request.deadline.min(completion_day_end(now)?);
        // A research-cycle job carries format "short" for schema reasons,
        // but its PersonaPlan is not a short: keep the Persona prompt's
        // own ceiling instead of clamping it to short_output_tokens
        // (that clamp starved the 2026-12-19 trial at ~4,000 tokens).
        if !research {
            request.max_output_tokens = if job.format == "short" {
                self.settings.generation.short_output_tokens
            } else {
                self.settings.generation.article_output_tokens
            };
        }
        if request.system_instruction.len() + request.user_evidence.len()
            > self.settings.generation.input_max_bytes
        {
            self.store
                .transition(&job, "input_failed", "prompt_bound", now, now)?;
            return Ok(true);
        }
        // Local daily token budget (providers without a metadata proof):
        // refuse dispatch before reserving an attempt when the counted
        // tokens plus this call's worst-case estimate would exceed the cap.
        // The adapter enforces the same guard; this keeps the attempt
        // unreserved so the job simply waits for the WIB day rollover.
        if self.settings.provider.name == crate::config::ProviderName::Inferway {
            let day_wib = crate::clock::wib_day(now).unwrap_or_default();
            let counted = self
                .store
                .provider_tokens_today(self.settings.provider.name.as_str(), &day_wib)?;
            let effective = request
                .max_output_tokens
                .min(self.settings.provider.max_output_tokens());
            let estimate = crate::providers::inferway::estimate_tokens(
                request.system_instruction.len() + request.user_evidence.len(),
                effective,
            );
            if counted.saturating_add(estimate) > self.settings.provider.daily_token_cap() {
                return Ok(false);
            }
        }
        match self.store.reserve_operation(
            Some(&job),
            Operation::ModelPost,
            serde_json::to_value(&request)?,
            now,
            self.settings.generation.daily_attempt_cap,
            self.settings.generation.model_spacing_seconds as i64 * 1000,
        ) {
            Ok(attempt) => {
                request.attempt_id = attempt.to_string();
                let current = self.store.job(id)?;
                if repair.is_some() {
                    self.store.write(
                        now,
                        "repair_started",
                        Some(id),
                        json!({"attempt":attempt}),
                        |tx| {
                            tx.execute("UPDATE jobs SET repairs_used=1 WHERE id=?1", [id])?;
                            Ok(())
                        },
                    )?;
                }
                self.dispatch(Dispatch {
                    job: Some(id),
                    attempt,
                    expected_version: current.version,
                    operation: ContentOperation::Model(Box::new(request)),
                })?;
                Ok(true)
            }
            Err(StoreError::Blocked) => Ok(false),
            Err(e) => Err(e),
        }
    }
    /// Evaluate a PersonaPlan response for a cycle job: chosen candidate
    /// becomes the revision record (alternates stay in plan_json),
    /// verdict corrections are audited, and persona/memory counters are
    /// recorded once per evaluated attempt (not on repair recompute).
    fn evaluate_persona(
        &mut self,
        job: &Job,
        snapshot: Arc<EvidenceSnapshot>,
        received: &ReceivedAttempt,
        request: &CompletionRequest,
        now: i64,
    ) -> Result<(ValidationReport, Option<RevisionRecord>, bool), StoreError> {
        let (evaluation, briefs, settings) =
            self.persona_evaluation(job, snapshot.clone(), received, now)?;
        if briefs.is_empty() {
            return Err(StoreError::Input);
        }
        let plan_errors = self.persona_plan_errors(job, &evaluation, &settings);
        let anchor_hash = snapshot.hash().to_string();
        // commit_revision requires report.snapshot_hash == the bound
        // snapshot hash. A brief's own snapshot_hash is the market
        // snapshot hash (market briefs) or absent (commentary briefs,
        // where the validator falls back to brief_id), so the wiring
        // layer rebinds every report to the cycle anchor. Candidate hash
        // already equals the copy hash in Phase A validation; it is set
        // explicitly for the chosen record below.
        let rebind = |mut report: ValidationReport| {
            report.snapshot_hash = anchor_hash.clone();
            report
        };
        if job.stage != "repair_queued" {
            let cycle_id = two_engines::cycle_id(&job.context).unwrap_or_default();
            let categories: Vec<String> = evaluation
                .candidates
                .iter()
                .map(|c| c.candidate.category.letter().to_string())
                .collect();
            let warnings: i64 = evaluation
                .candidates
                .iter()
                .map(|c| c.report.warnings.len() as i64)
                .sum();
            let corrected = evaluation.verdict_corrected;
            let chosen = evaluation.chosen_candidate_id.clone();
            let model_best = evaluation
                .plan
                .as_ref()
                .map(|plan| plan.verdict.best_candidate_id.clone());
            self.store.write(
                now,
                if corrected {
                    "persona.verdict_corrected"
                } else {
                    "persona.evaluated"
                },
                Some(job.id),
                json!({"cycle_id":cycle_id,"chosen_candidate_id":chosen,"model_best_candidate_id":model_best,"verdict_corrected":corrected,"candidates":categories.len(),"memory_warnings":warnings}),
                |tx| {
                    for category in &categories {
                        counter(tx, "persona_candidates_total", &format!("category=\"{category}\""), 1)?;
                    }
                    if corrected {
                        counter(tx, "persona_verdict_corrected_total", "", 1)?;
                    }
                    if warnings > 0 {
                        counter(tx, "memory_warnings_total", "", warnings)?;
                    }
                    Ok(())
                },
            )?;
            tracing::info!(engine = "persona", job = job.id, chosen = ?evaluation.chosen_candidate_id, verdict_corrected = corrected, "persona plan evaluated");
        }
        let repairable = evaluation.repairable || !plan_errors.is_empty();
        // A plan-level failure (wrong cycle, candidate bounds, incomplete
        // verdict) never commits, even when a candidate passed: one
        // bounded repair gets the chance to fix the envelope.
        if !plan_errors.is_empty() || !evaluation.verdict_errors.is_empty() {
            let mut report = evaluation
                .candidates
                .first()
                .map(|c| c.report.clone())
                .unwrap_or_else(|| {
                    PersonaValidator::schema_failure(
                        received.content().map(str::as_bytes).unwrap_or(&[]),
                        briefs.first().expect("cycle job has briefs"),
                        &two_engines::persona_context(
                            self.store.read(),
                            &settings,
                            now,
                            CurrentnessStage::Generation,
                            None,
                        )
                        .expect("persona context"),
                        "PersonaPlan envelope is invalid.",
                    )
                });
            for error in plan_errors.iter().chain(evaluation.verdict_errors.iter()) {
                report.reject("PE-VERDICT", "verdict", 0..0, error.clone());
            }
            return Ok((rebind(report), None, true));
        }
        match &evaluation.chosen_candidate_id {
            Some(chosen_id) => {
                let chosen = evaluation
                    .candidates
                    .iter()
                    .find(|c| &c.candidate.candidate_id == chosen_id)
                    .ok_or(StoreError::Input)?;
                let rendered = chosen.rendered.as_ref().ok_or(StoreError::Input)?;
                let mut report = rebind(chosen.report.clone());
                report.candidate_hash = content_hash(rendered.text.as_bytes());
                let record = RevisionRecord {
                    job_id: job.id.to_string(),
                    expected_version: job.version as u32,
                    format: "short",
                    lane: Lane::Market,
                    snapshot_hash: anchor_hash,
                    copy: rendered.text.clone(),
                    segments: rendered.segments.clone(),
                    report: report.clone(),
                    state: AutomatedState::Validated,
                    checklist: ReviewChecklist::default(),
                    prompt_hash: prompt_hash(request),
                    renderer_version: PERSONA_RENDERER_VERSION,
                };
                Ok((report, Some(record), false))
            }
            None => {
                let report = evaluation
                    .candidates
                    .iter()
                    .find(|c| {
                        evaluation.plan.as_ref().is_some_and(|plan| {
                            plan.verdict.best_candidate_id == c.candidate.candidate_id
                        })
                    })
                    .or_else(|| evaluation.candidates.first())
                    .map(|c| c.report.clone())
                    .unwrap_or_else(|| {
                        PersonaValidator::schema_failure(
                            received.content().map(str::as_bytes).unwrap_or(&[]),
                            briefs.first().expect("cycle job has briefs"),
                            &two_engines::persona_context(
                                self.store.read(),
                                &settings,
                                now,
                                CurrentnessStage::Generation,
                                None,
                            )
                            .expect("persona context"),
                            evaluation
                                .schema_error
                                .as_deref()
                                .unwrap_or("PersonaPlan could not be evaluated."),
                        )
                    });
                Ok((rebind(report), None, repairable))
            }
        }
    }
    pub(super) fn evaluate_report(
        &mut self,
        job: &Job,
        snapshot: Arc<EvidenceSnapshot>,
        now: i64,
    ) -> Result<(ValidationReport, Option<RevisionRecord>, bool), StoreError> {
        let attempt = if job.stage == "repair_queued" {
            job.context["repair_attempt"].as_i64().or(job.attempt)
        } else {
            job.attempt
        }
        .ok_or(StoreError::Input)?;
        let received = self.store.received(attempt)?;
        let context = self.context(&snapshot, now)?;
        let request: String = self.store.read().query_row(
            "SELECT request_json FROM attempts WHERE id=?1",
            [attempt],
            |r| r.get(0),
        )?;
        let value: Value = serde_json::from_str(&request)?;
        let request: CompletionRequest = serde_json::from_value(value["request"].clone())?;
        if two_engines::is_research_cycle(&job.context) {
            return self.evaluate_persona(job, snapshot, &received, &request, now);
        }
        if job.format == "short" {
            let brief = if job.lane == "market" {
                // Reconstruct the frame the stored plan was generated
                // with; re-rotating here could pick a different pair
                // and fail a valid candidate. An unparseable plan
                // falls back to rotation so the validator still
                // produces its schema-failure report.
                match received.content().and_then(|content| {
                    crate::editorial::short::plan::ShortPlan::parse(content.as_bytes()).ok()
                }) {
                    Some(plan) => ShortBrief::market_with_frame(snapshot, &plan.factual_frame_id),
                    None => ShortBrief::market(snapshot, &BTreeMap::new()),
                }
            } else {
                ShortBrief::opportunity(snapshot)
            }
            .map_err(|_| StoreError::Input)?;
            let candidate = ShortPostPipeline.evaluate_saved(
                received,
                attempt.to_string(),
                &brief,
                &context,
                &self.settings.provider.model,
                utc(job.expires)?,
            );
            let repairable = candidate
                .received
                .problem(&self.settings.provider.model)
                .map_or_else(
                    || ShortPostValidator::repairable(&candidate.report),
                    |p| p == "LENGTH_FINISH" && candidate.received.repairable_length(),
                );
            let record = candidate.rendered.map(|copy| RevisionRecord {
                job_id: job.id.to_string(),
                expected_version: job.version as u32,
                format: "short",
                lane: brief.lane(),
                snapshot_hash: brief.snapshot().hash().into(),
                copy: copy.text,
                segments: copy.segments,
                report: candidate.report.clone(),
                state: AutomatedState::Validated,
                checklist: ReviewChecklist::default(),
                prompt_hash: prompt_hash(&request),
                renderer_version: SHORT_RENDERER_VERSION,
            });
            Ok((candidate.report, record, repairable))
        } else {
            let brief = if job.lane == "market" {
                ArticleBrief::market(snapshot)
            } else {
                ArticleBrief::opportunity(snapshot)
            }
            .map_err(|_| StoreError::Input)?;
            let candidate = ArticlePipeline.evaluate_saved(
                received,
                attempt.to_string(),
                &brief,
                &context,
                &self.settings.provider.model,
                utc(job.expires)?,
            );
            let repairable = candidate
                .received
                .problem(&self.settings.provider.model)
                .map_or_else(
                    || ArticleValidator::repairable(&candidate.report),
                    |p| p == "LENGTH_FINISH" && candidate.received.repairable_length(),
                );
            let record = candidate.rendered.map(|copy| RevisionRecord {
                job_id: job.id.to_string(),
                expected_version: job.version as u32,
                format: "article",
                lane: brief.lane(),
                snapshot_hash: brief.snapshot().hash().into(),
                copy: copy.text,
                segments: copy.segments,
                report: candidate.report.clone(),
                state: AutomatedState::Validated,
                checklist: ReviewChecklist::default(),
                prompt_hash: prompt_hash(&request),
                renderer_version: ARTICLE_RENDERER_VERSION,
            });
            Ok((candidate.report, record, repairable))
        }
    }
    fn evaluate(&mut self, job: &Job, now: i64) -> Result<(), StoreError> {
        if job.stage == "candidate_saved" {
            self.store.write(now,"validation_started",Some(job.id),json!({"attempt":job.attempt}),|tx|{tx.execute("UPDATE jobs SET stage='validating',state_version=state_version+1 WHERE id=?1 AND state_version=?2",params![job.id,job.version])?;Ok(())})?;
        }
        let current = self.store.job(job.id)?;
        let job = &current;
        let received = self.store.received(job.attempt.ok_or(StoreError::Input)?)?;
        if let ReceivedAttempt::Error(error) = &received {
            if !received.repairable_length() {
                if received.response().is_some()
                    || matches!(
                        error.code,
                        crate::providers::ProviderCode::NullContent
                            | crate::providers::ProviderCode::EmptyContent
                            | crate::providers::ProviderCode::MalformedResponse
                    )
                {
                    let snapshot = Arc::new(load_snapshot(
                        self.store.read(),
                        job.snapshot.ok_or(StoreError::Input)?,
                    )?);
                    let (report, _, _) = self.evaluate_report(job, snapshot, now)?;
                    self.store.save_failed_report(job, &report, now)?;
                }
                if error.category == crate::providers::ProviderCategory::DailyQuota {
                    self.metadata = Metadata::default();
                }
                return self.fail_job(job, Operation::ModelPost, Failure::from(error), now);
            }
        }
        let snapshot = Arc::new(load_snapshot(
            self.store.read(),
            job.snapshot.ok_or(StoreError::Input)?,
        )?);
        let (report, record, repairable) = self.evaluate_report(job, snapshot, now)?;
        if report.passed {
            self.store
                .commit_revision(job, &record.ok_or(StoreError::Input)?, now)?;
            return Ok(());
        }
        self.store.save_failed_report(job, &report, now)?;
        if received.problem(&self.settings.provider.model).as_deref() == Some("MODEL_SUBSTITUTED") {
            return self.fail_job(
                job,
                Operation::ModelPost,
                Failure {
                    kind: FailureKind::ModelSubstituted,
                    certainty: crate::providers::DeliveryCertainty::ResponseReceived,
                    retry_after: None,
                    reset_at: None,
                },
                now,
            );
        }
        if report.has("SP-DUPLICATE") || report.has("AR-DUPLICATE") {
            // Identical to an already-delivered copy: a deduplicated
            // outcome, not a quality failure or a repair candidate
            // (mirrors the pipeline's Deduplicated journal event and
            // commit_revision's copy_already_delivered terminal).
            let revision_id = report
                .violations
                .iter()
                .find(|v| v.rule_id == "SP-DUPLICATE" || v.rule_id == "AR-DUPLICATE")
                .and_then(|v| {
                    v.explanation
                        .split("Already delivered as revision ")
                        .nth(1)
                        .and_then(|rest| rest.split(';').next())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "copy_already_delivered".into());
            self.store
                .transition(job, "deduplicated", &revision_id, now, now)?;
            return Ok(());
        }
        if repairable && job.repairs == 0 && job.candidates < 2 && job.attempts < 3 {
            self.store.transition(
                job,
                "repair_queued",
                "editorial_repair",
                now + self.settings.generation.model_spacing_seconds as i64 * 1000,
                now,
            )?;
        } else {
            self.store.transition(
                job,
                if now >= job.expires {
                    "expired"
                } else {
                    "quality_failed"
                },
                "validation_failed",
                now,
                now,
            )?;
        }
        Ok(())
    }
    fn fail_job(
        &mut self,
        job: &Job,
        operation: Operation,
        failure: Failure,
        now: i64,
    ) -> Result<(), StoreError> {
        self.store.service_outcome(operation, Some(failure), now)?;
        let mut services = self.store.services()?;
        let service = services.service(operation);
        let breaker = if let BreakerState::Open { until } = service.breaker.state {
            Some(until)
        } else {
            None
        };
        let key = format!(
            "{}-{}",
            job.id,
            if operation == Operation::ModelPost {
                "model"
            } else {
                "market"
            }
        );
        let decision = retry::decide(
            operation,
            failure,
            &RetryContext {
                operation_id: &key,
                now: utc(now)?,
                expires_at: utc(job.expires)?,
                dispatched_attempts: if operation == Operation::ModelPost {
                    job.attempts
                } else {
                    job.market_attempts
                },
                candidate_responses: job.candidates,
                repairs_used: job.repairs,
                request_spacing_until: None,
                breaker_until: breaker,
            },
        );
        let (stage, due) = match decision {
            RetryDecision::RetryAt(at) | RetryDecision::QuotaAt(at) => {
                ("retry_wait", at.timestamp_millis())
            }
            RetryDecision::Expired => ("expired", now),
            RetryDecision::Blocked => ("blocked", now),
            RetryDecision::Exhausted => ("input_failed", now),
            _ => ("input_failed", now),
        };
        self.store.write(now,"retry_decision",Some(job.id),json!({"decision":format!("{decision:?}"),"operation":key,"reason":format!("{:?}",failure.kind)}),|tx|{
            tx.execute("UPDATE attempts SET retry_classification=?1,not_before=?2 WHERE id=?3",params![format!("{decision:?}"),due,job.attempt])?;
            tx.execute("UPDATE jobs SET stage=?1,resume_stage=?2,not_before=?3,state_version=state_version+1,terminal_reason=?4 WHERE id=?5 AND state_version=?6",params![stage,if operation==Operation::ModelPost{if job.repairs>0{"repair_queued"}else{"evidence_ready"}}else{"preparing"},due,format!("{:?}",failure.kind),job.id,job.version])?;Ok(())
        })
    }
    /// Persist one research cycle outcome: bind the anchor snapshot,
    /// store briefs/radar/rejections in the job context, emit
    /// `research.brief_emitted` per brief (brief nested under "brief" so
    /// no promoted audit FK keys appear at the top level) plus one
    /// `research.cycle_completed` summary, and record research counters.
    /// An empty cycle ends `input_failed`/`cycle_empty` and Persona is
    /// never invoked; briefs without any anchor snapshot end
    /// `input_failed`/`no_anchor_snapshot`.
    fn handle_research(
        &mut self,
        job_id: Option<i64>,
        attempt: i64,
        expected: i64,
        outcome: ResearchOutcome,
        now: i64,
    ) -> Result<(), StoreError> {
        let job = self.store.job(job_id.ok_or(StoreError::Input)?)?;
        let ResearchOutcome {
            cycle,
            market_snapshot,
            market_error,
            market_failure,
        } = outcome;
        let cycle_id = cycle.cycle_id.clone();
        let briefs_json: Vec<Value> = cycle
            .briefs
            .iter()
            .map(|brief| serde_json::to_value(brief).unwrap_or(Value::Null))
            .collect();
        let radar_json = serde_json::to_value(&cycle.radar).unwrap_or(Value::Null);
        // Bound the stored rejection log; counters still count every one.
        let rejections_json: Vec<Value> = cycle
            .rejections
            .iter()
            .take(200)
            .map(|rejection| {
                let mut value = serde_json::to_value(rejection).unwrap_or(Value::Null);
                if let Some(detail) = value["detail"].as_str() {
                    value["detail"] = json!(crate::research::sources::truncate_chars(detail, 500));
                }
                value
            })
            .collect();
        let source_errors_json: Vec<Value> = cycle
            .source_errors
            .iter()
            .map(|error| json!({"source": error.source, "message": error.message}))
            .collect();
        let brief_kinds: Vec<String> = cycle
            .briefs
            .iter()
            .map(|brief| brief.source_kind.as_str().to_string())
            .collect();
        let rejection_reasons: Vec<String> = cycle
            .rejections
            .iter()
            .map(|rejection| rejection.reason_code.as_str().to_string())
            .collect();
        let status = if cycle.briefs.is_empty() {
            "cycle_empty"
        } else if market_snapshot.is_none()
            && two_engines::latest_market_snapshot(self.store.read())?.is_none()
        {
            "no_anchor_snapshot"
        } else if cycle.status == crate::research::cycle::CycleStatus::BriefsEmittedBelowMin {
            // Degraded but emitting: briefs still proceed to Persona,
            // the shortfall is the recorded status, never silent.
            "briefs_emitted_below_min"
        } else {
            "briefs_emitted"
        };
        let persona_json = two_engines::persona_settings_json(&self.settings.persona);
        let parent_draft = job.context["parent_draft"].clone();
        let parent_revision = job.context["parent_revision"].clone();
        let job_id = job.id;
        let candidates_collected = cycle.candidates_collected;
        let brief_count = cycle.briefs.len();
        self.store.write(
            now,
            "research.cycle_completed",
            Some(job_id),
            json!({
                "cycle_id": cycle_id,
                "status": status,
                "candidates_collected": candidates_collected,
                "briefs": brief_count,
                "radar": radar_json,
                "rejections": rejections_json,
                "source_errors": source_errors_json,
                "market_error": market_error,
            }),
            |tx| {
                tx.execute(
                    "UPDATE attempts SET outcome='complete',certainty='response_received',finished_at=?1,raw=?2 WHERE id=?3",
                    params![now, market_snapshot.as_ref().map(|s| s.raw().as_bytes()), attempt],
                )?;
                for brief in &briefs_json {
                    crate::storage::sqlite::event(
                        tx,
                        now,
                        "research.brief_emitted",
                        Some(job_id),
                        &json!({"cycle_id": cycle_id, "brief": brief}),
                    )?;
                }
                counter(tx, "research_cycles_total", &format!("status=\"{status}\""), 1)?;
                for kind in &brief_kinds {
                    counter(tx, "research_briefs_total", &format!("source_kind=\"{kind}\""), 1)?;
                }
                for reason in &rejection_reasons {
                    counter(tx, "research_rejections_total", &format!("reason=\"{reason}\""), 1)?;
                }
                if job.version != expected {
                    // The job moved on while research ran; the audit
                    // record above stands, the job is not resurrected.
                    return Ok(());
                }
                let mut context = json!({
                    "schema_version": 1,
                    "kind": "research_cycle",
                    "cycle_id": cycle_id,
                    "briefs": briefs_json,
                    "radar": radar_json,
                    "rejections": rejections_json,
                    "persona": persona_json,
                });
                if !parent_draft.is_null() {
                    context["parent_draft"] = parent_draft.clone();
                    context["parent_revision"] = parent_revision.clone();
                }
                match status {
                    "briefs_emitted" | "briefs_emitted_below_min" => {
                        let anchor = match &market_snapshot {
                            Some(snapshot) => insert_snapshot(tx, snapshot)?,
                            None => tx.query_row(
                                "SELECT id FROM source_snapshots WHERE lane='market' ORDER BY id DESC LIMIT 1",
                                [],
                                |row| row.get::<_, i64>(0),
                            )?,
                        };
                        tx.execute(
                            "UPDATE jobs SET snapshot_id=?1,stage='evidence_ready',context_json=?2,state_version=state_version+1 WHERE id=?3 AND state_version=?4",
                            params![anchor, context.to_string(), job_id, expected],
                        )?;
                        crate::storage::sqlite::event(
                            tx,
                            now,
                            "evidence_bound",
                            Some(job_id),
                            &json!({"snapshot": anchor}),
                        )?;
                    }
                    terminal => {
                        tx.execute(
                            "UPDATE jobs SET stage='input_failed',terminal_reason=?1,context_json=?2,state_version=state_version+1 WHERE id=?3 AND state_version=?4",
                            params![terminal, context.to_string(), job_id, expected],
                        )?;
                    }
                }
                Ok(())
            },
        )?;
        self.store
            .service_outcome(Operation::MarketGet, market_failure, now)?;
        tracing::info!(engine = "research", cycle_id = %cycle_id, status, briefs = brief_count, candidates = candidates_collected, "research cycle completed");
        Ok(())
    }
    pub(super) fn handle(&mut self, event: ContentEvent, now: i64) -> Result<(), AppError> {
        if self.flight != Some((event.attempt, event.job)) {
            return Err(AppError::new(
                ErrorCode::NotReady,
                "Unexpected worker result; admission stopped.",
            ));
        }
        self.flight = None;
        match event.outcome {
            Outcome::Panic => {
                return Err(AppError::new(
                    ErrorCode::NotReady,
                    "Content worker panicked; admission stopped.",
                ))
            }
            Outcome::Market(result) => {
                let job = self.store.job(event.job.ok_or(StoreError::Input)?)?;
                match result {
                    Ok(reply) => {
                        self.store.write(now,"source_result",Some(job.id),json!({"attempt":event.attempt,"snapshot_hash":reply.snapshot.hash(),"cache_hit":reply.cache_hit}),|tx|{
                            let snapshot=insert_snapshot(tx,&reply.snapshot)?;
                            tx.execute("UPDATE attempts SET outcome='complete',certainty='response_received',finished_at=?1,raw=?2 WHERE id=?3",params![now,reply.snapshot.raw().as_bytes(),event.attempt])?;
                            if job.version==event.expected_version {tx.execute("UPDATE jobs SET snapshot_id=?1,stage='evidence_ready',state_version=state_version+1 WHERE id=?2 AND state_version=?3",params![snapshot,job.id,event.expected_version])?;crate::storage::sqlite::event(tx,now,"evidence_bound",Some(job.id),&json!({"snapshot":snapshot}))?;}
                            counter(tx,"x_alpha_market_fetch_total",if reply.cache_hit{"outcome=\"cache\""}else{"outcome=\"success\""},1)?;Ok(())
                        })?;
                        self.store
                            .service_outcome(Operation::MarketGet, None, now)?;
                    }
                    Err(error) => {
                        self.store.write(now,"source_failed",Some(job.id),json!({"attempt":event.attempt,"code":error.code,"body_complete":error.body_complete,"byte_limit":1048576,"bytes_observed":error.bytes_observed,"prefix_hash":crate::domain::ids::content_hash(error.raw.as_bytes()),"retry_after_invalid":error.retry_after_invalid}),|tx|{tx.execute("UPDATE attempts SET outcome='failed',finished_at=?1,raw=?2,http_status=?3,response_json=?4 WHERE id=?5",params![now,error.raw.as_bytes(),if let FailureKind::Http(status)=error.failure.kind{Some(status)}else{None},serde_json::to_string(&json!({"schema_version":1,"failure":error.failure}))?,event.attempt])?;Ok(())})?;
                        if job.version == event.expected_version {
                            self.fail_job(&job, Operation::MarketGet, error.failure, now)?;
                        }
                    }
                }
            }
            Outcome::Research(outcome) => {
                let (job_id, attempt, expected) =
                    (event.job, event.attempt, event.expected_version);
                self.handle_research(job_id, attempt, expected, *outcome, now)?;
            }
            Outcome::Model(received) => {
                let job = self.store.job(event.job.ok_or(StoreError::Input)?)?;
                let active = self.store.save_completion_result_with_ceiling(
                    &job,
                    event.attempt,
                    &received,
                    self.settings.provider.name.as_str(),
                    now,
                    Some(self.settings.provider.max_output_tokens()),
                )?;
                if active && matches!(received.as_ref(), ReceivedAttempt::Response(_)) {
                    self.store
                        .service_outcome(Operation::ModelPost, None, now)?;
                }
            }
            Outcome::Capabilities(result) => match result {
                Ok(caps) => {
                    self.metadata.capabilities = Some(caps);
                    self.metadata_result(event.attempt, now, None)?;
                }
                Err(error) => self.metadata_result(event.attempt, now, Some(error))?,
            },
            Outcome::Quota(result) => match result {
                Ok(quota) => {
                    self.metadata.quota_reads += 1;
                    self.metadata.quota = Some(quota);
                    if self
                        .metadata
                        .quota
                        .as_ref()
                        .is_some_and(QuotaStatus::generation_ready)
                    {
                        self.metadata.checked_at = Some(now);
                    }
                    self.metadata_result(event.attempt, now, None)?;
                }
                Err(error) => self.metadata_result(event.attempt, now, Some(error))?,
            },
            Outcome::Backup(result) => {
                let day: Option<String> = self
                    .store
                    .read()
                    .query_row("SELECT backup_day FROM service_state", [], |r| r.get(0))
                    .map_err(StoreError::from)?;
                self.store.write(now,"backup_result",Some(event.attempt),json!({"receipt":result.as_ref().ok(),"success":result.is_ok()}),|tx|{
                    tx.execute("UPDATE attempts SET outcome=?1,finished_at=?2 WHERE id=?3",params![if result.is_ok(){"complete"}else{"failed"},now,event.attempt])?;
                    if result.is_ok(){tx.execute("UPDATE service_state SET daily_backup_day=coalesce(?1,daily_backup_day),backup_day=NULL,backup_due=NULL,backup_attempts=0",[&day])?;}else{tx.execute("UPDATE service_state SET backup_due=?1 WHERE backup_attempts<2",[now+1000])?;}Ok(())
                })?;
                if result.is_ok() {
                    self.store
                        .read()
                        .execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
                        .map_err(StoreError::from)?;
                }
            }
        }
        Ok(())
    }
    fn metadata_result(
        &mut self,
        attempt: i64,
        now: i64,
        error: Option<crate::providers::ProviderError>,
    ) -> Result<(), StoreError> {
        let mut due = now + 10000;
        let mut exhausted = false;
        if let Some(error) = &error {
            self.store
                .service_outcome(Operation::MetadataGet, Some(Failure::from(error)), now)?;
            let attempts: u32 = self.store.read().query_row(
                "SELECT metadata_attempts FROM service_state",
                [],
                |r| r.get(0),
            )?;
            let decision = retry::decide(
                Operation::MetadataGet,
                Failure::from(error),
                &RetryContext {
                    operation_id: "provider-metadata",
                    now: utc(now)?,
                    expires_at: utc(now + 86400000)?,
                    dispatched_attempts: attempts + 1,
                    candidate_responses: 0,
                    repairs_used: 0,
                    request_spacing_until: None,
                    breaker_until: None,
                },
            );
            match decision {
                RetryDecision::RetryAt(at) => due = at.timestamp_millis(),
                RetryDecision::Exhausted => {
                    due = now + 120000;
                    exhausted = true;
                }
                _ => {
                    due = error
                        .retry_after
                        .map_or(now + 900000, |at| at.timestamp_millis().max(now + 900000))
                }
            }
        } else if self
            .metadata
            .capabilities
            .as_ref()
            .is_some_and(|caps| caps.available != Some(true))
        {
            due = now + 900000;
            self.metadata.checked_at = Some(now);
            self.store.service_outcome(
                Operation::MetadataGet,
                Some(Failure {
                    kind: FailureKind::UnavailableModel,
                    certainty: crate::providers::DeliveryCertainty::ResponseReceived,
                    retry_after: None,
                    reset_at: None,
                }),
                now,
            )?;
        } else if self.metadata.quota.as_ref().is_some_and(|quota| {
            quota.free_eligibility == crate::providers::FreeEligibility::Ineligible
                || quota.fresh && !quota.generation_ready()
        }) || self.metadata.quota_reads >= 2 && !self.metadata.ready(now)
        {
            due = now + 900000;
            self.metadata.checked_at = Some(now);
            self.store.service_outcome(
                Operation::MetadataGet,
                Some(Failure {
                    kind: FailureKind::UnsupportedCapability,
                    certainty: crate::providers::DeliveryCertainty::ResponseReceived,
                    retry_after: None,
                    reset_at: None,
                }),
                now,
            )?;
        } else if self.metadata.ready(now) {
            due = now + 900000;
            self.store
                .service_outcome(Operation::MetadataGet, None, now)?;
        } else {
            self.store
                .service_outcome(Operation::MetadataGet, None, now)?;
        }
        if self.metadata.quota.as_ref().is_some_and(|q| {
            q.daily_requests
                .zip(q.requests_used_today)
                .is_some_and(|(limit, used)| used >= limit)
                || q.daily_cost_usd
                    .zip(q.cost_used_today_usd)
                    .is_some_and(|(limit, used)| used >= limit)
        }) {
            let reset = self
                .metadata
                .quota
                .as_ref()
                .and_then(|q| q.reset_at)
                .filter(|at| at.timestamp_millis() > now)
                .unwrap_or(retry::next_daily_reset(utc(now)?));
            due = reset.timestamp_millis();
            self.store.service_outcome(
                Operation::ModelPost,
                Some(Failure {
                    kind: FailureKind::DailyQuota,
                    certainty: crate::providers::DeliveryCertainty::ResponseReceived,
                    retry_after: None,
                    reset_at: Some(reset),
                }),
                now,
            )?;
        }
        let metadata =
            serde_json::to_string(&json!({"schema_version":1,"metadata":self.metadata}))?;
        self.store.write(now,"metadata_result",Some(attempt),json!({"ready":self.metadata.ready(now),"error":error.as_ref().map(|e|e.code.to_string()),"not_before":due}),|tx|{
            tx.execute("UPDATE attempts SET outcome=?1,finished_at=?2,response_json=?3 WHERE id=?4",params![if error.is_some(){"failed"}else{"complete"},now,metadata,attempt])?;
            tx.execute("UPDATE service_state SET metadata_json=?1,metadata_due=?2,metadata_attempts=CASE WHEN ?3 THEN metadata_attempts+1 ELSE 0 END",params![metadata,due,error.is_some()&&!exhausted])?;
            if error.is_none()&&self.metadata.ready(now) {
                tx.execute("UPDATE jobs SET stage=resume_stage,state_version=state_version+1,terminal_reason=NULL WHERE stage='blocked' AND resume_stage IN('evidence_ready','repair_queued') AND expires_at>?1",[now])?;
                if tx.changes()>0 {crate::storage::sqlite::event(tx,now,"provider_jobs_unblocked",None,&json!({"count":tx.changes()}))?;}
            }
            Ok(())
        })
    }
}

pub(crate) fn completion_day_end(now: i64) -> Result<chrono::DateTime<chrono::Utc>, StoreError> {
    let day = utc(now)?.date_naive().succ_opt().ok_or(StoreError::Input)?;
    Ok(day.and_hms_opt(0, 0, 0).ok_or(StoreError::Input)?.and_utc())
}
