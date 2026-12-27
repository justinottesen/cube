//! The solve timer, operated the way csTimer and competition timers are:
//! hold the start key until the timer arms, let go to start, press anything
//! to stop.
//!
//! The timer does no clock reading or key handling itself. The caller passes
//! in when each thing happened, which keeps the timing exactly as good as the
//! caller's timestamps and makes the logic testable.

use std::time::{Duration, Instant};

/// How long the start key must be held before letting go starts the timer.
/// Guards against starting by brushing the key.
pub const HOLD_TIME: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Waiting. The last time, if any, stays on display.
    Idle,
    /// The start key is down, but not for long enough yet. Letting go now does nothing.
    Holding,
    /// The start key has been down long enough. Letting go starts the timer.
    Armed,
    Running,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Idle,
    Held { since: Instant },
    Running { since: Instant },
}

#[derive(Clone, Copy, Debug)]
pub struct Timer {
    state: State,
    last: Option<Duration>,
}

impl Default for Timer {
    fn default() -> Self {
        Self::new()
    }
}

impl Timer {
    pub fn new() -> Self {
        Self { state: State::Idle, last: None }
    }

    pub fn phase(&self, now: Instant) -> Phase {
        match self.state {
            State::Idle => Phase::Idle,
            State::Held { since } if now.saturating_duration_since(since) >= HOLD_TIME => Phase::Armed,
            State::Held { .. } => Phase::Holding,
            State::Running { .. } => Phase::Running,
        }
    }

    /// What the display should read: the running time, zero while the start
    /// key is held, otherwise the last finished time.
    pub fn shown(&self, now: Instant) -> Duration {
        match self.state {
            State::Running { since } => now.saturating_duration_since(since),
            State::Held { .. } => Duration::ZERO,
            State::Idle => self.last.unwrap_or_default(),
        }
    }

    /// When the timer will arm, if the start key is being held and it has not yet.
    pub fn arms_at(&self, now: Instant) -> Option<Instant> {
        match self.state {
            State::Held { since } if self.phase(now) == Phase::Holding => Some(since + HOLD_TIME),
            _ => None,
        }
    }

    /// A key went down (a fresh press, not auto-repeat). `is_start_key` says
    /// whether it was the start key. Returns the solve time if this stopped
    /// the timer: any key stops it.
    pub fn key_down(&mut self, is_start_key: bool, at: Instant) -> Option<Duration> {
        match self.state {
            State::Running { since } => {
                let time = at.saturating_duration_since(since);
                self.state = State::Idle;
                self.last = Some(time);
                Some(time)
            }
            State::Idle if is_start_key => {
                self.state = State::Held { since: at };
                None
            }
            _ => None,
        }
    }

    /// The start key came up. Returns true if that started the timer.
    pub fn start_key_up(&mut self, at: Instant) -> bool {
        match self.phase(at) {
            Phase::Armed => {
                self.state = State::Running { since: at };
                true
            }
            Phase::Holding => {
                self.state = State::Idle;
                false
            }
            // Including the release of the key press that stopped the timer.
            Phase::Idle | Phase::Running => false,
        }
    }

    /// Backs out of a hold without starting, for when the window loses the
    /// keyboard or the solver changes their mind. A running timer keeps running.
    pub fn cancel_hold(&mut self) {
        if matches!(self.state, State::Held { .. }) {
            self.state = State::Idle;
        }
    }
}

/// Formats a time the way the sport does: hundredths of a second, cut off
/// rather than rounded, with minutes only when there are any.
pub fn format_time(time: Duration) -> String {
    let hundredths = time.as_millis() / 10;
    let (minutes, seconds, fraction) = (hundredths / 6000, hundredths / 100 % 60, hundredths % 100);
    if minutes > 0 {
        format!("{minutes}:{seconds:02}.{fraction:02}")
    } else {
        format!("{seconds}.{fraction:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn hold_release_and_press_times_a_solve() {
        let t0 = Instant::now();
        let mut timer = Timer::new();
        assert_eq!(timer.key_down(true, t0), None);
        assert_eq!(timer.phase(t0 + ms(100)), Phase::Holding);
        assert_eq!(timer.arms_at(t0 + ms(100)), Some(t0 + HOLD_TIME));
        assert_eq!(timer.phase(t0 + ms(300)), Phase::Armed);
        assert_eq!(timer.arms_at(t0 + ms(300)), None);

        assert!(timer.start_key_up(t0 + ms(800)));
        assert_eq!(timer.phase(t0 + ms(900)), Phase::Running);
        assert_eq!(timer.shown(t0 + ms(2000)), ms(1200));

        // The time runs from the release to the next key press, whatever the key.
        assert_eq!(timer.key_down(false, t0 + ms(13_140)), Some(ms(12_340)));
        assert_eq!(timer.phase(t0 + ms(13_200)), Phase::Idle);
        assert_eq!(timer.shown(t0 + ms(60_000)), ms(12_340), "the finished time stays up");
    }

    #[test]
    fn letting_go_too_early_does_not_start() {
        let t0 = Instant::now();
        let mut timer = Timer::new();
        timer.key_down(true, t0);
        assert!(!timer.start_key_up(t0 + ms(299)));
        assert_eq!(timer.phase(t0 + ms(400)), Phase::Idle);
    }

    #[test]
    fn stopping_with_the_start_key_does_not_begin_the_next_solve() {
        let t0 = Instant::now();
        let mut timer = Timer::new();
        timer.key_down(true, t0);
        timer.start_key_up(t0 + ms(500));
        assert_eq!(timer.key_down(true, t0 + ms(5500)), Some(ms(5000)));
        // Still holding the key that stopped it, then letting go: nothing happens.
        assert_eq!(timer.phase(t0 + ms(9000)), Phase::Idle);
        assert!(!timer.start_key_up(t0 + ms(9000)));
        assert_eq!(timer.phase(t0 + ms(9100)), Phase::Idle);
        // A fresh press begins the next hold.
        timer.key_down(true, t0 + ms(10_000));
        assert_eq!(timer.phase(t0 + ms(10_400)), Phase::Armed);
        assert_eq!(timer.shown(t0 + ms(10_400)), Duration::ZERO);
    }

    #[test]
    fn other_keys_do_nothing_unless_the_timer_is_running() {
        let t0 = Instant::now();
        let mut timer = Timer::new();
        assert_eq!(timer.key_down(false, t0), None);
        assert_eq!(timer.phase(t0 + ms(500)), Phase::Idle);
        timer.key_down(true, t0 + ms(1000));
        assert_eq!(timer.key_down(false, t0 + ms(1100)), None, "a second key during the hold is ignored");
        assert_eq!(timer.phase(t0 + ms(1400)), Phase::Armed);
    }

    #[test]
    fn a_hold_can_be_cancelled_but_a_running_timer_cannot() {
        let t0 = Instant::now();
        let mut timer = Timer::new();
        timer.key_down(true, t0);
        timer.cancel_hold();
        assert!(!timer.start_key_up(t0 + ms(1000)));
        assert_eq!(timer.phase(t0 + ms(1000)), Phase::Idle);

        timer.key_down(true, t0 + ms(2000));
        timer.start_key_up(t0 + ms(3000));
        timer.cancel_hold();
        assert_eq!(timer.phase(t0 + ms(4000)), Phase::Running);
    }

    #[test]
    fn times_are_cut_to_hundredths_not_rounded() {
        assert_eq!(format_time(ms(0)), "0.00");
        assert_eq!(format_time(ms(9_999)), "9.99");
        assert_eq!(format_time(ms(12_345)), "12.34");
        assert_eq!(format_time(ms(59_999)), "59.99");
        assert_eq!(format_time(ms(60_000)), "1:00.00");
        assert_eq!(format_time(ms(83_456)), "1:23.45");
        assert_eq!(format_time(ms(3_600_000)), "60:00.00");
    }
}
