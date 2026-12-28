//! One sitting at the timer: the scramble being followed, inspection, the
//! timed solve and what the cube did during it, and the solves so far.
//!
//! This is where the timer, the scramble guide and the cube's reports meet.
//! It is told what happened and when (a key, a turn of the cube) and decides
//! what that means. It reads no clock and touches no hardware itself.

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use crate::analysis::{self, Analysis};
use crate::guide::Guide;
use crate::moves::Move;
use crate::orientation::{Orientation, Rotation};
use crate::penalty::{self, Outcome, Problem, Scrambled};
use crate::scramble::Scramble;
use crate::solution::{self, Action, Recorded, Step};
use crate::state::CubeState;
use crate::timer::{Phase, Timer};

/// For this long after the timer stops, the cube is still watched: a turn
/// now means it was not at rest, solved, when the timer stopped. No longer
/// than a turn already under way takes to land: after that, a turn is the
/// next scramble being started.
pub const WATCH_AFTER_STOP: Duration = Duration::from_millis(300);
/// A turn reported this soon after the stop was made before it. The report
/// takes time to arrive, and a hand cannot get from the cube to the keyboard
/// any faster.
pub const LATE_ARRIVAL: Duration = Duration::from_millis(100);

/// One timed solve.
#[derive(Clone, Debug)]
pub struct Solve {
    /// When the timer stopped.
    pub finished: SystemTime,
    /// As timed, before any penalty.
    pub time: Duration,
    pub scramble: Option<Scramble>,
    /// Everything the cube reported during the solve, untouched. The
    /// solution is worked out from this, and a replay will be too.
    pub events: Vec<Recorded>,
    /// The solution as it would be written, starting with the rotations
    /// from the scrambling position to how the cube was picked up. Empty if
    /// no cube was connected.
    pub solution: Vec<Step>,
    /// Moves went missing on the way from the cube, so `events` has a hole in it.
    pub lost_moves: bool,
    /// What went wrong around the solve, penalties and all.
    pub problems: Vec<Problem>,
    /// Turns made in the moment after the timer stopped.
    pub after_stop: Vec<Recorded>,
    /// The rotations from the scrambling position to how the cube was being
    /// held when the timer started.
    pub picked_up: Vec<Rotation>,

    start_problems: Vec<Problem>,
    /// The cube when the timer stopped, and as last seen within the watch
    /// after it. `None` without a cube.
    at_stop: Option<CubeState>,
    at_rest: Option<CubeState>,
    /// Worked out the first time it is asked for.
    analysis: OnceLock<Analysis>,
}

/// What of a solve is kept when it is stored. The rest is worked out again.
#[derive(Clone, Debug, PartialEq)]
pub struct SolveRecord {
    pub finished: SystemTime,
    pub time: Duration,
    pub scramble: Option<Scramble>,
    pub events: Vec<Recorded>,
    pub lost_moves: bool,
    /// As judged at the time. Not judged again: that needs the cube.
    pub problems: Vec<Problem>,
    pub after_stop: Vec<Recorded>,
    pub picked_up: Vec<Rotation>,
}

impl Solve {
    pub fn outcome(&self) -> Outcome {
        penalty::outcome(self.time, &self.problems)
    }

    /// The solve broken down into the stages of its method.
    pub fn analysis(&self) -> &Analysis {
        self.analysis.get_or_init(|| analysis::analyse(self))
    }

    pub fn record(&self) -> SolveRecord {
        SolveRecord {
            finished: self.finished,
            time: self.time,
            scramble: self.scramble.clone(),
            events: self.events.clone(),
            lost_moves: self.lost_moves,
            problems: self.problems.clone(),
            after_stop: self.after_stop.clone(),
            picked_up: self.picked_up.clone(),
        }
    }

    /// A solve from an earlier sitting, as it was stored.
    pub fn restored(record: SolveRecord) -> Self {
        let mut solve = Self {
            finished: record.finished,
            time: record.time,
            scramble: record.scramble,
            events: record.events,
            solution: Vec::new(),
            lost_moves: record.lost_moves,
            problems: record.problems,
            after_stop: record.after_stop,
            picked_up: record.picked_up,
            start_problems: Vec::new(),
            at_stop: None,
            at_rest: None,
            analysis: OnceLock::new(),
        };
        solve.write_solution();
        solve
    }

    /// Works out everything that is derived from what was recorded.
    fn judge(&mut self) {
        self.problems = self.start_problems.clone();
        if let (Some(stopped), Some(rest)) = (&self.at_stop, &self.at_rest) {
            self.problems.extend(penalty::at_stop(stopped, rest));
        }
        self.write_solution();
    }

    fn write_solution(&mut self) {
        // It was read from the solution and the problems as they stood.
        self.analysis = OnceLock::new();
        self.solution.clear();
        if !self.events.is_empty() {
            self.solution = solution::inspection(self.picked_up.iter().copied());
            self.solution.extend(solution::simplify(&self.events));
        }
    }
}

/// What has happened to the list of solves that whoever stores it has not
/// been told about yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsaved {
    /// A solve was added at the end.
    Added,
    /// The newest solve was altered: the cube moved just after the stop.
    Altered,
}

/// What the cube reports while the timer runs.
#[derive(Debug)]
struct Recording {
    started: Instant,
    /// How the cube was being held when the timer started.
    held: Orientation,
    events: Vec<Recorded>,
    lost_moves: bool,
    problems: Vec<Problem>,
}

#[derive(Debug)]
pub struct Session {
    timer: Timer,
    scramble: Option<Scramble>,
    /// The connected cube's state, and how it is being held.
    cube: Option<CubeState>,
    orientation: Orientation,
    /// Follows the cube through the scramble. Needs both a cube and a scramble.
    guide: Option<Guide>,
    /// Since when the cube has been sitting scrambled.
    inspection: Option<Instant>,
    /// Being filled in while the timer runs.
    recording: Option<Recording>,
    /// When the timer last stopped: the newest solve is watched for a while after.
    stopped: Option<Instant>,
    solves: Vec<Solve>,
    unsaved: Option<Unsaved>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            timer: Timer::new(),
            scramble: None,
            cube: None,
            orientation: Orientation::HOME,
            guide: None,
            inspection: None,
            recording: None,
            stopped: None,
            solves: Vec::new(),
            unsaved: None,
        }
    }

    /// Puts another list of solves on show, such as a stored session's.
    /// Refused during a solve.
    pub fn replace_solves(&mut self, solves: Vec<Solve>) -> bool {
        if self.recording.is_some() {
            return false;
        }
        (self.solves, self.stopped, self.unsaved) = (solves, None, None);
        true
    }

    /// Takes a solve off the list, counting from the oldest at 0.
    pub fn remove_solve(&mut self, index: usize) -> Option<Solve> {
        if index >= self.solves.len() {
            return None;
        }
        if index + 1 == self.solves.len() {
            // The newest: nothing the cube does now can belong to it.
            (self.stopped, self.unsaved) = (None, None);
        }
        Some(self.solves.remove(index))
    }

    /// What has changed in the list of solves since this was last asked.
    pub fn take_unsaved(&mut self) -> Option<Unsaved> {
        self.unsaved.take()
    }

    pub fn timer(&self) -> &Timer {
        &self.timer
    }

    pub fn scramble(&self) -> Option<&Scramble> {
        self.scramble.as_ref()
    }

    /// The scramble's progress on the cube. `None` without a cube, or while solving.
    pub fn guide(&self) -> Option<&Guide> {
        self.guide.as_ref().filter(|_| self.recording.is_none())
    }

    /// How long the cube has been scrambled and waiting, if it is.
    pub fn inspection(&self, now: Instant) -> Option<Duration> {
        self.inspection.map(|since| now.saturating_duration_since(since))
    }

    /// Oldest first.
    pub fn solves(&self) -> &[Solve] {
        &self.solves
    }

    /// Shows a new scramble. `at` is now.
    pub fn give_scramble(&mut self, scramble: Scramble, at: Instant) {
        self.guide = self.cube.map(|cube| Guide::new(scramble.clone(), cube));
        self.scramble = Some(scramble);
        self.inspection = None;
        self.watch_inspection(at);
    }

    /// Drops the scramble on show, to be given another. Not while a solve of it is under way.
    pub fn skip_scramble(&mut self) {
        if self.recording.is_none() {
            (self.scramble, self.guide, self.inspection) = (None, None, None);
        }
    }

    /// A cube is connected and in this state, or it has told us that its
    /// state is not what we thought: turns were lost.
    pub fn cube_synced(&mut self, cube: CubeState, at: Instant) {
        self.cube = Some(cube);
        if let Some(recording) = &mut self.recording {
            recording.lost_moves = true;
        }
        match (&mut self.guide, &self.scramble) {
            (Some(guide), _) => guide.jumped(cube),
            (None, Some(scramble)) => self.guide = Some(Guide::new(scramble.clone(), cube)),
            (None, None) => {}
        }
        self.watch_inspection(at);
    }

    /// The cube is no longer connected.
    pub fn cube_gone(&mut self) {
        (self.cube, self.guide, self.inspection) = (None, None, None);
        if let Some(recording) = &mut self.recording {
            recording.lost_moves = true;
        }
    }

    /// The pose the cube is in was declared its home.
    pub fn cube_home(&mut self) {
        self.orientation = Orientation::HOME;
    }

    /// A face was turned at `at`. `mv` names it by its centre, `orientation`
    /// says how the cube was held, and `cube` is the state it is in now.
    pub fn cube_turned(&mut self, mv: Move, cube: CubeState, orientation: Orientation, at: Instant) {
        self.cube = Some(cube);
        self.orientation = orientation;
        let action = Action::Turn(orientation.seen_move(mv));
        if let Some(recording) = &mut self.recording {
            recording.events.push(Recorded { at: at.saturating_duration_since(recording.started), action });
            return;
        }
        self.after_stop(action, Some(cube), at);
        if let Some(guide) = &mut self.guide {
            guide.turned(mv, cube);
        }
        self.watch_inspection(at);
    }

    /// The whole cube was rotated at `at`, and is now held this way.
    pub fn cube_rotated(&mut self, rotation: Rotation, orientation: Orientation, at: Instant) {
        self.orientation = orientation;
        let action = Action::Rotation(rotation);
        match &mut self.recording {
            Some(recording) => recording.events.push(Recorded { at: at.saturating_duration_since(recording.started), action }),
            None => self.after_stop(action, None, at),
        }
    }

    /// Something the cube did with no solve running. If the last one has
    /// only just stopped, it still counts towards that.
    fn after_stop(&mut self, action: Action, cube: Option<CubeState>, at: Instant) {
        let (Some(stopped), Some(solve)) = (self.stopped, self.solves.last_mut()) else {
            return;
        };
        let late = at.saturating_duration_since(stopped);
        if late > WATCH_AFTER_STOP {
            return;
        }
        // Time since the solve started; a report can also date from just before the stop.
        let recorded = Recorded { at: (solve.time + late).saturating_sub(stopped.saturating_duration_since(at)), action };
        if late <= LATE_ARRIVAL {
            solve.events.push(recorded);
            solve.at_stop = cube.or(solve.at_stop);
        } else if cube.is_some() {
            solve.after_stop.push(recorded);
        }
        solve.at_rest = cube.or(solve.at_rest);
        solve.judge();
        self.unsaved.get_or_insert(Unsaved::Altered);
    }

    /// Inspection runs for as long as the cube sits scrambled before a solve.
    fn watch_inspection(&mut self, at: Instant) {
        if self.recording.is_some() {
            return;
        }
        if self.guide.as_ref().is_some_and(Guide::is_complete) {
            self.inspection.get_or_insert(at);
        } else {
            self.inspection = None;
        }
    }

    /// A key went down at `at` (not auto-repeat). Returns whether that
    /// stopped the timer, which leaves the session wanting a new scramble.
    /// `today` is the same moment by the calendar, to date the solve with.
    pub fn key_down(&mut self, is_start_key: bool, at: Instant, today: SystemTime) -> bool {
        let Some(time) = self.timer.key_down(is_start_key, at) else {
            return false;
        };
        let recording = self.recording.take();
        let (events, lost_moves, held, start_problems) = match recording {
            Some(recording) => (recording.events, recording.lost_moves, recording.held, recording.problems),
            None => (Vec::new(), false, Orientation::HOME, Vec::new()),
        };
        let mut solve = Solve {
            finished: today,
            time,
            scramble: self.scramble.take(),
            events,
            solution: Vec::new(),
            lost_moves,
            problems: Vec::new(),
            after_stop: Vec::new(),
            picked_up: held.rotations().collect(),
            start_problems,
            at_stop: self.cube,
            at_rest: self.cube,
            analysis: OnceLock::new(),
        };
        solve.judge();
        self.solves.push(solve);
        (self.guide, self.inspection, self.stopped) = (None, None, Some(at));
        self.unsaved = Some(Unsaved::Added);
        true
    }

    /// The start key came up. Returns whether that started the timer.
    pub fn start_key_up(&mut self, at: Instant) -> bool {
        if !self.timer.start_key_up(at) {
            return false;
        }
        let scrambled = self.guide.as_ref().map(|guide| match (guide.is_complete(), guide.was_complete()) {
            (true, _) => Scrambled::Yes,
            (false, true) => Scrambled::Undone,
            (false, false) => Scrambled::Never,
        });
        let inspection = self.inspection.take().map(|since| at.saturating_duration_since(since));
        self.recording = Some(Recording {
            started: at,
            held: self.orientation,
            events: Vec::new(),
            lost_moves: false,
            problems: penalty::at_start(inspection, scrambled),
        });
        self.stopped = None;
        true
    }

    /// Backs out of holding the start key without starting.
    pub fn cancel_hold(&mut self) {
        self.timer.cancel_hold();
    }

    pub fn phase(&self, now: Instant) -> Phase {
        self.timer.phase(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::penalty::Penalty;

    const SCRAMBLE: &str = "R U F2 D' L B2";
    const SOLUTION: &str = "B2 L' D F2 U' R'";

    /// A solver at the timer with a cube, and a clock that only moves when told to.
    struct Desk {
        session: Session,
        cube: CubeState,
        now: Instant,
    }

    impl Desk {
        /// A solved cube connected, and the scramble on show.
        fn new() -> Self {
            let mut desk = Self::without_cube();
            desk.session.cube_synced(desk.cube, desk.now);
            desk
        }

        fn without_cube() -> Self {
            let mut desk = Self { session: Session::new(), cube: CubeState::SOLVED, now: Instant::now() };
            desk.session.give_scramble(Scramble::parse(SCRAMBLE).unwrap(), desk.now);
            desk
        }

        fn wait(&mut self, ms: u64) -> &mut Self {
            self.now += Duration::from_millis(ms);
            self
        }

        /// Makes these turns, 100 ms apart, each reported as it is made.
        fn turn(&mut self, turns: &str) -> &mut Self {
            self.turn_reported_after(turns, 0)
        }

        /// Makes these turns now, but has each reach the session only `delay` ms later.
        fn turn_reported_after(&mut self, turns: &str, delay: u64) -> &mut Self {
            for turn in Scramble::parse(turns).unwrap().turns {
                let (prime, times) = if turn.quarters == 3 { (true, 1) } else { (false, turn.quarters) };
                for _ in 0..times {
                    self.wait(100);
                    let mv = Move::new(turn.face, prime);
                    self.cube.apply(mv);
                    self.session.cube_turned(mv, self.cube, Orientation::HOME, self.now + Duration::from_millis(delay));
                }
            }
            self
        }

        /// Holds the start key long enough and lets go.
        fn start(&mut self) -> &mut Self {
            assert!(!self.session.key_down(true, self.now, SystemTime::UNIX_EPOCH));
            self.wait(400);
            assert!(self.session.start_key_up(self.now));
            self
        }

        fn stop(&mut self) -> &mut Self {
            assert!(self.session.key_down(false, self.now, SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)));
            assert!(self.session.scramble().is_none(), "a stop uses up the scramble");
            self
        }

        fn inspection(&self) -> Option<Duration> {
            self.session.inspection(self.now)
        }

        fn last(&self) -> &Solve {
            self.session.solves().last().unwrap()
        }
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_clean_attempt_from_scramble_to_solved() {
        let mut desk = Desk::new();
        assert_eq!(desk.inspection(), None);
        desk.turn(SCRAMBLE);
        assert_eq!(desk.inspection(), Some(ms(0)), "inspection starts with the last turn of the scramble");
        assert_eq!(desk.wait(5000).inspection(), Some(ms(5000)));

        desk.start();
        assert_eq!(desk.inspection(), None);
        assert!(desk.session.guide().is_none(), "no scramble guidance during the solve");
        desk.turn(SOLUTION).wait(250).stop().wait(3000);

        let solve = desk.last();
        // Six turns, two of them half turns: eight quarters 100 ms apart, then 250 ms to the key.
        assert_eq!(solve.time, ms(800 + 250));
        assert_eq!(solve.problems, []);
        assert_eq!(solve.outcome().to_string(), "1.05");
        assert_eq!(solve.scramble.as_ref().unwrap().to_string(), SCRAMBLE);
        assert_eq!(solution::notation(&solve.solution), SOLUTION);
        assert_eq!(solve.events.len(), 8);
        assert!(solve.after_stop.is_empty() && !solve.lost_moves);
    }

    #[test]
    fn starting_late_is_penalised() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).wait(15_800).start().turn(SOLUTION).wait(200).stop();
        // 15.8 s waiting plus 0.4 s holding the key.
        assert_eq!(desk.last().problems, [Problem::LongInspection { took: ms(16_200) }]);
        assert_eq!(desk.last().outcome(), Outcome::Time { total: ms(1000 + 2000), added: 2 });

        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).wait(17_000).start().turn(SOLUTION).wait(200).stop();
        assert_eq!(desk.last().outcome(), Outcome::Dnf);
    }

    #[test]
    fn turning_during_inspection_stops_it_and_starting_then_is_a_dnf() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).wait(3000).turn("U");
        assert_eq!(desk.inspection(), None);
        desk.start().turn("U'").turn(SOLUTION).wait(200).stop();
        assert_eq!(desk.last().problems, [Problem::TurnedBeforeStart]);
        assert_eq!(desk.last().outcome(), Outcome::Dnf);
    }

    #[test]
    fn putting_the_cube_back_restarts_inspection() {
        // The last turn of the scramble overshot, and was corrected.
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).wait(3000).turn("B").wait(500).turn("B'");
        assert_eq!(desk.wait(2000).inspection(), Some(ms(2000)));
        desk.start().turn(SOLUTION).wait(200).stop();
        assert_eq!(desk.last().problems, []);
    }

    #[test]
    fn starting_without_scrambling_is_noted_but_not_penalised() {
        let mut desk = Desk::new();
        desk.turn("R U").start().turn("U' R'").wait(200).stop();
        assert_eq!(desk.last().problems, [Problem::NotScrambled]);
        assert_eq!(desk.last().outcome(), Outcome::Time { total: ms(400), added: 0 });
    }

    #[test]
    fn stopping_before_the_cube_is_solved() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn("B2 L' D F2 U'").wait(200).stop().wait(2000);
        assert_eq!(desk.last().problems, [Problem::StoppedEarly { one_turn_left: true }]);
        assert_eq!(desk.last().outcome().to_string(), "2.90+");

        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn("B2 L' D F2").wait(200).stop().wait(2000);
        assert_eq!(desk.last().problems, [Problem::StoppedEarly { one_turn_left: false }]);
        assert_eq!(desk.last().problems[0].penalty(), Some(Penalty::Dnf));
    }

    #[test]
    fn finishing_the_solve_after_the_stop_does_not_count() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn("B2 L' D F2 U'").wait(200).stop();
        // The last turn, a third of a second after the key.
        desk.wait(200).turn("R'");
        assert_eq!(desk.last().problems, [Problem::StoppedEarly { one_turn_left: true }]);
        assert_eq!(solution::notation(&desk.last().solution), "B2 L' D F2 U'");
        assert_eq!(solution::notation(&solution::as_reported(&desk.last().after_stop)), "R'");
    }

    #[test]
    fn a_last_turn_that_is_reported_late_still_counts() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn("B2 L' D F2 U'");
        // Made 150 ms before the key went down, heard of 60 ms after.
        desk.turn_reported_after("R'", 210).wait(150).stop().wait(2000);
        assert_eq!(desk.last().problems, []);
        assert_eq!(solution::notation(&desk.last().solution), SOLUTION);
        assert_eq!(desk.last().events.last().unwrap().at, desk.last().time + ms(60));
    }

    #[test]
    fn a_turn_too_many_right_after_the_stop() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn(SOLUTION).wait(150).stop();
        assert_eq!(desk.last().problems, []);
        desk.wait(50).turn("U");
        assert_eq!(desk.last().problems, [Problem::TurnedAfterStop { one_turn_off: true }]);
        assert_eq!(desk.last().outcome().to_string(), "2.95+");
        assert_eq!(solution::notation(&desk.last().solution), SOLUTION, "the solution itself is as it was");
        // And another makes it worse.
        desk.turn("R");
        assert_eq!(desk.last().problems, [Problem::TurnedAfterStop { one_turn_off: false }]);
        assert_eq!(desk.last().outcome(), Outcome::Dnf);
    }

    #[test]
    fn turns_well_after_the_stop_belong_to_the_next_scramble() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn(SOLUTION).wait(150).stop();
        desk.session.give_scramble(Scramble::parse("U R2 F").unwrap(), desk.now);
        // The first of them 350 ms after the stop: hands straight back on the cube.
        desk.wait(250).turn("U R2");
        assert_eq!(desk.last().problems, []);
        assert!(desk.last().after_stop.is_empty());
        assert!(!desk.session.guide().unwrap().is_complete());
        desk.turn("F");
        assert_eq!(desk.inspection(), Some(ms(0)));
    }

    #[test]
    fn after_a_dnf_the_next_scramble_starts_from_where_the_cube_is() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn("B2 L'").wait(200).stop().wait(2000);
        let next = Scramble::parse("U R2 F D L' B").unwrap();
        desk.session.give_scramble(next.clone(), desk.now);
        // Whatever the guide says leads to the new scramble's state.
        for _ in 0..40 {
            let steps = desk.session.guide().unwrap().steps();
            let Some(step) = steps.into_iter().find(|step| step.stage != crate::guide::Stage::Done) else { break };
            desk.turn(&step.turn.to_string());
        }
        assert_eq!(desk.cube, next.state());
        assert_eq!(desk.inspection(), Some(ms(0)));
    }

    #[test]
    fn without_a_cube_it_is_a_plain_timer() {
        let mut desk = Desk::without_cube();
        assert!(desk.session.guide().is_none());
        desk.wait(30_000).start().wait(12_340).stop().wait(2000);
        let solve = desk.last();
        assert_eq!((solve.time, &solve.problems[..]), (ms(12_340), &[][..]));
        assert!(solve.solution.is_empty() && solve.events.is_empty());
        assert_eq!(solve.scramble.as_ref().unwrap().to_string(), SCRAMBLE);
    }

    #[test]
    fn a_cube_that_connects_or_drops_out_part_way() {
        let mut desk = Desk::without_cube();
        // Connecting with the cube already half scrambled picks up from there.
        desk.cube = Scramble::parse("R U F2").unwrap().state();
        desk.session.cube_synced(desk.cube, desk.now);
        desk.turn("D' L B2");
        assert_eq!(desk.inspection(), Some(ms(0)));
        // Losing it ends inspection: there is nothing to go by any more.
        desk.session.cube_gone();
        assert_eq!(desk.inspection(), None);
        assert!(desk.session.guide().is_none());
        // And a solve it drops out of says so.
        desk.session.cube_synced(desk.cube, desk.now);
        desk.start().turn("B2 L'");
        desk.session.cube_gone();
        desk.wait(3000).stop();
        assert!(desk.last().lost_moves);
    }

    #[test]
    fn whoever_stores_the_solves_hears_of_each_change_once() {
        let mut desk = Desk::new();
        assert_eq!(desk.session.take_unsaved(), None);
        desk.turn(SCRAMBLE).start().turn(SOLUTION).wait(150).stop();
        assert_eq!(desk.session.take_unsaved(), Some(Unsaved::Added));
        assert_eq!(desk.session.take_unsaved(), None);
        // The turn too many changes the solve that was already handed over.
        desk.wait(200).turn("U");
        assert_eq!(desk.session.take_unsaved(), Some(Unsaved::Altered));
        // If nobody asked in between, it is still simply a new solve.
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).start().turn(SOLUTION).wait(150).stop().wait(200).turn("U");
        assert_eq!(desk.session.take_unsaved(), Some(Unsaved::Added));
    }

    #[test]
    fn a_solve_survives_being_stored_and_restored() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE).wait(16_000).start().turn("B2 L' D F2 U'").wait(150).stop().wait(200).turn("R'");
        let solve = desk.last();
        let restored = Solve::restored(solve.record());
        assert_eq!(restored.record(), solve.record());
        assert_eq!(restored.solution, solve.solution);
        assert_eq!(restored.outcome(), solve.outcome());
        assert_eq!(restored.problems.len(), 2);
        assert_eq!(restored.finished, SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    }

    #[test]
    fn solves_can_be_removed_and_the_list_replaced() {
        let mut desk = Desk::new();
        for _ in 0..3 {
            desk.session.give_scramble(Scramble::parse(SCRAMBLE).unwrap(), desk.now);
            let pause = 100 * (1 + desk.session.solves().len() as u64);
            desk.turn(SCRAMBLE).start().turn(SOLUTION).wait(pause).stop().wait(2000);
        }
        let times = |desk: &Desk| desk.session.solves().iter().map(|solve| solve.time.as_millis()).collect::<Vec<_>>();
        assert_eq!(times(&desk), [900, 1000, 1100]);
        assert_eq!(desk.session.remove_solve(1).unwrap().time, ms(1000));
        assert_eq!(times(&desk), [900, 1100]);
        assert!(desk.session.remove_solve(2).is_none());

        // Removing the newest right after its stop: a turn then is nobody's.
        desk.session.give_scramble(Scramble::parse(SCRAMBLE).unwrap(), desk.now);
        desk.turn(SCRAMBLE).start().turn(SOLUTION).wait(100).stop();
        desk.session.remove_solve(2);
        desk.wait(200).turn("U");
        assert_eq!(times(&desk), [900, 1100]);
        assert_eq!(desk.session.solves()[1].problems, []);
        assert_eq!(desk.session.take_unsaved(), None);

        // Another session's solves take their place, but not mid-solve.
        let other = vec![Solve::restored(desk.session.solves()[0].record())];
        assert!(desk.session.replace_solves(other.clone()));
        assert_eq!(times(&desk), [900]);
        desk.start();
        assert!(!desk.session.replace_solves(Vec::new()));
        assert_eq!(times(&desk), [900]);
    }

    #[test]
    fn skipping_a_scramble_is_refused_during_a_solve() {
        let mut desk = Desk::new();
        desk.turn(SCRAMBLE);
        desk.session.skip_scramble();
        assert!(desk.session.scramble().is_none() && desk.inspection().is_none());
        desk.session.give_scramble(Scramble::parse(SCRAMBLE).unwrap(), desk.now);
        assert_eq!(desk.inspection(), Some(ms(0)), "the cube is already in this scramble's state");
        desk.start();
        desk.session.skip_scramble();
        assert!(desk.session.scramble().is_some());
    }
}
