//! Random-state scrambles, the kind competitions use: pick one of the 43
//! quintillion cube states uniformly at random, then find a short sequence
//! of turns that produces it.
//!
//! The solving is done by min2phase, the two-phase solver behind csTimer and
//! the official WCA scrambler.

use std::fmt;

use crate::moves::{Face, Move};
use crate::state::CubeState;

/// Upper bound on scramble length. Any state can be reached in 20 turns; one
/// more makes the search finish in well under a millisecond.
const MAX_LENGTH: u8 = 21;

/// One turn as written in a scramble: a quarter turn either way, or a half turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Turn {
    pub face: Face,
    /// Clockwise quarter turns: 1, 2, or 3 (which is one counter-clockwise).
    pub quarters: u8,
}

impl Turn {
    pub const fn new(face: Face, quarters: u8) -> Self {
        Self { face, quarters }
    }

    pub fn inverse(self) -> Self {
        Self::new(self.face, 4 - self.quarters)
    }
}

impl fmt::Display for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let suffix = ["", "", "2", "'"][self.quarters as usize % 4];
        write!(f, "{}{suffix}", self.face.letter())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Scramble {
    pub turns: Vec<Turn>,
}

impl Scramble {
    /// A fresh random-state scramble. Takes about a millisecond (25 the first
    /// time, while the solver builds its tables).
    pub fn random() -> Self {
        // Nearly every attempt succeeds; the few rejects are states too close
        // to solved. The bound is there so a broken solver fails loudly
        // instead of spinning forever.
        for _ in 0..1000 {
            let target = min2phase::random_cube();
            // Scrambling is solving backwards: undo a solution, last turn first.
            let answer = min2phase::solve(&target, MAX_LENGTH);
            let Some(solution) = Self::parse(&answer) else {
                continue;
            };
            let scramble = solution.inverse();
            // Competition rules: a scramble must leave at least two turns to do.
            if scramble.turns.len() >= 2 && !within_one_turn_of_solved(&scramble.state()) {
                return scramble;
            }
        }
        panic!("the solver produced no usable scramble in 1000 attempts");
    }

    /// Reads turns such as `R U2 F'`, separated by spaces. `None` if anything else is in there.
    pub fn parse(text: &str) -> Option<Self> {
        let turn = |word: &str| {
            let mut letters = word.chars();
            let letter = letters.next()?;
            let face = Face::ALL.into_iter().find(|face| face.letter() == letter)?;
            let quarters = match letters.as_str() {
                "" | "1" => 1,
                "2" => 2,
                "'" | "3" => 3,
                _ => return None,
            };
            Some(Turn::new(face, quarters))
        };
        text.split_whitespace().map(turn).collect::<Option<Vec<_>>>().map(|turns| Self { turns })
    }

    /// The sequence that undoes this one.
    pub fn inverse(&self) -> Self {
        Self { turns: self.turns.iter().rev().map(|turn| turn.inverse()).collect() }
    }

    /// The state a solved cube is in after this scramble.
    pub fn state(&self) -> CubeState {
        let mut state = CubeState::SOLVED;
        for turn in &self.turns {
            for _ in 0..turn.quarters {
                state.apply(Move::new(turn.face, false));
            }
        }
        state
    }
}

impl fmt::Display for Scramble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, turn) in self.turns.iter().enumerate() {
            write!(f, "{}{turn}", if i == 0 { "" } else { " " })?;
        }
        Ok(())
    }
}

fn within_one_turn_of_solved(state: &CubeState) -> bool {
    state.is_solved()
        || Face::ALL.into_iter().any(|face| {
            let mut state = *state;
            (0..3).any(|_| {
                state.apply(Move::new(face, false));
                state.is_solved()
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_standard_notation() {
        let scramble = Scramble::parse("R U2 F'  D3 L1").unwrap();
        assert_eq!(scramble.to_string(), "R U2 F' D' L");
        assert_eq!(scramble.inverse().to_string(), "L' D F U2 R'");
        assert_eq!(Scramble::parse("R X"), None);
        assert_eq!(Scramble::parse("R22"), None);
        assert_eq!(Scramble::parse("Error 8"), None);
        assert_eq!(Scramble::parse("").unwrap().turns, []);
    }

    #[test]
    fn a_scramble_and_its_inverse_cancel() {
        let scramble = Scramble::parse("R U2 F' D B2 L'").unwrap();
        assert!(!scramble.state().is_solved());
        let both = Scramble { turns: [scramble.turns.clone(), scramble.inverse().turns].concat() };
        assert!(both.state().is_solved());
    }

    #[test]
    fn our_cube_model_agrees_with_the_solvers() {
        // Two independent implementations of the cube reach the same stickers.
        for text in ["R", "U'", "F2", "R U R' U'", "L2 D' B F2 U R' D2 L B' U2 F D R2"] {
            let theirs = min2phase::from_moves(&text.to_string()).unwrap();
            assert_eq!(Scramble::parse(text).unwrap().state().facelets(), theirs, "{text}");
        }
    }

    #[test]
    fn random_scrambles_are_valid_short_and_all_different() {
        let scrambles: Vec<Scramble> = (0..50).map(|_| Scramble::random()).collect();
        for scramble in &scrambles {
            assert!((2..=MAX_LENGTH as usize).contains(&scramble.turns.len()), "{scramble}");
            // No turn repeats the face before it; that would be one turn written as two.
            assert!(scramble.turns.windows(2).all(|pair| pair[0].face != pair[1].face), "{scramble}");
            assert!(scramble.state().is_valid());
            assert!(!within_one_turn_of_solved(&scramble.state()));
            // The solver agrees about where the scramble leads, and can get back.
            let theirs = min2phase::from_moves(&scramble.to_string()).unwrap();
            assert_eq!(scramble.state().facelets(), theirs);
        }
        let distinct: std::collections::HashSet<_> = scrambles.iter().collect();
        assert_eq!(distinct.len(), scrambles.len());
    }

    #[test]
    fn states_a_turn_from_solved_are_recognised() {
        assert!(within_one_turn_of_solved(&CubeState::SOLVED));
        assert!(within_one_turn_of_solved(&Scramble::parse("F2").unwrap().state()));
        assert!(within_one_turn_of_solved(&Scramble::parse("B'").unwrap().state()));
        assert!(!within_one_turn_of_solved(&Scramble::parse("R U").unwrap().state()));
    }
}
