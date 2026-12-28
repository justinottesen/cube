//! The cube as 54 coloured stickers in space, turned by geometry alone.
//!
//! [`CubeState`] follows the pieces of a cube whose centres never move, which
//! is all a smart cube can report. A written solution is freer: its slices,
//! wide turns and rotations carry the centres round with them. This is the
//! cube as it looks in the solver's hands, whatever has been done to it.
//!
//! Axes: x to the solver's right, y up, z towards the solver. A sticker is
//! found by the place of its piece (each coordinate -1, 0 or 1) and the side
//! of the cube it shows on. A colour is named after the face it starts on:
//! `Face::U` is white, on a cube scrambled white on top and green in front.

use crate::moves::Face;
use crate::solution::{Layers, Step};
use crate::state::CubeState;

/// Where a piece sits: the centre of the cube is `[0, 0, 0]`.
pub type Place = [i8; 3];

/// The colour of every sticker, in the order of [`CubeState::stickers`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Stickers([Face; 54]);

/// The direction a face looks out in.
pub fn normal(face: Face) -> Place {
    match face {
        Face::R => [1, 0, 0],
        Face::L => [-1, 0, 0],
        Face::U => [0, 1, 0],
        Face::D => [0, -1, 0],
        Face::F => [0, 0, 1],
        Face::B => [0, 0, -1],
    }
}

/// The face that looks out in this direction.
fn facing(normal: Place) -> Face {
    match normal {
        [1, 0, 0] => Face::R,
        [-1, 0, 0] => Face::L,
        [0, 1, 0] => Face::U,
        [0, -1, 0] => Face::D,
        [0, 0, 1] => Face::F,
        [0, 0, -1] => Face::B,
        other => unreachable!("{other:?} is not a face's direction"),
    }
}

/// Where a point goes in a clockwise quarter turn about `face`, as seen from
/// outside that face.
fn turned([x, y, z]: Place, face: Face) -> Place {
    match face {
        Face::R => [x, z, -y],
        Face::L => [x, -z, y],
        Face::U => [-z, y, x],
        Face::D => [z, y, -x],
        Face::F => [y, -x, z],
        Face::B => [-y, x, z],
    }
}

/// Which of the 54 a sticker is. Each face is read in rows, as it looks with
/// U on top (for U itself, B; for D, F).
fn index(place: Place, side: Face) -> usize {
    let [x, y, z] = place;
    let (row, column) = match side {
        Face::U => (z + 1, x + 1),
        Face::R => (1 - y, 1 - z),
        Face::F => (1 - y, x + 1),
        Face::D => (1 - z, x + 1),
        Face::L => (1 - y, z + 1),
        Face::B => (1 - y, 1 - x),
    };
    side as usize * 9 + (row * 3 + column) as usize
}

/// The other way round from [`index`].
fn sticker(index: usize) -> (Place, Face) {
    let side = Face::ALL[index / 9];
    let (row, column) = ((index % 9 / 3) as i8, (index % 3) as i8);
    let place = match side {
        Face::U => [column - 1, 1, row - 1],
        Face::R => [1, 1 - row, 1 - column],
        Face::F => [column - 1, 1 - row, 1],
        Face::D => [column - 1, -1, 1 - row],
        Face::L => [-1, 1 - row, column - 1],
        Face::B => [1 - column, 1 - row, -1],
    };
    (place, side)
}

impl From<&CubeState> for Stickers {
    fn from(state: &CubeState) -> Self {
        Self(state.stickers())
    }
}

impl Stickers {
    pub fn solved() -> Self {
        Self::from(&CubeState::SOLVED)
    }

    /// A solved cube being held with these colours in the middle of each
    /// side, given in the order of [`Face::ALL`].
    pub fn solved_showing(centres: [Face; 6]) -> Self {
        Self(std::array::from_fn(|index| centres[index / 9]))
    }

    /// Every sticker's colour, in the order of [`CubeState::stickers`].
    pub fn colours(&self) -> [Face; 54] {
        self.0
    }

    /// The same cube with every colour called by another name.
    pub fn recoloured(&self, name: impl Fn(Face) -> Face) -> Self {
        Self(self.0.map(name))
    }

    /// The colour of the sticker of the piece at `place` that shows on `side`.
    pub fn at(&self, place: Place, side: Face) -> Face {
        self.0[index(place, side)]
    }

    /// The colour in the middle of `side`.
    pub fn centre(&self, side: Face) -> Face {
        self.0[side as usize * 9 + 4]
    }

    /// The colours in the middle of each side, in the order of [`Face::ALL`].
    pub fn centres(&self) -> [Face; 6] {
        Face::ALL.map(|side| self.centre(side))
    }

    /// The side whose middle has this colour.
    pub fn side_of(&self, colour: Face) -> Face {
        Face::ALL.into_iter().find(|&side| self.centre(side) == colour).expect("every colour has a centre")
    }

    /// Whether the piece at `place` is where it belongs and the right way
    /// round, going by the centres.
    pub fn is_home(&self, place: Place) -> bool {
        (0..3).filter(|&axis| place[axis] != 0).all(|axis| {
            let mut out = [0; 3];
            out[axis] = place[axis];
            let side = facing(out);
            self.at(place, side) == self.centre(side)
        })
    }

    /// Every side one colour.
    pub fn is_solved(&self) -> bool {
        self.0.chunks(9).all(|side| side.iter().all(|&colour| colour == side[4]))
    }

    pub fn apply(&mut self, step: Step) {
        let out = normal(step.face);
        for _ in 0..step.quarters % 4 {
            let before = self.0;
            for (from, &colour) in before.iter().enumerate() {
                let (place, side) = sticker(from);
                // How far towards the turning face the piece is: 1 in its layer.
                let depth: i8 = (0..3).map(|axis| place[axis] * out[axis]).sum();
                let moves = match step.layers {
                    Layers::Face => depth == 1,
                    Layers::Wide => depth >= 0,
                    Layers::Slice => depth == 0,
                    Layers::Whole => true,
                };
                if moves {
                    self.0[index(turned(place, step.face), facing(turned(normal(side), step.face)))] = colour;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::scramble::Scramble;

    fn step(layers: Layers, face: Face, quarters: u8) -> Step {
        Step::new(layers, face, quarters, Duration::ZERO)
    }

    fn after(steps: &[Step]) -> Stickers {
        let mut cube = Stickers::solved();
        steps.iter().for_each(|&step| cube.apply(step));
        cube
    }

    #[test]
    fn every_sticker_has_its_own_number() {
        for number in 0..54 {
            let (place, side) = sticker(number);
            assert_eq!(index(place, side), number);
            // It shows on a side its piece is on.
            let out = normal(side);
            assert_eq!((0..3).map(|axis| place[axis] * out[axis]).sum::<i8>(), 1, "{number}");
        }
    }

    #[test]
    fn turns_go_the_way_notation_says() {
        // R takes the front stickers of the right column to the top.
        let cube = after(&[step(Layers::Face, Face::R, 1)]);
        assert_eq!(cube.at([1, 1, 0], Face::U), Face::F);
        assert_eq!(cube.at([1, 1, 1], Face::U), Face::F);
        assert_eq!(cube.at([0, 1, 1], Face::U), Face::U);
        // U takes the right-hand ones to the front.
        let cube = after(&[step(Layers::Face, Face::U, 1)]);
        assert_eq!(cube.at([0, 1, 1], Face::F), Face::R);
        assert_eq!(cube.at([0, 0, 1], Face::F), Face::F);
        // Four of anything is nothing.
        for layers in [Layers::Face, Layers::Wide, Layers::Slice, Layers::Whole] {
            for face in Face::ALL {
                assert_eq!(after(&[step(layers, face, 1); 4]), Stickers::solved());
                assert_eq!(after(&[step(layers, face, 2), step(layers, face, 1), step(layers, face, 1)]), Stickers::solved());
                assert_eq!(after(&[step(layers, face, 3), step(layers, face, 1)]), Stickers::solved());
            }
        }
    }

    #[test]
    fn it_agrees_with_the_cube_state_about_face_turns() {
        for _ in 0..50 {
            let scramble = Scramble::random();
            let turns: Vec<Step> = scramble.turns.iter().map(|turn| step(Layers::Face, turn.face, turn.quarters)).collect();
            assert_eq!(after(&turns), Stickers::from(&scramble.state()), "{scramble}");
        }
    }

    #[test]
    fn centres_stay_put_unless_the_middle_turns() {
        let home = Stickers::solved().centres();
        assert_eq!(home, Face::ALL);
        assert_eq!(after(&[step(Layers::Face, Face::R, 1), step(Layers::Face, Face::U, 2)]).centres(), home);
        // x: the whole cube the way R turns, so the front comes up.
        let cube = after(&[step(Layers::Whole, Face::R, 1)]);
        assert_eq!(cube.centre(Face::U), Face::F);
        assert_eq!(cube.centre(Face::B), Face::U);
        assert_eq!(cube.side_of(Face::U), Face::B);
        assert!(cube.is_solved());
        // M follows L: the front comes down. So does it in l, and goes up in r.
        assert_eq!(after(&[step(Layers::Slice, Face::L, 1)]).centre(Face::D), Face::F);
        assert_eq!(after(&[step(Layers::Wide, Face::L, 1)]).centre(Face::D), Face::F);
        assert_eq!(after(&[step(Layers::Wide, Face::R, 1)]).centre(Face::U), Face::F);
        assert!(!after(&[step(Layers::Slice, Face::L, 1)]).is_solved());
    }

    #[test]
    fn a_piece_is_home_when_it_matches_the_centres() {
        let cube = after(&[step(Layers::Face, Face::R, 1)]);
        assert!(cube.is_home([-1, 1, 1]) && cube.is_home([0, 1, 1]) && cube.is_home([1, 0, 0]));
        assert!(!cube.is_home([1, 1, 1]) && !cube.is_home([1, 0, 1]));
        // Rotating the cube takes the centres along: everything is still home.
        let cube = after(&[step(Layers::Whole, Face::F, 1)]);
        assert!((0..54).all(|number| cube.is_home(sticker(number).0)));
        // A solved cube held another way up.
        assert_eq!(Stickers::solved_showing(cube.centres()), cube);
    }
}
