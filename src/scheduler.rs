//! Fixed WIB instants, durable cursors, and one timely catch-up per schedule.
use crate::{
    clock::Clock,
    storage::{
        repository::{admit, admit_cycle, capacity, utc},
        sqlite::{event, Store, StoreError},
    },
};
use chrono::{Datelike, Duration as Delta, FixedOffset, TimeZone};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

fn default_schedule_kind() -> String {
    "legacy".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDefinition {
    pub id: String,
    /// `legacy` (pre-two-engines slot; the serde default so old
    /// definition_json still parses) or `research_cycle`.
    #[serde(default = "default_schedule_kind")]
    pub kind: String,
    pub format: String,
    pub lane: String,
    pub opportunity: Option<String>,
    pub hour: u8,
    pub minute: u8,
    /// Monday is bit zero, Sunday bit six.
    pub weekdays: u8,
    pub offset_minutes: i32,
}
impl ScheduleDefinition {
    pub fn is_research_cycle(&self) -> bool {
        self.kind == "research_cycle"
    }
    pub fn validate(&self) -> Result<(), StoreError> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !matches!(self.kind.as_str(), "legacy" | "research_cycle")
            // A research cycle reuses the short/market storage shape; the
            // schema CHECKs forbid a new format/lane without a migration.
            || (self.is_research_cycle()
                && (self.format != "short" || self.lane != "market" || self.opportunity.is_some()))
            || !matches!(self.format.as_str(), "short" | "article")
            || !matches!(self.lane.as_str(), "market" | "opportunity")
            || (self.lane == "opportunity") != self.opportunity.is_some()
            || self.hour > 23
            || self.minute > 59
            || self.weekdays == 0
            || self.weekdays > 127
            || self.offset_minutes != 420
        {
            return Err(StoreError::Input);
        }
        Ok(())
    }
}
/// The one definition-parse criterion shared by initialize and tick
/// (W8 sibling): exact wrapper shape (schema_version 1, no duplicate
/// keys anywhere — Value would dedup a tampered definition last-wins)
/// plus a definition that parses and validates. A row failing this
/// is exactly a row the tick would skip forever.
fn parse_definition(definition_json: &str) -> Option<ScheduleDefinition> {
    if crate::json_guard::has_duplicate_or_unscannable(definition_json.as_bytes()) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(definition_json).ok()?;
    if value["schema_version"].as_u64() != Some(1) {
        return None;
    }
    let parsed: ScheduleDefinition = serde_json::from_value(value["definition"].clone()).ok()?;
    parsed.validate().ok()?;
    Some(parsed)
}
pub(crate) fn set(
    tx: &Transaction<'_>,
    definition: &ScheduleDefinition,
    now: i64,
) -> Result<(), StoreError> {
    definition.validate()?;
    tx.execute("INSERT INTO schedules(external_id,enabled,version,format,lane,opportunity_id,hour,minute,weekdays,offset_minutes,activation_at,cursor,definition_json) VALUES(?1,1,1,?2,?3,?4,?5,?6,?7,?8,?9,?9,?10) ON CONFLICT(external_id) DO UPDATE SET enabled=1,version=version+1,format=excluded.format,lane=excluded.lane,opportunity_id=excluded.opportunity_id,hour=excluded.hour,minute=excluded.minute,weekdays=excluded.weekdays,offset_minutes=excluded.offset_minutes,activation_at=excluded.activation_at,cursor=max(schedules.cursor,excluded.cursor),definition_json=excluded.definition_json",params![definition.id,definition.format,definition.lane,definition.opportunity,definition.hour,definition.minute,definition.weekdays,definition.offset_minutes,now,serde_json::to_string(&json!({"schema_version":1,"definition":definition}))?])?;
    event(
        tx,
        now,
        "schedule_activated",
        None,
        &json!({"definition":definition}),
    )?;
    Ok(())
}
#[derive(Default)]
pub struct ClockWatch {
    previous: Option<(i64, Duration)>,
}
impl ClockWatch {
    pub fn observe(&mut self, clock: &dyn Clock) -> bool {
        let current = (clock.now_utc().timestamp_millis(), clock.monotonic());
        let healthy = self.previous.is_none_or(|(wall, mono)| {
            current.1.checked_sub(mono).is_some_and(|elapsed| {
                (i128::from(current.0) - i128::from(wall) - elapsed.as_millis() as i128).abs()
                    <= 300_000
            })
        });
        self.previous = Some(current);
        healthy
    }
}
impl Store {
    pub fn initialize_schedules(
        &mut self,
        settings: &crate::config::Settings,
        now: i64,
    ) -> Result<(), StoreError> {
        // Upgrade seeding (N10): a database with no research-cycle
        // schedule yet — fresh, or an upgraded DB still carrying only the
        // retired legacy market-short/market-article rows — retires those
        // legacy rows and seeds the research cycle from settings, in one
        // transaction. Once a VALID research-cycle row exists (even
        // disabled by the operator) schedules are operator-owned and left
        // untouched, so a deliberately re-added legacy schedule is not
        // fought. An INVALID research-cycle row (W8: e.g. hour=25, or a
        // research-cycle external_id whose definition no longer parses)
        // must not block that upgrade: it can never fire (the tick skips
        // invalid definitions), so treating it as operator-owned would
        // keep legacy firing forever and research would never seed. The
        // invalid rows are disabled with an audit event and the valid
        // cycle is seeded from settings in the same transaction; seeding
        // upserts by external_id, so an invalid `research-cycle` row is
        // replaced in place. Idempotent: after repair a valid row exists
        // and later calls return early above.
        let existing: Vec<(i64, String, bool, String)> = self
            .connection
            .prepare("SELECT id,external_id,enabled,definition_json FROM schedules ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let parse_of = |definition_json: &str| -> Option<ScheduleDefinition> {
            let value: serde_json::Value = serde_json::from_str(definition_json).ok()?;
            serde_json::from_value(value["definition"].clone()).ok()
        };
        let kind_of = |definition_json: &str| -> Option<String> {
            parse_of(definition_json).map(|definition| definition.kind)
        };
        // W8 sibling: every enabled row the tick would skip for a
        // parse/validate failure — unknown or case-variant kind,
        // unparseable definition under any external_id, duplicate
        // keys, wrong wrapper version — is disabled and audited here,
        // regardless of id/kind. Valid operator rows are untouched.
        let invalid_enabled: Vec<i64> = existing
            .iter()
            .filter(|(_, _, enabled, definition)| {
                *enabled && parse_definition(definition).is_none()
            })
            .map(|(id, _, _, _)| *id)
            .collect();
        if existing.iter().any(|(_, _, _, definition)| {
            parse_definition(definition).is_some_and(|parsed| parsed.is_research_cycle())
        }) {
            if invalid_enabled.is_empty() {
                return Ok(());
            }
            // Operator-owned schedules: repair only the invalid
            // enabled rows; no legacy retirement, no reseeding.
            return self.write(
                now,
                "schedules_initialized",
                None,
                json!({"retired_legacy":[],"repaired_invalid":invalid_enabled}),
                |tx| {
                    for id in &invalid_enabled {
                        tx.execute(
                            "UPDATE schedules SET enabled=0,version=CASE WHEN version<2147483647 THEN version+1 ELSE version END WHERE id=?1 AND enabled=1",
                            [id],
                        )?;
                        event(tx, now, "schedule_repaired", Some(*id), &json!({"reason":"invalid_schedule_disabled_on_initialize"}))?;
                    }
                    Ok(())
                },
            );
        }
        // Rows claiming to be the research cycle but unusable: parsed
        // kind is research_cycle yet validation fails, or the external_id
        // is a seeded research-cycle id whose definition is unparseable.
        // Union with every invalid enabled row (W8 sibling) so the
        // upgrade path repairs the same set the operator path would.
        let mut invalid_research: Vec<i64> = existing
            .iter()
            .filter(
                |(_, external_id, _, definition)| match parse_of(definition) {
                    Some(parsed) => parsed.is_research_cycle() && parsed.validate().is_err(),
                    None => {
                        external_id == "research-cycle"
                            || external_id.starts_with("research-cycle-")
                    }
                },
            )
            .map(|(id, _, _, _)| *id)
            .collect();
        for id in &invalid_enabled {
            if !invalid_research.contains(id) {
                invalid_research.push(*id);
            }
        }
        let legacy_enabled: Vec<i64> = existing
            .iter()
            .filter(|(id, external_id, enabled, definition)| {
                *enabled
                    && !invalid_research.contains(id)
                    && (kind_of(definition).as_deref() == Some("legacy")
                        || external_id.starts_with("market-short")
                        || external_id == "market-article")
            })
            .map(|(id, _, _, _)| *id)
            .collect();
        self.write(now, "schedules_initialized", None, json!({"retired_legacy":legacy_enabled,"repaired_invalid_research":invalid_research}), |tx| {
            for id in &invalid_research {
                tx.execute(
                    "UPDATE schedules SET enabled=0,version=CASE WHEN version<2147483647 THEN version+1 ELSE version END WHERE id=?1 AND enabled=1",
                    [id],
                )?;
                event(tx, now, "schedule_repaired", Some(*id), &json!({"reason":"invalid_research_cycle_replaced_on_upgrade"}))?;
            }
            for id in &legacy_enabled {
                tx.execute(
                    "UPDATE schedules SET enabled=0,version=CASE WHEN version<2147483647 THEN version+1 ELSE version END WHERE id=?1 AND enabled=1",
                    [id],
                )?;
                event(tx, now, "schedule_retired", Some(*id), &json!({"reason":"legacy_retired_on_upgrade"}))?;
            }
            for (index, time) in settings.schedule.research_cycle.iter().enumerate() {
                set(
                    tx,
                    &ScheduleDefinition {
                        id: if index == 0 {
                            "research-cycle".into()
                        } else {
                            format!("research-cycle-{}", index + 1)
                        },
                        kind: "research_cycle".into(),
                        format: "short".into(),
                        lane: "market".into(),
                        opportunity: None,
                        hour: time.hour,
                        minute: time.minute,
                        weekdays: 127,
                        offset_minutes: 420,
                    },
                    now,
                )?;
            }
            Ok(())
        })
    }
    pub fn tick_schedules(
        &mut self,
        now: i64,
        job_cap: u32,
        draft_cap: u32,
        daily_cap: u32,
    ) -> Result<(), StoreError> {
        let paused: bool = self.connection.query_row(
            "SELECT generation_paused OR clock_blocked FROM service_state",
            [],
            |r| r.get(0),
        )?;
        if paused {
            return Ok(());
        }
        // One corrupt/invalid stored definition must not abort the whole
        // tick: that schedule is skipped (cursor unadvanced, so fixing the
        // definition re-evaluates it) and every other schedule proceeds.
        // Same criterion initialize repairs by (W8 sibling): a row
        // failing it here was already disabled+audited there; this
        // skip remains the fail-closed backstop for rows written
        // between initializes.
        let schedules:Vec<(i64,i64,i64,String)>=self.connection.prepare("SELECT id,version,cursor,definition_json FROM schedules WHERE enabled=1 AND cursor<?1 ORDER BY id")?.query_map([now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect::<Result<_,_>>()?;
        for (id, version, cursor, definition) in schedules {
            let Some(d) = parse_definition(&definition) else {
                continue;
            };
            let start = cursor.max(now.saturating_sub(8 * 86_400_000));
            let instants = (|| -> Option<Vec<i64>> {
                let offset = FixedOffset::east_opt(d.offset_minutes * 60)?;
                let mut day = utc(start).ok()?.with_timezone(&offset).date_naive();
                let end = utc(now).ok()?.with_timezone(&offset).date_naive();
                let mut instants = Vec::new();
                while day <= end {
                    if d.weekdays & (1 << day.weekday().num_days_from_monday()) != 0 {
                        let local = day.and_hms_opt(u32::from(d.hour), u32::from(d.minute), 0)?;
                        let instant = offset
                            .from_local_datetime(&local)
                            .single()?
                            .timestamp_millis();
                        if instant > cursor && instant <= now {
                            instants.push(instant);
                        }
                    }
                    day = day.checked_add_signed(Delta::days(1))?;
                }
                Some(instants)
            })();
            let Some(instants) = instants else {
                continue;
            };
            let latest = instants.last().copied();
            if instants.is_empty() {
                continue;
            }
            self.write(now,"schedule_evaluated",Some(id),json!({"cursor_before":cursor,"cursor_after":now,"summarized_before":if start>cursor{Some(start)}else{None}}),|tx|{
                for &instant in &instants {
                    let missed=Some(instant)!=latest||now-instant>1_800_000;
                    tx.execute("INSERT OR IGNORE INTO schedule_slots(schedule_id,schedule_version,scheduled_at_utc,disposition,reason,definition_json) VALUES(?1,?2,?3,?4,?5,?6)",params![id,version,instant,if missed{"skipped_missed"}else{"deferred_capacity"},if missed{"missed_cutoff"}else{"capacity"},definition])?;
                    if tx.changes()>0 {event(tx,now,if missed{"slot_skipped"}else{"slot_deferred"},Some(id),&json!({"scheduled_at":instant}))?;}
                }
                tx.execute("UPDATE schedules SET cursor=max(cursor,?1) WHERE id=?2",(now,id))?;Ok(())
            })?;
        }
        let deferred:Vec<(i64,i64,String,bool)>=self.connection.prepare("SELECT slot.id,slot.scheduled_at_utc,slot.definition_json,s.enabled=1 AND s.version=slot.schedule_version AND s.definition_json=slot.definition_json FROM schedule_slots slot JOIN schedules s ON s.id=slot.schedule_id WHERE slot.disposition='deferred_capacity' ORDER BY slot.scheduled_at_utc,slot.id")?.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect::<Result<_,_>>()?;
        for (slot, instant, definition, current) in deferred {
            let Some(d) = parse_definition(&definition) else {
                continue;
            };
            let day = utc(now)?.format("%Y-%m-%d").to_string();
            let used: i64 = self.connection.query_row(
                "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",
                [day],
                |r| r.get(0),
            )?;
            if current
                && now - instant <= 1_800_000
                && (!capacity(&self.connection, job_cap, draft_cap)?
                    || used >= i64::from(daily_cap))
            {
                continue;
            }
            self.write(now,"slot_resolved",Some(slot),json!({"scheduled_at":instant}),|tx|{
                let current:Option<bool>=tx.query_row("SELECT s.enabled=1 AND s.version=slot.schedule_version AND s.definition_json=slot.definition_json FROM schedule_slots slot JOIN schedules s ON s.id=slot.schedule_id WHERE slot.id=?1 AND slot.disposition='deferred_capacity'",[slot],|r|r.get(0)).optional()?;
                let Some(current) = current else { return Ok(()); };
                if !current {
                    tx.execute("UPDATE schedule_slots SET disposition='skipped_missed',reason='schedule_changed' WHERE id=?1", [slot])?;
                    event(tx,now,"slot_skipped",Some(slot),&json!({"reason":"schedule_changed"}))?;
                } else if now-instant>1_800_000 {
                    tx.execute("UPDATE schedule_slots SET disposition='skipped_missed',reason='capacity_cutoff' WHERE id=?1",[slot])?;
                    event(tx,now,"slot_skipped",Some(slot),&json!({"reason":"capacity_cutoff"}))?;
                } else {
                    let used:i64=tx.query_row("SELECT count(*) FROM attempts WHERE operation='model' AND utc_day=?1",[utc(now)?.format("%Y-%m-%d").to_string()],|r|r.get(0))?;
                    if !capacity(tx,job_cap,draft_cap)? || used>=i64::from(daily_cap) { return Ok(()); }
                    let admitted = if d.is_research_cycle() {
                        admit_cycle(tx, now, &format!("cycle-{instant}"), None, Some(slot), None)
                    } else {
                        admit(tx,now,&d.format,&d.lane,d.opportunity.as_deref(),None,Some(slot))
                    };
                    match admitted {
                        Ok(job)=>{tx.execute("UPDATE schedule_slots SET disposition='admitted',job_id=?1,reason=NULL WHERE id=?2",(job,slot))?;event(tx,now,"slot_admitted",Some(slot),&json!({"job":job}))?;},
                        Err(StoreError::Input)=>{tx.execute("UPDATE schedule_slots SET disposition='skipped_missed',reason='opportunity_ineligible' WHERE id=?1",[slot])?;},
                        Err(e)=>return Err(e)
                    }
                }Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Settings, DEFAULT_SETTINGS};

    fn seed_legacy_and_invalid(store: &mut Store, now: i64, invalid_id: &str) {
        let invalid = ScheduleDefinition {
            id: invalid_id.into(),
            kind: "research_cycle".into(),
            format: "short".into(),
            lane: "market".into(),
            opportunity: None,
            hour: 25,
            minute: 0,
            weekdays: 127,
            offset_minutes: 420,
        };
        store
            .write(now, "test_seed", None, json!({}), |tx| {
                set(
                    tx,
                    &ScheduleDefinition {
                        id: "market-short-1".into(),
                        kind: "legacy".into(),
                        format: "short".into(),
                        lane: "market".into(),
                        opportunity: None,
                        hour: 9,
                        minute: 0,
                        weekdays: 127,
                        offset_minutes: 420,
                    },
                    now,
                )?;
                tx.execute(
                    "INSERT INTO schedules(external_id,enabled,version,format,lane,hour,minute,weekdays,offset_minutes,activation_at,cursor,definition_json) VALUES(?1,1,1,'short','market',9,0,127,420,?2,?2,?3)",
                    params![
                        invalid_id,
                        now,
                        serde_json::to_string(
                            &json!({"schema_version":1,"definition":invalid})
                        )?
                    ],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn enabled(store: &Store, external_id: &str) -> bool {
        store
            .read()
            .query_row(
                "SELECT enabled FROM schedules WHERE external_id=?1",
                [external_id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    }

    #[test]
    fn w8_invalid_research_row_does_not_block_legacy_retirement() {
        let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
        let now = 1_700_000_000_000;
        // Invalid row squatting on the seeded id, and under another id.
        for invalid_id in ["research-cycle", "research-cycle-9"] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = Store::open(&dir.path().join("state"), now).unwrap();
            seed_legacy_and_invalid(&mut store, now, invalid_id);
            store.initialize_schedules(&settings, now).unwrap();
            assert!(!enabled(&store, "market-short-1"), "{invalid_id}");
            assert!(enabled(&store, "research-cycle"), "{invalid_id}");
            if invalid_id != "research-cycle" {
                assert!(!enabled(&store, invalid_id), "{invalid_id}");
            }
            // The seeded row is a valid research cycle.
            let definition_json: String = store
                .read()
                .query_row(
                    "SELECT definition_json FROM schedules WHERE external_id='research-cycle'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let value: serde_json::Value = serde_json::from_str(&definition_json).unwrap();
            let definition: ScheduleDefinition =
                serde_json::from_value(value["definition"].clone()).unwrap();
            assert!(definition.is_research_cycle());
            definition.validate().unwrap();
            // Repair was audited.
            let repaired: i64 = store
                .read()
                .query_row(
                    "SELECT count(*) FROM audit_events WHERE event_type='schedule_repaired'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(repaired, 1, "{invalid_id}");
            // Idempotent / operator-owned afterwards: a deliberately
            // re-enabled legacy schedule is not fought.
            store
                .read()
                .execute(
                    "UPDATE schedules SET enabled=1 WHERE external_id='market-short-1'",
                    [],
                )
                .unwrap();
            store.initialize_schedules(&settings, now + 1000).unwrap();
            assert!(enabled(&store, "market-short-1"), "{invalid_id}");
            assert!(enabled(&store, "research-cycle"), "{invalid_id}");
        }
    }

    #[test]
    fn w8_sibling_invalid_enabled_rows_disabled_regardless_of_id_or_kind() {
        // W8 sibling: unknown/case-variant kind or an unparseable
        // definition under a non-research-cycle id stayed enabled
        // forever, tick-skipped silently. Initialize now disables
        // and audits every enabled row the tick would skip, even
        // when a valid research cycle already exists (operator-owned
        // path), and leaves valid operator rows unchanged.
        let settings = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
        let now = 1_700_000_000_000;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("state"), now).unwrap();
        let definition = |id: &str, kind: &str, hour: u8| ScheduleDefinition {
            id: id.into(),
            kind: kind.into(),
            format: "short".into(),
            lane: "market".into(),
            opportunity: None,
            hour,
            minute: 0,
            weekdays: 127,
            offset_minutes: 420,
        };
        store
            .write(now, "test_seed", None, json!({}), |tx| {
                // Valid research cycle: operator-owned path.
                set(tx, &definition("research-cycle", "research_cycle", 9), now)?;
                // Valid operator legacy row: must stay enabled.
                set(tx, &definition("my-legacy", "legacy", 10), now)?;
                for (external_id, definition_json) in [
                    (
                        "case-variant",
                        serde_json::to_string(&json!({"schema_version":1,"definition":definition("case-variant", "Research_Cycle", 9)}))?,
                    ),
                    (
                        "hyphen-kind",
                        serde_json::to_string(&json!({"schema_version":1,"definition":definition("hyphen-kind", "research-cycle", 9)}))?,
                    ),
                    (
                        "padded-kind",
                        serde_json::to_string(&json!({"schema_version":1,"definition":definition("padded-kind", " research_cycle ", 9)}))?,
                    ),
                    ("garbage", "[1,2,3]".to_string()),
                    (
                        "research-cycleX",
                        "{\"schema_version\":1,\"definition\":null}".to_string(),
                    ),
                    (
                        "dup-keys",
                        "{\"schema_version\":1,\"schema_version\":1,\"definition\":null}".to_string(),
                    ),
                    (
                        "wrong-version",
                        serde_json::to_string(&json!({"schema_version":2,"definition":definition("wrong-version", "legacy", 9)}))?,
                    ),
                ] {
                    tx.execute(
                        "INSERT INTO schedules(external_id,enabled,version,format,lane,hour,minute,weekdays,offset_minutes,activation_at,cursor,definition_json) VALUES(?1,1,1,'short','market',9,0,127,420,?2,?2,?3)",
                        params![external_id, now, definition_json],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        store.initialize_schedules(&settings, now).unwrap();
        for external_id in [
            "case-variant",
            "hyphen-kind",
            "padded-kind",
            "garbage",
            "research-cycleX",
            "dup-keys",
            "wrong-version",
        ] {
            assert!(!enabled(&store, external_id), "{external_id} disabled");
        }
        assert!(enabled(&store, "research-cycle"));
        assert!(enabled(&store, "my-legacy"), "valid operator row unchanged");
        let repaired: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM audit_events WHERE event_type='schedule_repaired'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(repaired, 7);
        // Idempotent: a second initialize repairs nothing more.
        store.initialize_schedules(&settings, now + 1000).unwrap();
        let repaired: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM audit_events WHERE event_type='schedule_repaired'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(repaired, 7);
        assert!(enabled(&store, "my-legacy"));
    }
}
