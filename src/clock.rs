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
}
