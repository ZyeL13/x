//! Controller-owned delivery transactions and the single bounded sender role.
use super::{
    client::{Identity, SentMessage, TelegramClient, TelegramError},
    interactive::{self, Outbound, PendingInput},
    package::{self, PackageInput},
};
use crate::{
    app::{
        two_engines,
        workers::{dispatch_channel, event_channel},
    },
    domain::{
        draft::{MARKET_READY_MAX_AGE_MINUTES, REVIEW_WINDOW_MS},
        evidence::EvidenceData,
        ids::{content_hash, ordered_hash},
    },
    retry::{self, Operation, RetryContext, RetryDecision},
    storage::{
        repository::{load_snapshot, utc},
        sqlite::{counter, event, Store, StoreError},
    },
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::mpsc::{Receiver, SyncSender, TryRecvError},
    thread::JoinHandle,
};

type DuePartRow = (
    i64,
    i64,
    i64,
    u32,
    i64,
    String,
    Option<i64>,
    String,
    String,
    Option<i64>,
    Option<i64>,
);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramState {
    pub schema_version: u32,
    pub identity: Option<Identity>,
    pub setup_due: i64,
    pub setup_attempts: u32,
    pub setup_blocked: bool,
    pub send_due: i64,
    pub send_blocked: bool,
    pub poll_due: i64,
    pub poll_attempts: u32,
    pub poll_blocked: bool,
    pub last_poll: Option<String>,
    pub last_send: Option<String>,
    pub last_poll_at: Option<i64>,
    pub last_send_at: Option<i64>,
    pub idle_cursor: bool,
    pub authorized_user: Option<i64>,
    pub authorized_chat: Option<i64>,
    /// Bot-menu assertion state (W4): a failed menu leg is cosmetic
    /// and never blocks poll/send; it is recorded here, shown in
    /// /status, and retried on its own backoff (`menu_due`).
    #[serde(default)]
    pub menu_stale: bool,
    #[serde(default)]
    pub menu_attempts: u32,
    #[serde(default)]
    pub menu_due: i64,
    #[serde(default)]
    pub menu_error: Option<String>,
    /// Pending Edit/Reject prompt (interactive bot). Lives in this
    /// existing JSON state: restart-safe until its expiry, no migration.
    #[serde(default)]
    pub pending_input: Option<PendingInput>,
}
pub fn state(c: &Connection) -> Result<TelegramState, StoreError> {
    let raw: String = c.query_row("SELECT telegram_json FROM service_state", [], |r| r.get(0))?;
    Ok(serde_json::from_str(&raw)?)
}
pub(crate) fn save_state(tx: &Transaction<'_>, value: &TelegramState) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE service_state SET telegram_json=?1",
        [serde_json::to_string(value)?],
    )?;
    Ok(())
}
/// Review expiry (UTC ms) for a delivered revision: delivery
/// completion + 4 hours. Delivery completion is the last confirmed
/// send attempt of the review package for this revision (any resend
/// generation, so a re-delivery restarts the window). Drafts that
/// reached awaiting_review without confirmed send attempts (restore
/// confirm-sent, fixtures) fall back to the revision creation time.
/// `None` when the revision does not exist.
pub fn review_deadline(
    c: &Connection,
    draft: i64,
    revision: u32,
) -> Result<Option<i64>, StoreError> {
    let delivered: Option<i64> = c
        .query_row(
            "SELECT max(a.finished_at) FROM attempts a \
             JOIN outbox_parts p ON p.id=a.part_id \
             JOIN outbox_deliveries d ON d.id=p.delivery_id \
             WHERE d.draft_id=?1 AND d.revision=?2 \
               AND d.package_purpose='review' AND p.state='sent' \
               AND a.outcome='complete' AND a.finished_at IS NOT NULL",
            params![draft, revision],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    // A package completed by human confirmation (found) has no
    // complete send attempt for the uncertain part; its audit event
    // is the delivery-completion instant.
    let found: Option<i64> = c
        .query_row(
            "SELECT max(e.at_utc) FROM audit_events e \
             JOIN outbox_parts p ON p.id=e.entity_id \
             JOIN outbox_deliveries d ON d.id=p.delivery_id \
             WHERE e.event_type='human_found' AND d.draft_id=?1 \
               AND d.revision=?2 AND d.package_purpose='review'",
            params![draft, revision],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let delivered = match (delivered, found) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let anchor = match delivered {
        Some(at) => Some(at),
        None => c
            .query_row(
                "SELECT created_at FROM (SELECT created_at FROM short_revisions \
                 WHERE draft_id=?1 AND revision=?2 UNION ALL \
                 SELECT created_at FROM article_revisions \
                 WHERE draft_id=?1 AND revision=?2) LIMIT 1",
                params![draft, revision],
                |r| r.get::<_, i64>(0),
            )
            .optional()?,
    };
    Ok(anchor.map(|at| at.saturating_add(REVIEW_WINDOW_MS)))
}

pub fn current(
    c: &Connection,
    draft: i64,
    revision: u32,
    now: i64,
    ready: bool,
) -> Result<bool, StoreError> {
    let (format, current, reconcile): (String, Option<u32>, bool) = c.query_row(
        "SELECT format,current_revision,reconciliation_required FROM drafts WHERE id=?1",
        [draft],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let clock: bool = c.query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))?;
    if current != Some(revision) || reconcile || clock {
        return Ok(false);
    }
    // Ready (approve) is bounded by the 4-hour review window from
    // delivery, for every draft kind. This fails closed even if the
    // expiry sweep has not run yet.
    if ready {
        match review_deadline(c, draft, revision)? {
            Some(deadline) if now < deadline => {}
            _ => return Ok(false),
        }
    }
    // Two-engines commentary drafts are bound by brief freshness, not the
    // legacy market snapshot age; market-frame candidates fall through to
    // the stage windows below. At Ready the brief bound extends by the
    // review window (dispatch already required delivery inside the raw
    // bound), except opportunity briefs, whose deadline is a hard
    // external expiry.
    if format == "short" {
        if let Some(persona) = two_engines::persona_revision(c, draft, revision)? {
            if persona.candidate.factual_frame_id.is_none() {
                // Opportunity briefs re-check the bound catalog version
                // against the active catalog at delivery and at
                // ready/approve: revocation or a source edit blocks
                // the draft even inside its freshness deadline.
                if persona.brief.source_kind == crate::research::brief::SourceKind::Opportunity
                    && !two_engines::opportunity_binding_current(c, &persona.brief)?
                {
                    return Ok(false);
                }
                let mut bound = two_engines::persona_deadline(&persona);
                if ready
                    && persona.brief.source_kind != crate::research::brief::SourceKind::Opportunity
                {
                    bound = bound.saturating_add(REVIEW_WINDOW_MS);
                }
                return Ok(now <= bound);
            }
        } else if two_engines::is_research_draft(c, draft)? {
            // Research-cycle draft whose persona revision no longer
            // resolves (corrupt stored briefs/plan/copy drift): never
            // fall back to legacy currentness against the cycle anchor
            // snapshot. Not current; the caller expires/rejects only
            // this draft.
            return Ok(false);
        }
    }
    let table = if format == "short" {
        "short_revisions"
    } else {
        "article_revisions"
    };
    let snapshot: i64 = c.query_row(
        &format!("SELECT snapshot_id FROM {table} WHERE draft_id=?1 AND revision=?2 AND valid=1"),
        params![draft, revision],
        |r| r.get(0),
    )?;
    // A poisoned/pre-canonicalization snapshot row makes this draft
    // not current; it must not propagate and kill the controller.
    let snapshot = match load_snapshot(c, snapshot) {
        Ok(snapshot) => snapshot,
        Err(error) if error.is_stored_input() => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(match snapshot.data() {
        EvidenceData::Market(observations) => {
            let age = match (format.as_str(), ready) {
                ("short", false) => 1800000,
                // 30m delivery bound + 4h review window.
                ("short", true) => MARKET_READY_MAX_AGE_MINUTES * 60_000,
                (_, false) => 21600000,
                (_, true) => 86400000,
            };
            observations.iter().all(|o| {
                o.close_time().timestamp_millis() >= now - age
                    && o.close_time().timestamp_millis() <= now + 300000
            })
        }
        EvidenceData::Opportunity(o) => {
            let active: Option<String> = c
                .query_row(
                    "SELECT version_hash FROM opportunities WHERE external_id=?1 AND active=1",
                    [o.id()],
                    |r| r.get(0),
                )
                .optional()?;
            o.current_errors(utc(now)?, active.as_deref()).is_empty()
        }
    })
}

fn effective_deadline(
    c: &Connection,
    delivery: i64,
    draft: i64,
    revision: u32,
    purpose: &str,
) -> Result<i64, StoreError> {
    let mut expires: i64 = c.query_row(
        "SELECT expires_at FROM outbox_deliveries WHERE id=?1",
        [delivery],
        |r| r.get(0),
    )?;
    if purpose != "review" {
        return Ok(expires);
    }
    let (format,snapshot):(String,i64)=c.query_row("SELECT f.format,r.snapshot_id FROM drafts f JOIN (SELECT draft_id,revision,snapshot_id FROM short_revisions UNION ALL SELECT draft_id,revision,snapshot_id FROM article_revisions) r ON r.draft_id=f.id AND r.revision=?2 WHERE f.id=?1",params![draft,revision],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if format == "short" {
        if let Some(persona) = two_engines::persona_revision(c, draft, revision)? {
            if persona.candidate.factual_frame_id.is_none() {
                return Ok(expires.min(two_engines::persona_deadline(&persona)));
            }
        }
    }
    // Poisoned snapshot: leave the stored expiry; the current() check
    // in the same dispatch transaction expires this delivery/draft.
    let evidence = match load_snapshot(c, snapshot) {
        Ok(evidence) => evidence,
        Err(error) if error.is_stored_input() => return Ok(expires),
        Err(error) => return Err(error),
    };
    match evidence.data() {
        EvidenceData::Market(rows) => {
            let age = if format == "short" {
                1_800_000
            } else {
                21_600_000
            };
            for row in rows {
                expires = expires.min(row.close_time().timestamp_millis().saturating_add(age));
            }
        }
        EvidenceData::Opportunity(opportunity) => {
            expires = expires.min(
                opportunity
                    .verified_at()
                    .timestamp_millis()
                    .saturating_add(86_400_000),
            );
            if let Some(deadline) = opportunity.deadline() {
                expires = expires.min(deadline.timestamp_millis());
            }
        }
    }
    Ok(expires)
}

fn delivered_duplicate(c: &Connection, delivery: i64) -> Result<Option<i64>, StoreError> {
    c.query_row("SELECT other.draft_id FROM outbox_deliveries target JOIN drafts own ON own.id=target.draft_id JOIN (SELECT draft_id,revision,content_hash FROM short_revisions WHERE valid=1 UNION ALL SELECT draft_id,revision,content_hash FROM article_revisions WHERE valid=1) content ON content.draft_id=target.draft_id AND content.revision=target.revision JOIN (SELECT draft_id,revision,content_hash FROM short_revisions WHERE valid=1 UNION ALL SELECT draft_id,revision,content_hash FROM article_revisions WHERE valid=1) other ON other.content_hash=content.content_hash JOIN drafts previous ON previous.id=other.draft_id AND previous.format=own.format AND previous.lane=own.lane JOIN outbox_deliveries sent ON sent.draft_id=other.draft_id AND sent.revision=other.revision AND sent.state='delivered' AND sent.package_purpose='review' WHERE target.id=?1 AND target.resend_generation=0 AND target.actor_ref IS NULL AND sent.id!=target.id ORDER BY sent.id LIMIT 1",[delivery],|r|r.get(0)).optional().map_err(Into::into)
}

/// Pure review-card parts for a persona draft: header format/lane,
/// winning-brief provenance, and extra lines (radar, verdict,
/// category/scores/alternates). Shared by delivery and the fixture
/// dry-run example so the sample card is the real card. Advisory
/// repetition warnings are appended by the caller from storage.
/// Lines are truncated so the card stays bounded.
pub fn persona_card_parts(
    persona: &two_engines::PersonaRevision,
) -> (String, String, String, Vec<String>) {
    let cap = |text: &str, max: usize| crate::research::sources::truncate_chars(text, max);
    let mut lines = vec![format!(
        "Radar: {} ({})",
        cap(&persona.brief.topic, 160),
        cap(&persona.brief.source_name, 80)
    )];
    if let Some(plan) = &persona.plan {
        let alternates: Vec<&str> = plan
            .candidates
            .iter()
            .map(|candidate| candidate.candidate_id.as_str())
            .filter(|id| *id != persona.candidate.candidate_id)
            .collect();
        if persona.verdict_corrected {
            lines.push(format!(
                "Verdict (model pick {}, overridden by re-rank): {}",
                persona
                    .model_best_candidate_id
                    .as_deref()
                    .unwrap_or(&plan.verdict.best_candidate_id),
                cap(&plan.verdict.reason, 240)
            ));
        } else {
            lines.push(format!("Verdict: {}", cap(&plan.verdict.reason, 240)));
        }
        lines.push(format!(
            "Category {}; candidate {}; scores relevance {} originality {} personality {} entertainment {} context {}; alternates: {} (promote <draft> <candidate> via CLI).",
            persona.candidate.category.letter(),
            persona.candidate.candidate_id,
            persona.candidate.scores.relevance,
            persona.candidate.scores.originality,
            persona.candidate.scores.personality,
            persona.candidate.scores.entertainment,
            persona.candidate.scores.context,
            alternates.join(", ")
        ));
    } else if persona.human_edit {
        lines.push("Human edit of a persona draft (commentary-only).".into());
    }
    (
        "persona".to_string(),
        format!(
            "category-{}-{}",
            persona.candidate.category.letter(),
            persona.brief.source_kind.as_str()
        ),
        persona_provenance(persona),
        lines,
    )
}

/// Advisory repetition-warning lines from the revision's validation
/// report, bounded to three.
fn warning_lines(c: &Connection, draft: i64, revision: u32) -> Result<Vec<String>, StoreError> {
    let cap = |text: &str, max: usize| crate::research::sources::truncate_chars(text, max);
    let mut lines = Vec::new();
    let report: Option<String> = c
        .query_row(
            "SELECT report_json FROM validation_reports WHERE draft_id=?1 AND revision=?2 ORDER BY id DESC LIMIT 1",
            params![draft, revision],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(report) = report {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&report) {
            if let Some(warnings) = value["warnings"].as_array() {
                for warning in warnings.iter().take(3) {
                    if let Some(explanation) = warning["explanation"].as_str() {
                        lines.push(format!("Warning: {}", cap(explanation, 240)));
                    }
                }
            }
        }
    }
    Ok(lines)
}

/// Source block for a persona card: ONLY the winning brief's attributed
/// sources. The revision's bound snapshot is the cycle anchor (usually a
/// Binance market snapshot) and must never be rendered as provenance for
/// a commentary brief; it is the market brief's own evidence only when
/// the winning brief is the market brief.
fn persona_provenance(persona: &two_engines::PersonaRevision) -> String {
    use crate::research::brief::SourceKind;
    let brief = &persona.brief;
    let cap = |text: &str, max: usize| crate::research::sources::truncate_chars(text, max);
    match brief.source_kind {
        SourceKind::Market => match brief.market_snapshot.as_deref() {
            Some(snapshot) if matches!(snapshot.data(), EvidenceData::Market(_)) => {
                crate::sources::facts::source_references(snapshot).join("\n")
            }
            _ => format!(
                "Source: {} (market snapshot unavailable on this card).",
                cap(&brief.source_name, 80)
            ),
        },
        SourceKind::Opportunity => {
            let mut lines = Vec::new();
            if let Some(url) = &brief.official_url {
                lines.push(format!("Official source: {}", cap(url, 512)));
            }
            if let Some(url) = &brief.source_url {
                lines.push(format!(
                    "Verification source: {} {}",
                    cap(&brief.source_name, 80),
                    cap(url, 512)
                ));
            }
            if lines.is_empty() {
                lines.push(format!("Source: {}", cap(&brief.source_name, 80)));
            }
            lines.join("\n")
        }
        SourceKind::Observation => match &brief.attested_by {
            Some(by) => format!("Source: human observation attested by {}.", cap(by, 80)),
            None => "Source: human observation.".into(),
        },
        SourceKind::News | SourceKind::XPost | SourceKind::Reddit => match &brief.source_url {
            Some(url) => format!("Source: {} {}", cap(&brief.source_name, 80), cap(url, 512)),
            None => format!("Source: {}", cap(&brief.source_name, 80)),
        },
    }
}

/// Called in the passing-revision transaction, including when delivery is unconfigured.
pub(crate) fn enqueue_package(
    tx: &Transaction<'_>,
    draft: i64,
    revision: u32,
    now: i64,
) -> Result<i64, StoreError> {
    enqueue_new_package(tx, draft, revision, now, 0, None)
}
pub(crate) fn enqueue_new_package(
    tx: &Transaction<'_>,
    draft: i64,
    revision: u32,
    now: i64,
    generation: i64,
    actor: Option<&str>,
) -> Result<i64, StoreError> {
    let (format,lane,copy,hash,snapshot,expires): (String,String,String,String,i64,i64) = tx.query_row("SELECT d.format,d.lane,r.copy,r.content_hash,r.snapshot_id,d.expires_at FROM drafts d JOIN (SELECT draft_id,revision,copy,content_hash,snapshot_id FROM short_revisions UNION ALL SELECT draft_id,revision,copy,content_hash,snapshot_id FROM article_revisions) r ON r.draft_id=d.id AND r.revision=?2 WHERE d.id=?1", params![draft,revision], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    let ns: String = tx.query_row("SELECT review_namespace FROM service_state", [], |r| {
        r.get(0)
    })?;
    // Poisoned anchor snapshot (R6): persona cards render provenance
    // from the winning brief and never needed the anchor, so a
    // resolved persona draft still packages. Legacy/unresolved
    // drafts keep the stored-input error: callers contain it per
    // draft (package_legacy expires the draft, resend rejects), and
    // packaging a legacy card without its evidence provenance would
    // present copy whose source block cannot be shown.
    let evidence = match load_snapshot(tx, snapshot) {
        Ok(evidence) => Some(evidence),
        Err(error) if error.is_stored_input() => None,
        Err(error) => return Err(error),
    };
    let tg = state(tx)?;
    let destination = tg
        .identity
        .as_ref()
        .map_or("unconfigured", |i| i.destination.as_str());
    // Persona drafts are stored as short/market rows bound to the cycle
    // anchor snapshot, so the stored format/lane and the anchor's source
    // block describe the cycle plumbing, not the winning brief. Render
    // the card from the resolved candidate + brief instead; legacy
    // drafts keep their stored lane and their own snapshot provenance.
    let persona = if format == "short" {
        two_engines::persona_revision(tx, draft, revision)?
    } else {
        None
    };
    if evidence.is_none() && persona.is_none() {
        return Err(StoreError::Input);
    }
    let (card_format, card_lane, provenance, extra_lines) = match &persona {
        Some(persona) => {
            let (format, lane, provenance, mut lines) = persona_card_parts(persona);
            lines.extend(warning_lines(tx, draft, revision)?);
            (format, lane, provenance, lines)
        }
        None if format == "short" && two_engines::is_research_draft(tx, draft)? => (
            // Research-cycle draft whose persona revision no longer
            // resolves: never fall back to the anchor snapshot's source
            // block, which would misattribute the draft.
            "persona".to_string(),
            "unresolved".to_string(),
            "Source: persona brief unresolved on this card; do not approve until the radar is restored."
                .to_string(),
            Vec::new(),
        ),
        None => (
            format.clone(),
            lane.clone(),
            match &evidence {
                Some(evidence) => crate::sources::facts::source_references(evidence).join("\n"),
                None => "Source: evidence snapshot unavailable on this card; do not approve until the evidence is restored."
                    .to_string(),
            },
            Vec::new(),
        ),
    };
    let parts = package::build(&PackageInput {
        namespace: &ns,
        draft,
        revision,
        format: &card_format,
        lane: &card_lane,
        copy: &copy,
        hash: &hash,
        provenance: &provenance,
        current_until: expires,
        extra_lines: &extra_lines,
    })
    .map_err(|_| StoreError::Input)?;
    let package_hash = ordered_hash(parts.iter().map(|p| p.payload.clone()));
    tx.execute("INSERT INTO outbox_deliveries(draft_id,revision,package_purpose,package_hash,destination_fingerprint,state,expires_at,resend_generation,actor_ref) VALUES(?1,?2,'review',?3,?4,?5,?6,?7,?8) ON CONFLICT(draft_id,revision,package_purpose,resend_generation) DO NOTHING", params![draft,revision,package_hash,destination,if tg.identity.is_some(){"pending"}else{"blocked_package"},expires,generation,actor])?;
    let delivery:i64=tx.query_row("SELECT id FROM outbox_deliveries WHERE draft_id=?1 AND revision=?2 AND package_purpose='review' AND resend_generation=?3",params![draft,revision,generation],|r|r.get(0))?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM outbox_parts WHERE delivery_id=?1)",
        [delivery],
        |r| r.get(0),
    )?;
    if exists {
        return Ok(delivery);
    }
    for (index, part) in parts.iter().enumerate() {
        tx.execute("INSERT INTO outbox_parts(delivery_id,sequence,purpose,payload,body_start,body_end,payload_hash,state,not_before) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8)", params![delivery,index as i64,part.purpose,part.payload,part.body.as_ref().map(|r|r.start as i64),part.body.as_ref().map(|r|r.end as i64),content_hash(part.payload.as_bytes()),now])?;
    }
    let ids: Vec<i64> = tx
        .prepare("SELECT id FROM outbox_parts WHERE delivery_id=?1 ORDER BY sequence")?
        .query_map([delivery], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let card = format!(
        "{}\nDelivery {delivery}; part IDs: {}.",
        parts[0].payload,
        ids.iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    );
    if !package::bounded(&card) {
        return Err(StoreError::Input);
    }
    tx.execute(
        "UPDATE outbox_parts SET payload=?1,payload_hash=?2 WHERE id=?3",
        params![card, content_hash(card.as_bytes()), ids[0]],
    )?;
    let payloads: Vec<String> = tx
        .prepare("SELECT payload FROM outbox_parts WHERE delivery_id=?1 ORDER BY sequence")?
        .query_map([delivery], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    tx.execute(
        "UPDATE outbox_deliveries SET package_hash=?1 WHERE id=?2",
        params![ordered_hash(payloads), delivery],
    )?;
    event(
        tx,
        now,
        "outbox_enqueued",
        Some(draft),
        &json!({"draft":draft,"revision":revision,"delivery":delivery}),
    )?;
    Ok(delivery)
}

pub struct SendTask {
    pub part: i64,
    pub delivery: i64,
    pub attempt: i64,
    pub version: i64,
    pub payload: String,
    pub edit: Option<i64>,
    pub expires_at: i64,
    /// Inline keyboard derived at reserve time for the review controls
    /// part; `None` for every other part. Derived, never stored: the
    /// outbox payload stays the durable record, and the keyboard is a
    /// pure function of namespace/draft/revision/candidate position.
    pub markup: Option<serde_json::Value>,
    /// Code entity derived at reserve time for a copy part, spanning
    /// exactly the copy body so tap-to-copy yields the exact post
    /// text; `None` for every other part. Derived, never stored, and
    /// the payload text is sent byte-identical either way. Deriving
    /// here covers every path that (re)sends a copy part — initial
    /// delivery, promote/edit packages, resend, and recovery of a
    /// pending part — because all of them reserve through this task.
    pub entities: Option<serde_json::Value>,
}
impl std::fmt::Debug for SendTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SendTask")
            .field("part", &self.part)
            .field("delivery", &self.delivery)
            .field("attempt", &self.attempt)
            .finish_non_exhaustive()
    }
}
pub struct SendEvent {
    pub task: SendTask,
    pub result: Result<SentMessage, TelegramError>,
    pub panicked: bool,
}
/// One unit of sender work: a durable outbox part, or interactive UI
/// feedback (reply / card edit / callback answer). Both share the one
/// sender worker and its one-request-at-a-time chat budget.
pub enum SenderTask {
    Part(SendTask),
    Interactive(Outbound),
}
pub enum SenderEvent {
    Part(SendEvent),
    Interactive {
        task: Outbound,
        result: Result<(), TelegramError>,
        panicked: bool,
    },
}
pub struct Sender {
    dispatch: Option<SyncSender<SenderTask>>,
    pub events: Receiver<SenderEvent>,
    handle: Option<JoinHandle<()>>,
}
impl Sender {
    pub fn start(client: TelegramClient) -> Result<Self, StoreError> {
        let (dispatch, tasks) = dispatch_channel::<SenderTask>();
        let (results, events) = event_channel();
        let handle = std::thread::Builder::new()
            .name("telegram-sender".into())
            .spawn(move || {
                while let Ok(task) = tasks.recv() {
                    let (event, panicked) = match task {
                        SenderTask::Part(task) => {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    client.send_before(
                                        &task.payload,
                                        task.edit,
                                        task.expires_at,
                                        task.markup.as_ref(),
                                        task.entities.as_ref(),
                                    )
                                }));
                            let panicked = result.is_err();
                            let result = result.unwrap_or_else(|_| {
                                Err(TelegramError::new(
                                    "WORKER_PANIC",
                                    crate::retry::FailureKind::Transport,
                                    crate::providers::DeliveryCertainty::OutcomeUnknown,
                                ))
                            });
                            (
                                SenderEvent::Part(SendEvent {
                                    task,
                                    result,
                                    panicked,
                                }),
                                panicked,
                            )
                        }
                        SenderTask::Interactive(task) => {
                            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                || match &task {
                                    Outbound::Reply { text, markup } => {
                                        client.send_with_markup(text, markup.as_ref()).map(|_| ())
                                    }
                                    Outbound::EditText {
                                        message_id,
                                        text,
                                        markup,
                                    } => client
                                        .edit_with_markup(text, *message_id, markup.as_ref())
                                        .map(|_| ()),
                                    Outbound::EditMarkup { message_id, markup } => {
                                        client.edit_reply_markup(*message_id, markup)
                                    }
                                    Outbound::Answer { callback_id, text } => {
                                        client.answer_callback(callback_id, text.as_deref())
                                    }
                                },
                            ));
                            let panicked = result.is_err();
                            let result = result.unwrap_or_else(|_| {
                                Err(TelegramError::new(
                                    "WORKER_PANIC",
                                    crate::retry::FailureKind::Transport,
                                    crate::providers::DeliveryCertainty::OutcomeUnknown,
                                ))
                            });
                            (
                                SenderEvent::Interactive {
                                    task,
                                    result,
                                    panicked,
                                },
                                panicked,
                            )
                        }
                    };
                    if results.send(event).is_err() || panicked {
                        break;
                    }
                }
            })?;
        Ok(Self {
            dispatch: Some(dispatch),
            events,
            handle: Some(handle),
        })
    }
    pub fn dispatch(&self, task: SendTask) -> Result<(), StoreError> {
        if !package::bounded(&task.payload) {
            return Err(StoreError::Input);
        }
        self.dispatch
            .as_ref()
            .unwrap()
            .try_send(SenderTask::Part(task))
            .map_err(|_| StoreError::Blocked)
    }
    pub fn dispatch_outbound(&self, task: Outbound) -> Result<(), StoreError> {
        let bounded = match &task {
            Outbound::Reply { text, .. } | Outbound::EditText { text, .. } => {
                package::bounded(text)
            }
            Outbound::EditMarkup { .. } | Outbound::Answer { .. } => true,
        };
        if !bounded {
            return Err(StoreError::Input);
        }
        self.dispatch
            .as_ref()
            .unwrap()
            .try_send(SenderTask::Interactive(task))
            .map_err(|_| StoreError::Blocked)
    }
    pub fn try_event(&self) -> Result<Option<SenderEvent>, StoreError> {
        match self.events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(_) => Err(StoreError::Blocked),
        }
    }
    pub fn join(mut self) -> Result<(), StoreError> {
        self.dispatch.take();
        if self.handle.take().is_some_and(|h| h.join().is_err()) {
            return Err(StoreError::Blocked);
        }
        Ok(())
    }
}

impl Store {
    pub fn expire_telegram_deliveries(&mut self, now: i64) -> Result<(), StoreError> {
        let clock_blocked: bool =
            self.read()
                .query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))?;
        if clock_blocked {
            return Ok(());
        }
        let expired:Vec<(i64,i64,u32,String)>=self.read().prepare("SELECT id,draft_id,revision,package_purpose FROM outbox_deliveries WHERE expires_at<=?1 AND state IN('pending','sending','retry_wait','blocked_package')")?.query_map([now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect::<Result<_,_>>()?;
        for (delivery, draft, revision, purpose) in expired {
            // Per-delivery containment (R5): the status card is
            // best-effort. An oversized stored review_namespace made
            // status() fail inside this write transaction, rolling the
            // expiry back so every later turn errored on the same row.
            let expire = |store: &mut Store, with_status: bool| {
                store.write(now,"delivery_expired",Some(delivery),json!({"delivery":delivery,"draft":draft,"revision":revision,"reason":"delivery_deadline"}),|tx|{
                    tx.execute("UPDATE outbox_parts SET state='canceled' WHERE delivery_id=?1 AND state='pending'",[delivery])?;
                    tx.execute("UPDATE outbox_deliveries SET state='expired',state_version=state_version+1 WHERE id=?1",[delivery])?;
                    if purpose=="review"{
                        tx.execute("UPDATE drafts SET lifecycle='expired',state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle IN('awaiting_delivery','delivery_uncertain')",params![draft,revision])?;
                        if with_status && tx.changes()>0{
                            match super::review::status(tx,draft,revision,"Delivery expired before the complete review package was confirmed. Do not approve incomplete copy.",now) {
                                Ok(()) => {}
                                Err(error) if error.is_stored_input() => {}
                                Err(error) => return Err(error),
                            }
                        }
                    }Ok(())
                })
            };
            match expire(self, true) {
                Ok(()) => {}
                // Any other stored-input failure in the expiry write:
                // retry once without the status card so the delivery
                // still expires and later deliveries still process.
                Err(error) if error.is_stored_input() => expire(self, false)?,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    pub fn package_legacy_deliveries(&mut self, now: i64) -> Result<(), StoreError> {
        let pending:Vec<(i64,u32)>=self.read().prepare("SELECT d.draft_id,d.revision FROM outbox_deliveries d JOIN drafts f ON f.id=d.draft_id WHERE d.state='blocked_package' AND f.current_revision=d.revision AND NOT EXISTS(SELECT 1 FROM outbox_parts p WHERE p.delivery_id=d.id)")?.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<Result<_,_>>()?;
        for (draft, revision) in pending {
            // Per-draft containment at startup: a poisoned snapshot
            // behind one blocked package expires only that draft,
            // never Controller::new (restart crash-loop).
            match self.write(
                now,
                "legacy_package_prepared",
                Some(draft),
                json!({"revision":revision}),
                |tx| enqueue_package(tx, draft, revision, now).map(|_| ()),
            ) {
                Ok(()) => {}
                Err(error) if error.is_stored_input() => {
                    self.write(now,"delivery_expired",Some(draft),json!({"draft":draft,"revision":revision,"reason":"stored_input_invalid"}),|tx|{
                        tx.execute("UPDATE outbox_deliveries SET state='expired',state_version=state_version+1 WHERE draft_id=?1 AND revision=?2 AND package_purpose='review' AND state='blocked_package'",params![draft,revision])?;
                        tx.execute("UPDATE drafts SET lifecycle='expired',state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle IN('awaiting_delivery','delivery_uncertain')",params![draft,revision])?;
                        Ok(())
                    })?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    pub fn reserve_send(
        &mut self,
        destination: &str,
        now: i64,
    ) -> Result<Option<SendTask>, StoreError> {
        let waiting_since = std::time::Instant::now();
        let clock_blocked: bool =
            self.read()
                .query_row("SELECT clock_blocked FROM service_state", [], |r| r.get(0))?;
        if clock_blocked {
            return Ok(None);
        }
        self.expire_telegram_deliveries(now)?;
        let tg = state(self.read())?;
        if tg
            .identity
            .as_ref()
            .is_none_or(|i| i.destination != destination)
            || tg.send_due > now
            || tg.send_blocked
        {
            return Ok(None);
        }
        let next:Option<DuePartRow> = self.read().query_row(
            "SELECT p.id,d.id,d.draft_id,d.revision,d.state_version,p.payload,p.edit_message_id,d.destination_fingerprint,p.purpose,p.body_start,p.body_end FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id JOIN drafts f ON f.id=d.draft_id WHERE p.state='pending' AND p.not_before<=?1 AND p.attempts<5 AND d.state IN('pending','sending','retry_wait') AND d.reconciliation_required=0 AND (d.package_purpose!='review' OR (f.current_revision=d.revision AND f.lifecycle='awaiting_delivery')) AND NOT EXISTS(SELECT 1 FROM outbox_parts earlier WHERE earlier.delivery_id=d.id AND earlier.sequence<p.sequence AND earlier.state!='sent') ORDER BY CASE WHEN d.package_purpose='status' THEN 0 ELSE 1 END,d.id,p.sequence LIMIT 1", [now], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?))).optional()?;
        let Some((
            part,
            delivery,
            draft,
            revision,
            version,
            payload,
            edit,
            bound,
            part_purpose,
            body_start,
            body_end,
        )) = next
        else {
            return Ok(None);
        };
        if bound != destination {
            self.write(now,"delivery_destination_blocked",Some(delivery),json!({"delivery":delivery}),|tx|{tx.execute("UPDATE outbox_deliveries SET state='blocked_destination',state_version=state_version+1 WHERE id=?1",[delivery])?;Ok(())})?;
            return Ok(None);
        }
        let purpose: String = self.read().query_row(
            "SELECT package_purpose FROM outbox_deliveries WHERE id=?1",
            [delivery],
            |r| r.get(0),
        )?;
        if purpose == "review" && !current(self.read(), draft, revision, now, false)? {
            self.write(now,"delivery_expired",Some(delivery),json!({"delivery":delivery,"reason":"source_currentness"}),|tx|{tx.execute("UPDATE outbox_parts SET state='canceled' WHERE delivery_id=?1 AND state='pending'",[delivery])?;tx.execute("UPDATE outbox_deliveries SET state='expired',state_version=state_version+1 WHERE id=?1",[delivery])?;tx.execute("UPDATE drafts SET lifecycle='expired',state_version=state_version+1 WHERE id=?1 AND current_revision=?2",params![draft,revision])?;Ok(())})?;
            return Ok(None);
        }
        let reserved=self.write(now,"send_started",Some(part),json!({"delivery":delivery,"draft":draft,"revision":revision,"before":"pending","after":"sending"}),|tx|{
            // D28: the dispatch decision uses refreshed time, so a storage wait cannot
            // outlive the delivery deadline. Only the decision uses refreshed time;
            // spacing and attempt timestamps keep the caller's `now`, so parts
            // reserved exactly one spacing interval apart stay reservable (D18).
            let decision_now=now.saturating_add(waiting_since.elapsed().as_millis().min(i64::MAX as u128) as i64);
            let expires_at=effective_deadline(tx,delivery,draft,revision,&purpose)?;
            if decision_now>=expires_at || purpose=="review" && !current(tx,draft,revision,decision_now,false)? {
                tx.execute("UPDATE outbox_parts SET state='canceled' WHERE delivery_id=?1 AND state='pending'",[delivery])?;
                tx.execute("UPDATE outbox_deliveries SET state='expired',state_version=state_version+1 WHERE id=?1",[delivery])?;
                if purpose=="review" { tx.execute("UPDATE drafts SET lifecycle='expired',state_version=state_version+1 WHERE id=?1 AND current_revision=?2",params![draft,revision])?; }
                event(tx,decision_now,"delivery_expired",Some(delivery),&json!({"reason":"dispatch_deadline"}))?;
                return Ok(None);
            }
            if purpose=="review" {
                if let Some(previous)=delivered_duplicate(tx,delivery)? {
                    tx.execute("UPDATE outbox_parts SET state='canceled' WHERE delivery_id=?1 AND state='pending'",[delivery])?;
                    tx.execute("UPDATE outbox_deliveries SET state='canceled',state_version=state_version+1 WHERE id=?1",[delivery])?;
                    tx.execute("UPDATE drafts SET lifecycle='superseded',deduplication_ref=?1,state_version=state_version+1 WHERE id=?2 AND current_revision=?3",params![previous,draft,revision])?;
                    event(tx,now,"delivery_deduplicated",Some(delivery),&json!({"draft":draft,"previous_draft":previous}))?;
                    return Ok(None);
                }
            }
            let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox_parts WHERE state='sending')",[],|r|r.get(0))?;
            if active {return Err(StoreError::Blocked);}
            if tx.execute("UPDATE outbox_deliveries SET state='sending' WHERE id=?1 AND state_version=?2",params![delivery,version])?!=1{return Err(StoreError::Conflict);}
            tx.execute("INSERT INTO attempts(operation,part_id,expected_version,request_hash,request_json,started_at) VALUES('send',?1,?2,?3,?4,?5)",params![part,version,content_hash(payload.as_bytes()),json!({"schema_version":1,"payload_hash":content_hash(payload.as_bytes()),"edit_message_id":edit}).to_string(),now])?;
            let attempt=tx.last_insert_rowid();
            tx.execute("UPDATE outbox_parts SET state='sending',attempts=attempts+1 WHERE id=?1 AND state='pending'",[part])?;
            let mut tg=state(tx)?;tg.send_due=now+1000;save_state(tx,&tg)?;Ok(Some((attempt,expires_at)))
        })?;
        let Some((attempt, expires_at)) = reserved else {
            return Ok(None);
        };
        // The copy part carries a code entity over exactly its copy
        // body (tap-to-copy); every other part sends plain. Derived
        // from the stored payload + body range, so a part enqueued
        // before this change, a promote/edit package, and a resend
        // all render the same entity with the text untouched.
        let entities = if part_purpose == "copy" {
            package::stored_copy_entities(&payload, body_start, body_end)
        } else {
            None
        };
        // The final controls message carries the inline keyboard. It is
        // derived here, at reserve time, from stored identity only —
        // namespace, draft, revision, and the current candidate's
        // carousel position — so no markup is ever persisted and a
        // re-reserved part renders the same buttons.
        let markup = if purpose == "review" {
            if part_purpose == "controls" {
                let namespace: String = self.read().query_row(
                    "SELECT review_namespace FROM service_state",
                    [],
                    |r| r.get(0),
                )?;
                // The reservation already committed (part is
                // `sending` with a live attempt): a stored-input
                // failure deriving the carousel must not strand it
                // with no task (N4). Fall back to the plain keyboard;
                // text commands still review the draft.
                let views = match interactive::candidate_views(self.read(), draft, revision) {
                    Ok(views) => views,
                    Err(error) if error.is_stored_input() => None,
                    Err(error) => return Err(error),
                };
                let viewing = views
                    .as_ref()
                    .map(|views| &views[interactive::current_index(views)]);
                Some(interactive::review_keyboard(
                    &namespace, draft, revision, viewing,
                ))
            } else {
                None
            }
        } else {
            None
        };
        Ok(Some(SendTask {
            part,
            delivery,
            attempt,
            version,
            payload,
            edit,
            expires_at,
            markup,
            entities,
        }))
    }
    pub fn finish_send(&mut self, result_event: &SendEvent, now: i64) -> Result<(), StoreError> {
        let task = &result_event.task;
        self.write(now,"send_result",Some(task.part),json!({"attempt":task.attempt,"delivery":task.delivery,"success":result_event.result.is_ok(),"code":result_event.result.as_ref().err().map(|e|e.code)}),|tx|{
            let (version,expires,attempts,draft,revision,purpose):(i64,i64,u32,i64,u32,String)=tx.query_row("SELECT d.state_version,d.expires_at,p.attempts,d.draft_id,d.revision,d.package_purpose FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE p.id=?1",[task.part],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
            let mut tg=state(tx)?;tg.last_send_at=Some(now);
            match &result_event.result {
                Ok(sent)=>{
                    tx.execute("UPDATE attempts SET outcome='complete',certainty='response_received',finished_at=?1,response_json=?2 WHERE id=?3 AND outcome='in_flight'",params![now,serde_json::to_string(sent)?,task.attempt])?;
                    if tx.changes()==0{return Ok(());}
                    tx.execute("UPDATE outbox_parts SET state='sent',telegram_message_id=?1,acknowledgment_source='api' WHERE id=?2 AND state='sending'",params![sent.message_id,task.part])?;
                    tg.last_send=Some("confirmed".into());
                    if version==task.version {
                        let remaining:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox_parts WHERE delivery_id=?1 AND state!='sent')",[task.delivery],|r|r.get(0))?;
                        tx.execute("UPDATE outbox_deliveries SET state=?1,current_part=current_part+1 WHERE id=?2",params![if remaining{"pending"}else{"delivered"},task.delivery])?;
                        if !remaining&&purpose=="review" {
                            // Review expiry: 4 hours from delivery
                            // completion. Stamp drafts.expires_at so
                            // queue/CLI/edit surfaces agree with
                            // review_deadline().
                            tx.execute("UPDATE drafts SET lifecycle='awaiting_review',expires_at=?3,state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle='awaiting_delivery'",params![draft,revision,now.saturating_add(REVIEW_WINDOW_MS)])?;
                        }
                    }
                    counter(tx,"x_alpha_telegram_send_total","outcome=\"confirmed\"",1)?;
                }
                Err(error)=>{
                    if matches!(error.failure.kind,crate::retry::FailureKind::Http(401|403)|crate::retry::FailureKind::Authentication){tg.send_blocked=true;}
                    let key=format!("telegram-part-{}",task.part);
                    let mut failure=error.failure;
                    if task.edit.is_some()&&retry::classify(Operation::TelegramSend,failure)==retry::Classification::Uncertain{
                        failure.kind=crate::retry::FailureKind::Transport;failure.certainty=crate::providers::DeliveryCertainty::NotDispatched;
                    }
                    let decision=if error.code=="DELIVERY_EXPIRED" { RetryDecision::Expired } else { retry::decide(Operation::TelegramSend,failure,&RetryContext{operation_id:&key,now:utc(now)?,expires_at:utc(expires)?,dispatched_attempts:attempts,candidate_responses:0,repairs_used:0,request_spacing_until:Some(utc(tg.send_due)?),breaker_until:None}) };
                    let (part_state,delivery_state,due)=match decision{RetryDecision::RetryAt(at)=>("pending","retry_wait",at.timestamp_millis()),RetryDecision::Uncertain=>("uncertain","uncertain",now),RetryDecision::Expired=>("canceled","expired",now),_=>("failed","failed",now)};
                    tx.execute("UPDATE attempts SET outcome=?1,certainty=?2,finished_at=?3,http_status=?4,raw=?5,retry_classification=?6,not_before=?7,response_json=?8 WHERE id=?9 AND outcome='in_flight'",params![part_state,if error.code=="DELIVERY_EXPIRED" {"not_dispatched"} else if delivery_state=="uncertain"{"outcome_unknown"}else{"response_received"},now,error.http_status,error.raw,format!("{decision:?}"),due,json!({"schema_version":1,"code":error.code,"failure":error.failure,"body_complete":error.body_complete,"bytes_observed":error.bytes_observed,"retry_after_invalid":error.retry_after_invalid}).to_string(),task.attempt])?;
                    if tx.changes()==0{return Ok(());}
                    tx.execute("UPDATE outbox_parts SET state=?1,not_before=?2 WHERE id=?3 AND state='sending'",params![part_state,due,task.part])?;
                    tg.last_send=Some(if delivery_state=="uncertain"{"uncertain"}else{error.code}.into());
                    if due>now {tg.send_due=tg.send_due.max(due);}
                    if version==task.version {
                        tx.execute("UPDATE outbox_deliveries SET state=?1 WHERE id=?2",params![delivery_state,task.delivery])?;
                        if error.code=="DELIVERY_EXPIRED" && purpose=="review" {
                            tx.execute("UPDATE outbox_parts SET state='canceled' WHERE delivery_id=?1 AND state='pending'",[task.delivery])?;
                            tx.execute("UPDATE drafts SET lifecycle='expired',state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle='awaiting_delivery'",params![draft,revision])?;
                        }
                        if delivery_state=="uncertain"&&purpose=="review" {tx.execute("UPDATE drafts SET lifecycle='delivery_uncertain',state_version=state_version+1 WHERE id=?1 AND current_revision=?2 AND lifecycle='awaiting_delivery'",params![draft,revision])?;}
                    }
                    if task.edit.is_some()&&error.http_status==Some(400)&&attempts<5{
                        // One separately tracked replacement-status send if the old card
                        // no longer exists or cannot be edited. No copy is regenerated.
                        tx.execute("UPDATE outbox_parts SET edit_message_id=NULL,state='pending',not_before=?1 WHERE id=?2",params![tg.send_due.max(now+1000),task.part])?;
                        tx.execute("UPDATE outbox_deliveries SET state='pending' WHERE id=?1 AND state_version=?2",params![task.delivery,task.version])?;
                    }
                    counter(tx,"x_alpha_telegram_send_total",if delivery_state=="uncertain"{"outcome=\"uncertain\""}else{"outcome=\"failed\""},1)?;
                    event(tx,now,"send_retry_decision",Some(task.part),&json!({"attempt":task.attempt,"delivery":task.delivery,"decision":format!("{decision:?}")}))?;
                }
            }
            save_state(tx,&tg)
        })
    }
}

#[cfg(test)]
mod medium_tests {
    use super::*;
    use crate::{
        app::phase5_tests as p5,
        clock::Clock,
        storage::repository::{self, Command},
    };
    use std::{
        sync::{atomic::AtomicUsize, Arc},
        time::Duration,
    };

    #[test]
    fn legacy_card_keeps_stored_lane_and_snapshot_provenance() {
        // Regression guard for the persona card fix: a legacy (non
        // research-cycle) draft must keep its stored lane header and
        // its own snapshot's source block.
        let (_root, store, _clock) = crate::telegram::review::medium_tests::ready_store();
        let payload: String = store
            .read()
            .query_row(
                "SELECT payload FROM outbox_parts WHERE purpose='review_card'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(payload.contains("short/opportunity"), "{payload}");
        assert!(payload.contains("Sumber resmi:"), "{payload}");
        assert!(!payload.contains("persona/category-"), "{payload}");
    }

    #[test]
    fn review_deadline_is_delivery_plus_four_hours_boundary() {
        let (_root, store, _clock) = crate::telegram::review::medium_tests::ready_store();
        let created: i64 = store
            .read()
            .query_row(
                "SELECT created_at FROM short_revisions WHERE draft_id=1 AND revision=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // No confirmed send attempts in this fixture: revision
        // creation is the fallback anchor.
        let deadline = review_deadline(store.read(), 1, 1).unwrap().unwrap();
        assert_eq!(deadline, created + REVIEW_WINDOW_MS);
        assert!(current(store.read(), 1, 1, deadline - 1, true).unwrap());
        assert!(!current(store.read(), 1, 1, deadline, true).unwrap());
        assert!(!current(store.read(), 1, 1, deadline + 1, true).unwrap());
    }

    #[test]
    fn d18_pending_identical_copies_are_deduplicated_before_dispatch() {
        let (_root, mut store, clock) = crate::telegram::review::medium_tests::ready_store();
        let at = clock.now_utc().timestamp_millis();
        repository::enqueue(
            store.directory(),
            "duplicate",
            &Command::Draft {
                format: "short".into(),
                lane: "opportunity".into(),
                opportunity: Some("sample".into()),
            },
            at,
        )
        .unwrap();
        store.process_commands(at, 100, 20).unwrap();
        clock.advance(Duration::from_secs(10));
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
            if controller.store.job(2).unwrap().stage == "complete" {
                break;
            }
        }
        let mut store = p5::into_store(controller);
        assert_eq!(store.job(2).unwrap().stage, "complete");
        let count: i64 = store
            .read()
            .query_row(
                "SELECT count(DISTINCT content_hash) FROM short_revisions",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        store
            .telegram_setup(
                &Identity {
                    bot_id: 99,
                    destination: "synthetic-destination".into(),
                },
                at,
            )
            .unwrap();
        // Complete the first package with positively acknowledged parts.
        for sequence in 0..3 {
            let task = store
                .reserve_send("synthetic-destination", at + 20_000 + sequence * 1000)
                .unwrap()
                .unwrap();
            assert_eq!(task.delivery, 1);
            let sent = SentMessage {
                message_id: 100 + sequence,
                date: at / 1000,
                payload_hash: content_hash(task.payload.as_bytes()),
            };
            store
                .finish_send(
                    &SendEvent {
                        task,
                        result: Ok(sent),
                        panicked: false,
                    },
                    at + 20_000 + sequence * 1000,
                )
                .unwrap();
        }
        assert!(store
            .reserve_send("synthetic-destination", at + 30_000)
            .unwrap()
            .is_none());
        let (state, reference): (String, Option<i64>) = store
            .read()
            .query_row(
                "SELECT lifecycle,deduplication_ref FROM drafts WHERE id=2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, "superseded");
        assert_eq!(reference, Some(1));
    }

    #[test]
    fn d28_storage_wait_cannot_outlive_the_delivery_deadline() {
        let (_root, mut store, clock) = crate::telegram::review::medium_tests::ready_store();
        let at = clock.now_utc().timestamp_millis();
        store
            .telegram_setup(
                &Identity {
                    bot_id: 99,
                    destination: "synthetic-destination".into(),
                },
                at,
            )
            .unwrap();
        let expires = at + 10;
        store
            .read()
            .execute("UPDATE outbox_deliveries SET expires_at=?1", [expires])
            .unwrap();
        let blocker =
            rusqlite::Connection::open(store.directory().join(crate::storage::sqlite::DATABASE))
                .unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            blocker.execute_batch("COMMIT").unwrap();
        });
        let task = store.reserve_send("synthetic-destination", at).unwrap();
        handle.join().unwrap();
        assert!(task.is_none());
        let attempts: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='send'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(attempts, 0);
        let state: String = store
            .read()
            .query_row("SELECT state FROM outbox_deliveries WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, "expired");
    }

    #[test]
    fn d28_sender_rechecks_expiry_after_worker_delay_without_http() {
        let (_root, mut store, clock) = crate::telegram::review::medium_tests::ready_store();
        let at = clock.now_utc().timestamp_millis();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let settings =
            crate::config::Settings::parse(crate::config::DEFAULT_SETTINGS.as_bytes()).unwrap();
        let secrets = crate::config::TelegramSecrets {
            token: crate::config::SecretString::new("synthetic-token".into()).unwrap(),
            chat: 12345,
        };
        let client = TelegramClient::loopback(
            &settings,
            secrets,
            clock.clone(),
            format!("http://{}", listener.local_addr().unwrap()),
        );
        store
            .telegram_setup(
                &Identity {
                    bot_id: 99,
                    destination: client.destination(),
                },
                at,
            )
            .unwrap();
        store
            .read()
            .execute("UPDATE outbox_deliveries SET expires_at=?1", [at + 1000])
            .unwrap();
        let task = store
            .reserve_send(&client.destination(), at)
            .unwrap()
            .unwrap();
        clock.advance(Duration::from_secs(2));
        let sender = Sender::start(client).unwrap();
        sender.dispatch(task).unwrap();
        let event = sender.events.recv_timeout(Duration::from_secs(3)).unwrap();
        let SenderEvent::Part(event) = event else {
            panic!("expected a part event");
        };
        let error = event.result.as_ref().unwrap_err();
        assert_eq!(error.code, "DELIVERY_EXPIRED");
        assert_eq!(
            error.failure.certainty,
            crate::providers::DeliveryCertainty::NotDispatched
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        store.finish_send(&event, at + 2000).unwrap();
        sender.join().unwrap();
        let remaining: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM outbox_parts WHERE state IN('pending','sending')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn expire_deliveries_status_failure_does_not_roll_back_expiry() {
        // R5: status() inside the expiry transaction could fail on
        // stored input (the audit's oversized-namespace shape is
        // CHECK-constrained to 16 chars in schema, so this uses a
        // corrupt telegram_json identity, which status() parses),
        // rolling the expiry back so every turn errored on the same
        // delivery row.
        let (_root, mut store, clock) = crate::telegram::review::medium_tests::ready_store();
        let at = clock.now_utc().timestamp_millis();
        store
            .telegram_setup(
                &Identity {
                    bot_id: 99,
                    destination: "synthetic-destination".into(),
                },
                at,
            )
            .unwrap();
        store
            .read()
            .execute(
                "UPDATE service_state SET telegram_json='{\"identity\":42}'",
                [],
            )
            .unwrap();
        let expires: i64 = store
            .read()
            .query_row(
                "SELECT expires_at FROM outbox_deliveries WHERE package_purpose='review'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        store.expire_telegram_deliveries(expires + 1).unwrap();
        let delivery_state: String = store
            .read()
            .query_row(
                "SELECT state FROM outbox_deliveries WHERE package_purpose='review'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(delivery_state, "expired");
        let lifecycle: String = store
            .read()
            .query_row("SELECT lifecycle FROM drafts WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(lifecycle, "expired");
        // Repeat turns are stable, not an error loop.
        store.expire_telegram_deliveries(expires + 2).unwrap();
    }
}
