//! Turning what the cube reported during a solve into the solution a person
//! would write down.
//!
//! A smart cube only ever reports quarter turns of single faces, named by
//! their centres, and its gyro says how the core is turned in space. So a
//! half turn arrives as two quarter turns, and anything that moves the core
//! arrives in disguise:
//!
//! - a slice (`M`) moves the core while both outer layers stay put, which the
//!   cube reports as `R L'` plus a whole-cube rotation `x'`;
//! - a wide turn (`r`) moves the core while one outer layer stays put: `L`
//!   plus the rotation `x`.
//!
//! [`simplify`] undoes the disguise. Every rewrite it makes is an exact
//! identity, so the result always leaves the cube in the same state, held the
//! same way, as the turns it was given. What it has to judge is only which
//! spelling is the truer one: whether an `L` and an `x` close together were a
//! single `r` or really one after the other.

use std::fmt;
use std::time::Duration;

use crate::moves::{Face, Move};
use crate::orientation::{Axis, Rotation};

/// The gyro settles on a rotation a little after the turn that caused it has
/// been reported: it waits until the core is well past halfway, and it only
/// reports 10 to 25 times a second. A rotation this long after a turn can
/// still be the same motion.
const ROTATION_LAG: Duration = Duration::from_millis(500);
/// The other way round is rarer and tighter: the rotation is reported first.
const ROTATION_LEAD: Duration = Duration::from_millis(150);
/// The two outer layers of a slice turn are reported at most this far apart.
const SLICE_SPREAD: Duration = Duration::from_millis(250);

/// One thing the cube reported during a solve, as the solver saw it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recorded {
    /// Time since the solve started.
    pub at: Duration,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Turn(Move),
    Rotation(Rotation),
}

impl Action {
    /// Reads what [`fmt::Display`] writes: `R'` for a turn, `x2` for a rotation.
    pub fn parse(text: &str) -> Option<Self> {
        Move::parse(text).map(Action::Turn).or_else(|| Rotation::parse(text).map(Action::Rotation))
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Turn(mv) => mv.fmt(f),
            Action::Rotation(rotation) => rotation.fmt(f),
        }
    }
}

/// Which part of the cube a step turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layers {
    /// One outer layer: `R`.
    Face,
    /// An outer layer and the middle one next to it: `r`.
    Wide,
    /// The middle layer alone: `M`.
    Slice,
    /// The whole cube: `x`.
    Whole,
}

/// One step of a written solution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub layers: Layers,
    /// The face the turn is named after, which also sets its direction:
    /// clockwise when looking at this face. `M` follows L, `E` follows D,
    /// `S` follows F; `x`, `y` and `z` follow R, U and F.
    pub face: Face,
    /// Clockwise quarter turns: 1, 2, or 3 (which is one counter-clockwise).
    pub quarters: u8,
    /// When it began, since the start of the solve.
    pub at: Duration,
}

impl Step {
    fn rotation(rotation: Rotation, at: Duration) -> Self {
        let face = match rotation.axis {
            Axis::X => Face::R,
            Axis::Y => Face::U,
            Axis::Z => Face::F,
        };
        Self { layers: Layers::Whole, face, quarters: rotation.quarters, at }
    }

    /// The same step, named after the face that notation uses for it.
    fn named(mut self) -> Self {
        let standard = match self.layers {
            Layers::Face | Layers::Wide => true,
            Layers::Slice => matches!(self.face, Face::L | Face::D | Face::F),
            Layers::Whole => is_positive(self.face),
        };
        if !standard {
            self.face = opposite(self.face);
            self.quarters = (4 - self.quarters) % 4;
        }
        self
    }

    /// Which way it turns about its axis, for a quarter turn: +1 with x, y or z.
    fn spin(self) -> i8 {
        let clockwise = if self.quarters == 3 { -1 } else { 1 };
        if is_positive(self.face) { clockwise } else { -clockwise }
    }

    fn axis(self) -> Axis {
        axis(self.face)
    }

    /// How this step is written once the cube has been rotated by `rotation`
    /// (a whole-cube step): the same layers, under their new name.
    fn after(mut self, rotation: Step) -> Self {
        let ring = ring(rotation.face);
        if let Some(place) = ring.iter().position(|&face| face == self.face) {
            self.face = ring[(place + rotation.quarters as usize) % 4];
        }
        self
    }

    fn inverse(mut self) -> Self {
        self.quarters = (4 - self.quarters) % 4;
        self
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let step = self.named();
        let letter = match (step.layers, step.face) {
            (Layers::Face, face) => face.letter(),
            (Layers::Wide, face) => face.letter().to_ascii_lowercase(),
            (Layers::Slice, Face::L) => 'M',
            (Layers::Slice, Face::D) => 'E',
            (Layers::Slice, _) => 'S',
            (Layers::Whole, Face::R) => 'x',
            (Layers::Whole, Face::U) => 'y',
            (Layers::Whole, _) => 'z',
        };
        let suffix = ["", "", "2", "'"][step.quarters as usize % 4];
        f.pad(&format!("{letter}{suffix}"))
    }
}

/// Steps as one line of notation: `R U2 M' x`.
pub fn notation(steps: &[Step]) -> String {
    steps.iter().map(Step::to_string).collect::<Vec<_>>().join(" ")
}

/// The rotations that bring a cube from the scrambling position to how it
/// was being held, as the opening steps of a solution.
pub fn inspection(rotations: impl IntoIterator<Item = Rotation>) -> Vec<Step> {
    rotations.into_iter().map(|rotation| Step::rotation(rotation, Duration::ZERO)).collect()
}

/// A solve exactly as reported, with no rewriting: quarter turns and rotations.
pub fn as_reported(recorded: &[Recorded]) -> Vec<Step> {
    recorded
        .iter()
        .map(|&Recorded { at, action }| match action {
            Action::Turn(mv) => Step { layers: Layers::Face, face: mv.face, quarters: if mv.prime { 3 } else { 1 }, at },
            Action::Rotation(rotation) => Step::rotation(rotation, at),
        })
        .collect()
}

/// Rewrites a solve as reported, in order of arrival, the way it would be
/// written: slices and wide turns in place of the turns and rotations that
/// stood for them, and half turns in place of two quarter turns.
///
/// Turns are never cancelled against each other: `R R'` stays, because it
/// happened. Rotations are, because they are an estimate from the gyro and a
/// rotation there and straight back is noise.
pub fn simplify(recorded: &[Recorded]) -> Vec<Step> {
    // In quarter turns, so that each half of a half turn can find its own partners.
    let mut steps = Vec::with_capacity(recorded.len());
    // Where a half rotation starts: the first of its two quarters.
    let mut half_rotations = Vec::new();
    for &Recorded { at, action } in recorded {
        match action {
            Action::Turn(mv) => {
                let quarters = if mv.prime { 3 } else { 1 };
                steps.push(Some(Step { layers: Layers::Face, face: mv.face, quarters, at }));
            }
            Action::Rotation(rotation) => {
                let quarter = Step::rotation(Rotation::new(rotation.axis, if rotation.quarters == 3 { 3 } else { 1 }), at);
                if rotation.quarters == 2 {
                    half_rotations.push(steps.len());
                    steps.push(Some(quarter));
                }
                steps.push(Some(quarter));
            }
        }
    }
    for index in 0..steps.len() {
        if !steps[index].is_some_and(|step| step.layers == Layers::Whole) {
            continue;
        }
        if absorb_rotation(&mut steps, index) || !half_rotations.contains(&index) {
            continue;
        }
        // A half rotation does not say which way round it went, and the turns
        // it belongs to only fit one way. Try it as two quarters the other way.
        let flip = |steps: &mut [Option<Step>]| {
            for quarter in &mut steps[index..index + 2] {
                *quarter = quarter.map(Step::inverse);
            }
        };
        flip(&mut steps);
        if !absorb_rotation(&mut steps, index) {
            flip(&mut steps);
        }
    }
    merge(steps.into_iter().flatten().collect())
}

/// If the rotation at `index` came from the core being turned against one or
/// both of the outer layers on its axis, replaces it and those turns with the
/// wide or slice turn that was really made. Returns whether it did.
fn absorb_rotation(steps: &mut [Option<Step>], index: usize) -> bool {
    let rotation = steps[index].unwrap();
    // A layer held still while the core turns one way is seen by the core to
    // turn the other way.
    let held = |step: Step| step.layers == Layers::Face && step.axis() == rotation.axis() && step.spin() == -rotation.spin();
    // Stepping the rotation over a rotation about another axis would change
    // what both of them mean. Nothing that far away belongs to it anyway.
    let reachable = |step: Step| step.layers != Layers::Whole || step.axis() == rotation.axis();

    // The likeliest such turn on each of the two faces, as (where, how far
    // off): [the face the rotation follows, the other]. "How far off" is the
    // time between turn and rotation, counted for more when the turn came
    // second, in proportion to how much rarer that is.
    let mut found: [Option<(usize, Duration)>; 2] = [None, None];
    let mut consider = |place: usize, step: Step, apart: Duration| {
        let side = &mut found[(step.face != rotation.face) as usize];
        if held(step) && side.is_none_or(|(_, best)| apart < best) {
            *side = Some((place, apart));
        }
    };
    for place in (0..index).rev() {
        let Some(step) = steps[place] else { continue };
        let apart = rotation.at.saturating_sub(step.at);
        if apart > ROTATION_LAG || !reachable(step) {
            break;
        }
        consider(place, step, apart);
    }
    for (place, step) in steps.iter().enumerate().skip(index + 1) {
        let Some(step) = *step else { continue };
        let apart = step.at.saturating_sub(rotation.at);
        if apart > ROTATION_LEAD || !reachable(step) {
            break;
        }
        consider(place, step, apart.mul_f64(ROTATION_LAG.as_secs_f64() / ROTATION_LEAD.as_secs_f64()));
    }

    let (first, second) = match found {
        [None, None] => return false,
        [Some((place, _)), None] | [None, Some((place, _))] => (place, None),
        [Some((a, a_apart)), Some((b, b_apart))] => {
            let (early, late) = (a.min(b), a.max(b));
            let (early_at, late_at) = (steps[early].unwrap().at, steps[late].unwrap().at);
            // To be one slice turn, the two must have happened together, with
            // nothing between them that they could not have swapped places with.
            let together = late_at.saturating_sub(early_at) <= SLICE_SPREAD
                && steps[early + 1..late].iter().flatten().all(|between| between.axis() == rotation.axis());
            if together {
                (early, Some(late))
            } else {
                (if a_apart <= b_apart { a } else { b }, None)
            }
        }
    };

    // Bring the rotation next to the turn. Each step it passes on the way
    // gets the name its layers have on the other side of the rotation.
    for passed in &mut steps[first.min(index) + 1..first.max(index)] {
        *passed = passed.map(|step| step.after(if index > first { rotation } else { rotation.inverse() }));
    }
    let turn = steps[first].unwrap();
    let (layers, face) = match second {
        // Both outer layers held: the middle one turned, the way the rotation went.
        Some(_) => (Layers::Slice, rotation.face),
        // One outer layer held: the other two turned.
        None => (Layers::Wide, opposite(turn.face)),
    };
    let quarters = if face == rotation.face { rotation.quarters } else { 4 - rotation.quarters };
    steps[first] = Some(Step { layers, face, quarters, at: turn.at }.named());
    steps[index] = None;
    if let Some(second) = second {
        steps[second] = None;
    }
    true
}

/// Joins quarter turns of the same layers into half turns, and adds up
/// rotations about the same axis. Steps about one axis can swap places, so
/// `L R L` joins as readily as `L L R`.
fn merge(steps: Vec<Step>) -> Vec<Step> {
    let mut steps: Vec<Option<Step>> = steps.into_iter().map(|step| Some(step.named())).collect();
    for index in 0..steps.len() {
        let (this, later) = steps[index..].split_first_mut().unwrap();
        let Some(mut step) = *this else { continue };
        for slot in later {
            let Some(other) = *slot else { continue };
            if other.axis() != step.axis() {
                break;
            }
            if (other.layers, other.face) != (step.layers, step.face) {
                continue;
            }
            if step.layers == Layers::Whole {
                step.quarters = (step.quarters + other.quarters) % 4;
                *slot = None;
            } else if step.quarters == other.quarters && step.quarters != 2 {
                step.quarters = 2;
                *slot = None;
                break;
            } else {
                // The same layers again, but not a half turn: leave both as made.
                break;
            }
        }
        *this = (step.quarters != 0).then_some(step);
    }
    steps.into_iter().flatten().collect()
}

fn axis(face: Face) -> Axis {
    match face {
        Face::R | Face::L => Axis::X,
        Face::U | Face::D => Axis::Y,
        Face::F | Face::B => Axis::Z,
    }
}

/// Whether x, y or z follows this face.
fn is_positive(face: Face) -> bool {
    matches!(face, Face::R | Face::U | Face::F)
}

fn opposite(face: Face) -> Face {
    match face {
        Face::U => Face::D,
        Face::D => Face::U,
        Face::R => Face::L,
        Face::L => Face::R,
        Face::F => Face::B,
        Face::B => Face::F,
    }
}

/// The four faces around `face`, each followed by where a clockwise quarter
/// turn of the whole cube about `face` takes it.
fn ring(face: Face) -> [Face; 4] {
    use Face::*;
    match face {
        R => [F, U, B, D],
        L => [F, D, B, U],
        U => [F, L, B, R],
        D => [F, R, B, L],
        F => [U, R, D, L],
        B => [U, L, D, R],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// Reads `R L' x'@40 U`: turns and rotations, each 100 ms after the one
    /// before unless it says how many milliseconds after.
    fn recorded(text: &str) -> Vec<Recorded> {
        let mut at = Duration::ZERO;
        text.split_whitespace()
            .map(|word| {
                let (name, gap) = word.split_once('@').map_or((word, 100), |(name, gap)| (name, gap.parse().unwrap()));
                at += ms(gap);
                let quarters = match &name[1..] {
                    "" => 1,
                    "2" => 2,
                    "'" => 3,
                    other => panic!("bad suffix {other}"),
                };
                let letter = name.chars().next().unwrap();
                let action = match letter {
                    'x' => Action::Rotation(Rotation::new(Axis::X, quarters)),
                    'y' => Action::Rotation(Rotation::new(Axis::Y, quarters)),
                    'z' => Action::Rotation(Rotation::new(Axis::Z, quarters)),
                    _ => {
                        assert_ne!(quarters, 2, "cubes report quarter turns only");
                        let face = Face::ALL.into_iter().find(|face| face.letter() == letter).unwrap();
                        Action::Turn(Move::new(face, quarters == 3))
                    }
                };
                Recorded { at, action }
            })
            .collect()
    }

    fn simplified(text: &str) -> String {
        notation(&simplify(&recorded(text)))
    }

    /// A cube made of stickers in space, turned by geometry alone. It knows
    /// nothing of the identities `simplify` relies on, which is what makes it
    /// a fair judge of them. Axes: x right, y up, z towards the solver.
    #[derive(Clone, PartialEq, Debug)]
    struct Model(Vec<([i8; 3], [i8; 3], usize)>);

    impl Model {
        fn solved() -> Self {
            let mut stickers = Vec::new();
            for (colour, normal) in Face::ALL.map(normal).into_iter().enumerate() {
                for a in -1..=1 {
                    for b in -1..=1 {
                        // The nine places on this face: fill the two coordinates the normal leaves free.
                        let mut free = [a, b].into_iter();
                        let place = normal.map(|n| if n == 0 { free.next().unwrap() } else { n });
                        stickers.push((place, normal, colour));
                    }
                }
            }
            Self(stickers)
        }

        fn apply(&mut self, step: Step) {
            let normal = normal(step.face);
            let along = normal.iter().position(|&n| n != 0).unwrap();
            let sign = normal[along];
            // A clockwise quarter turn seen from outside the face.
            let turn = |[x, y, z]: [i8; 3]| match (along, sign) {
                (0, 1) => [x, z, -y],
                (0, _) => [x, -z, y],
                (1, 1) => [-z, y, x],
                (1, _) => [z, y, -x],
                (_, 1) => [y, -x, z],
                (_, _) => [-y, x, z],
            };
            for _ in 0..step.quarters {
                for (place, facing, _) in &mut self.0 {
                    let depth = place[along] * sign;
                    let moves = match step.layers {
                        Layers::Face => depth == 1,
                        Layers::Wide => depth >= 0,
                        Layers::Slice => depth == 0,
                        Layers::Whole => true,
                    };
                    if moves {
                        (*place, *facing) = (turn(*place), turn(*facing));
                    }
                }
            }
        }

        fn after(steps: &[Step]) -> Self {
            let mut model = Self::solved();
            steps.iter().for_each(|&step| model.apply(step));
            model.0.sort();
            model
        }
    }

    fn normal(face: Face) -> [i8; 3] {
        match face {
            Face::R => [1, 0, 0],
            Face::L => [-1, 0, 0],
            Face::U => [0, 1, 0],
            Face::D => [0, -1, 0],
            Face::F => [0, 0, 1],
            Face::B => [0, 0, -1],
        }
    }

    #[test]
    fn the_model_turns_the_way_notation_says() {
        // R takes the front stickers of the right column to the top.
        let mut model = Model::solved();
        model.apply(Step { layers: Layers::Face, face: Face::R, quarters: 1, at: Duration::ZERO });
        let front = Face::ALL.iter().position(|&face| face == Face::F).unwrap();
        assert!(model.0.contains(&([1, 1, 0], [0, 1, 0], front)));
        // Four of anything is nothing, and the textbook identities hold.
        for text in ["R R R R", "x x x x", "R L' x' R L' x' R L' x' R L' x'"] {
            assert_eq!(Model::after(&as_reported(&recorded(text))), Model::after(&[]), "{text}");
        }
        let step = |layers, face, quarters| Step { layers, face, quarters, at: Duration::ZERO };
        for (text, layers, face, quarters) in [
            ("R L' x'", Layers::Slice, Face::L, 1), // M
            ("U D' y'", Layers::Slice, Face::D, 1), // E
            ("F' B z", Layers::Slice, Face::F, 1),  // S
            ("L x", Layers::Wide, Face::R, 1),      // r
            ("U y'", Layers::Wide, Face::D, 1),     // d
            ("F z'", Layers::Wide, Face::B, 1),     // b
        ] {
            assert_eq!(Model::after(&as_reported(&recorded(text))), Model::after(&[step(layers, face, quarters)]), "{text}");
        }
    }

    #[test]
    fn two_quarter_turns_become_a_half_turn() {
        assert_eq!(simplified("L L"), "L2");
        assert_eq!(simplified("L' L'"), "L2");
        assert_eq!(simplified("R U U R' F F"), "R U2 R' F2");
        // However long the pause between them.
        assert_eq!(simplified("U U@5000"), "U2");
    }

    #[test]
    fn half_turns_are_found_across_the_opposite_face() {
        // The two faces of one axis can be turned in either order.
        assert_eq!(simplified("L R L"), "L2 R");
        assert_eq!(simplified("U D U D"), "U2 D2");
        assert_eq!(simplified("U D' U D'"), "U2 D2");
        // But not across anything else.
        assert_eq!(simplified("L U L"), "L U L");
    }

    #[test]
    fn turns_are_never_cancelled_or_folded_further() {
        assert_eq!(simplified("R R'"), "R R'");
        assert_eq!(simplified("R R R"), "R2 R");
        assert_eq!(simplified("R R R R"), "R2 R2");
    }

    #[test]
    fn slices_are_recognised() {
        assert_eq!(simplified("R L'@20 x'@60"), "M");
        assert_eq!(simplified("L R'@20 x@60"), "M'");
        assert_eq!(simplified("U D'@20 y'@60"), "E");
        assert_eq!(simplified("D U'@20 y@60"), "E'");
        assert_eq!(simplified("F' B@20 z@60"), "S");
        assert_eq!(simplified("B' F@20 z'@60"), "S'");
    }

    #[test]
    fn a_half_slice_arrives_as_four_turns_and_two_rotations() {
        assert_eq!(simplified("L R'@20 L@40 R'@20 x@30 x@50"), "M2");
        assert_eq!(simplified("L R'@20 R'@40 L@20 x2@60"), "M2");
        // A half rotation has no direction of its own; it takes the turns'.
        assert_eq!(simplified("R L'@20 L'@40 R@20 x2@60"), "M2");
        assert_eq!(simplified("L L@60 x2@40"), "r2");
        assert_eq!(simplified("L' L'@60 x2@40"), "r2");
        assert_eq!(simplified("U x2@60 U"), "U x2 U");
        // Done slowly: each rotation belongs with the turns before it, even
        // though the next pair of turns is just as close on the other side.
        assert_eq!(simplified("R L'@120 x'@120 R@120 L'@120 x'@120"), "M2");
        assert_eq!(simplified("L L@40 R'@10 R'@40 x@10 x@60"), "M2");
    }

    #[test]
    fn wide_turns_are_recognised() {
        assert_eq!(simplified("L x@60"), "r");
        assert_eq!(simplified("L' x'@60"), "r'");
        assert_eq!(simplified("R x'@60"), "l");
        assert_eq!(simplified("D y@60"), "u");
        assert_eq!(simplified("U y'@60"), "d");
        assert_eq!(simplified("U' y@60"), "d'");
        assert_eq!(simplified("B z@60"), "f");
        assert_eq!(simplified("F z'@60"), "b");
        assert_eq!(simplified("L L@80 x@20 x@80"), "r2");
    }

    #[test]
    fn a_rotation_may_be_noticed_after_the_next_turn() {
        // M then U, with the gyro catching up late: by then the U was
        // reported under the name its layer had before the rotation.
        assert_eq!(simplified("R L'@10 B@90 x'@40"), "M U");
        // And the rotation of a wide turn can be reported just ahead of it,
        // which beats an older turn that would also fit.
        assert_eq!(simplified("U x@400 L@50 U"), "U r U");
        assert_eq!(simplified("L U@100 x@300 L@30 U"), "L U r U");
        // Here the U is written after the rotation that came before it, so
        // it names the layer that was F: the same layer as the first turn.
        assert_eq!(simplified("F x@400 U@20 L@30"), "F2 r");
    }

    #[test]
    fn rotations_on_their_own_stay_rotations() {
        assert_eq!(simplified("R U x@2000 R"), "R U x R");
        assert_eq!(simplified("y y"), "y2");
        assert_eq!(simplified("y y2"), "y'");
        // There and straight back is the gyro wavering.
        assert_eq!(simplified("R z z' U"), "R U");
        // A turn the rotation's own way was not a layer being held still.
        assert_eq!(simplified("R x@60"), "R x");
        // Nor was one too long before it, or about another axis.
        assert_eq!(simplified("L x@900"), "L x");
        assert_eq!(simplified("U x@60"), "U x");
    }

    #[test]
    fn turns_apart_are_not_a_slice() {
        // R, then 400 ms later a wide turn of the right-hand layers.
        assert_eq!(simplified("R' L@400 x@60"), "R' r");
        // An F between them: they cannot have been one motion.
        assert_eq!(simplified("R' F@40 L@40 x@60"), "R' F r");
    }

    #[test]
    fn a_real_looking_solve_fragment_reads_naturally() {
        // r U R' U' r' F R F', as a GAN cube would report it.
        assert_eq!(simplified("L x@50 U R' U' L' x'@50 F R F'"), "r U R' U' r' F R F'");
        // M2 U M2 U2 M2 U M2, with the gyro a turn behind on the last slice.
        let h_perm = "R L'@15 R@60 L'@15 x2@40 U R' L@15 x@50 R'@20 L@15 x@50 U U \
                      L R'@15 L@60 R'@15 x2@40 U L' R@15 L'@60 R@15 x'@40 x'@60";
        assert_eq!(simplified(h_perm), "M2 U M2 U2 M2 U M2");
    }

    #[test]
    fn simplifying_never_changes_where_the_cube_ends_up() {
        // Thousands of random recordings, dense enough that turns and
        // rotations keep landing inside each other's time windows.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for round in 0..4000 {
            let mut at = Duration::ZERO;
            let length = 1 + random(24);
            let events: Vec<Recorded> = (0..length)
                .map(|_| {
                    at += ms([0, 10, 40, 120, 300, 700][random(6) as usize]);
                    let action = if random(3) == 0 {
                        let axis = [Axis::X, Axis::Y, Axis::Z][random(3) as usize];
                        Action::Rotation(Rotation::new(axis, 1 + random(3) as u8))
                    } else {
                        Action::Turn(Move::new(Face::ALL[random(6) as usize], random(2) == 0))
                    };
                    Recorded { at, action }
                })
                .collect();
            let simple = simplify(&events);
            assert_eq!(
                Model::after(&simple),
                Model::after(&as_reported(&events)),
                "round {round}: {} became {}",
                notation(&as_reported(&events)),
                notation(&simple)
            );
            assert!(simple.len() <= events.len());
            assert!(simple.iter().all(|step| (1..=3).contains(&step.quarters)));
        }
    }

    #[test]
    fn what_the_cube_reported_reads_back_as_written() {
        for text in ["R", "U'", "B", "x", "y2", "z'"] {
            assert_eq!(Action::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Action::parse("R'"), Some(Action::Turn(Move::new(Face::R, true))));
        assert_eq!(Action::parse("y2"), Some(Action::Rotation(Rotation::new(Axis::Y, 2))));
        for text in ["", "R2", "M", "x3", "r", "R' "] {
            assert_eq!(Action::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn steps_are_written_in_standard_notation() {
        let step = |layers, face, quarters| Step { layers, face, quarters, at: Duration::ZERO }.to_string();
        assert_eq!(step(Layers::Face, Face::B, 3), "B'");
        assert_eq!(step(Layers::Wide, Face::F, 2), "f2");
        assert_eq!(step(Layers::Slice, Face::L, 1), "M");
        // The middle layer turned the way R goes is M'.
        assert_eq!(step(Layers::Slice, Face::R, 1), "M'");
        assert_eq!(step(Layers::Slice, Face::U, 3), "E");
        assert_eq!(step(Layers::Slice, Face::B, 2), "S2");
        assert_eq!(step(Layers::Whole, Face::L, 1), "x'");
        assert_eq!(step(Layers::Whole, Face::U, 2), "y2");
        assert_eq!(notation(&inspection([Rotation::new(Axis::Z, 2), Rotation::new(Axis::Y, 3)])), "z2 y'");
    }
}
