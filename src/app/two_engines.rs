//! Shared two-engines wiring helpers: cycle job context, brief rebinding,
//! Persona validation context, and chosen-candidate identification.
//! Used by the controller, Telegram review, CLI, and analytics so every
//! surface reads a PersonaPlan the same way.

use crate::{
    config::PersonaSettings,
    domain::{
        draft::{CurrentnessStage, DeliveredCopy},
        evidence::{EvidenceSnapshot, Lane},
    },
    editorial::persona::{
        plan::Candidate, render, validate::DeliveredHash, PersonaContext, PersonaPlan,
    },
    research::brief::{Category, ResearchBrief, SourceKind},
    storage::{
        repository::{load_snapshot, shared_copies, utc},
        sqlite::StoreError,
    },
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

/// True when a job context marks a two-engines research cycle job.
pub fn is_research_cycle(context: &Value) -> bool {
    context["kind"] == "research_cycle"
}

pub fn cycle_id(context: &Value) -> Option<String> {
    context["cycle_id"].as_str().map(str::to_string)
}

/// Persona settings snapshot stored in the job context at brief-emission
/// time, so review/promote re-validation uses the same gate the cycle
/// generated under even if operator settings changed since. Falls back to
/// defaults for contexts without a snapshot.
pub fn persona_settings(context: &Value) -> PersonaSettings {
    let stored = &context["persona"];
    if stored.is_object() {
        if let Ok(settings) = serde_json::from_value::<PersonaSettings>(stored.clone()) {
            return settings;
        }
    }
    PersonaSettings::default()
}

pub fn persona_settings_json(settings: &PersonaSettings) -> Value {
    serde_json::to_value(settings).unwrap_or_else(|_| json!({}))
}

/// Briefs stored in a cycle job context, with the bound anchor snapshot
/// rebound onto market briefs (`market_snapshot` is serde-skipped, so a
/// deserialized brief cannot render frames until this runs).
pub fn briefs_from_context(
    context: &Value,
    anchor: Option<Arc<EvidenceSnapshot>>,
) -> Result<Vec<ResearchBrief>, StoreError> {
    let raw = context["briefs"].as_array().cloned().unwrap_or_default();
    let mut briefs = Vec::with_capacity(raw.len());
    for value in raw {
        let mut brief: ResearchBrief = serde_json::from_value(value)?;
        if brief.source_kind == SourceKind::Market {
            brief.market_snapshot = anchor.clone();
        }
        briefs.push(brief);
    }
    Ok(briefs)
}

/// Delivered short copies for PE-DUPLICATE: every short revision whose
/// review package was delivered, newest first, bounded at the newest
/// 2,000 delivered revisions (raised from 500; the bound is a memory
/// guard, and copies older than the newest 2,000 deliveries are the
/// documented residual duplicate window). Each entry carries both
/// the raw content hash and the normalized-copy hash, so PE-DUPLICATE
/// is an exact normalized match (ARCH 8.2), not raw-byte equality.
pub fn delivered_hashes(c: &Connection) -> Result<Vec<DeliveredHash>, StoreError> {
    let rows: Vec<(String, String, i64, u32)> = c
        .prepare(
            "SELECT r.content_hash, r.copy, d.id, r.revision FROM drafts d \
             JOIN short_revisions r ON r.draft_id = d.id \
             JOIN outbox_deliveries o ON o.draft_id = d.id AND o.revision = r.revision \
             WHERE o.package_purpose = 'review' AND o.state = 'delivered' \
             ORDER BY d.id DESC, r.revision DESC LIMIT 2000",
        )?
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(hash, copy, draft, revision)| DeliveredHash {
            hash,
            normalized_hash: crate::editorial::primitives::text::normalized_copy_hash(&copy),
            revision_id: format!("{draft}:{revision}"),
        })
        .collect())
}

/// Delivered legacy copies for SP/AR-DUPLICATE: every short/article
/// revision whose review package was delivered, newest first, bounded
/// at the newest 2,000 delivered revisions across both formats (the
/// same documented residual window as `delivered_hashes`). The hash
/// is the normalized-copy hash, so duplicate detection is an exact
/// normalized match, not raw-byte equality. `exclude` drops one
/// draft/revision: review actions on an already-delivered revision
/// must not fail duplicate validation against themselves.
pub fn delivered_copies(
    c: &Connection,
    exclude: Option<(i64, u32)>,
) -> Result<Vec<DeliveredCopy>, StoreError> {
    let rows: Vec<(String, String, String, i64, u32)> = c
        .prepare(
            "SELECT format, lane, copy, draft_id, revision FROM ( \
               SELECT d.format AS format, d.lane AS lane, r.copy AS copy, \
                      d.id AS draft_id, r.revision AS revision, r.created_at AS created_at \
               FROM drafts d \
               JOIN short_revisions r ON r.draft_id = d.id \
               JOIN outbox_deliveries o ON o.draft_id = d.id AND o.revision = r.revision \
               WHERE o.package_purpose = 'review' AND o.state = 'delivered' \
               UNION ALL \
               SELECT d.format, d.lane, r.copy, d.id, r.revision, r.created_at \
               FROM drafts d \
               JOIN article_revisions r ON r.draft_id = d.id \
               JOIN outbox_deliveries o ON o.draft_id = d.id AND o.revision = r.revision \
               WHERE o.package_purpose = 'review' AND o.state = 'delivered' \
             ) ORDER BY created_at DESC, draft_id DESC, revision DESC LIMIT 2000",
        )?
        .query_map([], |row| {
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
        .filter(|(_, _, _, draft, revision)| exclude != Some((*draft, *revision)))
        .filter_map(|(format, lane, copy, draft, revision)| {
            Some(DeliveredCopy {
                lane: match lane.as_str() {
                    "market" => Lane::Market,
                    "opportunity" => Lane::Opportunity,
                    _ => return None,
                },
                format: match format.as_str() {
                    "short" => "short",
                    "article" => "article",
                    _ => return None,
                },
                hash: crate::editorial::primitives::text::normalized_copy_hash(&copy),
                revision_id: format!("{draft}:{revision}"),
            })
        })
        .collect())
}

/// Least-recently-delivered market pair rotation input for the legacy
/// short lane (`ShortBrief::market`): symbol -> latest delivered
/// revision time, from delivered short revisions whose stored plan
/// names a factual frame (`<SYMBOL>.<field>`). Bounded scan of the
/// newest 2,000 delivered revisions. Persona plans are skipped: their
/// chosen candidate is not named by the plan alone, and guessing a
/// pair from alternates would corrupt rotation. Production call
/// sites must pass this map at generation time instead of an empty
/// map, or rotation is dead and the lexical-first pair always wins.
pub fn delivered_market_pairs(
    c: &Connection,
) -> Result<BTreeMap<String, chrono::DateTime<chrono::Utc>>, StoreError> {
    let rows: Vec<(String, i64)> = c
        .prepare(
            "SELECT r.plan_json, r.created_at FROM drafts d \
             JOIN short_revisions r ON r.draft_id = d.id \
             JOIN outbox_deliveries o ON o.draft_id = d.id AND o.revision = r.revision \
             WHERE o.package_purpose = 'review' AND o.state = 'delivered' \
             ORDER BY r.created_at DESC, d.id DESC, r.revision DESC LIMIT 2000",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut pairs: BTreeMap<String, chrono::DateTime<chrono::Utc>> = BTreeMap::new();
    for (plan_json, created_at) in rows {
        let Ok(value) = serde_json::from_str::<Value>(&plan_json) else {
            continue;
        };
        let Some(frame_id) = value["factual_frame_id"].as_str() else {
            continue;
        };
        let Some((symbol, _field)) = frame_id.split_once('.') else {
            continue;
        };
        if symbol.is_empty() {
            continue;
        }
        if let Ok(at) = utc(created_at) {
            pairs
                .entry(symbol.to_string())
                .and_modify(|existing| {
                    if at > *existing {
                        *existing = at;
                    }
                })
                .or_insert(at);
        }
    }
    Ok(pairs)
}

/// Build the Persona validation context from stored state: delivered
/// hashes (PE-DUPLICATE), the editorial-memory window (advisory warnings,
/// only when memory is enabled), and the configured gate/threshold.
pub fn persona_context(
    c: &Connection,
    settings: &PersonaSettings,
    now: i64,
    stage: CurrentnessStage,
    exclude: Option<(i64, u32)>,
) -> Result<PersonaContext, StoreError> {
    // `exclude` drops one draft/revision from the delivered set: review
    // actions on an already-delivered revision must not fail
    // PE-DUPLICATE against itself.
    let mut delivered = delivered_hashes(c)?;
    if let Some((draft, revision)) = exclude {
        delivered.retain(|entry| entry.revision_id != format!("{draft}:{revision}"));
    }
    // Active catalog versions for the PE-CURRENT opportunity re-check:
    // every persona validation surface (generation, delivery-stage
    // promote/edit, ready-stage approve) builds its context here, so
    // revocation/version-change is enforced uniformly.
    let active_opportunity_versions: BTreeMap<String, String> = c
        .prepare(
            "SELECT external_id,version_hash FROM opportunities WHERE active = 1 ORDER BY external_id LIMIT 100",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(PersonaContext {
        now: utc(now)?,
        stage,
        delivered,
        active_opportunity_versions,
        context_gate: settings.context_gate,
        memory: if settings.memory_enabled {
            shared_copies(c, settings.memory_posts)?
        } else {
            Vec::new()
        },
        similarity_threshold: settings.similarity_threshold,
    })
}

/// The candidate of a PersonaPlan with this exact candidate ID, if
/// any. Identity by ID is the unambiguous path; prefer it wherever a
/// stored candidate record names the ID (promote revisions store the
/// candidate object itself).
pub fn candidate_by_id<'a>(plan: &'a PersonaPlan, candidate_id: &str) -> Option<&'a Candidate> {
    plan.candidates
        .iter()
        .find(|candidate| candidate.candidate_id == candidate_id)
}

/// The candidate of a PersonaPlan whose rendered copy equals `copy`,
/// but only when exactly one candidate renders to that copy. When
/// several candidates share the rendered copy the identity is
/// ambiguous and this returns `None` (fail closed) instead of
/// attributing category/scores/promote state to the first match.
/// New plans cannot contain duplicate rendered copy at all
/// (PE-ORIGINALITY in persona evaluation); this guards stored plans
/// from before that rule.
pub fn chosen_candidate<'a>(
    plan: &'a PersonaPlan,
    briefs: &[ResearchBrief],
    copy: &str,
) -> Option<&'a Candidate> {
    let mut matches = plan.candidates.iter().filter(|candidate| {
        briefs
            .iter()
            .find(|brief| brief.brief_id == candidate.brief_id)
            .and_then(|brief| render::render(candidate, brief).ok())
            .is_some_and(|rendered| rendered.text == copy)
    });
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first)
}

/// Parse a stored plan_json as a PersonaPlan; `None` for legacy
/// ShortPlan/ArticlePlan/human-edit JSON.
pub fn persona_plan(plan_json: &str) -> Option<PersonaPlan> {
    let value: Value = serde_json::from_str(plan_json).ok()?;
    if value.get("candidates").is_none() || value.get("verdict").is_none() {
        return None;
    }
    serde_json::from_value(value).ok()
}

/// True when plan_json is a human-edit revision of a persona draft.
pub fn is_human_edit(plan_json: &str) -> bool {
    serde_json::from_str::<Value>(plan_json)
        .map(|value| value["human_edit"] == true)
        .unwrap_or(false)
}

/// One shared persona draft with its chosen candidate resolved.
pub struct SharedPersona {
    pub draft_id: i64,
    pub copy: String,
    pub plan: PersonaPlan,
    pub chosen: Candidate,
    pub briefs: Vec<ResearchBrief>,
}

/// Shared drafts whose current revision is a PersonaPlan, newest first,
/// with the chosen candidate identified by rendered-copy equality.
/// Bounded; legacy/human-edit revisions are skipped.
pub fn shared_persona_drafts(
    c: &Connection,
    limit: usize,
) -> Result<Vec<SharedPersona>, StoreError> {
    let rows: Vec<(i64, String, String, i64, String)> = c
        .prepare(
            "SELECT d.id, r.copy, r.plan_json, r.snapshot_id, j.context_json FROM drafts d \
             JOIN short_revisions r ON r.draft_id = d.id AND r.revision = d.current_revision \
             JOIN jobs j ON j.id = d.job_id \
             WHERE d.lifecycle = 'shared_reported' \
             ORDER BY d.created_at DESC, d.id DESC LIMIT ?1",
        )?
        .query_map([limit.min(500) as i64], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (draft_id, copy, plan_json, snapshot_id, context_json) in rows {
        let Some(plan) = persona_plan(&plan_json) else {
            continue;
        };
        let context: Value = serde_json::from_str(&context_json).unwrap_or(Value::Null);
        let anchor = load_snapshot(c, snapshot_id).ok().map(Arc::new);
        let Ok(briefs) = briefs_from_context(&context, anchor) else {
            continue;
        };
        if let Some(chosen) = chosen_candidate(&plan, &briefs, &copy) {
            out.push(SharedPersona {
                draft_id,
                copy,
                chosen: chosen.clone(),
                plan,
                briefs,
            });
        }
    }
    Ok(out)
}

/// Published-category distribution over shared persona drafts, for the
/// verdict re-rank tie-break (long-term 40/30/20/10 target, never a
/// per-cycle quota).
pub fn category_distribution(c: &Connection) -> Result<BTreeMap<Category, usize>, StoreError> {
    let mut distribution = BTreeMap::new();
    for shared in shared_persona_drafts(c, 500)? {
        *distribution.entry(shared.chosen.category).or_default() += 1;
    }
    Ok(distribution)
}

/// Prior briefs from the audit log for the saturation window: every
/// `research.brief_emitted` brief inside `days`, newest first, bounded
/// at 5,000 audit rows / 2,000 briefs (raised from 500/200, which
/// truncated a 90-day window at high brief volume; the bound remains
/// a documented memory guard).
/// Briefs from `exclude_cycle` are skipped (a re-run never saturates
/// against itself).
pub fn prior_briefs(
    c: &Connection,
    now: i64,
    days: i64,
    exclude_cycle: &str,
) -> Result<Vec<ResearchBrief>, StoreError> {
    let since = now.saturating_sub(days.max(0).saturating_mul(86_400_000));
    let rows: Vec<String> = c
        .prepare(
            "SELECT details FROM audit_events WHERE event_type = 'research.brief_emitted' \
             AND at_utc >= ?1 ORDER BY id DESC LIMIT 5000",
        )?
        .query_map([since], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut briefs = Vec::new();
    for details in rows {
        let Ok(value) = serde_json::from_str::<Value>(&details) else {
            continue;
        };
        // audit details are wrapped as {"schema_version":1,"data":{...}}.
        let brief_value = &value["data"]["brief"];
        if brief_value.is_null() {
            continue;
        }
        if let Ok(brief) = serde_json::from_value::<ResearchBrief>(brief_value.clone()) {
            if brief.cycle_id != exclude_cycle {
                briefs.push(brief);
            }
        }
        if briefs.len() >= 2000 {
            break;
        }
    }
    Ok(briefs)
}

/// Active opportunity catalog entries, bounded, for the Research
/// opportunity adapter. Entries whose snapshot cannot load are skipped
/// (the catalog import path owns their validation).
pub fn active_opportunities(
    c: &Connection,
) -> Result<Vec<crate::sources::opportunities::Opportunity>, StoreError> {
    let ids: Vec<i64> = c
        .prepare(
            "SELECT snapshot_id FROM opportunities WHERE active = 1 ORDER BY external_id LIMIT 100",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut entries = Vec::new();
    for id in ids {
        if let Ok(snapshot) = load_snapshot(c, id) {
            if let crate::domain::evidence::EvidenceData::Opportunity(entry) = snapshot.data() {
                entries.push((**entry).clone());
            }
        }
    }
    Ok(entries)
}

/// Latest stored market snapshot id, if any (the cycle anchor fallback
/// when the live market fetch failed).
pub fn latest_market_snapshot(c: &Connection) -> Result<Option<i64>, StoreError> {
    Ok(c.query_row(
        "SELECT id FROM source_snapshots WHERE lane = 'market' ORDER BY id DESC LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()?)
}

/// Validate an optional shared-post URL: HTTPS, at most 512 bytes, no
/// whitespace/control/backslash, dotted host. Same shape as brief source
/// URLs; the value is recorded, never fetched.
pub fn valid_shared_url(url: &str) -> bool {
    url.len() <= 512
        && url.starts_with("https://")
        && url.is_ascii()
        && !url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
        && url[8..].split('/').next().is_some_and(|host| {
            !host.contains('@')
                && host.contains('.')
                && !host.starts_with('.')
                && !host.ends_with('.')
        })
}

/// A stored persona revision resolved to its candidate + brief.
pub struct PersonaRevision {
    pub candidate: Candidate,
    pub brief: ResearchBrief,
    pub plan: Option<PersonaPlan>,
    pub copy: String,
    pub context: Value,
    pub human_edit: bool,
    /// The model's verdict pick, when a plan is stored. Card surfaces
    /// must attribute `plan.verdict.reason` to this candidate, not to
    /// the shown candidate, when the two differ.
    pub model_best_candidate_id: Option<String>,
    /// True when the shown candidate is not the model's verdict pick
    /// (pipeline re-rank overrode it, or a human promoted an
    /// alternate): the verdict reason does not justify the shown
    /// candidate and must be labeled corrected/overridden on the card.
    pub verdict_corrected: bool,
}

/// Resolve a short revision as a persona revision (PersonaPlan or
/// human-edit wrapper). `None` for legacy revisions or unresolvable
/// stored data; callers fall back to the legacy path.
pub fn persona_revision(
    c: &Connection,
    draft: i64,
    revision: u32,
) -> Result<Option<PersonaRevision>, StoreError> {
    let row: Option<(String, String, String, i64, String)> = c
        .query_row(
            "SELECT r.copy, r.plan_json, r.candidate, r.snapshot_id, j.context_json FROM drafts d \
             JOIN short_revisions r ON r.draft_id = d.id AND r.revision = ?2 \
             JOIN jobs j ON j.id = d.job_id WHERE d.id = ?1",
            params![draft, revision],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((copy, plan_json, candidate_json, snapshot_id, context_json)) = row else {
        return Ok(None);
    };
    let context: Value = serde_json::from_str(&context_json).unwrap_or(Value::Null);
    if !is_research_cycle(&context) {
        return Ok(None);
    }
    let anchor = load_snapshot(c, snapshot_id).ok().map(Arc::new);
    // Corrupt stored briefs make the revision unresolvable, not a
    // controller error: callers treat a research draft with no persona
    // revision as not current and expire/reject only that draft (H3).
    // Systemic storage errors still propagate.
    let briefs = match briefs_from_context(&context, anchor) {
        Ok(briefs) => briefs,
        Err(error) if error.is_stored_input() => return Ok(None),
        Err(error) => return Err(error),
    };
    if let Some(plan) = persona_plan(&plan_json) {
        // Identity by candidate ID first: promote revisions store the
        // candidate object itself in the candidate column, naming the
        // exact ID even when another candidate renders identical
        // copy. The ID is trusted only when that candidate renders
        // to the stored copy. Initial revisions store the whole plan
        // there, so they fall back to unique-copy matching, which
        // fails closed on ambiguity instead of guessing.
        let by_id = serde_json::from_str::<Candidate>(&candidate_json)
            .ok()
            .and_then(|stored| candidate_by_id(&plan, &stored.candidate_id).cloned())
            .filter(|candidate| {
                briefs
                    .iter()
                    .find(|brief| brief.brief_id == candidate.brief_id)
                    .and_then(|brief| render::render(candidate, brief).ok())
                    .is_some_and(|rendered| rendered.text == copy)
            });
        let Some(candidate) = by_id.or_else(|| chosen_candidate(&plan, &briefs, &copy).cloned())
        else {
            return Ok(None);
        };
        let Some(brief) = briefs
            .iter()
            .find(|brief| brief.brief_id == candidate.brief_id)
            .cloned()
        else {
            return Ok(None);
        };
        let model_best = plan.verdict.best_candidate_id.clone();
        let verdict_corrected = candidate.candidate_id != model_best;
        return Ok(Some(PersonaRevision {
            candidate,
            brief,
            plan: Some(plan),
            copy,
            context,
            human_edit: false,
            model_best_candidate_id: Some(model_best),
            verdict_corrected,
        }));
    }
    if is_human_edit(&plan_json) {
        let value: Value = serde_json::from_str(&plan_json).unwrap_or(Value::Null);
        if let Ok(candidate) = serde_json::from_value::<Candidate>(value["candidate"].clone()) {
            if let Some(brief) = briefs
                .iter()
                .find(|brief| brief.brief_id == candidate.brief_id)
                .cloned()
            {
                return Ok(Some(PersonaRevision {
                    candidate,
                    brief,
                    plan: None,
                    copy,
                    context,
                    human_edit: true,
                    model_best_candidate_id: None,
                    verdict_corrected: false,
                }));
            }
        }
    }
    Ok(None)
}

/// True when an opportunity brief's bound catalog identity still
/// matches the active catalog. A brief without a binding (stored
/// before it existed) or whose entry was revoked/version-changed is
/// not current, even inside its freshness deadline.
pub fn opportunity_binding_current(
    c: &Connection,
    brief: &ResearchBrief,
) -> Result<bool, StoreError> {
    let (Some(id), Some(hash)) = (
        brief.opportunity_id.as_deref(),
        brief.opportunity_version_hash.as_deref(),
    ) else {
        return Ok(false);
    };
    let active: Option<String> = c
        .query_row(
            "SELECT version_hash FROM opportunities WHERE external_id=?1 AND active=1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(active.as_deref() == Some(hash))
}

/// True when a draft's job is a two-engines research cycle, even if
/// its persona revision no longer resolves (stored plan/copy/brief
/// drift). Such a draft must never fall back to legacy currentness
/// against the cycle anchor snapshot.
pub fn is_research_draft(c: &Connection, draft: i64) -> Result<bool, StoreError> {
    let context: Option<String> = c
        .query_row(
            "SELECT j.context_json FROM drafts d JOIN jobs j ON j.id = d.job_id WHERE d.id = ?1",
            [draft],
            |row| row.get(0),
        )
        .optional()?;
    Ok(context
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .is_some_and(|value| is_research_cycle(&value)))
}

/// Currentness deadline (UTC ms) for a persona revision: market-frame
/// candidates keep the legacy stage windows (handled by callers via the
/// snapshot); commentary candidates are bound by brief freshness, with
/// market briefs using the cycle window (deadline + 24h).
pub fn persona_deadline(revision: &PersonaRevision) -> i64 {
    let deadline = revision.brief.freshness_deadline.timestamp_millis();
    if revision.brief.source_kind == SourceKind::Market
        && revision.candidate.factual_frame_id.is_none()
    {
        deadline.saturating_add(86_400_000)
    } else {
        deadline
    }
}

/// Job context + snapshot for a draft, for review surfaces.
pub fn draft_job_context(c: &Connection, draft: i64) -> Result<Option<(i64, Value)>, StoreError> {
    let row: Option<(i64, String)> = c
        .query_row(
            "SELECT j.id, j.context_json FROM drafts d JOIN jobs j ON j.id = d.job_id WHERE d.id = ?1",
            params![draft],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((job, context)) => Some((job, serde_json::from_str(&context)?)),
        None => None,
    })
}
