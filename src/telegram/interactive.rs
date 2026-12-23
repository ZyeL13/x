//! Interactive Telegram surface: inline buttons, candidate carousel,
//! pending-input prompts, and slash commands.
//!
//! Buttons are a new input surface, not new semantics: every tap is
//! translated into the same review action the plain-text reply commands
//! already use (`super::review::apply`), with the same expected-revision
//! and lifecycle checks. Carousel position lives in `callback_data`
//! (stateless): the viewed candidate index travels with each button, so
//! there is no server-side session to expire or desynchronize, and an old
//! card's buttons still name exactly the draft/revision/index they were
//! rendered for — staleness is then decided by the stored state, fail
//! closed. The one piece of conversational state, a pending edit/reject
//! prompt, lives in the existing `TelegramState` JSON (no new table or
//! migration), so it survives a restart until its expiry; after expiry
//! the prompt is dead and the user taps Edit/Reject again.
use super::{
    deliver,
    review::{self, Action, ReviewRequest},
};
use crate::{
    app::two_engines,
    clock::wib_day,
    domain::ids::content_hash,
    editorial::persona::render as persona_render,
    storage::{
        repository::{admit_cycle, capacity},
        sqlite::{counter, event, Store, StoreError},
    },
};
use chrono::{DateTime, Datelike, FixedOffset, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// How long an Edit/Reject prompt waits for the user's next message.
pub const PENDING_INPUT_TTL_MS: i64 = 15 * 60 * 1000;
/// Telegram's hard bound for `callback_data`.
pub const CALLBACK_DATA_MAX: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackAction {
    Approve,
    Reject,
    Edit,
    Regenerate,
    /// View candidate `index` in the carousel (no state change).
    View,
    /// Promote candidate `index` through the existing promotion path.
    Promote,
    /// Cancel a pending edit/reject prompt.
    CancelInput,
}
impl CallbackAction {
    fn code(self) -> char {
        match self {
            Self::Approve => 'a',
            Self::Reject => 'r',
            Self::Edit => 'e',
            Self::Regenerate => 'g',
            Self::View => 'v',
            Self::Promote => 'p',
            Self::CancelInput => 'c',
        }
    }
    fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "a" => Self::Approve,
            "r" => Self::Reject,
            "e" => Self::Edit,
            "g" => Self::Regenerate,
            "v" => Self::View,
            "p" => Self::Promote,
            "c" => Self::CancelInput,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Edit => "edit",
            Self::Regenerate => "regenerate",
            Self::View => "view",
            Self::Promote => "promote",
            Self::CancelInput => "cancel_input",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callback {
    pub namespace: String,
    pub draft: i64,
    pub revision: u32,
    pub action: CallbackAction,
    /// Carousel index; meaningful for View/Promote, 0 otherwise.
    pub index: usize,
}

/// Encode one button payload: `x1:<namespace>:<draft>:<revision>:<code>:<index>`.
/// IDs and an action code only, never text. Worst case (16-hex namespace,
/// i64 draft, u32 revision) is well under Telegram's 64-byte bound.
pub fn encode_callback(
    namespace: &str,
    draft: i64,
    revision: u32,
    action: CallbackAction,
    index: usize,
) -> String {
    let data = format!(
        "x1:{namespace}:{draft}:{revision}:{}:{index}",
        action.code()
    );
    debug_assert!(data.len() <= CALLBACK_DATA_MAX, "{data}");
    data
}

/// Strict decode. Anything malformed, oversized, or unknown is `None`;
/// the caller answers the callback with a plain toast and changes nothing.
pub fn decode_callback(data: &str) -> Option<Callback> {
    if data.is_empty() || data.len() > CALLBACK_DATA_MAX || !data.is_ascii() {
        return None;
    }
    let mut fields = data.split(':');
    if fields.next()? != "x1" {
        return None;
    }
    let namespace = fields.next()?;
    if namespace.len() != 16 || !namespace.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let draft: i64 = fields.next()?.parse().ok()?;
    let revision: u32 = fields.next()?.parse().ok()?;
    let action = CallbackAction::from_code(fields.next()?)?;
    let index: usize = fields.next()?.parse().ok()?;
    if fields.next().is_some() || draft <= 0 || revision == 0 || index > 999 {
        return None;
    }
    // Canonical form only: no leading zeros or signs smuggled past parse.
    if encode_callback(namespace, draft, revision, action, index) != data {
        return None;
    }
    Some(Callback {
        namespace: namespace.to_string(),
        draft,
        revision,
        action,
        index,
    })
}

/// One candidate as the carousel shows it: rendered text plus scores,
/// resolved from the stored PersonaPlan without promoting anything.
#[derive(Debug, Clone)]
pub struct CandidateView {
    pub index: usize,
    pub total: usize,
    pub candidate_id: String,
    pub category: String,
    pub scores: [i32; 5],
    pub text: String,
    /// This candidate is the revision's current copy.
    pub is_current: bool,
    /// This candidate is the verdict's pick.
    pub is_verdict: bool,
}

/// All candidates of a persona revision in plan order (verdict pick and
/// alternates), or `None` for legacy/human-edit revisions with no plan.
pub fn candidate_views(
    c: &Connection,
    draft: i64,
    revision: u32,
) -> Result<Option<Vec<CandidateView>>, StoreError> {
    let Some(persona) = two_engines::persona_revision(c, draft, revision)? else {
        return Ok(None);
    };
    let Some(plan) = &persona.plan else {
        return Ok(None);
    };
    let snapshot: Option<i64> = c
        .query_row(
            "SELECT snapshot_id FROM short_revisions WHERE draft_id=?1 AND revision=?2",
            params![draft, revision],
            |row| row.get(0),
        )
        .optional()?;
    let anchor = snapshot
        .and_then(|id| crate::storage::repository::load_snapshot(c, id).ok())
        .map(std::sync::Arc::new);
    // Corrupt stored briefs: no carousel, not a poisoned inbox row.
    let briefs = match two_engines::briefs_from_context(&persona.context, anchor) {
        Ok(briefs) => briefs,
        Err(error) if error.is_stored_input() => return Ok(None),
        Err(error) => return Err(error),
    };
    let total = plan.candidates.len();
    let mut views = Vec::with_capacity(total);
    for (index, candidate) in plan.candidates.iter().enumerate() {
        let text = briefs
            .iter()
            .find(|brief| brief.brief_id == candidate.brief_id)
            .and_then(|brief| persona_render::render(candidate, brief).ok())
            .map(|rendered| rendered.text)
            // A candidate that no longer renders is shown as its raw
            // commentary; viewing never promotes, and promotion itself
            // re-renders and re-validates through the existing path.
            .unwrap_or_else(|| candidate.commentary.join(" "));
        views.push(CandidateView {
            index,
            total,
            candidate_id: candidate.candidate_id.clone(),
            category: candidate.category.letter().to_string(),
            scores: [
                candidate.scores.relevance,
                candidate.scores.originality,
                candidate.scores.personality,
                candidate.scores.entertainment,
                candidate.scores.context,
            ],
            text,
            is_current: candidate.candidate_id == persona.candidate.candidate_id,
            is_verdict: candidate.candidate_id == plan.verdict.best_candidate_id,
        });
    }
    Ok(Some(views))
}

/// The candidate the card opens on: the current copy's position.
pub fn current_index(views: &[CandidateView]) -> usize {
    views.iter().position(|view| view.is_current).unwrap_or(0)
}

fn button(
    text: &str,
    namespace: &str,
    draft: i64,
    revision: u32,
    action: CallbackAction,
    index: usize,
) -> Value {
    json!({
        "text": text,
        "callback_data": encode_callback(namespace, draft, revision, action, index),
    })
}

/// Inline keyboard for the controls message. `viewing` is the candidate
/// currently shown (carousel position from callback_data); `None` for
/// drafts without candidates. While an alternate is being viewed, the
/// Approve slot becomes Promote, so Approve can never be mistaken as
/// approving the viewed alternate — it only ever approves the current
/// revision, and it is only offered while that revision is on screen.
pub fn review_keyboard(
    namespace: &str,
    draft: i64,
    revision: u32,
    viewing: Option<&CandidateView>,
) -> Value {
    let primary = match viewing {
        Some(view) if !view.is_current => button(
            &format!("Promote {}", view.candidate_id),
            namespace,
            draft,
            revision,
            CallbackAction::Promote,
            view.index,
        ),
        _ => button(
            "Approve (Siap disalin)",
            namespace,
            draft,
            revision,
            CallbackAction::Approve,
            0,
        ),
    };
    let mut rows = vec![
        vec![
            primary,
            button(
                "Reject (Tolak)",
                namespace,
                draft,
                revision,
                CallbackAction::Reject,
                0,
            ),
        ],
        vec![
            button(
                "Edit (Revisi)",
                namespace,
                draft,
                revision,
                CallbackAction::Edit,
                0,
            ),
            button(
                "Regenerate",
                namespace,
                draft,
                revision,
                CallbackAction::Regenerate,
                0,
            ),
        ],
    ];
    if let Some(view) = viewing {
        if view.total > 1 {
            // Bounds clamp: prev on the first and next on the last point
            // at the same index, so a tap re-renders and toasts position
            // instead of wrapping silently to the other end.
            let prev = view.index.saturating_sub(1);
            let next = (view.index + 1).min(view.total - 1);
            rows.push(vec![
                button(
                    "◀ Prev",
                    namespace,
                    draft,
                    revision,
                    CallbackAction::View,
                    prev,
                ),
                button(
                    &format!("{}/{} · {}", view.index + 1, view.total, view.candidate_id),
                    namespace,
                    draft,
                    revision,
                    CallbackAction::View,
                    view.index,
                ),
                button(
                    "Next ▶",
                    namespace,
                    draft,
                    revision,
                    CallbackAction::View,
                    next,
                ),
            ]);
        }
    }
    json!({ "inline_keyboard": rows })
}

/// Keyboard with no buttons: editing a message to this removes its keys.
pub fn empty_keyboard() -> Value {
    json!({ "inline_keyboard": [] })
}

/// Cancel-only keyboard for an edit/reject prompt message.
pub fn cancel_keyboard(namespace: &str, draft: i64, revision: u32) -> Value {
    json!({ "inline_keyboard": [[
        button("Cancel", namespace, draft, revision, CallbackAction::CancelInput, 0)
    ]] })
}

/// Controls-message text while browsing the carousel. The header line
/// keeps the review identity so a plain-text reply to this message still
/// anchors to the same draft/revision (back-compat with text commands).
pub fn carousel_text(
    namespace: &str,
    draft: i64,
    revision: u32,
    view: &CandidateView,
    current_candidate_id: &str,
) -> String {
    let role = if view.is_current && view.is_verdict {
        "current copy, verdict pick"
    } else if view.is_current {
        "current copy"
    } else if view.is_verdict {
        "verdict pick, not current"
    } else {
        "alternate, viewing only — not promoted"
    };
    format!(
        "{}Candidate {}/{} ({}) — {}.\nCategory {}; scores relevance {} originality {} personality {} entertainment {} context {}.\nCurrent copy is candidate {}. Promote makes the viewed candidate the new revision; Approve only appears on the current copy and asserts the review checklist.\n\n{}",
        super::package::header(namespace, draft, revision, 1, 1),
        view.index + 1,
        view.total,
        view.candidate_id,
        role,
        view.category,
        view.scores[0],
        view.scores[1],
        view.scores[2],
        view.scores[3],
        view.scores[4],
        current_candidate_id,
        view.text,
    )
}

/// Controls-message text after the draft leaves awaiting_review: the
/// resulting state, no buttons. Header keeps the review identity.
pub fn final_text(namespace: &str, draft: i64, revision: u32, state_line: &str) -> String {
    format!(
        "{}{}",
        super::package::header(namespace, draft, revision, 1, 1),
        state_line
    )
}

/// A pending Edit/Reject prompt: the user's next plain message is the
/// replacement text (edit) or the reason (reject). Stored in the
/// existing TelegramState JSON; expiry is part of the record, so a
/// restart neither resurrects a stale prompt nor loses a live one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingInput {
    /// "edit" or "reject".
    pub kind: String,
    pub draft: i64,
    pub revision: u32,
    pub namespace: String,
    pub expires_at: i64,
}
impl PendingInput {
    pub fn is_edit(&self) -> bool {
        self.kind == "edit"
    }
}

/// One interactive outbound Telegram call, produced by inbox processing
/// and dispatched through the existing sender worker. These are UI
/// feedback (replies, card edits, callback answers), not delivery of
/// record: the durable outbox still owns review packages, and every
/// state transition commits before its feedback is queued. A crash can
/// drop queued feedback; the committed state stands, stale buttons fail
/// closed on tap, and /status or a fresh tap re-syncs the user.
#[derive(Debug, Clone)]
pub enum Outbound {
    Reply {
        text: String,
        markup: Option<Value>,
    },
    EditText {
        message_id: i64,
        text: String,
        markup: Option<Value>,
    },
    EditMarkup {
        message_id: i64,
        markup: Value,
    },
    Answer {
        callback_id: String,
        text: Option<String>,
    },
}
impl Outbound {
    pub fn is_answer(&self) -> bool {
        matches!(self, Self::Answer { .. })
    }
}

/// Controller facts the bot commands need but storage does not own:
/// provider identity/readiness and budget caps. Built fresh each turn.
#[derive(Debug, Clone)]
pub struct BotContext {
    pub provider_name: String,
    pub provider_model: String,
    pub provider_available: bool,
    pub metadata_ready: bool,
    pub daily_token_cap: u64,
    pub daily_attempt_cap: u32,
    pub job_cap: u32,
    pub draft_cap: u32,
}
impl Default for BotContext {
    fn default() -> Self {
        Self {
            provider_name: "unknown".into(),
            provider_model: "unknown".into(),
            provider_available: false,
            metadata_ready: false,
            daily_token_cap: 0,
            daily_attempt_cap: 0,
            job_cap: 100,
            draft_cap: 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotCommand {
    Status,
    Queue,
    Cycle,
    Cancel,
}

/// Parse a slash command (`/status`, optionally `/status@botname`).
/// Anything else, including review verbs, is not a bot command.
pub fn parse_command(text: &str) -> Option<BotCommand> {
    let first = text.split_whitespace().next()?;
    let name = first.strip_prefix('/')?;
    let name = name.split('@').next()?;
    match name.to_ascii_lowercase().as_str() {
        "status" => Some(BotCommand::Status),
        "queue" => Some(BotCommand::Queue),
        "cycle" => Some(BotCommand::Cycle),
        "cancel" => Some(BotCommand::Cancel),
        _ => None,
    }
}

/// True for any slash-led first token, known or not. Used to decide that
/// a message during a pending prompt is a command, not edit text.
pub fn looks_like_command(text: &str) -> bool {
    text.trim_start().starts_with('/')
}

pub fn wib_offset() -> FixedOffset {
    FixedOffset::east_opt(7 * 3600).expect("WIB offset is valid")
}

/// `2026-12-22 19:00 WIB` for a UTC-millis instant.
pub fn format_wib(now_ms: i64) -> String {
    DateTime::from_timestamp_millis(now_ms)
        .map(|at| {
            at.with_timezone(&wib_offset())
                .format("%Y-%m-%d %H:%M WIB")
                .to_string()
        })
        .unwrap_or_else(|| "unknown time".into())
}

/// Compact age: `45s`, `12m`, `3h05m`, `2d04h`.
pub fn format_age(age_ms: i64) -> String {
    let seconds = (age_ms.max(0)) / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h{:02}m", seconds / 3600, (seconds % 3600) / 60)
    } else {
        format!("{}d{:02}h", seconds / 86_400, (seconds % 86_400) / 3600)
    }
}

/// Next scheduled research-cycle instant strictly after `now`, from
/// enabled schedule definitions `(hour, minute, weekdays)` in WIB
/// (Monday is bit zero). Pure; the caller reads definitions from storage.
pub fn next_schedule(schedules: &[(u8, u8, u8)], now_ms: i64) -> Option<i64> {
    let offset = wib_offset();
    let today = DateTime::from_timestamp_millis(now_ms)?
        .with_timezone(&offset)
        .date_naive();
    let mut best: Option<i64> = None;
    for day_offset in 0..8 {
        let day = today.checked_add_signed(chrono::Duration::days(day_offset))?;
        for &(hour, minute, weekdays) in schedules {
            if weekdays & (1 << day.weekday().num_days_from_monday()) == 0 {
                continue;
            }
            let local = day.and_hms_opt(u32::from(hour), u32::from(minute), 0)?;
            let instant = offset
                .from_local_datetime(&local)
                .single()?
                .timestamp_millis();
            if instant > now_ms && best.is_none_or(|current| instant < current) {
                best = Some(instant);
            }
        }
    }
    best
}

/// Result of one inbox-processing pass: rows handled plus interactive
/// feedback for the sender worker, in dispatch order (answers first
/// within each update, so spinners stop promptly).
pub struct ProcessOutcome {
    pub handled: usize,
    pub outbound: Vec<Outbound>,
}

struct Handled {
    result: Value,
    outbound: Vec<Outbound>,
    draft: Option<i64>,
    revision: Option<u32>,
    /// Plain-text reply path only: also enqueue the legacy status-card
    /// response, exactly as before buttons existed.
    status_response: bool,
}
impl Handled {
    fn new(result: Value) -> Self {
        Self {
            result,
            outbound: Vec::new(),
            draft: None,
            revision: None,
            status_response: false,
        }
    }
}

fn current_namespace(tx: &rusqlite::Transaction<'_>) -> Result<String, StoreError> {
    Ok(
        tx.query_row("SELECT review_namespace FROM service_state", [], |r| {
            r.get(0)
        })?,
    )
}

fn draft_state(
    tx: &rusqlite::Transaction<'_>,
    draft: i64,
) -> Result<Option<(u32, String)>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT current_revision,lifecycle FROM drafts WHERE id=?1",
            [draft],
            |r| Ok((r.get::<_, Option<u32>>(0)?.unwrap_or(0), r.get(1)?)),
        )
        .optional()?)
}

/// Latest confirmed controls message for a draft/revision, if sent.
fn controls_message_id(
    tx: &rusqlite::Transaction<'_>,
    draft: i64,
    revision: u32,
) -> Result<Option<i64>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT p.telegram_message_id FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id \
             WHERE d.draft_id=?1 AND d.revision=?2 AND p.purpose='controls' AND p.state='sent' \
             ORDER BY p.id DESC LIMIT 1",
            params![draft, revision],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

/// Edit the controls message to its final state with buttons removed.
fn final_controls(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    draft: i64,
    revision: u32,
    state_line: &str,
) -> Result<Option<Outbound>, StoreError> {
    Ok(
        controls_message_id(tx, draft, revision)?.map(|message_id| Outbound::EditText {
            message_id,
            text: final_text(namespace, draft, revision, state_line),
            markup: Some(empty_keyboard()),
        }),
    )
}

/// Apply one review action through the shared state machine, with the
/// same savepoint isolation the text-command path uses: a blocked
/// prerequisite or stored-input failure (R2: `Payload` from a
/// wrong-shape stored plan/result parse, matching the sibling
/// `process_commands` catch) rejects this action only, never the
/// inbox row. `Schema` rides along via `is_stored_input()`
/// deliberately (R7): no per-action producer exists today, and if
/// one appears, rejecting this action with a recorded reason beats
/// poisoning the drain. Systemic errors still propagate.
#[allow(clippy::too_many_arguments)]
fn apply_action(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    draft: i64,
    revision: u32,
    action: &Action,
    request_id: &str,
    actor: &str,
    ctx: &BotContext,
    now: i64,
) -> Result<Value, StoreError> {
    tx.execute_batch("SAVEPOINT human_review_action")?;
    match review::apply(
        tx,
        &ReviewRequest {
            namespace,
            draft,
            revision,
            action,
            request_id,
            actor,
            job_cap: ctx.job_cap,
            draft_cap: ctx.draft_cap,
            now,
        },
    ) {
        Ok(result) => {
            tx.execute_batch("RELEASE human_review_action")?;
            Ok(result)
        }
        Err(error)
            if error.is_stored_input()
                || matches!(
                    error,
                    StoreError::Blocked | StoreError::QueueFull | StoreError::Conflict
                ) =>
        {
            tx.execute_batch("ROLLBACK TO human_review_action; RELEASE human_review_action")?;
            Ok(json!({"status":"rejected","reason":"REVIEW_PREREQUISITE_BLOCKED"}))
        }
        Err(error) => {
            // Release the savepoint so the caller's transaction is
            // not left with a dangling savepoint on systemic errors.
            let _ =
                tx.execute_batch("ROLLBACK TO human_review_action; RELEASE human_review_action");
            Err(error)
        }
    }
}

/// Plain-language toast for a review-action result.
fn toast_for(result: &Value, applied: &str) -> String {
    // A deterministic button request_id replays as already_applied with
    // the original result nested inside.
    if result["status"] == "already_applied" && result["result"].is_object() {
        let inner = &result["result"];
        return if inner["status"] == "rejected" {
            format!("Already tried: {}", toast_for(inner, applied))
        } else {
            "Already done — nothing changed.".into()
        };
    }
    let inner = result;
    match inner["status"].as_str() {
        Some("applied") => applied.to_string(),
        Some("already_applied") => "Already done — nothing changed.".into(),
        Some("conflict") => "Stale card: the draft moved to a newer revision.".into(),
        _ => match inner["reason"].as_str() {
            Some("VALIDATION_FAILED") => {
                "Validation failed; the current draft is unchanged.".into()
            }
            Some("REVIEW_NOT_CURRENT_OR_INCOMPLETE") => {
                "Not current anymore; nothing was approved.".into()
            }
            Some("REVIEW_TERMINAL") => "This draft is already closed.".into(),
            Some("REVIEW_EXPIRED") => {
                "Review window expired (4 hours from delivery); nothing was applied.".into()
            }
            Some("NOT_AWAITING_REVIEW") => "Draft is not awaiting review; buttons are off.".into(),
            Some("CLOCK_BLOCKED") => "Blocked: clock problem on the controller.".into(),
            Some("EVIDENCE_NOT_CURRENT") => "Evidence is stale; cannot regenerate from it.".into(),
            Some("UNKNOWN_CANDIDATE") => "That candidate no longer exists.".into(),
            Some("REVIEW_PREREQUISITE_BLOCKED") => {
                "Blocked by a prerequisite (queue full or not ready).".into()
            }
            _ => "Not applied.".into(),
        },
    }
}

/// The 4-hour review gate every review surface shares (N18):
/// callbacks enforced it, text replies and pending prompts did not,
/// so owner text reject/regenerate (and a pending reject/edit inside
/// its 15-minute TTL) applied after the deadline, before the sweep.
/// `None` deadline (no such revision) is not expired here; the
/// lifecycle/revision checks decide those rows.
fn review_window_expired(
    tx: &rusqlite::Transaction<'_>,
    draft: i64,
    revision: u32,
    now: i64,
) -> Result<bool, StoreError> {
    Ok(deliver::review_deadline(tx, draft, revision)?.is_some_and(|deadline| now >= deadline))
}

fn answer(callback_id: &str, text: Option<String>) -> Outbound {
    Outbound::Answer {
        callback_id: callback_id.to_string(),
        text,
    }
}

/// Handle one authorized callback query. Every path answers the
/// callback; stale or malformed taps change nothing.
#[allow(clippy::too_many_arguments)]
fn handle_callback(
    tx: &rusqlite::Transaction<'_>,
    update: &Value,
    bot: i64,
    user: i64,
    ctx: &BotContext,
    now: i64,
) -> Result<Handled, StoreError> {
    let callback = &update["callback_query"];
    let callback_id = super::receive::callback_id(update).unwrap_or_default();
    let data = callback["data"].as_str().unwrap_or("");
    let Some(tap) = decode_callback(data) else {
        let mut handled = Handled::new(json!({"status":"rejected","reason":"MALFORMED_CALLBACK"}));
        handled
            .outbound
            .push(answer(&callback_id, Some("Button not recognized.".into())));
        return Ok(handled);
    };
    let mut handled = Handled::new(json!({"status":"rejected","reason":"STALE_CALLBACK"}));
    handled.draft = Some(tap.draft);
    handled.revision = Some(tap.revision);
    let namespace = current_namespace(tx)?;
    let message_id = callback["message"]["message_id"].as_i64();
    // Cancel is bound to the pending prompt, not to the controls card.
    if tap.action == CallbackAction::CancelInput {
        let mut state = deliver::state(tx)?;
        let matches = state.pending_input.as_ref().is_some_and(|pending| {
            pending.draft == tap.draft
                && pending.revision == tap.revision
                && pending.namespace == namespace
                && tap.namespace == namespace
        });
        if matches {
            state.pending_input = None;
            deliver::save_state(tx, &state)?;
            handled.result = json!({"status":"applied","action":"cancel_input"});
            handled
                .outbound
                .push(answer(&callback_id, Some("Cancelled.".into())));
            if let Some(message_id) = message_id {
                handled.outbound.push(Outbound::EditText {
                    message_id,
                    text: final_text(&namespace, tap.draft, tap.revision, "Prompt cancelled."),
                    markup: Some(empty_keyboard()),
                });
            }
        } else {
            handled
                .outbound
                .push(answer(&callback_id, Some("Nothing to cancel.".into())));
        }
        return Ok(handled);
    }
    // Fail closed on namespace, revision, lifecycle, and card identity.
    let state = draft_state(tx, tap.draft)?;
    let stale = |handled: &mut Handled, toast: &str| {
        handled
            .outbound
            .push(answer(&callback_id, Some(toast.to_string())));
    };
    if tap.namespace != namespace {
        stale(&mut handled, "Old card from a previous installation.");
        return Ok(handled);
    }
    let Some((current_revision, lifecycle)) = state else {
        stale(&mut handled, "Unknown draft.");
        return Ok(handled);
    };
    if current_revision != tap.revision {
        handled.result = json!({"status":"conflict","reason":"VERSION_CONFLICT","current_revision":current_revision});
        stale(
            &mut handled,
            "Stale card: the draft moved to a newer revision.",
        );
        if let Some(message_id) = message_id {
            handled.outbound.push(Outbound::EditMarkup {
                message_id,
                markup: empty_keyboard(),
            });
        }
        return Ok(handled);
    }
    if lifecycle != "awaiting_review" {
        handled.result =
            json!({"status":"rejected","reason":"NOT_AWAITING_REVIEW","state":lifecycle});
        stale(
            &mut handled,
            &format!("Draft is {lifecycle}; buttons are off."),
        );
        if let Some(message_id) = message_id {
            handled.outbound.push(Outbound::EditMarkup {
                message_id,
                markup: empty_keyboard(),
            });
        }
        return Ok(handled);
    }
    // The tap must come from the confirmed controls message we sent for
    // this revision — not a duplicate, a forward, or an unconfirmed send.
    if controls_message_id(tx, tap.draft, tap.revision)? != message_id || message_id.is_none() {
        stale(
            &mut handled,
            "Card not confirmed; reply with a text command instead.",
        );
        return Ok(handled);
    }
    let message_id = message_id.unwrap();
    // Review window (4 hours from delivery) passed but the expiry
    // sweep has not run yet: fail closed and strip the buttons now.
    if review_window_expired(tx, tap.draft, tap.revision, now)? {
        handled.result = json!({"status":"rejected","reason":"REVIEW_EXPIRED","state":lifecycle});
        stale(
            &mut handled,
            "Review window expired (4 hours from delivery); buttons are off.",
        );
        handled.outbound.push(Outbound::EditMarkup {
            message_id,
            markup: empty_keyboard(),
        });
        return Ok(handled);
    }
    let actor = format!("telegram:{user}");
    // Deterministic request IDs make a double-tap replay as
    // already_applied inside the shared state machine instead of
    // applying twice (notably Regenerate, which leaves the lifecycle
    // awaiting_review). A deliberate repeat stays available as a text
    // command, whose request ID is per-update.
    let request_id = format!(
        "cb:{}:{}:{}:{}",
        tap.draft,
        tap.revision,
        tap.action.name(),
        tap.index
    );
    let _ = bot;
    match tap.action {
        CallbackAction::View => {
            let views = candidate_views(tx, tap.draft, tap.revision)?;
            let Some(views) = views.filter(|views| tap.index < views.len()) else {
                stale(&mut handled, "That candidate no longer exists.");
                return Ok(handled);
            };
            let view = &views[tap.index];
            let current_id = views[current_index(&views)].candidate_id.clone();
            handled.result =
                json!({"status":"applied","action":"view","index":tap.index,"total":view.total});
            handled.outbound.push(answer(
                &callback_id,
                Some(format!("Candidate {}/{}", tap.index + 1, view.total)),
            ));
            handled.outbound.push(Outbound::EditText {
                message_id,
                text: carousel_text(&namespace, tap.draft, tap.revision, view, &current_id),
                markup: Some(review_keyboard(
                    &namespace,
                    tap.draft,
                    tap.revision,
                    Some(view),
                )),
            });
        }
        CallbackAction::Promote => {
            let views = candidate_views(tx, tap.draft, tap.revision)?;
            let Some(view) = views
                .as_ref()
                .and_then(|views| views.get(tap.index))
                .cloned()
            else {
                stale(&mut handled, "That candidate no longer exists.");
                return Ok(handled);
            };
            if view.is_current {
                handled.result = json!({"status":"already_applied","reason":"ALREADY_CURRENT"});
                handled.outbound.push(answer(
                    &callback_id,
                    Some("That candidate is already the current copy.".into()),
                ));
                return Ok(handled);
            }
            let result = apply_action(
                tx,
                &namespace,
                tap.draft,
                tap.revision,
                &Action::Promote {
                    candidate_id: view.candidate_id.clone(),
                },
                &request_id,
                &actor,
                ctx,
                now,
            )?;
            handled.outbound.push(answer(
                &callback_id,
                Some(toast_for(
                    &result,
                    &format!("Promoted {}; new card follows.", view.candidate_id),
                )),
            ));
            if result["status"] == "applied" {
                if let Some(edit) = final_controls(
                    tx,
                    &namespace,
                    tap.draft,
                    tap.revision,
                    &format!(
                        "Candidate {} promoted. This revision is superseded; review the new package.",
                        view.candidate_id
                    ),
                )? {
                    handled.outbound.push(edit);
                }
            }
            handled.result = result;
        }
        CallbackAction::Approve | CallbackAction::Regenerate => {
            let (action, applied, final_line) = if tap.action == CallbackAction::Approve {
                (
                    Action::Approve,
                    "Approved: ready to copy manually.",
                    "Ready: human checklist asserted. Manually copy the text yourself, then reply shared.",
                )
            } else {
                (
                    Action::Regenerate,
                    "Regeneration queued as a fresh cycle.",
                    "Regeneration queued. This card stays reviewable until the replacement lands.",
                )
            };
            let result = apply_action(
                tx,
                &namespace,
                tap.draft,
                tap.revision,
                &action,
                &request_id,
                &actor,
                ctx,
                now,
            )?;
            handled
                .outbound
                .push(answer(&callback_id, Some(toast_for(&result, applied))));
            // Approve leaves awaiting_review: buttons come off in place.
            // Regenerate keeps this revision reviewable, buttons stay.
            if tap.action == CallbackAction::Approve
                && matches!(
                    result["status"].as_str(),
                    Some("applied" | "already_applied")
                )
            {
                if let Some(edit) =
                    final_controls(tx, &namespace, tap.draft, tap.revision, final_line)?
                {
                    handled.outbound.push(edit);
                }
            }
            handled.result = result;
        }
        CallbackAction::Edit | CallbackAction::Reject => {
            let kind = if tap.action == CallbackAction::Edit {
                "edit"
            } else {
                "reject"
            };
            let mut state = deliver::state(tx)?;
            let replaced = state.pending_input.is_some();
            state.pending_input = Some(PendingInput {
                kind: kind.into(),
                draft: tap.draft,
                revision: tap.revision,
                namespace: namespace.clone(),
                expires_at: now + PENDING_INPUT_TTL_MS,
            });
            deliver::save_state(tx, &state)?;
            handled.result = json!({"status":"applied","action":format!("{kind}_prompt")});
            handled.outbound.push(answer(
                &callback_id,
                Some(if kind == "edit" {
                    "Send the replacement text.".into()
                } else {
                    "Send the rejection reason.".into()
                }),
            ));
            let prompt = if kind == "edit" {
                format!(
                    "Edit draft {} revision {}: send the full replacement text as your next message (plain message, not a reply). It goes through the same validation as the text edit command. /cancel or the button below aborts. Prompt expires in 15 minutes.{}",
                    tap.draft,
                    tap.revision,
                    if replaced { " Previous prompt replaced." } else { "" }
                )
            } else {
                format!(
                    "Reject draft {} revision {}: send the reason as your next message (plain message, not a reply). /cancel or the button below aborts. Prompt expires in 15 minutes.{}",
                    tap.draft,
                    tap.revision,
                    if replaced { " Previous prompt replaced." } else { "" }
                )
            };
            handled.outbound.push(Outbound::Reply {
                text: prompt,
                markup: Some(cancel_keyboard(&namespace, tap.draft, tap.revision)),
            });
        }
        CallbackAction::CancelInput => unreachable!("handled above"),
    }
    Ok(handled)
}

/// Resolve a reply anchor: exact stored payload first (legacy), then
/// the confirmed Telegram message ID, so replies still anchor after the
/// controls/card text was edited in place (carousel, final state).
fn reply_anchor(
    tx: &rusqlite::Transaction<'_>,
    bot: i64,
    reply: &Value,
) -> Result<Option<(i64, u32, String)>, StoreError> {
    if reply["from"]["id"].as_i64() != Some(bot) || reply["from"]["is_bot"] != true {
        return Ok(None);
    }
    let payload = reply["text"].as_str().unwrap_or("");
    let namespace = payload.split_whitespace().nth(1).unwrap_or("").to_string();
    let exact: Option<(i64, u32)> = tx
        .query_row(
            "SELECT d.draft_id,d.revision FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id \
             WHERE p.payload_hash=?1 AND p.payload=?2 AND (p.telegram_message_id=?3 OR p.state='uncertain') \
             ORDER BY p.id DESC LIMIT 1",
            params![
                content_hash(payload.as_bytes()),
                payload,
                reply["message_id"].as_i64()
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((draft, revision)) = exact {
        return Ok(Some((draft, revision, namespace)));
    }
    let Some(message_id) = reply["message_id"].as_i64().filter(|id| *id > 0) else {
        return Ok(None);
    };
    let by_id: Option<(i64, u32)> = tx
        .query_row(
            "SELECT d.draft_id,d.revision FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id \
             WHERE p.telegram_message_id=?1 AND p.state='sent' ORDER BY p.id DESC LIMIT 1",
            [message_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(by_id.map(|(draft, revision)| (draft, revision, namespace)))
}

fn status_text(
    tx: &rusqlite::Transaction<'_>,
    ctx: &BotContext,
    now: i64,
) -> Result<String, StoreError> {
    let (paused, clock_blocked): (bool, bool) = tx.query_row(
        "SELECT generation_paused,clock_blocked FROM service_state",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let awaiting: i64 = tx.query_row(
        "SELECT count(*) FROM drafts WHERE lifecycle='awaiting_review'",
        [],
        |r| r.get(0),
    )?;
    let active_jobs: i64 = tx.query_row(
        "SELECT count(*) FROM jobs WHERE stage IN('queued','preparing','fetching','evidence_ready','generating','candidate_saved','validating','repair_queued','retry_wait','blocked')",
        [],
        |r| r.get(0),
    )?;
    let day_wib = wib_day(now).unwrap_or_default();
    let counted: i64 = tx
        .query_row(
            "SELECT tokens FROM provider_token_usage WHERE day_wib=?1 AND provider=?2",
            params![day_wib, ctx.provider_name],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let utc_day = DateTime::from_timestamp_millis(now)
        .map(|at| at.format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    let attempts: i64 = tx.query_row(
        "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",
        [utc_day],
        |r| r.get(0),
    )?;
    let definitions: Vec<(u8, u8, u8)> = tx
        .prepare(
            "SELECT hour,minute,weekdays FROM schedules WHERE enabled=1 \
             AND json_extract(definition_json,'$.definition.kind')='research_cycle'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let next = next_schedule(&definitions, now)
        .map(format_wib)
        .unwrap_or_else(|| "none scheduled".into());
    let controller = if clock_blocked {
        "clock blocked"
    } else if paused {
        "paused"
    } else {
        "running"
    };
    let provider = if !ctx.provider_available {
        "not configured".to_string()
    } else if ctx.metadata_ready {
        format!("{} ({}) ready", ctx.provider_name, ctx.provider_model)
    } else {
        format!(
            "{} ({}) not ready yet",
            ctx.provider_name, ctx.provider_model
        )
    };
    // Stale bot menu (W4) is visible here; it never blocks
    // poll/send, and its retry is already scheduled.
    let tg = deliver::state(tx)?;
    let menu = if tg.menu_stale {
        format!(
            "\nBot menu: stale ({}), retry scheduled; commands still work by typing them.",
            tg.menu_error.as_deref().unwrap_or("unknown error")
        )
    } else {
        String::new()
    };
    Ok(format!(
        "Controller: {controller}. Provider: {provider}.\nBudget today: {counted}/{} counted tokens (WIB), {attempts}/{} model attempts (UTC).\nQueue: {awaiting} draft(s) awaiting review, {active_jobs} active job(s).\nNext scheduled cycle: {next}.{menu}",
        ctx.daily_token_cap, ctx.daily_attempt_cap
    ))
}

fn queue_text(tx: &rusqlite::Transaction<'_>, now: i64) -> Result<String, StoreError> {
    let rows: Vec<(i64, u32, i64)> = tx
        .prepare(
            "SELECT d.id,d.current_revision,coalesce((SELECT max(created_at) FROM short_revisions r WHERE r.draft_id=d.id AND r.revision=d.current_revision),d.created_at) \
             FROM drafts d WHERE d.lifecycle='awaiting_review' ORDER BY d.id LIMIT 20",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    if rows.is_empty() {
        return Ok("No drafts awaiting review.".into());
    }
    let mut lines = vec![format!("Awaiting review ({}):", rows.len())];
    for (draft, revision, created) in rows {
        let expiry = match deliver::review_deadline(tx, draft, revision)? {
            Some(deadline) if deadline > now => {
                format!(", expires in {}", format_age(deadline - now))
            }
            Some(_) => ", expired".to_string(),
            None => String::new(),
        };
        lines.push(format!(
            "Draft {draft} revision {revision}, age {}{expiry}",
            format_age(now - created)
        ));
    }
    Ok(lines.join("\n"))
}

/// Admit one manual research cycle through the same capacity gate as
/// the CLI, plus the bot-facing plain-reason blocks: already running,
/// budget, readiness. Never bypasses a gate to admit.
fn cycle_command(
    tx: &rusqlite::Transaction<'_>,
    ctx: &BotContext,
    now: i64,
) -> Result<(Value, String), StoreError> {
    let blocked = |reason: &str, text: String| {
        (
            json!({"status":"rejected","reason":reason,"command":"cycle"}),
            text,
        )
    };
    let (paused, clock_blocked): (bool, bool) = tx.query_row(
        "SELECT generation_paused,clock_blocked FROM service_state",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if clock_blocked {
        return Ok(blocked(
            "CLOCK_BLOCKED",
            "Cycle not started: controller clock is blocked.".into(),
        ));
    }
    if paused {
        return Ok(blocked(
            "GENERATION_PAUSED",
            "Cycle not started: generation is paused.".into(),
        ));
    }
    let active: Option<(i64, String)> = tx
        .query_row(
            "SELECT id,stage FROM jobs WHERE stage IN('queued','preparing','fetching','evidence_ready','generating','candidate_saved','validating','repair_queued','retry_wait','blocked') \
             AND json_extract(context_json,'$.kind')='research_cycle' ORDER BY id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((job, stage)) = active {
        return Ok(blocked(
            "CYCLE_ALREADY_ACTIVE",
            format!("Cycle not started: job {job} is already {stage}."),
        ));
    }
    let queued_command: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM command_inbox WHERE status='pending' AND command_type='research_cycle')",
        [],
        |r| r.get(0),
    )?;
    if queued_command {
        return Ok(blocked(
            "CYCLE_ALREADY_QUEUED",
            "Cycle not started: one is already queued from the CLI.".into(),
        ));
    }
    if !capacity(tx, ctx.job_cap, ctx.draft_cap)? {
        return Ok(blocked(
            "QUEUE_FULL",
            "Cycle not started: job/draft queue is full.".into(),
        ));
    }
    let utc_day = DateTime::from_timestamp_millis(now)
        .map(|at| at.format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    let attempts: i64 = tx.query_row(
        "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",
        [utc_day],
        |r| r.get(0),
    )?;
    if attempts >= i64::from(ctx.daily_attempt_cap) {
        return Ok(blocked(
            "DAILY_ATTEMPT_BUDGET",
            format!(
                "Cycle not started: daily model-attempt budget used ({attempts}/{}).",
                ctx.daily_attempt_cap
            ),
        ));
    }
    let day_wib = wib_day(now).unwrap_or_default();
    let counted: i64 = tx
        .query_row(
            "SELECT tokens FROM provider_token_usage WHERE day_wib=?1 AND provider=?2",
            params![day_wib, ctx.provider_name],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if ctx.daily_token_cap > 0 && counted >= ctx.daily_token_cap as i64 {
        return Ok(blocked(
            "DAILY_TOKEN_BUDGET",
            format!(
                "Cycle not started: daily token budget used ({counted}/{} counted).",
                ctx.daily_token_cap
            ),
        ));
    }
    if !ctx.provider_available {
        return Ok(blocked(
            "PROVIDER_NOT_CONFIGURED",
            "Cycle not started: no provider is configured.".into(),
        ));
    }
    if !ctx.metadata_ready {
        return Ok(blocked(
            "PROVIDER_NOT_READY",
            "Cycle not started: provider readiness check has not passed yet.".into(),
        ));
    }
    let cycle_id = format!("cycle-{now}");
    let job = admit_cycle(tx, now, &cycle_id, None, None, None)?;
    Ok((
        json!({"status":"applied","command":"cycle","job_id":job,"cycle_id":cycle_id}),
        format!("Cycle queued: job {job} ({cycle_id}). The review card follows here."),
    ))
}

fn command_reply(
    tx: &rusqlite::Transaction<'_>,
    command: BotCommand,
    ctx: &BotContext,
    now: i64,
) -> Result<(Value, String), StoreError> {
    Ok(match command {
        BotCommand::Status => (
            json!({"status":"applied","command":"status"}),
            status_text(tx, ctx, now)?,
        ),
        BotCommand::Queue => (
            json!({"status":"applied","command":"queue"}),
            queue_text(tx, now)?,
        ),
        BotCommand::Cycle => cycle_command(tx, ctx, now)?,
        BotCommand::Cancel => (
            json!({"status":"applied","command":"cancel"}),
            "Nothing to cancel.".into(),
        ),
    })
}

/// Consume the pending prompt with this message text (edit replacement
/// or reject reason) through the shared review-action path.
#[allow(clippy::too_many_arguments)]
fn consume_pending(
    tx: &rusqlite::Transaction<'_>,
    pending: &PendingInput,
    text: &str,
    user: i64,
    update_id: &Value,
    bot: i64,
    ctx: &BotContext,
    now: i64,
) -> Result<Handled, StoreError> {
    let mut handled = Handled::new(json!({"status":"rejected","reason":"PENDING_STALE"}));
    handled.draft = Some(pending.draft);
    handled.revision = Some(pending.revision);
    let namespace = current_namespace(tx)?;
    let clear = |tx: &rusqlite::Transaction<'_>| -> Result<(), StoreError> {
        let mut state = deliver::state(tx)?;
        state.pending_input = None;
        deliver::save_state(tx, &state)
    };
    if pending.namespace != namespace {
        clear(tx)?;
        handled.outbound.push(Outbound::Reply {
            text:
                "That prompt is from a previous installation; tap Edit/Reject on the current card."
                    .into(),
            markup: None,
        });
        return Ok(handled);
    }
    let state = draft_state(tx, pending.draft)?;
    if state.as_ref().is_none_or(|(revision, lifecycle)| {
        *revision != pending.revision || lifecycle != "awaiting_review"
    }) {
        clear(tx)?;
        let lifecycle = state
            .map(|(_, lifecycle)| lifecycle)
            .unwrap_or_else(|| "unknown".into());
        handled.outbound.push(Outbound::Reply {
            text: format!(
                "Draft {} is no longer awaiting review ({lifecycle}); prompt dropped, nothing changed.",
                pending.draft
            ),
            markup: None,
        });
        return Ok(handled);
    }
    // 4-hour review gate (N18): the prompt's own 15-minute TTL does
    // not extend the review window.
    if review_window_expired(tx, pending.draft, pending.revision, now)? {
        clear(tx)?;
        handled.result = json!({"status":"rejected","reason":"REVIEW_EXPIRED"});
        handled.outbound.push(Outbound::Reply {
            text: format!(
                "Review window expired (4 hours from delivery); draft {} {} was not applied.",
                pending.draft,
                if pending.is_edit() { "edit" } else { "reject" }
            ),
            markup: None,
        });
        return Ok(handled);
    }
    if text.trim().is_empty() {
        // Keep the prompt: a sticker/photo is not an edit. Empty or
        // oversized text that does arrive is decided by the existing
        // edit validation below, not by a second rule here.
        handled.result = json!({"status":"rejected","reason":"EMPTY_INPUT"});
        handled.outbound.push(Outbound::Reply {
            text: if pending.is_edit() {
                "Send the replacement text, or /cancel.".into()
            } else {
                "Send the rejection reason, or /cancel.".into()
            },
            markup: None,
        });
        return Ok(handled);
    }
    let action = if pending.is_edit() {
        Action::Edit { text: text.into() }
    } else {
        Action::Reject {
            reason: text.into(),
        }
    };
    let result = apply_action(
        tx,
        &namespace,
        pending.draft,
        pending.revision,
        &action,
        &format!("update:{bot}:{update_id}"),
        &format!("telegram:{user}"),
        ctx,
        now,
    )?;
    match result["status"].as_str() {
        Some("applied") => {
            clear(tx)?;
            if pending.is_edit() {
                let next = result["revision"].as_u64().unwrap_or(0);
                handled.outbound.push(Outbound::Reply {
                    text: format!("Edit applied as revision {next}; review the new package."),
                    markup: None,
                });
                if let Some(edit) = final_controls(
                    tx,
                    &namespace,
                    pending.draft,
                    pending.revision,
                    &format!("Superseded by human edit revision {next}."),
                )? {
                    handled.outbound.push(edit);
                }
            } else {
                handled.outbound.push(Outbound::Reply {
                    text: "Rejected by human review.".into(),
                    markup: None,
                });
                if let Some(edit) = final_controls(
                    tx,
                    &namespace,
                    pending.draft,
                    pending.revision,
                    "Rejected by human review.",
                )? {
                    handled.outbound.push(edit);
                }
            }
        }
        Some("already_applied") => {
            clear(tx)?;
            handled.outbound.push(Outbound::Reply {
                text: "Unchanged text; nothing to apply.".into(),
                markup: None,
            });
        }
        _ => {
            // Validation failure keeps the draft awaiting review and the
            // prompt open for a corrected message until expiry/cancel.
            let mut lines = vec![format!(
                "{} not applied ({}). Draft {} is still awaiting review; send corrected text or /cancel.",
                if pending.is_edit() { "Edit" } else { "Reject" },
                result["reason"].as_str().unwrap_or("rejected"),
                pending.draft
            )];
            if let Some(violations) = result["report"]["violations"].as_array() {
                for violation in violations.iter().take(3) {
                    if let (Some(rule), Some(explanation)) = (
                        violation["rule_id"].as_str(),
                        violation["explanation"].as_str(),
                    ) {
                        lines.push(format!("- {rule}: {explanation}"));
                    }
                }
            }
            handled.outbound.push(Outbound::Reply {
                text: lines.join("\n"),
                markup: None,
            });
        }
    }
    handled.result = result;
    Ok(handled)
}

/// Handle one authorized message: pending prompt first (with command /
/// reply-action escape hatches), then slash commands, then the legacy
/// plain-text reply commands unchanged.
#[allow(clippy::too_many_arguments)]
fn handle_message(
    tx: &rusqlite::Transaction<'_>,
    update: &Value,
    bot: i64,
    user: i64,
    ctx: &BotContext,
    now: i64,
) -> Result<Handled, StoreError> {
    let message = &update["message"];
    let text = message["text"].as_str().unwrap_or("");
    let reply = &message["reply_to_message"];
    let anchor = reply_anchor(tx, bot, reply)?;
    let mut notes: Vec<String> = Vec::new();

    let mut state = deliver::state(tx)?;
    if let Some(pending) = state.pending_input.clone() {
        if now > pending.expires_at {
            state.pending_input = None;
            deliver::save_state(tx, &state)?;
            if parse_command(text).is_none() && anchor.is_none() {
                let mut handled =
                    Handled::new(json!({"status":"rejected","reason":"PENDING_INPUT_EXPIRED"}));
                handled.draft = Some(pending.draft);
                handled.revision = Some(pending.revision);
                handled.outbound.push(Outbound::Reply {
                    text: format!(
                        "The {} prompt for draft {} expired; tap {} again on the card.",
                        pending.kind,
                        pending.draft,
                        if pending.is_edit() { "Edit" } else { "Reject" }
                    ),
                    markup: None,
                });
                return Ok(handled);
            }
            notes.push("Expired prompt dropped.".into());
        } else if parse_command(text) == Some(BotCommand::Cancel) {
            state.pending_input = None;
            deliver::save_state(tx, &state)?;
            let mut handled = Handled::new(json!({"status":"applied","command":"cancel"}));
            handled.draft = Some(pending.draft);
            handled.revision = Some(pending.revision);
            handled.outbound.push(Outbound::Reply {
                text: format!("{} prompt cancelled.", pending.kind),
                markup: None,
            });
            return Ok(handled);
        } else if looks_like_command(text) {
            // A command instead of edit text cancels the prompt; the
            // command itself still runs.
            state.pending_input = None;
            deliver::save_state(tx, &state)?;
            notes.push(format!("{} prompt cancelled.", pending.kind));
        } else if anchor.as_ref().is_some_and(|(draft, revision, _)| {
            review::parse_action(text, *draft, *revision).is_ok()
                || matches!(
                    text.split_whitespace()
                        .next()
                        .map(|verb| verb.trim_start_matches('/')),
                    Some("found" | "resend")
                )
        }) {
            state.pending_input = None;
            deliver::save_state(tx, &state)?;
            notes.push(format!("{} prompt cancelled.", pending.kind));
        } else {
            return consume_pending(
                tx,
                &pending,
                text,
                user,
                &update["update_id"],
                bot,
                ctx,
                now,
            );
        }
    }

    if let Some(command) = parse_command(text) {
        let (result, reply_text) = command_reply(tx, command, ctx, now)?;
        let mut handled = Handled::new(result);
        let prefix = if notes.is_empty() {
            String::new()
        } else {
            format!("{} ", notes.join(" "))
        };
        handled.outbound.push(Outbound::Reply {
            text: format!("{prefix}{reply_text}"),
            markup: None,
        });
        return Ok(handled);
    }
    if looks_like_command(text) && anchor.is_none() {
        let mut handled = Handled::new(json!({"status":"rejected","reason":"UNKNOWN_COMMAND"}));
        handled.outbound.push(Outbound::Reply {
            text: "Unknown command. Use /status, /queue, /cycle, or /cancel; review actions are the card buttons or a reply to the card.".into(),
            markup: None,
        });
        return Ok(handled);
    }

    // Legacy plain-text reply commands, unchanged semantics.
    let Some((draft, revision, namespace)) = anchor else {
        let mut handled = Handled::new(
            json!({"status":"rejected","reason":"UNKNOWN_NAMESPACE_OR_REVISION_REPLY"}),
        );
        handled.outbound.push(Outbound::Reply {
            text: "Reply to a review card with approve / reject <reason> / edit <text> / regenerate, use the card buttons, or /status /queue /cycle.".into(),
            markup: None,
        });
        return Ok(handled);
    };
    let mut handled = Handled::new(json!({"status":"rejected","reason":"INVALID_REVIEW_COMMAND"}));
    handled.draft = Some(draft);
    handled.revision = Some(revision);
    handled.status_response = true;
    let payload = reply["text"].as_str().unwrap_or("");
    let reconciliation = text
        .split_whitespace()
        .next()
        .map(|verb| verb.trim_start_matches('/'));
    if matches!(reconciliation, Some("found" | "resend")) {
        let requested = text
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse::<i64>().ok());
        handled.result = if let Some(part) = requested {
            let exact: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE p.id=?1 AND d.draft_id=?2 AND d.revision=?3 AND p.payload_hash=?4)",
                params![part, draft, revision, content_hash(payload.as_bytes())],
                |r| r.get(0),
            )?;
            if exact && namespace == current_namespace(tx)? {
                if reconciliation == Some("found") {
                    match review::found(tx, part, reply["message_id"].as_i64(), now) {
                        Ok(result) => result,
                        Err(error) if error.is_stored_input() => {
                            json!({"status":"rejected","reason":"FOUND_BLOCKED"})
                        }
                        Err(error) => return Err(error),
                    }
                } else {
                    match review::resend(tx, part, "telegram", now) {
                        Ok(result) => result,
                        Err(error)
                            if error.is_stored_input() || matches!(error, StoreError::Blocked) =>
                        {
                            json!({"status":"rejected","reason":"RESEND_BLOCKED"})
                        }
                        Err(error) => return Err(error),
                    }
                }
            } else {
                json!({"status":"rejected","reason":"PART_REPLY_MISMATCH"})
            }
        } else {
            json!({"status":"rejected","reason":"INVALID_PART_ID"})
        };
        return Ok(handled);
    }
    let parsed = review::parse_action(text, draft, revision);
    // 4-hour review gate (N18): text reject/regenerate/edit/promote
    // on an awaiting_review draft respect the same deadline the
    // buttons enforce. Approve keeps its existing currentness gate;
    // shared is a post-ready disposition and is not gated here.
    let expired_gate = match &parsed {
        Ok(
            Action::Reject { .. }
            | Action::Regenerate
            | Action::Edit { .. }
            | Action::Promote { .. },
        ) => {
            draft_state(tx, draft)?.is_some_and(|(current, lifecycle)| {
                current == revision && lifecycle == "awaiting_review"
            }) && review_window_expired(tx, draft, revision, now)?
        }
        _ => false,
    };
    match parsed {
        Ok(_) if expired_gate => {
            handled.result = json!({"status":"rejected","reason":"REVIEW_EXPIRED"});
            handled.outbound.push(Outbound::Reply {
                text: "Review window expired (4 hours from delivery); nothing was applied.".into(),
                markup: None,
            });
        }
        Ok(action) => {
            let result = apply_action(
                tx,
                &namespace,
                draft,
                revision,
                &action,
                &format!("update:{bot}:{}", update["update_id"]),
                &format!("telegram:{user}"),
                ctx,
                now,
            )?;
            // A text action that closes or supersedes the revision also
            // takes the buttons off the controls message in place.
            let closed = matches!(action, Action::Approve | Action::Reject { .. })
                && matches!(
                    result["status"].as_str(),
                    Some("applied" | "already_applied")
                );
            let superseded = matches!(action, Action::Edit { .. } | Action::Promote { .. })
                && result["status"] == "applied";
            if closed || superseded {
                let line = match &action {
                    Action::Approve => {
                        "Ready: human checklist asserted. Manually copy the text yourself, then reply shared."
                    }
                    Action::Reject { .. } => "Rejected by human review.",
                    _ => "Superseded by a newer revision; review the new package.",
                };
                if let Some(edit) = final_controls(tx, &namespace, draft, revision, line)? {
                    handled.outbound.push(edit);
                }
            }
            handled.result = result;
        }
        Err(reason) => {
            handled.result = json!({"status":"rejected","reason":reason});
        }
    }
    if !notes.is_empty() {
        handled.outbound.push(Outbound::Reply {
            text: notes.join(" "),
            markup: None,
        });
    }
    Ok(handled)
}

fn error_kind(error: &StoreError) -> &'static str {
    match error {
        StoreError::Sql(_) => "sql",
        StoreError::Io(_) => "io",
        StoreError::Schema => "schema",
        StoreError::Permissions => "permissions",
        StoreError::AlreadyRunning => "already_running",
        StoreError::Conflict => "conflict",
        StoreError::Blocked => "blocked",
        StoreError::QueueFull => "queue_full",
        StoreError::Input => "input",
        StoreError::Payload(_) => "payload",
        StoreError::Injected => "injected",
    }
}

/// Dead-letter one inbox row (N4): mark it handled with a recorded
/// `quarantined` outcome so later rows process and restart does not
/// re-enter it. The raw update is retained for operator inspection.
fn quarantine_inbox(
    store: &mut Store,
    inbox: i64,
    now: i64,
    user: Option<i64>,
    error: &StoreError,
) -> Result<(), StoreError> {
    let kind = error_kind(error);
    store.write(
        now,
        "telegram_inbox_quarantined",
        Some(inbox),
        json!({"error": kind}),
        |tx| {
            tx.execute(
                "UPDATE telegram_inbox SET handled_at=?1,parsing_result=?2,actor_id=?3,outcome='quarantined' WHERE id=?4 AND handled_at IS NULL",
                params![
                    now,
                    json!({"status":"quarantined","reason":"HANDLER_ERROR","error":kind})
                        .to_string(),
                    user,
                    inbox
                ],
            )?;
            counter(tx, "x_alpha_telegram_inbox_quarantined_total", "", 1)?;
            Ok(())
        },
    )
}

/// Process unhandled inbox rows: callbacks, commands, pending prompts,
/// and legacy text replies. Authorization is rechecked here even though
/// ingress already filtered; unauthorized callbacks are answered
/// silently and change nothing.
///
/// One unprocessable row must not poison all Telegram processing
/// (N4): a row whose raw payload no longer parses, or whose handler
/// fails with a per-row error (stored input, blocked prerequisite,
/// queue-full, conflict), is quarantined with a recorded outcome and
/// later rows still process. Systemic storage errors
/// (Sql/Io/Permissions/AlreadyRunning/Injected) still propagate, and
/// corrupt global Telegram state fails the drain before any row is
/// touched, preserving the inbox for after the state is repaired.
pub fn process_inbox(
    store: &mut Store,
    authorized: Option<i64>,
    chat: Option<i64>,
    now: i64,
    ctx: &BotContext,
) -> Result<ProcessOutcome, StoreError> {
    // Global-state preflight: corrupt telegram_json is not one row's
    // fault. Fail before touching rows so human actions stay queued
    // instead of being dead-lettered one by one.
    deliver::state(store.read())?;
    let rows: Vec<(i64, i64, Vec<u8>)> = store
        .read()
        .prepare("SELECT id,bot_id,raw FROM telegram_inbox WHERE handled_at IS NULL ORDER BY id LIMIT 100")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut outbound = Vec::new();
    for (inbox, bot, raw) in &rows {
        let update: Value = match serde_json::from_slice(raw) {
            Ok(update) => update,
            Err(error) => {
                quarantine_inbox(store, *inbox, now, None, &StoreError::Payload(error))?;
                continue;
            }
        };
        let allowed = super::receive::authorized_update(&update, authorized, chat);
        let is_callback =
            update["callback_query"].is_object() || update["callback_id"].as_str().is_some();
        let user = if update["callback_query"].is_object() {
            update["callback_query"]["from"]["id"].as_i64()
        } else {
            update["message"]["from"]["id"].as_i64()
        };
        let mut row_outbound = Vec::new();
        let written = store.write(
            now,
            "telegram_inbox_handled",
            Some(*inbox),
            json!({"ignored_ingress":!allowed}),
            |tx| {
                let handled = if !allowed {
                    let mut handled =
                        Handled::new(json!({"status":"ignored","reason":"UNAUTHORIZED_OR_IRRELEVANT"}));
                    // Every callback is answered, unauthorized silently:
                    // the spinner stops and no state leaks.
                    if let Some(callback_id) = super::receive::callback_id(&update)
                        .or_else(|| update["callback_id"].as_str().map(str::to_string))
                    {
                        handled.outbound.push(answer(&callback_id, None));
                    }
                    handled
                } else if is_callback {
                    handle_callback(tx, &update, *bot, user.unwrap_or_default(), ctx, now)?
                } else {
                    handle_message(tx, &update, *bot, user.unwrap_or_default(), ctx, now)?
                };
                let result = &handled.result;
                tx.execute(
                    "UPDATE telegram_inbox SET handled_at=?1,parsing_result=?2,actor_id=?3,draft_id=?4,revision=?5,outcome=?6 WHERE id=?7",
                    params![
                        now,
                        result.to_string(),
                        user,
                        handled.draft,
                        handled.revision,
                        result["status"].as_str(),
                        inbox
                    ],
                )?;
                if allowed {
                    event(
                        tx,
                        now,
                        "telegram_review_outcome",
                        handled.draft,
                        &json!({"draft":handled.draft,"revision":handled.revision,"actor":user.map(|id|format!("telegram:{id}")),"outcome":result["status"],"reason":result["reason"]}),
                    )?;
                } else {
                    tx.execute(
                        "UPDATE telegram_inbox SET raw=?1,actor_id=NULL WHERE id=?2",
                        params![
                            serde_json::to_vec(
                                &json!({"update_id":update["update_id"],"ignored":true})
                            )?,
                            inbox
                        ],
                    )?;
                    super::receive::trim_ignored(tx)?;
                    counter(tx, "x_alpha_telegram_ignored_total", "", 1)?;
                }
                if handled.status_response {
                    if let (Some(draft), Some(_revision)) = (handled.draft, handled.revision) {
                        let current: Option<u32> = tx
                            .query_row(
                                "SELECT current_revision FROM drafts WHERE id=?1",
                                [draft],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(current) = current {
                            let response = if result["reason"] == "VALIDATION_FAILED" {
                                format!("Edit rejected. Rule report: {}", result["report"])
                            } else {
                                format!("Review response: {result}")
                            };
                            let response = if super::package::bounded(&response) {
                                response
                            } else {
                                "Edit rejected. The full rule report is saved locally; use show and audit export."
                                    .into()
                            };
                            // Status card is best-effort: its failure
                            // must not roll back the review action
                            // that already applied in this transaction.
                            match review::status(tx, draft, current, &response, now) {
                                Ok(()) => {}
                                Err(error) if error.is_stored_input() => {}
                                Err(error) => return Err(error),
                            }
                        }
                    }
                }
                row_outbound = handled.outbound;
                Ok(())
            },
        );
        match written {
            Ok(()) => outbound.append(&mut row_outbound),
            Err(error)
                if error.is_stored_input()
                    || matches!(
                        error,
                        StoreError::Blocked | StoreError::QueueFull | StoreError::Conflict
                    ) =>
            {
                // The row transaction rolled back; dead-letter the
                // row and keep draining (N4). Answer a quarantined
                // callback so the spinner stops.
                quarantine_inbox(store, *inbox, now, user, &error)?;
                if let Some(callback_id) = super::receive::callback_id(&update)
                    .or_else(|| update["callback_id"].as_str().map(str::to_string))
                {
                    outbound.push(answer(
                        &callback_id,
                        allowed.then(|| {
                            "That action could not be processed; nothing was applied.".into()
                        }),
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(ProcessOutcome {
        handled: rows.len(),
        outbound,
    })
}

/// Controls messages whose buttons should already be off: the draft
/// left awaiting_review (or this revision was superseded) through any
/// path, including CLI review. The runtime sweeps these with an
/// in-memory cleaned set; edits are idempotent, so a restart simply
/// re-cleans the most recent few once.
pub fn stale_controls(c: &Connection, limit: i64) -> Result<Vec<(i64, u32, i64)>, StoreError> {
    let rows = c
        .prepare(
            "SELECT d.draft_id,d.revision,p.telegram_message_id FROM outbox_parts p \
             JOIN outbox_deliveries d ON d.id=p.delivery_id JOIN drafts f ON f.id=d.draft_id \
             WHERE p.purpose='controls' AND p.state='sent' AND p.telegram_message_id IS NOT NULL \
             AND (d.revision != f.current_revision \
                  OR f.lifecycle NOT IN('awaiting_review','awaiting_delivery')) \
             ORDER BY p.id DESC LIMIT ?1",
        )?
        .query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(index: usize, total: usize, is_current: bool) -> CandidateView {
        CandidateView {
            index,
            total,
            candidate_id: format!("c{}", index + 1),
            category: "B".into(),
            scores: [8, 7, 9, 8, 8],
            text: "Fixture candidate text.".into(),
            is_current,
            is_verdict: index == 0,
        }
    }

    fn keyboard_rows(markup: &Value) -> Vec<Vec<(String, String)>> {
        markup["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                row.as_array()
                    .unwrap()
                    .iter()
                    .map(|b| {
                        (
                            b["text"].as_str().unwrap().to_string(),
                            b["callback_data"].as_str().unwrap().to_string(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn callback_round_trip_every_action_and_length_bound() {
        for action in [
            CallbackAction::Approve,
            CallbackAction::Reject,
            CallbackAction::Edit,
            CallbackAction::Regenerate,
            CallbackAction::View,
            CallbackAction::Promote,
            CallbackAction::CancelInput,
        ] {
            let data = encode_callback("0123456789abcdef", 42, 3, action, 2);
            assert!(data.len() <= CALLBACK_DATA_MAX);
            let decoded = decode_callback(&data).unwrap();
            assert_eq!(decoded.action, action);
            assert_eq!(decoded.draft, 42);
            assert_eq!(decoded.revision, 3);
            assert_eq!(decoded.index, 2);
        }
        // Worst-case IDs still fit Telegram's 64-byte bound.
        let data = encode_callback(
            "0123456789abcdef",
            i64::MAX,
            u32::MAX,
            CallbackAction::Promote,
            999,
        );
        assert!(data.len() <= CALLBACK_DATA_MAX, "{data}");
        assert!(decode_callback(&data).is_some());
    }

    #[test]
    fn malformed_callback_data_is_rejected() {
        for bad in [
            "",
            "approve",
            "x1:0123456789abcdef:1:1:a",
            "x1:0123456789abcdef:1:1:a:0:extra",
            "x2:0123456789abcdef:1:1:a:0",
            "x1:xyz:1:1:a:0",
            "x1:0123456789abcde:1:1:a:0",
            "x1:0123456789abcdef:0:1:a:0",
            "x1:0123456789abcdef:-1:1:a:0",
            "x1:0123456789abcdef:1:0:a:0",
            "x1:0123456789abcdef:1:1:z:0",
            "x1:0123456789abcdef:1:1:v:1000",
            "x1:0123456789abcdef:01:1:a:0",
            "x1:0123456789abcdef:1:1:a:00",
            "x1:0123456789abcdef:1:1:a:-1",
        ] {
            assert!(decode_callback(bad).is_none(), "{bad}");
        }
        assert!(decode_callback(&"x".repeat(65)).is_none());
        assert!(decode_callback(&"é".repeat(40)).is_none());
    }

    #[test]
    fn keyboard_layout_current_alternate_and_bounds() {
        let ns = "0123456789abcdef";
        // No candidates: two action rows, Approve present.
        let rows = keyboard_rows(&review_keyboard(ns, 7, 2, None));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].0, "Approve (Siap disalin)");
        assert_eq!(rows[0][1].0, "Reject (Tolak)");
        assert_eq!(rows[1][0].0, "Edit (Revisi)");
        assert_eq!(rows[1][1].0, "Regenerate");
        for row in &rows {
            for (_, data) in row {
                assert!(data.len() <= CALLBACK_DATA_MAX);
                assert!(decode_callback(data).is_some());
            }
        }
        // Viewing the current candidate of 8: Approve stays, nav row 3/8.
        let rows = keyboard_rows(&review_keyboard(ns, 7, 2, Some(&view(2, 8, true))));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][0].0, "Approve (Siap disalin)");
        assert_eq!(rows[2][1].0, "3/8 · c3");
        assert_eq!(decode_callback(&rows[2][0].1).unwrap().index, 1);
        assert_eq!(decode_callback(&rows[2][2].1).unwrap().index, 3);
        // Viewing an alternate: Promote replaces Approve.
        let rows = keyboard_rows(&review_keyboard(ns, 7, 2, Some(&view(4, 8, false))));
        assert_eq!(rows[0][0].0, "Promote c5");
        let promote = decode_callback(&rows[0][0].1).unwrap();
        assert_eq!(promote.action, CallbackAction::Promote);
        assert_eq!(promote.index, 4);
        // Bounds clamp instead of wrapping.
        let rows = keyboard_rows(&review_keyboard(ns, 7, 2, Some(&view(0, 8, true))));
        assert_eq!(decode_callback(&rows[2][0].1).unwrap().index, 0);
        let rows = keyboard_rows(&review_keyboard(ns, 7, 2, Some(&view(7, 8, false))));
        assert_eq!(decode_callback(&rows[2][2].1).unwrap().index, 7);
        // Single candidate: no navigation row.
        let rows = keyboard_rows(&review_keyboard(ns, 7, 2, Some(&view(0, 1, true))));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn carousel_text_names_role_scores_and_current() {
        let text = carousel_text("0123456789abcdef", 7, 2, &view(2, 8, false), "c1");
        assert!(text.starts_with("Review 0123456789abcdef draft 7 revision 2 part 1/1\n"));
        assert!(text.contains("Candidate 3/8 (c3)"));
        assert!(text.contains("alternate, viewing only"));
        assert!(text.contains("Current copy is candidate c1"));
        assert!(text.contains("Fixture candidate text."));
        assert!(super::super::package::bounded(&text));
    }

    #[test]
    fn command_parsing_and_schedule_math() {
        assert_eq!(parse_command("/status"), Some(BotCommand::Status));
        assert_eq!(parse_command("/queue@x_alpha_bot"), Some(BotCommand::Queue));
        assert_eq!(parse_command(" /cycle "), Some(BotCommand::Cycle));
        assert_eq!(parse_command("/cancel"), Some(BotCommand::Cancel));
        assert_eq!(parse_command("status"), None);
        assert_eq!(parse_command("/approve"), None);
        assert_eq!(parse_command(""), None);
        assert!(looks_like_command("/whatever"));
        assert!(!looks_like_command("replacement text"));
        // 2026-12-22 is a Tuesday; 05:00 UTC = 12:00 WIB. A daily 19:00
        // WIB slot is next today; a Monday-only 19:00 slot is next Monday.
        let now = DateTime::parse_from_rfc3339("2026-12-22T05:00:00Z")
            .unwrap()
            .timestamp_millis();
        let daily = next_schedule(&[(19, 0, 127)], now).unwrap();
        assert_eq!(format_wib(daily), "2026-12-22 19:00 WIB");
        let monday = next_schedule(&[(19, 0, 1)], now).unwrap();
        assert_eq!(format_wib(monday), "2026-12-28 19:00 WIB");
        assert_eq!(next_schedule(&[], now), None);
        assert_eq!(format_age(45_000), "45s");
        assert_eq!(format_age(12 * 60_000), "12m");
        assert_eq!(format_age(3 * 3_600_000 + 5 * 60_000), "3h05m");
    }
}
