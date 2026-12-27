//! What can go wrong with an attempt apart from the solving, and what it
//! costs, after the WCA regulations: two seconds added, or the attempt not
//! counting at all (DNF, "did not finish").

use std::fmt;
use std::time::Duration;

use crate::state::CubeState;
use crate::timer::format_time;

/// How long there is to look at the scrambled cube before starting.
pub const INSPECTION: Duration = Duration::from_secs(15);
/// Starting later than that costs two seconds; later than this, the attempt.
pub const INSPECTION_LIMIT: Duration = Duration::from_secs(17);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Penalty {
    PlusTwo,
    Dnf,
}

/// Something that went wrong with an attempt. Kept with the solve, so that a
/// penalty can always say where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The timer was started more than 15 seconds after scrambling finished.
    LongInspection { took: Duration },
    /// The cube was scrambled, then turned again before the timer started:
    /// the solve began before the clock did.
    TurnedBeforeStart,
    /// The cube was never in the scrambled state. No penalty, but the solve
    /// is not a solve of its scramble.
    NotScrambled,
    /// The timer was stopped with the cube unsolved.
    StoppedEarly { one_turn_left: bool },
    /// The cube was solved when the timer stopped, and turned straight after.
    TurnedAfterStop { one_turn_off: bool },
}

impl Problem {
    pub fn penalty(self) -> Option<Penalty> {
        let by_turns = |one: bool| if one { Penalty::PlusTwo } else { Penalty::Dnf };
        match self {
            Problem::LongInspection { took } if took > INSPECTION_LIMIT => Some(Penalty::Dnf),
            Problem::LongInspection { .. } => Some(Penalty::PlusTwo),
            Problem::TurnedBeforeStart => Some(Penalty::Dnf),
            Problem::NotScrambled => None,
            Problem::StoppedEarly { one_turn_left: one } | Problem::TurnedAfterStop { one_turn_off: one } => Some(by_turns(one)),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Problem::LongInspection { took } => {
                write!(f, "Inspection took {} seconds; the limit is 15", format_time(took))
            }
            Problem::TurnedBeforeStart => write!(f, "The cube was turned after scrambling, before the timer started"),
            Problem::NotScrambled => write!(f, "The cube was not in the scrambled state when the timer started"),
            Problem::StoppedEarly { one_turn_left: true } => write!(f, "The timer was stopped one turn before the cube was solved"),
            Problem::StoppedEarly { one_turn_left: false } => write!(f, "The timer was stopped before the cube was solved"),
            Problem::TurnedAfterStop { one_turn_off: true } => {
                write!(f, "The cube was turned right after the timer stopped, leaving it one turn from solved")
            }
            Problem::TurnedAfterStop { one_turn_off: false } => {
                write!(f, "The cube was turned right after the timer stopped, leaving it unsolved")
            }
        }
    }
}

/// How the scrambling stood when the timer was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scrambled {
    Yes,
    /// It had been, and was turned since.
    Undone,
    Never,
}

/// Judges the start of an attempt. `inspection` is how long the cube had
/// been scrambled; both are `None` when there was no cube to go by.
pub fn at_start(inspection: Option<Duration>, scrambled: Option<Scrambled>) -> Vec<Problem> {
    let mut problems = Vec::new();
    match scrambled {
        Some(Scrambled::Undone) => problems.push(Problem::TurnedBeforeStart),
        Some(Scrambled::Never) => problems.push(Problem::NotScrambled),
        Some(Scrambled::Yes) | None => {}
    }
    if let Some(took) = inspection.filter(|&took| took > INSPECTION) {
        problems.push(Problem::LongInspection { took });
    }
    problems
}

/// Judges the end of an attempt from the cube as it was when the timer
/// stopped, and as it lay shortly afterwards.
pub fn at_stop(stopped: &CubeState, rest: &CubeState) -> Option<Problem> {
    if !stopped.is_solved() {
        Some(Problem::StoppedEarly { one_turn_left: stopped.is_one_turn_from_solved() })
    } else if !rest.is_solved() {
        Some(Problem::TurnedAfterStop { one_turn_off: rest.is_one_turn_from_solved() })
    } else {
        None
    }
}

/// What an attempt comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The time, counting `added` seconds of penalties.
    Time { total: Duration, added: u64 },
    Dnf,
}

pub fn outcome(time: Duration, problems: &[Problem]) -> Outcome {
    let penalties = || problems.iter().filter_map(|problem| problem.penalty());
    if penalties().any(|penalty| penalty == Penalty::Dnf) {
        return Outcome::Dnf;
    }
    // Each one adds its own two seconds.
    let added = 2 * penalties().count() as u64;
    Outcome::Time { total: time + Duration::from_secs(added), added }
}

impl fmt::Display for Outcome {
    /// `12.34`, `14.34+` for a time with penalties in it, or `DNF`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Outcome::Time { total, added: 0 } => f.pad(&format_time(total)),
            Outcome::Time { total, .. } => f.pad(&format!("{}+", format_time(total))),
            Outcome::Dnf => f.pad("DNF"),
        }
    }
}

/// What an inspection clock shows: whole seconds left, then the penalty for
/// starting now.
pub fn inspection_readout(elapsed: Duration) -> String {
    if elapsed > INSPECTION_LIMIT {
        "DNF".to_owned()
    } else if elapsed > INSPECTION {
        "+2".to_owned()
    } else {
        // 15 for the whole of the first second, 1 for the last.
        ((INSPECTION - elapsed).as_secs_f64().ceil() as u64).max(1).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scramble::Scramble;

    fn secs(seconds: f32) -> Duration {
        Duration::from_secs_f32(seconds)
    }

    fn state(turns: &str) -> CubeState {
        Scramble::parse(turns).unwrap().state()
    }

    #[test]
    fn a_clean_attempt_has_no_problems() {
        assert_eq!(at_start(Some(secs(9.0)), Some(Scrambled::Yes)), []);
        assert_eq!(at_start(Some(secs(15.0)), Some(Scrambled::Yes)), []);
        assert_eq!(at_start(None, None), []);
        assert_eq!(at_stop(&CubeState::SOLVED, &CubeState::SOLVED), None);
    }

    #[test]
    fn inspection_costs_two_seconds_past_15_and_the_attempt_past_17() {
        let long = at_start(Some(secs(16.2)), Some(Scrambled::Yes));
        assert_eq!(long, [Problem::LongInspection { took: secs(16.2) }]);
        assert_eq!(long[0].penalty(), Some(Penalty::PlusTwo));
        assert_eq!(at_start(Some(secs(17.0)), Some(Scrambled::Yes))[0].penalty(), Some(Penalty::PlusTwo));
        assert_eq!(at_start(Some(secs(17.5)), Some(Scrambled::Yes))[0].penalty(), Some(Penalty::Dnf));
    }

    #[test]
    fn turning_before_the_timer_starts_loses_the_attempt() {
        let problems = at_start(None, Some(Scrambled::Undone));
        assert_eq!(problems, [Problem::TurnedBeforeStart]);
        assert_eq!(outcome(secs(10.0), &problems), Outcome::Dnf);
        // Never scrambled at all is recorded, without a penalty.
        let problems = at_start(None, Some(Scrambled::Never));
        assert_eq!(problems, [Problem::NotScrambled]);
        assert_eq!(outcome(secs(10.0), &problems), Outcome::Time { total: secs(10.0), added: 0 });
    }

    #[test]
    fn the_cube_at_the_stop_decides_between_two_seconds_and_dnf() {
        let solved = CubeState::SOLVED;
        assert_eq!(at_stop(&state("U"), &state("U")), Some(Problem::StoppedEarly { one_turn_left: true }));
        assert_eq!(at_stop(&state("U2"), &state("U2")).unwrap().penalty(), Some(Penalty::PlusTwo));
        assert_eq!(at_stop(&state("R U"), &state("R U")), Some(Problem::StoppedEarly { one_turn_left: false }));
        assert_eq!(at_stop(&state("R U"), &state("R U")).unwrap().penalty(), Some(Penalty::Dnf));
        // Finishing it after the stop does not make it finished in time.
        assert_eq!(at_stop(&state("U"), &solved), Some(Problem::StoppedEarly { one_turn_left: true }));
        // Solved at the stop, then a turn too many.
        assert_eq!(at_stop(&solved, &state("U")), Some(Problem::TurnedAfterStop { one_turn_off: true }));
        assert_eq!(at_stop(&solved, &state("U R")).unwrap().penalty(), Some(Penalty::Dnf));
    }

    #[test]
    fn penalties_add_up_and_a_dnf_beats_them_all() {
        let late = Problem::LongInspection { took: secs(16.0) };
        let early = Problem::StoppedEarly { one_turn_left: true };
        assert_eq!(outcome(secs(12.34), &[]).to_string(), "12.34");
        assert_eq!(outcome(secs(12.34), &[early]).to_string(), "14.34+");
        assert_eq!(outcome(secs(12.34), &[late, early]), Outcome::Time { total: secs(16.34), added: 4 });
        assert_eq!(outcome(secs(12.34), &[late, Problem::TurnedBeforeStart]).to_string(), "DNF");
        assert_eq!(outcome(secs(59.5), &[early]).to_string(), "1:01.50+");
    }

    #[test]
    fn the_inspection_clock_counts_down_then_names_the_penalty() {
        assert_eq!(inspection_readout(secs(0.0)), "15");
        assert_eq!(inspection_readout(secs(0.9)), "15");
        assert_eq!(inspection_readout(secs(1.1)), "14");
        assert_eq!(inspection_readout(secs(14.5)), "1");
        assert_eq!(inspection_readout(secs(15.0)), "1");
        assert_eq!(inspection_readout(secs(15.5)), "+2");
        assert_eq!(inspection_readout(secs(17.5)), "DNF");
    }
}
