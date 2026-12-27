use crate::moves::{Face, Move};

/// Cube state at the cubie level, using Kociemba's conventions.
///
/// Corner slots are URF, UFL, ULB, UBR, DFR, DLF, DBL, DRB and edge slots are
/// UR, UF, UL, UB, DR, DF, DL, DB, FR, FL, BL, BR. `cp[i]` is the corner cubie
/// sitting in slot `i` and `co[i]` its twist (0..3); likewise `ep`/`eo` (0..2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CubeState {
    pub cp: [u8; 8],
    pub co: [u8; 8],
    pub ep: [u8; 12],
    pub eo: [u8; 12],
}

/// The six clockwise quarter turns, indexed by `Face as usize`.
const TURNS: [CubeState; 6] = [
    CubeState {
        cp: [3, 0, 1, 2, 4, 5, 6, 7],
        co: [0; 8],
        ep: [3, 0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11],
        eo: [0; 12],
    },
    CubeState {
        cp: [4, 1, 2, 0, 7, 5, 6, 3],
        co: [2, 0, 0, 1, 1, 0, 0, 2],
        ep: [8, 1, 2, 3, 11, 5, 6, 7, 4, 9, 10, 0],
        eo: [0; 12],
    },
    CubeState {
        cp: [1, 5, 2, 3, 0, 4, 6, 7],
        co: [1, 2, 0, 0, 2, 1, 0, 0],
        ep: [0, 9, 2, 3, 4, 8, 6, 7, 1, 5, 10, 11],
        eo: [0, 1, 0, 0, 0, 1, 0, 0, 1, 1, 0, 0],
    },
    CubeState {
        cp: [0, 1, 2, 3, 5, 6, 7, 4],
        co: [0; 8],
        ep: [0, 1, 2, 3, 5, 6, 7, 4, 8, 9, 10, 11],
        eo: [0; 12],
    },
    CubeState {
        cp: [0, 2, 6, 3, 4, 1, 5, 7],
        co: [0, 1, 2, 0, 0, 2, 1, 0],
        ep: [0, 1, 10, 3, 4, 5, 9, 7, 8, 2, 6, 11],
        eo: [0; 12],
    },
    CubeState {
        cp: [0, 1, 3, 7, 4, 5, 2, 6],
        co: [0, 0, 1, 2, 0, 0, 2, 1],
        ep: [0, 1, 2, 11, 4, 5, 6, 10, 8, 9, 3, 7],
        eo: [0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 1],
    },
];

/// Facelet indices (0..54, URFDLB faces of 9 each) covered by each corner and edge slot.
const CORNER_FACELETS: [[usize; 3]; 8] = [
    [8, 9, 20],
    [6, 18, 38],
    [0, 36, 47],
    [2, 45, 11],
    [29, 26, 15],
    [27, 44, 24],
    [33, 53, 42],
    [35, 17, 51],
];
const EDGE_FACELETS: [[usize; 2]; 12] = [
    [5, 10],
    [7, 19],
    [3, 37],
    [1, 46],
    [32, 16],
    [28, 25],
    [30, 43],
    [34, 52],
    [23, 12],
    [21, 41],
    [50, 39],
    [48, 14],
];

impl CubeState {
    pub const SOLVED: CubeState = CubeState {
        cp: [0, 1, 2, 3, 4, 5, 6, 7],
        co: [0; 8],
        ep: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        eo: [0; 12],
    };

    pub fn is_solved(&self) -> bool {
        *self == Self::SOLVED
    }

    /// True if every cubie appears exactly once and orientations are in range.
    pub fn is_valid(&self) -> bool {
        fn is_permutation(values: &[u8]) -> bool {
            let mut seen = 0u16;
            for &v in values {
                if v as usize >= values.len() {
                    return false;
                }
                seen |= 1 << v;
            }
            seen == (1u16 << values.len()) - 1
        }
        is_permutation(&self.cp)
            && is_permutation(&self.ep)
            && self.co.iter().all(|&o| o < 3)
            && self.eo.iter().all(|&o| o < 2)
    }

    pub fn apply(&mut self, mv: Move) {
        let turn = &TURNS[mv.face as usize];
        for _ in 0..if mv.prime { 3 } else { 1 } {
            *self = self.then(turn);
        }
    }

    /// Whether a single turn of one face, quarter or half, would solve it.
    pub fn is_one_turn_from_solved(&self) -> bool {
        Face::ALL.into_iter().any(|face| {
            let mut state = *self;
            (0..3).any(|_| {
                state.apply(Move::new(face, false));
                state.is_solved()
            })
        })
    }

    /// What undoes this state: the state a solved cube is in after the turns
    /// that would solve this one.
    pub fn inverse(&self) -> CubeState {
        let mut inverse = Self::SOLVED;
        for i in 0..8 {
            let cubie = self.cp[i] as usize;
            inverse.cp[cubie] = i as u8;
            inverse.co[cubie] = (3 - self.co[i]) % 3;
        }
        for i in 0..12 {
            let cubie = self.ep[i] as usize;
            inverse.ep[cubie] = i as u8;
            inverse.eo[cubie] = self.eo[i];
        }
        inverse
    }

    /// The state reached by performing on `self` the turns that take a
    /// solved cube to `turn`.
    pub fn then(&self, turn: &CubeState) -> CubeState {
        let mut next = *self;
        for i in 0..8 {
            let from = turn.cp[i] as usize;
            next.cp[i] = self.cp[from];
            next.co[i] = (self.co[from] + turn.co[i]) % 3;
        }
        for i in 0..12 {
            let from = turn.ep[i] as usize;
            next.ep[i] = self.ep[from];
            next.eo[i] = (self.eo[from] + turn.eo[i]) % 2;
        }
        next
    }

    /// The 54-character facelet string (faces in URFDLB order, row by row),
    /// the format solvers and most cubing tools exchange.
    pub fn facelets(&self) -> String {
        self.stickers().iter().map(|face| face.letter()).collect()
    }

    /// The colour of each of the 54 stickers, named by the face whose centre
    /// has that colour. Same order as [`Self::facelets`].
    pub fn stickers(&self) -> [Face; 54] {
        let mut out: [Face; 54] = std::array::from_fn(|i| Face::ALL[i / 9]);
        for i in 0..8 {
            for p in 0..3 {
                out[CORNER_FACELETS[i][(p + self.co[i] as usize) % 3]] =
                    Face::ALL[CORNER_FACELETS[self.cp[i] as usize][p] / 9];
            }
        }
        for i in 0..12 {
            for p in 0..2 {
                out[EDGE_FACELETS[i][(p + self.eo[i] as usize) % 2]] =
                    Face::ALL[EDGE_FACELETS[self.ep[i] as usize][p] / 9];
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f_then_r_matches_the_reference_example() {
        let mut state = CubeState::SOLVED;
        state.apply(Move::new(Face::F, false));
        state.apply(Move::new(Face::R, false));
        assert_eq!(state.cp, [0, 5, 2, 1, 7, 4, 6, 3]);
        assert_eq!(state.co, [1, 2, 0, 2, 1, 1, 0, 2]);
        assert_eq!(state.ep, [1, 9, 2, 3, 11, 8, 6, 7, 4, 5, 10, 0]);
        assert_eq!(state.eo, [1, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0]);
        assert_eq!(
            state.facelets(),
            "UUFUUFLLFUUURRRRRRFFRFFDFFDRRBDDBDDBLLDLLDLLDLBBUBBUBB"
        );
    }

    #[test]
    fn every_turn_has_order_four_and_a_working_inverse() {
        for face in Face::ALL {
            let mut state = CubeState::SOLVED;
            for _ in 0..4 {
                state.apply(Move::new(face, false));
                assert!(state.is_valid());
            }
            assert!(state.is_solved(), "{face:?} x4");
            state.apply(Move::new(face, false));
            assert!(!state.is_solved());
            state.apply(Move::new(face, true));
            assert!(state.is_solved(), "{face:?} then its inverse");
        }
    }

    #[test]
    fn states_combine_and_invert() {
        let apply = |state: &mut CubeState, moves: &[(Face, bool)]| moves.iter().for_each(|&(face, prime)| state.apply(Move::new(face, prime)));
        let first = [(Face::R, false), (Face::U, true), (Face::F, false), (Face::D, false), (Face::L, true)];
        let second = [(Face::B, false), (Face::U, false), (Face::R, true), (Face::F, true)];
        let (mut a, mut b, mut both) = (CubeState::SOLVED, CubeState::SOLVED, CubeState::SOLVED);
        apply(&mut a, &first);
        apply(&mut b, &second);
        apply(&mut both, &first);
        apply(&mut both, &second);
        assert_eq!(a.then(&b), both);
        assert_eq!(a.then(&a.inverse()), CubeState::SOLVED);
        assert_eq!(a.inverse().then(&a), CubeState::SOLVED);
        // What takes `a` to `both` is `b`.
        assert_eq!(a.inverse().then(&both), b);
        assert!(a.inverse().is_valid());
    }

    #[test]
    fn one_turn_from_solved_is_recognised() {
        let after = |moves: &[(Face, bool)]| {
            let mut state = CubeState::SOLVED;
            moves.iter().for_each(|&(face, prime)| state.apply(Move::new(face, prime)));
            state
        };
        assert!(!CubeState::SOLVED.is_one_turn_from_solved());
        assert!(after(&[(Face::B, true)]).is_one_turn_from_solved());
        assert!(after(&[(Face::F, false), (Face::F, false)]).is_one_turn_from_solved());
        assert!(!after(&[(Face::R, false), (Face::U, false)]).is_one_turn_from_solved());
        // A slice turn off is two faces off.
        assert!(!after(&[(Face::R, false), (Face::L, true)]).is_one_turn_from_solved());
    }

    #[test]
    fn sexy_move_has_order_six() {
        let sexy = [(Face::R, false), (Face::U, false), (Face::R, true), (Face::U, true)];
        let mut state = CubeState::SOLVED;
        for round in 1..=6 {
            for (face, prime) in sexy {
                state.apply(Move::new(face, prime));
            }
            assert_eq!(state.is_solved(), round == 6);
        }
    }
}
