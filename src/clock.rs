use chrono::{DateTime, TimeDelta, Utc};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// UTC is for persisted instants; monotonic elapsed time is for deadlines/cache age.
pub trait Clock: Send + Sync {
    fn now_utc(&self) -> DateTime<Utc>;
    fn monotonic(&self) -> Duration;
}

pub struct SystemClock {
    origin: Instant,
}
impl Default for SystemClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}
impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }
    fn monotonic(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// Independent wall/monotonic movement allows reversal and clock-jump tests.
pub struct TestClock {
    state: Mutex<(DateTime<Utc>, Duration)>,
}
impl TestClock {
    pub fn new(utc: DateTime<Utc>) -> Self {
        Self {
            state: Mutex::new((utc, Duration::ZERO)),
        }
    }
    pub fn advance(&self, elapsed: Duration) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.0 += TimeDelta::from_std(elapsed).expect("test clock duration is representable");
        s.1 += elapsed;
    }
    pub fn shift_utc(&self, delta: TimeDelta) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).0 += delta;
    }
}
impl Clock for TestClock {
    fn now_utc(&self) -> DateTime<Utc> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).0
    }
    fn monotonic(&self) -> Duration {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).1
    }
}

/// Fixed WIB (UTC+07:00) calendar helpers. V1 has no DST or zone database;
/// settings validation pins the same offset and label.
pub const WIB_OFFSET_MINUTES: i32 = 420;

fn wib_offset() -> chrono::FixedOffset {
    chrono::FixedOffset::east_opt(WIB_OFFSET_MINUTES * 60).expect("fixed WIB offset is valid")
}

/// WIB calendar day (`YYYY-MM-DD`) containing a persisted UTC instant.
pub fn wib_day(now_ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(now_ms).map(|at| {
        at.with_timezone(&wib_offset())
            .format("%Y-%m-%d")
            .to_string()
    })
}

/// Next WIB midnight strictly after `now`, as a UTC instant.
pub fn next_wib_midnight(now: DateTime<Utc>) -> DateTime<Utc> {
    let offset = wib_offset();
    let local = now.with_timezone(&offset);
    let next_day = local
        .date_naive()
        .succ_opt()
        .expect("WIB calendar day has a successor");
    next_day
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists in a fixed offset")
        .and_local_timezone(offset)
        .single()
        .expect("fixed offset has no ambiguous local times")
        .with_timezone(&Utc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wall_jump_does_not_rewind_monotonic_time() {
        let start = DateTime::parse_from_rfc3339("2026-12-07T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let clock = TestClock::new(start);
        clock.advance(Duration::from_secs(12));
        clock.shift_utc(TimeDelta::minutes(-10));
        assert_eq!(clock.monotonic(), Duration::from_secs(12));
        assert_eq!(clock.now_utc(), start - TimeDelta::seconds(588));
    }
    #[test]
    fn elapsed_time_crosses_utc_midnight_and_fixed_wib_offset() {
        let start = "2026-12-07T23:59:59.999Z".parse().unwrap();
        let clock = TestClock::new(start);
        let injected: &dyn Clock = &clock;
        clock.advance(Duration::from_millis(1));
        assert_eq!(
            injected.now_utc(),
            "2026-12-08T00:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(injected.monotonic(), Duration::from_millis(1));
        let wib = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
        assert_eq!(
            injected.now_utc().with_timezone(&wib).to_rfc3339(),
            "2026-12-08T07:00:00+07:00"
        );
        clock.shift_utc(TimeDelta::days(1));
        assert_eq!(injected.monotonic(), Duration::from_millis(1));
        assert_eq!(
            injected.now_utc(),
            "2026-12-09T00:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }
    #[test]
    fn system_clock_is_usable_through_the_shared_contract() {
        let clock = SystemClock::default();
        let injected: &dyn Clock = &clock;
        let first = injected.monotonic();
        let before = Utc::now();
        let observed = injected.now_utc();
        let after = Utc::now();
        assert!(injected.monotonic() >= first);
        assert!((before..=after).contains(&observed));
    }
    #[test]
    fn wib_day_and_midnight_roll_over_at_1700_utc() {
        // 16:59:59Z is 23:59:59 WIB the same calendar day; 17:00Z flips it.
        let before: DateTime<Utc> = "2026-12-16T16:59:59Z".parse().unwrap();
        let after: DateTime<Utc> = "2026-12-16T17:00:00Z".parse().unwrap();
        assert_eq!(
            wib_day(before.timestamp_millis()).as_deref(),
            Some("2026-12-16")
        );
        assert_eq!(
            wib_day(after.timestamp_millis()).as_deref(),
            Some("2026-12-17")
        );
        assert_eq!(next_wib_midnight(before), after);
        assert_eq!(
            next_wib_midnight(after),
            "2026-12-17T17:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }
}
