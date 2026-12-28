//! Playing a recorded solve back.
//!
//! A replay is a clock running over the solve's own time, and everything
//! shown follows from where that clock stands: which steps have been made,
//! and how far along the one being made is. So playing, stepping, dragging
//! the clock about and jumping to a step are all the same thing, a way of
//! moving the clock.
//!
//! It reads no real clock itself: it is told how much time has passed.

use std::time::Duration;

use crate::analysis;
use crate::session::Solve;
use crate::solution::Step;
use crate::stickers::Stickers;

/// A turn is shown starting this long before the cube reported it: the
/// report comes when the turn is all but made.
const LEAD: Duration = Duration::from_millis(100);
/// No step is shown faster than this, however close on the last one it
/// came, or it would not be seen at all.
const SHORTEST: Duration = Duration::from_millis(30);
/// Stepping through one step takes at most this long, whatever pause the
/// step has in the middle of it.
const STEP_TIME: Duration = Duration::from_millis(300);
/// How fast a replay can be played, as multiples of how fast it was solved.
pub const SPEEDS: [f32; 6] = [0.1, 0.25, 0.5, 1.0, 2.0, 4.0];
const USUAL_SPEED: usize = 3;

/// When a step is shown being made, on the solve's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    begin: Duration,
    end: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Paused,
    Playing,
    /// Going to `to`, forwards or back, and stopping there: one step.
    /// `rate` is how fast, in the same terms as a speed.
    Stepping { to: Duration, rate: f32 },
}

#[derive(Clone, Debug)]
pub struct Replay {
    steps: Vec<Step>,
    /// `states[n]` is the cube after `n` steps.
    states: Vec<Stickers>,
    spans: Vec<Span>,
    length: Duration,
    /// Where the clock stands.
    at: Duration,
    motion: Motion,
    /// Which of [`SPEEDS`].
    speed: usize,
}

impl Replay {
    /// A replay of `solve`, or why there cannot be one.
    pub fn of(solve: &Solve) -> Result<Self, &'static str> {
        Ok(Self::new(&analysis::start(solve)?, &solve.solution, solve.time))
    }

    /// A replay of `steps` made on a cube that started as `start`, timed at `time`.
    pub fn new(start: &Stickers, steps: &[Step], time: Duration) -> Self {
        let mut states = vec![start.clone()];
        let mut spans: Vec<Span> = Vec::with_capacity(steps.len());
        // The rotations a solution opens with are how the cube was picked
        // up before the timer started: they are not shown being made.
        let picked_up = steps.iter().take_while(|step| !step.is_turn() && step.until.is_zero()).count();
        for (index, &step) in steps.iter().enumerate() {
            let mut cube = states[index].clone();
            cube.apply(step);
            states.push(cube);
            let before = spans.last().map_or(Duration::ZERO, |span| span.end);
            spans.push(if index < picked_up {
                Span { begin: Duration::ZERO, end: Duration::ZERO }
            } else {
                // One at a time, in order, each as near its own time as the last allows.
                let begin = step.at.saturating_sub(LEAD).max(before);
                Span { begin, end: step.until.max(begin + SHORTEST) }
            });
        }
        let length = spans.last().map_or(time, |last| last.end.max(time));
        Self { steps: steps.to_vec(), states, spans, length, at: Duration::ZERO, motion: Motion::Paused, speed: USUAL_SPEED }
    }

    /// How long the replay runs: the solve's time, or a little more if its
    /// last turn was reported after the stop.
    pub fn length(&self) -> Duration {
        self.length
    }

    /// Where the clock stands.
    pub fn position(&self) -> Duration {
        self.at
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// When each step is done being shown.
    pub fn step_ends(&self) -> impl Iterator<Item = Duration> + '_ {
        self.spans.iter().map(|span| span.end)
    }

    /// Playing on by itself, as opposed to standing still or making one step.
    pub fn is_playing(&self) -> bool {
        self.motion == Motion::Playing
    }

    pub fn speed(&self) -> f32 {
        SPEEDS[self.speed]
    }

    pub fn can_go_faster(&self) -> bool {
        self.speed + 1 < SPEEDS.len()
    }

    pub fn can_go_slower(&self) -> bool {
        self.speed > 0
    }

    pub fn faster(&mut self) {
        self.speed = (self.speed + 1).min(SPEEDS.len() - 1);
    }

    pub fn slower(&mut self) {
        self.speed = self.speed.saturating_sub(1);
    }

    /// Plays on from here; from the start, if this is the end.
    pub fn play(&mut self) {
        if self.at >= self.length {
            self.at = Duration::ZERO;
        }
        self.motion = Motion::Playing;
    }

    pub fn pause(&mut self) {
        self.finish_step();
        self.motion = Motion::Paused;
    }

    pub fn toggle(&mut self) {
        if self.is_playing() { self.pause() } else { self.play() }
    }

    /// Back to the start, standing still.
    pub fn reset(&mut self) {
        (self.at, self.motion) = (Duration::ZERO, Motion::Paused);
    }

    /// Puts the clock at `at`. Goes on playing if it was.
    pub fn seek(&mut self, at: Duration) {
        self.stop_stepping();
        self.at = at.min(self.length);
    }

    /// Puts the clock where step `index` is about to be made.
    pub fn show_step(&mut self, index: usize) {
        if let Some(span) = self.spans.get(index) {
            self.seek(span.begin);
        }
    }

    /// Makes the next step and stops.
    pub fn step_forward(&mut self) {
        self.finish_step();
        if let Some(&span) = self.spans.get(self.steps_done()) {
            self.at = self.at.max(span.begin);
            self.motion = Motion::Stepping { to: span.end, rate: self.stepping_rate(span) };
        } else {
            self.motion = Motion::Paused;
        }
    }

    /// Takes the last step back and stops.
    pub fn step_back(&mut self) {
        self.finish_step();
        // The last step that has at least begun.
        let begun = self.spans.partition_point(|span| span.begin < self.at);
        if let Some(&span) = begun.checked_sub(1).and_then(|last| self.spans.get(last)) {
            self.at = self.at.min(span.end);
            self.motion = Motion::Stepping { to: span.begin, rate: self.stepping_rate(span) };
        } else {
            self.reset();
        }
    }

    fn stepping_rate(&self, span: Span) -> f32 {
        let unhurried = (span.end - span.begin).as_secs_f32() / STEP_TIME.as_secs_f32();
        self.speed().max(unhurried)
    }

    /// A step under way is made at once, so that the next thing asked for
    /// starts from a whole number of steps.
    fn finish_step(&mut self) {
        if let Motion::Stepping { to, .. } = self.motion {
            (self.at, self.motion) = (to, Motion::Paused);
        }
    }

    /// A step under way is left where it is.
    fn stop_stepping(&mut self) {
        if let Motion::Stepping { .. } = self.motion {
            self.motion = Motion::Paused;
        }
    }

    /// Moves the clock on by `real` of real time. Returns whether it is
    /// still moving, and so wants calling again soon.
    pub fn advance(&mut self, real: Duration) -> bool {
        match self.motion {
            Motion::Paused => {}
            Motion::Playing => {
                self.at += real.mul_f32(self.speed());
                if self.at >= self.length {
                    (self.at, self.motion) = (self.length, Motion::Paused);
                }
            }
            Motion::Stepping { to, rate } => {
                let moved = real.mul_f32(rate);
                self.at = if to >= self.at { (self.at + moved).min(to) } else { self.at.saturating_sub(moved).max(to) };
                if self.at == to {
                    self.motion = Motion::Paused;
                }
            }
        }
        self.motion != Motion::Paused
    }

    /// How many steps have been made in full.
    pub fn steps_done(&self) -> usize {
        self.spans.partition_point(|span| span.end <= self.at)
    }

    /// The step being made, or else the one to be made next. `None` at the end.
    pub fn next_step(&self) -> Option<usize> {
        Some(self.steps_done()).filter(|&next| next < self.steps.len())
    }

    /// The cube as it stands, not counting a step that is under way.
    pub fn cube(&self) -> &Stickers {
        &self.states[self.steps_done()]
    }

    /// The step under way, and how far along it is, from 0 to 1.
    pub fn turning(&self) -> Option<(Step, f32)> {
        let index = self.next_step()?;
        let (step, span) = (self.steps[index], self.spans[index]);
        if self.at <= span.begin {
            return None;
        }
        // How far along a movement lasting from `from` to `to` is, easing
        // in and out the way a hand does.
        let moved = |from: Duration, to: Duration| {
            let whole = to.saturating_sub(from).as_secs_f32();
            let part = if whole > 0.0 { (self.at.saturating_sub(from).as_secs_f32() / whole).clamp(0.0, 1.0) } else { 1.0 };
            part * part * (3.0 - 2.0 * part)
        };
        let progress = if step.until > step.at {
            // Two movements, one for its first turn and one for its last: a
            // half turn made in two goes, with however long between them.
            let first_made = step.at.clamp(span.begin + SHORTEST / 2, span.end);
            let last_begun = step.until.saturating_sub(LEAD).clamp(span.begin, span.end);
            0.5 * moved(span.begin, first_made) + 0.5 * moved(last_begun, span.end)
        } else {
            moved(span.begin, span.end)
        };
        Some((step, progress))
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::moves::Face;
    use crate::session::SolveRecord;
    use crate::solution::Layers;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn turn(face: Face, quarters: u8, at: u64) -> Step {
        Step::new(Layers::Face, face, quarters, ms(at))
    }

    /// A cube picked up with a `z2`, then R at 1 s, U at 1.2 s, a U2 made in
    /// two goes at 2 s and 2.6 s, and F at 3 s; stopped at 3.5 s.
    fn replay() -> Replay {
        let steps = [
            Step::new(Layers::Whole, Face::F, 2, Duration::ZERO),
            turn(Face::R, 1, 1000),
            turn(Face::U, 1, 1200),
            Step { until: ms(2600), ..turn(Face::U, 2, 2000) },
            turn(Face::F, 1, 3000),
        ];
        Replay::new(&Stickers::solved(), &steps, ms(3500))
    }

    fn after(steps: &[Step]) -> Stickers {
        let mut cube = Stickers::solved();
        steps.iter().for_each(|&step| cube.apply(step));
        cube
    }

    /// Lets real time pass in frames, as the window does.
    fn run(replay: &mut Replay, real: u64) {
        for _ in 0..real / 10 {
            replay.advance(ms(10));
        }
    }

    #[test]
    fn it_starts_still_with_the_cube_as_it_was_picked_up() {
        let replay = replay();
        assert_eq!(replay.position(), Duration::ZERO);
        assert!(!replay.is_playing());
        assert_eq!(replay.length(), ms(3500));
        // The rotation before the timer started has been made already.
        assert_eq!(replay.steps_done(), 1);
        assert_eq!(replay.cube(), &after(&replay.steps()[..1]));
        assert_eq!(replay.turning(), None);
        assert_eq!(replay.next_step(), Some(1));
    }

    #[test]
    fn playing_makes_each_step_at_the_time_it_was_made() {
        let mut replay = replay();
        replay.play();
        assert!(replay.is_playing());
        run(&mut replay, 500);
        assert_eq!((replay.position(), replay.steps_done(), replay.turning()), (ms(500), 1, None));

        // R is under way from a tenth of a second before it was reported.
        run(&mut replay, 450);
        let (step, progress) = replay.turning().expect("R is being made");
        assert_eq!(step.to_string(), "R");
        assert!((0.4..0.6).contains(&progress), "{progress}");
        assert_eq!(replay.cube(), &after(&replay.steps()[..1]));

        run(&mut replay, 60);
        assert_eq!((replay.steps_done(), replay.turning()), (2, None));
        assert_eq!(replay.cube(), &after(&replay.steps()[..2]));

        // To the end, where it stops by itself with every step made.
        assert!(replay.advance(ms(10)));
        run(&mut replay, 3000);
        assert!(!replay.is_playing() && !replay.advance(ms(10)));
        assert_eq!((replay.position(), replay.steps_done(), replay.next_step()), (ms(3500), 5, None));
        assert_eq!(replay.cube(), &after(replay.steps()));
        // Played again from the end, it starts over.
        replay.play();
        assert_eq!(replay.position(), Duration::ZERO);
    }

    #[test]
    fn a_half_turn_made_in_two_goes_is_shown_in_two_goes() {
        let mut replay = replay();
        // Between its two quarters it stands half made.
        replay.seek(ms(2300));
        let (step, progress) = replay.turning().unwrap();
        assert_eq!((step.to_string().as_str(), progress), ("U2", 0.5));
        assert_eq!(replay.steps_done(), 3);
        replay.seek(ms(2550));
        assert!((0.7..0.8).contains(&replay.turning().unwrap().1));
        replay.seek(ms(2600));
        assert_eq!((replay.steps_done(), replay.turning()), (4, None));
    }

    #[test]
    fn the_speed_scales_the_clock() {
        let mut replay = replay();
        assert_eq!(replay.speed(), 1.0);
        replay.slower();
        replay.slower();
        assert_eq!(replay.speed(), 0.25);
        replay.play();
        run(&mut replay, 1000);
        assert!((replay.position().as_secs_f32() - 0.25).abs() < 0.001);
        for _ in 0..10 {
            replay.faster();
        }
        assert_eq!(replay.speed(), 4.0);
        assert!(!replay.can_go_faster() && replay.can_go_slower());
        run(&mut replay, 500);
        assert!((replay.position().as_secs_f32() - 2.25).abs() < 0.001);
        for _ in 0..10 {
            replay.slower();
        }
        assert_eq!(replay.speed(), 0.1);
        assert!(replay.can_go_faster() && !replay.can_go_slower());
    }

    #[test]
    fn stepping_makes_one_step_and_stops() {
        let mut replay = replay();
        replay.step_forward();
        // It goes straight to where R begins, and is seen being made.
        assert_eq!(replay.position(), ms(900));
        assert!(replay.advance(ms(50)));
        assert_eq!(replay.turning().unwrap().0.to_string(), "R");
        run(&mut replay, 100);
        assert_eq!((replay.position(), replay.steps_done()), (ms(1000), 2));
        assert!(!replay.advance(ms(10)) && !replay.is_playing());

        // Asked for again before it is done, the step under way is made at once.
        replay.step_forward();
        replay.step_forward();
        assert_eq!(replay.steps_done(), 3);
        assert_eq!(replay.turning().map(|(step, _)| step.to_string()), None);
        run(&mut replay, 1000);
        // The half turn with its pause does not take the pause's time to step through.
        assert_eq!((replay.position(), replay.steps_done()), (ms(2600), 4));
        replay.step_forward();
        run(&mut replay, 1000);
        assert_eq!((replay.position(), replay.steps_done(), replay.next_step()), (ms(3000), 5, None));
        // Nothing more to make.
        replay.step_forward();
        assert!(!replay.advance(ms(10)));
        assert_eq!(replay.position(), ms(3000));
    }

    #[test]
    fn stepping_back_takes_one_step_back() {
        let mut replay = replay();
        replay.seek(ms(3400));
        for (begins, done) in [(2900, 4), (1900, 3), (1100, 2), (900, 1)] {
            replay.step_back();
            assert!(replay.advance(ms(10)), "it is seen going back");
            run(&mut replay, 1000);
            assert_eq!((replay.position(), replay.steps_done()), (ms(begins), done));
            assert_eq!(replay.cube(), &after(&replay.steps()[..done]));
        }
        // The rotation before the start cannot be taken back: that is the start.
        replay.step_back();
        run(&mut replay, 1000);
        assert_eq!((replay.position(), replay.steps_done()), (Duration::ZERO, 1));

        // From the middle of a step, it is that step that is taken back.
        replay.seek(ms(950));
        replay.step_back();
        run(&mut replay, 1000);
        assert_eq!(replay.position(), ms(900));
        // And there and back again comes to the same place.
        replay.step_forward();
        run(&mut replay, 1000);
        replay.step_back();
        run(&mut replay, 1000);
        assert_eq!((replay.position(), replay.steps_done()), (ms(900), 1));
    }

    #[test]
    fn the_clock_can_be_put_anywhere() {
        let mut replay = replay();
        replay.show_step(4);
        assert_eq!((replay.position(), replay.next_step(), replay.steps_done()), (ms(2900), Some(4), 4));
        assert!(!replay.is_playing());
        // A step picked while playing is played on from.
        replay.play();
        replay.show_step(2);
        assert!(replay.is_playing());
        assert_eq!((replay.position(), replay.next_step()), (ms(1100), Some(2)));
        // The rotation before the start is at the start.
        replay.show_step(0);
        assert_eq!(replay.position(), Duration::ZERO);
        replay.seek(ms(60_000));
        assert_eq!(replay.position(), ms(3500));
        replay.show_step(99);
        assert_eq!(replay.position(), ms(3500));
        replay.reset();
        assert_eq!(replay.position(), Duration::ZERO);
        assert!(!replay.is_playing());
        // Pausing leaves the clock where it is.
        replay.play();
        run(&mut replay, 700);
        replay.toggle();
        run(&mut replay, 700);
        assert_eq!(replay.position(), ms(700));
    }

    #[test]
    fn steps_on_each_others_heels_are_still_shown_one_at_a_time() {
        // Three turns reported within 10 ms, and one reported after the stop.
        let steps = [turn(Face::R, 1, 500), turn(Face::U, 1, 505), turn(Face::F, 1, 510), turn(Face::L, 1, 1030)];
        let mut replay = Replay::new(&Stickers::solved(), &steps, ms(1000));
        let ends: Vec<Duration> = replay.step_ends().collect();
        assert_eq!(ends, [ms(500), ms(530), ms(560), ms(1030)]);
        assert_eq!(replay.length(), ms(1030));
        replay.seek(ms(545));
        assert_eq!(replay.turning().unwrap().0.to_string(), "F");
        assert_eq!(replay.steps_done(), 2);
        for done in 3..=4 {
            replay.step_forward();
            run(&mut replay, 1000);
            assert_eq!(replay.steps_done(), done);
        }
    }

    #[test]
    fn a_solve_with_no_moves_has_no_replay() {
        let solve = Solve::restored(SolveRecord {
            finished: SystemTime::UNIX_EPOCH,
            time: ms(5000),
            scramble: None,
            events: Vec::new(),
            lost_moves: false,
            problems: Vec::new(),
            after_stop: Vec::new(),
            picked_up: Vec::new(),
        });
        assert!(Replay::of(&solve).is_err());
    }
}
