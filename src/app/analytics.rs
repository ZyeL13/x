//! Read-only editorial analytics (two-engines design section 8.5 M5).
//! Every number comes from existing tables: drafts, revisions (PersonaPlan
//! in plan_json, parsed in Rust), review actions, audit events, and metric
//! counters. Engagement metrics do not exist in this application and are
//! never invented here.

use super::two_engines;
use crate::storage::sqlite::StoreError;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn count(c: &Connection, sql: &str) -> Result<i64, StoreError> {
    Ok(c.query_row(sql, [], |row| row.get(0))?)
}

/// Compute the analytics report as JSON. `drafts_generated` counts every
/// draft ever committed; approval/rejection rates are over decided drafts
/// (ready + shared_reported + rejected); published-by-category, average
/// scores, and top metaphors come from shared PersonaPlan drafts with the
/// chosen candidate resolved by rendered-copy equality.
pub fn report(c: &Connection) -> Result<Value, StoreError> {
    let drafts_generated = count(c, "SELECT count(*) FROM drafts")?;
    let ready = count(c, "SELECT count(*) FROM drafts WHERE lifecycle = 'ready'")?;
    let shared = count(
        c,
        "SELECT count(*) FROM drafts WHERE lifecycle = 'shared_reported'",
    )?;
    let rejected = count(
        c,
        "SELECT count(*) FROM drafts WHERE lifecycle = 'rejected'",
    )?;
    let decided = ready + shared + rejected;
    let rate = |numerator: i64| -> Option<f64> {
        (decided > 0).then(|| numerator as f64 / decided as f64)
    };

    let shared_persona = two_engines::shared_persona_drafts(c, 500)?;
    let mut by_category: BTreeMap<String, usize> = BTreeMap::new();
    let mut metaphors: BTreeMap<String, usize> = BTreeMap::new();
    let (mut originality, mut personality, mut scored) = (0i64, 0i64, 0i64);
    for draft in &shared_persona {
        *by_category
            .entry(draft.chosen.category.letter().to_string())
            .or_default() += 1;
        if let Some(metaphor) = &draft.chosen.metaphor {
            *metaphors.entry(metaphor.clone()).or_default() += 1;
        }
        originality += i64::from(draft.chosen.scores.originality);
        personality += i64::from(draft.chosen.scores.personality);
        scored += 1;
    }
    let mut top_metaphors: Vec<(String, usize)> = metaphors.into_iter().collect();
    top_metaphors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_metaphors.truncate(10);

    // Repetition warnings: advisory warnings recorded on validation
    // reports (report_json.warnings), summed in Rust.
    let report_rows: Vec<String> = c
        .prepare("SELECT report_json FROM validation_reports ORDER BY id DESC LIMIT 2000")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut repetition_warnings = 0usize;
    for raw in &report_rows {
        if let Ok(value) = serde_json::from_str::<Value>(raw) {
            repetition_warnings += value["warnings"].as_array().map_or(0, Vec::len);
        }
    }

    // Research-to-publication conversion: briefs emitted (audit) versus
    // brief topics that reached a shared draft.
    let briefs_emitted = count(
        c,
        "SELECT count(*) FROM audit_events WHERE event_type = 'research.brief_emitted'",
    )?;
    let cycles_completed = count(
        c,
        "SELECT count(*) FROM audit_events WHERE event_type = 'research.cycle_completed'",
    )?;
    let mut shared_topics: Vec<String> = Vec::new();
    for draft in &shared_persona {
        if let Some(brief) = draft
            .briefs
            .iter()
            .find(|brief| brief.brief_id == draft.chosen.brief_id)
        {
            if !shared_topics.contains(&brief.topic) {
                shared_topics.push(brief.topic.clone());
            }
        }
    }

    Ok(json!({
        "drafts_generated": drafts_generated,
        "ready": ready,
        "shared": shared,
        "rejected": rejected,
        "decided": decided,
        "approval_rate": rate(ready + shared),
        "rejection_rate": rate(rejected),
        "published_by_category": by_category,
        "shared_persona_drafts": shared_persona.len(),
        "avg_originality": (scored > 0).then(|| originality as f64 / scored as f64),
        "avg_personality": (scored > 0).then(|| personality as f64 / scored as f64),
        "top_metaphors": top_metaphors.iter().map(|(metaphor, n)| json!({"metaphor": metaphor, "count": n})).collect::<Vec<_>>(),
        "repetition_warnings": repetition_warnings,
        "research_cycles_completed": cycles_completed,
        "briefs_emitted": briefs_emitted,
        "shared_topics": shared_topics,
        "briefs_to_shared_topics": if briefs_emitted > 0 {
            json!(shared_topics.len() as f64 / briefs_emitted as f64)
        } else {
            Value::Null
        },
        "engagement": Value::Null,
        "engagement_note": "Engagement is not recorded by this application and is never estimated.",
    }))
}

/// Human-readable rendering of `report`.
pub fn render(c: &Connection) -> Result<String, StoreError> {
    let value = report(c)?;
    let pct = |key: &str| match value[key].as_f64() {
        Some(rate) => format!("{:.1}%", rate * 100.0),
        None => "n/a (nothing decided yet)".into(),
    };
    let avg = |key: &str| match value[key].as_f64() {
        Some(score) => format!("{score:.2}"),
        None => "n/a".into(),
    };
    let categories = value["published_by_category"]
        .as_object()
        .map(|map| {
            ["A", "B", "C", "D"]
                .iter()
                .map(|letter| {
                    format!(
                        "{letter}={}",
                        map.get(*letter).and_then(Value::as_u64).unwrap_or(0)
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let metaphors = value["top_metaphors"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    format!(
                        "{} ({})",
                        row["metaphor"].as_str().unwrap_or(""),
                        row["count"]
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default();
    Ok(format!(
        "Drafts generated: {}\nReady: {}; shared: {}; rejected: {} (decided {})\nApproval rate: {}; rejection rate: {}\nPublished by category (shared persona drafts {}): {}\nAverage scores of shared: originality {}, personality {}\nTop metaphors: {}\nRepetition warnings recorded: {}\nResearch cycles completed: {}; briefs emitted: {}; shared topics: {}\nEngagement: not recorded (never estimated).\n",
        value["drafts_generated"],
        value["ready"],
        value["shared"],
        value["rejected"],
        value["decided"],
        pct("approval_rate"),
        pct("rejection_rate"),
        value["shared_persona_drafts"],
        categories,
        avg("avg_originality"),
        avg("avg_personality"),
        if metaphors.is_empty() { "none".into() } else { metaphors },
        value["repetition_warnings"],
        value["research_cycles_completed"],
        value["briefs_emitted"],
        value["shared_topics"].as_array().map_or(0, Vec::len),
    ))
}
