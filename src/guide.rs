//! Following a scramble on a real cube: which turns are done, which is next,
//! and how to get back after a wrong one.
//!
//! The guide goes by the state of the cube, not by counting turns. Whenever
//! the cube is in a state that lies on the way, that is where the guide is,
//! however the cube got there. So the two halves of `R2` count one at a
//! time, `U D` can be done as `D U`, and undoing a turn steps back.
//!
//! Off the way, it shows the turns that undo the wrong ones. After more than
//! a few of those, or when the cube was not solved to begin with, it works
//! out a new way from wherever the cube is to the same scrambled state: what
//! matters about a scramble is where it ends up.

use crate::moves::Move;
use crate::scramble::{Scramble, Turn};
use crate::state::CubeState;

/// With more wrong turns than this to undo, a new way is worked out instead.
const MAX_STRAY: usize = 4;

/// A sequence of turns and the state of the cube before, between and after them.
#[derive(Clone, Debug)]
struct Path {
    turns: Vec<Turn>,
    /// One more than there are turns: `states[n]` is the cube after `n` of them.
    states: Vec<CubeState>,
}

impl Path {
    fn new(from: CubeState, turns: Vec<Turn>) -> Self {
        let mut state = from;
        let mut states = vec![from];
        for turn in &turns {
            turn.apply_to(&mut state);
            states.push(state);
        }
        Self { turns, states }
    }

    /// How many turns along the path this state is, if it is on it.
    fn find(&self, state: &CubeState) -> Option<usize> {
        self.states.iter().rposition(|on_path| on_path == state)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Done,
    /// Takes back a wrong turn. To be made before anything else.
    Undo,
    Todo,
}

/// One turn as the guide shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuideStep {
    pub turn: Turn,
    pub stage: Stage,
}

#[derive(Clone, Debug)]
pub struct Guide {
    scramble: Scramble,
    /// The scramble as written, from a solved cube.
    written: Path,
    /// The way being followed: `written`, or another to the same state.
    path: Path,
    /// How many of the path's turns are behind the cube.
    done: usize,
    /// Turns made since then that leave the cube off the path, each face's
    /// combined, oldest first.
    stray: Vec<Turn>,
    cube: CubeState,
    reached: bool,
}

impl Guide {
    /// Starts guiding a cube that is in the state `cube` towards the state
    /// `scramble` describes.
    pub fn new(scramble: Scramble, cube: CubeState) -> Self {
        let written = Path::new(CubeState::SOLVED, scramble.turns.clone());
        let mut guide = Self { scramble, path: written.clone(), written, done: 0, stray: Vec::new(), cube, reached: false };
        guide.jumped(cube);
        guide
    }

    pub fn scramble(&self) -> &Scramble {
        &self.scramble
    }

    /// The scrambled state.
    pub fn target(&self) -> CubeState {
        *self.written.states.last().unwrap()
    }

    /// The cube is scrambled, right now.
    pub fn is_complete(&self) -> bool {
        self.cube == self.target()
    }

    /// The cube has been scrambled at some point, whatever was done to it since.
    pub fn was_complete(&self) -> bool {
        self.reached
    }

    /// A face of the cube was turned, leaving it in the state `cube`.
    pub fn turned(&mut self, mv: Move, cube: CubeState) {
        let quarters = if mv.prime { 3 } else { 1 };
        // Faces on one axis turn independently, so this turn adds to an
        // earlier one of its face if only turns of that axis came between.
        let run = self.stray.iter().rposition(|turn| !turn.face.same_axis(mv.face)).map_or(0, |other| other + 1);
        match (run..self.stray.len()).find(|&place| self.stray[place].face == mv.face) {
            Some(place) => {
                self.stray[place].quarters = (self.stray[place].quarters + quarters) % 4;
                if self.stray[place].quarters == 0 {
                    self.stray.remove(place);
                }
            }
            None => self.stray.push(Turn::new(mv.face, quarters)),
        }
        self.cube = cube;
        self.locate();
    }

    /// The cube is in the state `cube`, by turns unknown: it has just been
    /// connected, or turns were lost on the way.
    pub fn jumped(&mut self, cube: CubeState) {
        self.stray.clear();
        self.cube = cube;
        self.locate();
    }

    fn locate(&mut self) {
        if let Some(done) = self.path.find(&self.cube) {
            (self.done, self.stray) = (done, Vec::new());
        } else if let Some(done) = self.written.find(&self.cube) {
            // Back on the scramble as written, say by solving the cube.
            (self.path, self.done, self.stray) = (self.written.clone(), done, Vec::new());
        } else if (self.stray.is_empty() || self.stray.len() > MAX_STRAY)
            && let Some(route) = Scramble::between(&self.cube, &self.target())
        {
            (self.path, self.done, self.stray) = (Path::new(self.cube, route.turns), 0, Vec::new());
        }
        self.reached |= self.is_complete();
    }

    /// The whole way as it should be shown: the turns already made, then any
    /// to take back, then those still to make. Making the first one that is
    /// not done is always right. A turn partly made shows what is left of it.
    pub fn steps(&self) -> Vec<GuideStep> {
        let step = |stage| move |&turn: &Turn| GuideStep { turn, stage };
        let (behind, ahead) = self.path.turns.split_at(self.done);
        // The turns that can be made now: the next one, and the one after it
        // too if they are on the same axis, since those go in either order.
        let open = match ahead {
            [first, second, ..] if first.face.same_axis(second.face) => 2,
            [] => 0,
            _ => 1,
        };
        let (open, later) = ahead.split_at(open);
        // Stray turns of those faces are progress, or progress the wrong way
        // round. Anything from the first other turn on has to be taken back.
        let begun = self.stray.iter().take_while(|stray| open.iter().any(|turn| turn.face == stray.face)).count();
        let (begun, wrong) = self.stray.split_at(begun);

        let mut steps: Vec<GuideStep> = behind.iter().map(step(Stage::Done)).collect();
        steps.extend(wrong.iter().rev().map(|turn| GuideStep { turn: turn.inverse(), stage: Stage::Undo }));
        steps.extend(open.iter().map(|&turn| {
            let made = begun.iter().find(|stray| stray.face == turn.face).map_or(0, |stray| stray.quarters);
            match (4 + turn.quarters - made) % 4 {
                0 => GuideStep { turn, stage: Stage::Done },
                left => GuideStep { turn: Turn::new(turn.face, left), stage: Stage::Todo },
            }
        }));
        steps.extend(later.iter().map(step(Stage::Todo)));
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moves::Face;

    /// A cube with a guide watching it.
    struct Bench {
        cube: CubeState,
        guide: Guide,
    }

    impl Bench {
        fn new(scramble: &str) -> Self {
            Self::from(scramble, "")
        }

        /// With the cube already turned by `before`.
        fn from(scramble: &str, before: &str) -> Self {
            let cube = Scramble::parse(before).unwrap().state();
            Self { cube, guide: Guide::new(Scramble::parse(scramble).unwrap(), cube) }
        }

        /// Makes these turns, a quarter at a time as a cube reports them.
        fn turn(&mut self, turns: &str) -> &mut Self {
            for turn in Scramble::parse(turns).unwrap().turns {
                let (prime, times) = if turn.quarters == 3 { (true, 1) } else { (false, turn.quarters) };
                for _ in 0..times {
                    let mv = Move::new(turn.face, prime);
                    self.cube.apply(mv);
                    self.guide.turned(mv, self.cube);
                }
            }
            self
        }

        /// The guide's steps: done ones in (brackets), undoing ones marked `!`.
        fn shown(&self) -> String {
            let words = self.guide.steps().into_iter().map(|step| match step.stage {
                Stage::Done => format!("({})", step.turn),
                Stage::Undo => format!("!{}", step.turn),
                Stage::Todo => step.turn.to_string(),
            });
            words.collect::<Vec<_>>().join(" ")
        }

        /// Does what the guide says until it is satisfied. Returns the turns made.
        fn obey(&mut self) -> usize {
            for made in 0..100 {
                let Some(next) = self.guide.steps().into_iter().find(|step| step.stage != Stage::Done) else {
                    assert!(self.guide.is_complete(), "nothing left to do, yet not scrambled: {}", self.shown());
                    return made;
                };
                self.turn(&next.turn.to_string());
            }
            panic!("still not scrambled after 100 turns: {}", self.shown());
        }
    }

    #[test]
    fn progress_follows_the_turns() {
        let mut bench = Bench::new("R U2 F' D");
        assert_eq!(bench.shown(), "R U2 F' D");
        assert_eq!(bench.turn("R").shown(), "(R) U2 F' D");
        assert_eq!(bench.turn("U2 F'").shown(), "(R) (U2) (F') D");
        assert!(!bench.guide.is_complete());
        assert_eq!(bench.turn("D").shown(), "(R) (U2) (F') (D)");
        assert!(bench.guide.is_complete() && bench.guide.was_complete());
    }

    #[test]
    fn a_half_turn_counts_one_quarter_at_a_time_either_way_round() {
        let mut bench = Bench::new("R U2 F");
        assert_eq!(bench.turn("R U").shown(), "(R) U F");
        assert_eq!(bench.turn("U").shown(), "(R) (U2) F");
        let mut bench = Bench::new("R U2 F");
        assert_eq!(bench.turn("R U'").shown(), "(R) U' F");
        assert_eq!(bench.turn("U'").shown(), "(R) (U2) F");
    }

    #[test]
    fn opposite_faces_can_be_turned_in_either_order() {
        let mut bench = Bench::new("F U D2 R");
        assert_eq!(bench.turn("F D").shown(), "(F) U D R");
        assert_eq!(bench.turn("D").shown(), "(F) U (D2) R");
        assert_eq!(bench.turn("U").shown(), "(F) (U) (D2) R");
        // Or a bit of each.
        let mut bench = Bench::new("F U2 D2 R");
        assert_eq!(bench.turn("F D U D U").shown(), "(F) (U2) (D2) R");
    }

    #[test]
    fn a_turn_the_wrong_way_round_shows_what_now_gets_there() {
        let mut bench = Bench::new("R U F");
        assert_eq!(bench.turn("R U'").shown(), "(R) U2 F");
        assert_eq!(bench.turn("U2").shown(), "(R) (U) F");
        // Too far is a turn finished and then a wrong one.
        let mut bench = Bench::new("R U F");
        assert_eq!(bench.turn("R U U").shown(), "(R) (U) !U' F");
    }

    #[test]
    fn wrong_turns_are_to_be_undone_newest_first() {
        let mut bench = Bench::new("R U F");
        assert_eq!(bench.turn("R F").shown(), "(R) !F' U F");
        assert_eq!(bench.turn("D2").shown(), "(R) !D2 !F' U F");
        assert_eq!(bench.turn("D").shown(), "(R) !D !F' U F");
        assert_eq!(bench.turn("D").shown(), "(R) !F' U F");
        assert_eq!(bench.turn("F'").shown(), "(R) U F");
        // A wrong turn after the start of a right one.
        let mut bench = Bench::new("R U2 F");
        assert_eq!(bench.turn("R U L").shown(), "(R) !L' U F");
        // The opposite face is a wrong turn too, unless it is the next one.
        let mut bench = Bench::new("R U F");
        assert_eq!(bench.turn("R D").shown(), "(R) !D' U F");
    }

    #[test]
    fn undoing_a_scramble_turn_steps_back() {
        let mut bench = Bench::new("R U F");
        assert_eq!(bench.turn("R U U'").shown(), "(R) U F");
        assert_eq!(bench.turn("R'").shown(), "R U F");
    }

    #[test]
    fn turning_on_after_the_end_asks_for_it_back() {
        let mut bench = Bench::new("R U F");
        assert_eq!(bench.turn("R U F F").shown(), "(R) (U) (F) !F'");
        assert!(!bench.guide.is_complete() && bench.guide.was_complete());
        assert!(bench.turn("F'").guide.is_complete());
    }

    #[test]
    fn far_off_the_way_a_new_one_is_worked_out() {
        let mut bench = Bench::new("R U F D2 L B' R2 U'");
        bench.turn("R U B D");
        assert_eq!(bench.shown(), "(R) (U) !D' !B' F D2 L B' R2 U'");
        bench.turn("L F' R");
        // More than can sensibly be undone: the old way is gone.
        let steps = bench.guide.steps();
        assert!(steps.iter().all(|step| step.stage == Stage::Todo), "{}", bench.shown());
        assert!(bench.obey() <= 21);
        assert_eq!(bench.cube, Scramble::parse("R U F D2 L B' R2 U'").unwrap().state());
    }

    #[test]
    fn an_unsolved_cube_gets_its_own_way_to_the_same_state() {
        let mut bench = Bench::from("R U F D2 L B' R2 U'", "F2 L' D B U2 R");
        assert!(bench.guide.steps().iter().all(|step| step.stage == Stage::Todo));
        assert_ne!(bench.shown(), "R U F D2 L B' R2 U'");
        bench.obey();
        assert_eq!(bench.cube, Scramble::parse("R U F D2 L B' R2 U'").unwrap().state());
    }

    #[test]
    fn solving_the_cube_brings_back_the_scramble_as_written() {
        let mut bench = Bench::from("R U F D2", "L");
        assert_ne!(bench.shown(), "R U F D2");
        assert_eq!(bench.turn("L'").shown(), "R U F D2");
        // And a cube that happens to be part of the way along starts there.
        assert_eq!(Bench::from("R U F D2", "R U").shown(), "(R) (U) F D2");
    }

    #[test]
    fn a_jump_in_the_cubes_state_is_followed() {
        let mut bench = Bench::new("R U F D2");
        bench.turn("R B");
        bench.cube = Scramble::parse("R U F").unwrap().state();
        bench.guide.jumped(bench.cube);
        assert_eq!(bench.shown(), "(R) (U) (F) D2");
    }

    #[test]
    fn doing_what_it_says_always_ends_scrambled() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for _ in 0..300 {
            let scramble = Scramble::random();
            let mut bench = Bench { cube: CubeState::SOLVED, guide: Guide::new(scramble.clone(), CubeState::SOLVED) };
            // Follow it for a while, wander off, follow, wander...
            for _ in 0..random(4) {
                for _ in 0..random(12) {
                    if let Some(next) = bench.guide.steps().into_iter().find(|step| step.stage != Stage::Done) {
                        bench.turn(&next.turn.to_string());
                    }
                }
                for _ in 0..random(7) {
                    let turn = Turn::new(Face::ALL[random(6) as usize], 1 + random(3) as u8);
                    bench.turn(&turn.to_string());
                }
            }
            bench.obey();
            assert_eq!(bench.cube, scramble.state());
            assert!(bench.guide.steps().iter().all(|step| step.stage == Stage::Done));
        }
    }
}
