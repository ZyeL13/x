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
        // transaction. Once a research-cycle row exists (even disabled by
        // the operator) schedules are operator-owned and left untouched,
        // so a deliberately re-added legacy schedule is not fought.
        let existing: Vec<(i64, String, bool, String)> = self
            .connection
            .prepare("SELECT id,external_id,enabled,definition_json FROM schedules ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let kind_of = |definition_json: &str| -> Option<String> {
            let value: serde_json::Value = serde_json::from_str(definition_json).ok()?;
            let definition: ScheduleDefinition =
                serde_json::from_value(value["definition"].clone()).ok()?;
            Some(definition.kind)
        };
        if existing
            .iter()
            .any(|(_, _, _, definition)| kind_of(definition).as_deref() == Some("research_cycle"))
        {
            return Ok(());
        }
        let legacy_enabled: Vec<i64> = existing
            .iter()
            .filter(|(_, external_id, enabled, definition)| {
                *enabled
                    && (kind_of(definition).as_deref() == Some("legacy")
                        || external_id.starts_with("market-short")
                        || external_id == "market-article")
            })
            .map(|(id, _, _, _)| *id)
            .collect();
        self.write(now, "schedules_initialized", None, json!({"retired_legacy":legacy_enabled}), |tx| {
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
        let parse_definition = |definition: &str| -> Option<ScheduleDefinition> {
            let value: serde_json::Value = serde_json::from_str(definition).ok()?;
            let parsed: ScheduleDefinition =
                serde_json::from_value(value["definition"].clone()).ok()?;
            parsed.validate().ok()?;
            Some(parsed)
        };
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
