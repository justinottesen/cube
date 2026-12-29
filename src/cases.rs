//! The cases of CFOP, by the names they are known by: the 41 ways a pair
//! can lie before it goes in and the 57 ways the last layer can need
//! orienting, both by number, and the 21 ways it can need permuting, by
//! letter. The numbers are those of the speedsolving.com wiki.
//!
//! A case is told from what the cube looks like, with the colour of the
//! cross to say which way is down. It is the same case however the cube is
//! held, whichever slot the pair belongs in, and however the top happens to
//! be turned.

use std::cmp::Reverse;
use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

use crate::moves::Face;
use crate::solution::{self, Layers, Step};
use crate::state::CubeState;
use crate::stickers::{Place, Stickers, normal};

/// One case of one stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Case {
    /// A pair and its slot, 1 to 41.
    F2l(u8),
    /// The last layer to orient, 1 to 57.
    Oll(u8),
    /// The last layer to permute.
    Pll(Pll),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Pll {
    Aa,
    Ab,
    E,
    F,
    Ga,
    Gb,
    Gc,
    Gd,
    H,
    Ja,
    Jb,
    Na,
    Nb,
    Ra,
    Rb,
    T,
    Ua,
    Ub,
    V,
    Y,
    Z,
}

/// Which stage a case belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Set {
    F2l,
    Oll,
    Pll,
}

impl Set {
    pub const ALL: [Set; 3] = [Set::F2l, Set::Oll, Set::Pll];

    pub fn name(self) -> &'static str {
        match self {
            Set::F2l => "F2L",
            Set::Oll => "OLL",
            Set::Pll => "PLL",
        }
    }

    /// The set with this name, as [`Self::name`] gives it.
    pub fn named(name: &str) -> Option<Set> {
        Set::ALL.into_iter().find(|set| set.name() == name)
    }

    /// Its cases, in the order they are listed by.
    pub fn cases(self) -> Vec<Case> {
        match self {
            Set::F2l => (1..=F2L.len() as u8).map(Case::F2l).collect(),
            Set::Oll => (1..=OLL.len() as u8).map(Case::Oll).collect(),
            Set::Pll => PLL.iter().map(|&(pll, ..)| Case::Pll(pll)).collect(),
        }
    }
}

impl Case {
    pub fn set(self) -> Set {
        match self {
            Case::F2l(_) => Set::F2l,
            Case::Oll(_) => Set::Oll,
            Case::Pll(_) => Set::Pll,
        }
    }

    /// The case of `set` that [`Self::short`] writes this way.
    pub fn named(set: Set, short: &str) -> Option<Case> {
        set.cases().into_iter().find(|case| case.short() == short)
    }

    /// A cube with this case on it and nothing else to speak of, to draw
    /// the case from: the cross down, and for a pair, its slot at front
    /// right. Only the pieces the case is about are sure to be where a
    /// cube could have them.
    pub fn example(self) -> Stickers {
        match self {
            Case::F2l(number) => Stickers::from(&f2l_example(F2L[number as usize - 1])),
            Case::Oll(number) => Stickers::from(&oll_example(OLL[number as usize - 1])),
            Case::Pll(pll) => {
                // As it is before the usual way of solving it.
                let (.., usual) = PLL.iter().find(|(name, ..)| *name == pll).expect("every one is listed");
                let mut cube = Stickers::solved();
                solution::parse(usual).expect("written as steps").into_iter().rev().for_each(|step| cube.apply(step.inverse()));
                most_in_place(&cube)
            }
        }
    }

    /// The same seen from another side: the cube turned about its top by
    /// so many quarters, as `y` turns it, and the colours called by the
    /// sides their centres are on then, so that it is the case that has
    /// gone round and not the colours.
    pub fn example_from(self, quarters: u8) -> Stickers {
        let mut cube = self.example();
        cube.apply(Step::new(Layers::Whole, Face::U, quarters % 4, Duration::ZERO));
        cube.recoloured(|colour| cube.side_of(colour))
    }

    /// What it is called within its set: `12`, `37`, `Ga`.
    pub fn short(self) -> String {
        match self {
            Case::F2l(number) | Case::Oll(number) => number.to_string(),
            Case::Pll(pll) => format!("{pll:?}"),
        }
    }
}

/// In full: `F2L 12`, `OLL 37`, `PLL Ga`.
impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.set().name(), self.short())
    }
}

/// The pair that belongs in `slot` and where it lies, on a cube whose cross
/// is `cross`. Slots are counted as the sides around the cross are, each
/// between a side and the next.
///
/// `None` unless both its pieces are in the top layer or in their own slot,
/// and not both home: with a piece in another pair's slot there is no name
/// for it.
pub fn f2l(cube: &Stickers, cross: Face, slot: usize) -> Option<Case> {
    let seen = turned_least(Frame::new(cube, cross).pair(slot)?, turn_pair);
    let table = F2L_SEEN.get_or_init(|| {
        let seen = |&case: &&str| {
            let cube = Stickers::from(&f2l_example(case));
            turned_least(Frame::new(&cube, Face::D).pair(0).expect("a pair where it was put"), turn_pair)
        };
        F2L.iter().map(seen).collect()
    });
    table.iter().position(|case| *case == seen).map(|index| Case::F2l(index as u8 + 1))
}

/// Which way the last layer's pieces are turned, on a cube whose first two
/// layers are done. `None` if the top is one colour already.
pub fn oll(cube: &Stickers, cross: Face) -> Option<Case> {
    let seen = turned_least(Frame::new(cube, cross).twists()?, turn_layer);
    let table = OLL_SEEN.get_or_init(|| {
        let seen = |&case: &(&str, &str)| {
            let cube = Stickers::from(&oll_example(case));
            turned_least(Frame::new(&cube, Face::D).twists().expect("a last layer"), turn_layer)
        };
        OLL.iter().map(seen).collect()
    });
    table.iter().position(|case| *case == seen).map(|index| Case::Oll(index as u8 + 1))
}

/// How the last layer's pieces are placed, on a cube with the top one
/// colour and the rest done. `None` if they are right by each other
/// already, the layer being a turn from solved at most.
pub fn pll(cube: &Stickers, cross: Face) -> Option<Case> {
    let seen = turned_least(Frame::new(cube, cross).places()?, turn_places);
    let table = PLL_SEEN.get_or_init(|| {
        let seen = |&case: &(Pll, &str, &str, &str)| {
            let cube = Stickers::from(&pll_example(case));
            turned_least(Frame::new(&cube, Face::D).places().expect("a last layer"), turn_places)
        };
        PLL.iter().map(seen).collect()
    });
    table.iter().position(|case| *case == seen).map(|index| Case::Pll(PLL[index].0))
}

/// Whether the cross is whole and each pair marked in `slots` is home.
pub(crate) fn built(cube: &Stickers, cross: Face, slots: [bool; 4]) -> bool {
    let frame = Frame::new(cube, cross);
    let down = normal(frame.bottom);
    (0..4).all(|at| {
        let beside = add(frame.out[at], frame.out[(at + 1) % 4]);
        cube.is_home(add(down, frame.out[at])) && (!slots[at] || (cube.is_home(beside) && cube.is_home(add(down, beside))))
    })
}

/// Whether the last layer's pieces all show the top's colour on top.
pub(crate) fn oriented(cube: &Stickers, cross: Face) -> bool {
    Frame::new(cube, cross).twists() == Some([0; 8])
}

static F2L_SEEN: OnceLock<Vec<[u8; 4]>> = OnceLock::new();
static OLL_SEEN: OnceLock<Vec<[u8; 8]>> = OnceLock::new();
static PLL_SEEN: OnceLock<Vec<[u8; 8]>> = OnceLock::new();

/// The pairs by number, each as it lies for the slot at front right with
/// the cross down. The corner is above its slot (`U`) or in it (`D`), with
/// its twist; the edge is at the place named, flipped (`1`) or not. Twists
/// and flips are those of [`CubeState`].
#[rustfmt::skip]
const F2L: [&str; 41] = [
    "U2 UR0", "U1 UF1", "U2 UL1", "U1 UB0", "U2 UB0", "U1 UL1", "U2 UL0", "U1 UB1", "U2 UB1", "U1 UL0",
    "U2 UR1", "U1 UF0", "U2 UF1", "U1 UR0", "U2 UF0", "U1 UR1", "U0 UR0", "U0 UF1", "U0 UB0", "U0 UL1",
    "U0 UL0", "U0 UB1", "U0 UF0", "U0 UR1", "D0 UR0", "D0 UF1", "D1 UR0", "D2 UF1", "D1 UF1", "D2 UR0",
    "U0 FR1", "U0 FR0", "U2 FR0", "U1 FR0", "U2 FR1", "U1 FR1", "D0 FR1", "D1 FR0", "D2 FR0", "D1 FR1",
    "D2 FR1",
];

/// The orientations by number: the flips of the edges at UR, UF, UL and UB,
/// then the twists of the corners at URF, UFL, ULB and UBR.
#[rustfmt::skip]
const OLL: [(&str, &str); 57] = [
    ("1111", "2121"), ("1111", "2211"), ("1111", "2220"), ("1111", "1110"), ("1100", "2202"), ("1100", "1101"),
    ("1100", "2022"), ("1100", "1110"), ("1100", "0111"), ("1100", "0222"), ("1100", "2220"), ("1100", "1011"),
    ("1010", "2202"), ("1010", "1110"), ("1010", "2220"), ("1010", "1101"), ("1111", "2010"), ("1111", "2100"),
    ("1111", "1200"), ("1111", "0000"), ("0000", "2121"), ("0000", "2211"), ("0000", "2100"), ("0000", "1200"),
    ("0000", "2010"), ("0000", "1110"), ("0000", "2220"), ("1100", "0000"), ("1100", "0120"), ("1100", "0012"),
    ("1100", "1200"), ("1100", "2001"), ("1010", "1200"), ("1010", "0120"), ("1100", "0201"), ("1100", "2010"),
    ("1100", "0102"), ("1100", "1020"), ("1010", "0201"), ("1010", "2010"), ("1100", "0021"), ("1100", "0210"),
    ("1100", "2100"), ("1100", "1002"), ("1010", "2100"), ("1010", "0210"), ("1100", "1221"), ("1100", "2211"),
    ("1100", "2112"), ("1100", "1122"), ("1010", "1221"), ("1010", "2211"), ("1100", "1212"), ("1100", "2121"),
    ("1010", "1212"), ("1010", "2121"), ("1010", "0000"),
];

/// The permutations: which edge is at UR, UF, UL and UB, then which corner
/// at URF, UFL, ULB and UBR, each numbered by where it belongs. Then a
/// usual way of solving it, which is what says from which side it is
/// usually looked at and drawn.
#[rustfmt::skip]
const PLL: [(Pll, &str, &str, &str); 21] = [
    (Pll::Aa, "0123", "1203", "x R' U R' D2 R U' R' D2 R2 x'"),
    (Pll::Ab, "0123", "2013", "x R2 D2 R U R' D2 R U' R x'"),
    (Pll::E, "0123", "1032", "x' R U' R' D R U R' D' R U R' D R U' R' D' x"),
    (Pll::F, "2103", "1023", "R' U' F' R U R' U' R' F R2 U' R' U' R U R' U R"),
    (Pll::Ga, "0312", "1203", "R2 U R' U R' U' R U' R2 D U' R' U R D'"),
    (Pll::Gb, "0231", "2013", "R' U' R U D' R2 U R' U R U' R U' R2 D"),
    (Pll::Gc, "1203", "2013", "R2 U' R U' R U R' U R2 D' U R U' R' D"),
    (Pll::Gd, "2013", "1203", "R U R' U' D R2 U' R U' R' U R' U R2 D'"),
    (Pll::H, "2301", "0123", "M2 U M2 U2 M2 U M2"),
    (Pll::Ja, "1023", "1023", "x R2 F R F' R U2 r' U r U2 x'"),
    (Pll::Jb, "0213", "1023", "R U R' F' R U R' U' R' F R2 U' R'"),
    (Pll::Na, "0321", "2103", "R U R' U R U R' F' R U R' U' R' F R2 U' R' U2 R U' R'"),
    (Pll::Nb, "2103", "2103", "R' U R U' R' F' U' F R U R' F R' F' R U' R"),
    (Pll::Ra, "3120", "1023", "R U' R' U' R U R D R' U' R D' R' U2 R'"),
    (Pll::Rb, "0132", "1023", "R2 F R U R U' R' F' R U2 R' U2 R"),
    (Pll::T, "0321", "1023", "R U R' U' R' F R2 U' R' U' R U R' F'"),
    (Pll::Ua, "2013", "0123", "R U' R U R U R U' R' U' R2"),
    (Pll::Ub, "1203", "0123", "R2 U R U R' U' R' U' R' U R'"),
    (Pll::V, "0213", "2103", "R' U R' U' B' R' B2 U' B' U B' R B R"),
    (Pll::Y, "1023", "2103", "F R U' R' U' R U R' F' R U R' U' R' F R F'"),
    (Pll::Z, "1032", "0123", "M' U M2 U M2 U M' U2 M2"),
];

fn f2l_example(case: &str) -> CubeState {
    let (corner, edge) = case.split_once(' ').expect("a corner and an edge");
    let (corner_at, twist) = (if corner.starts_with('D') { 4 } else { 0 }, digit(corner, 1));
    let edge_at = ["UR", "UF", "UL", "UB", "", "", "", "", "FR"].iter().position(|name| *name == &edge[..2]).expect("an edge's place");
    let mut state = CubeState::SOLVED;
    state.cp.swap(4, corner_at);
    state.co[corner_at] = twist;
    state.ep.swap(8, edge_at);
    state.eo[edge_at] = digit(edge, 2);
    state
}

fn oll_example((edges, corners): (&str, &str)) -> CubeState {
    let mut state = CubeState::SOLVED;
    for place in 0..4 {
        state.eo[place] = digit(edges, place);
        state.co[place] = digit(corners, place);
    }
    state
}

fn pll_example((_, edges, corners, _): (Pll, &str, &str, &str)) -> CubeState {
    let mut state = CubeState::SOLVED;
    for place in 0..4 {
        state.ep[place] = digit(edges, place);
        state.cp[place] = digit(corners, place);
    }
    state
}

/// A last layer to permute as it is drawn: looking the same from the same
/// side, but turned against the rest of the cube whichever way leaves the
/// most of it where it belongs. Which pieces have to go where depends on
/// that turn, and a way of solving a case may end with one; without it,
/// three corners and three edges going round would as soon be drawn as two
/// corners changing places and four edges going round.
fn most_in_place(cube: &Stickers) -> Stickers {
    let turned = |by: u8| {
        let mut cube = cube.clone();
        if by > 0 {
            // The layer one way and the whole cube back the other: the
            // layer looks as it did, and the rest has gone round under it.
            cube.apply(Step::new(Layers::Face, Face::U, by, Duration::ZERO));
            cube.apply(Step::new(Layers::Whole, Face::U, 4 - by, Duration::ZERO));
        }
        // Each colour called by the side its centre is on now, the rest of
        // the cube is as it was, and the layer's colours have changed instead.
        cube.recoloured(|colour| cube.side_of(colour))
    };
    let order = |cube: &Stickers| {
        let places = Frame::new(cube, Face::D).places().expect("a last layer");
        let home = |pieces: &[u8]| pieces.iter().enumerate().filter(|&(at, &piece)| at == piece as usize).count();
        // How many pieces the longest round of changing places takes in.
        let longest = |pieces: &[u8]| (0..4).map(|start| 1 + std::iter::successors(Some(pieces[start] as usize), |&at| Some(pieces[at] as usize)).take_while(|&at| at != start).count()).max();
        let (edges, corners) = places.split_at(4);
        // The most at home; then no round longer than need be; then the
        // corners at home sooner than the edges.
        (Reverse(home(edges) + home(corners)), longest(edges).max(longest(corners)), Reverse(home(corners)))
    };
    (0..4).map(turned).min_by_key(order).expect("four ways to choose from")
}

fn digit(text: &str, at: usize) -> u8 {
    text.as_bytes()[at] - b'0'
}

/// Of all the ways of looking at the same thing, the one that sorts first.
fn turned_least<const N: usize>(seen: [u8; N], turned: fn([u8; N], usize) -> Vec<[u8; N]>) -> [u8; N] {
    (0..4).flat_map(|by| turned(seen, by)).min().expect("four ways at least")
}

/// A pair after the top is turned: what is up there moves, what is in the
/// slot does not.
fn turn_pair([corner, twist, edge, flip]: [u8; 4], by: usize) -> Vec<[u8; 4]> {
    let moved = |place: u8| if place < 4 { (place + by as u8) % 4 } else { place };
    vec![[moved(corner), twist, moved(edge), flip]]
}

/// A layer's twists looked at from the next side along.
fn turn_layer(seen: [u8; 8], by: usize) -> Vec<[u8; 8]> {
    vec![std::array::from_fn(|index| seen[index / 4 * 4 + (index + by) % 4])]
}

/// A layer's places looked at from another side, and with the layer turned
/// each way against the rest of the cube.
fn turn_places(seen: [u8; 8], by: usize) -> Vec<[u8; 8]> {
    let looked = turn_layer(seen, by)[0];
    (0..4).map(|turned| looked.map(|piece| (piece + turned) % 4)).collect()
}

/// A cube as CFOP sees it once the colour of the cross is known: which way
/// is down, and the four sides around in order.
struct Frame<'a> {
    cube: &'a Stickers,
    cross: Face,
    /// The colours of the four sides, in order.
    ring: [Face; 4],
    /// The sides those colours' centres are on now.
    sides: [Face; 4],
    out: [Place; 4],
    top: Face,
    bottom: Face,
}

fn add(a: Place, b: Place) -> Place {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

impl<'a> Frame<'a> {
    fn new(cube: &'a Stickers, cross: Face) -> Self {
        // By colour: centres move in slices, wide turns and rotations.
        let ring = solution::ring(cross);
        let sides = ring.map(|colour| cube.side_of(colour));
        Self { cube, cross, ring, sides, out: sides.map(normal), top: cube.side_of(cross.opposite()), bottom: cube.side_of(cross) }
    }

    /// The colours of the top edge on side `at`: on top, then on the side.
    fn top_edge(&self, at: usize) -> [Face; 2] {
        let place = add(normal(self.top), self.out[at]);
        [self.cube.at(place, self.top), self.cube.at(place, self.sides[at])]
    }

    /// The colours of the corner between side `at` and the next, in the top
    /// layer or the bottom: on top or bottom, on the side, on the next side.
    fn corner(&self, layer: Face, at: usize) -> [Face; 3] {
        let next = (at + 1) % 4;
        let place = add(normal(layer), add(self.out[at], self.out[next]));
        [self.cube.at(place, layer), self.cube.at(place, self.sides[at]), self.cube.at(place, self.sides[next])]
    }

    /// The colours of the edge between side `at` and the next.
    fn middle_edge(&self, at: usize) -> [Face; 2] {
        let next = (at + 1) % 4;
        let place = add(self.out[at], self.out[next]);
        [self.cube.at(place, self.sides[at]), self.cube.at(place, self.sides[next])]
    }

    /// Where the pair of `slot` is: the corner's place and twist, then the
    /// edge's place and flip. A place is how far round the top from above
    /// the slot, or 4 for in the slot.
    fn pair(&self, slot: usize) -> Option<[u8; 4]> {
        let colours = [self.ring[slot], self.ring[(slot + 1) % 4]];
        let these = |shown: [Face; 2]| shown == colours || shown == [colours[1], colours[0]];
        let above = |at: usize| ((at + 4 - slot) % 4) as u8;

        let corners = (0..4).map(|at| (above(at), self.corner(self.top, at))).chain([(4, self.corner(self.bottom, slot))]);
        let (corner, twist) = corners
            .filter_map(|(place, shown)| {
                let twist = shown.iter().position(|&colour| colour == self.cross)?;
                these([shown[(twist + 1) % 3], shown[(twist + 2) % 3]]).then_some((place, twist as u8))
            })
            .next()?;
        let edges = (0..4).map(|at| (above(at), self.top_edge(at))).chain([(4, self.middle_edge(slot))]);
        let (edge, flip) = edges.filter(|&(_, shown)| these(shown)).map(|(place, shown)| (place, u8::from(shown[0] != colours[0]))).next()?;
        Some([corner, twist, edge, flip])
    }

    /// Where the top's colour shows on each of the last layer's edges, then
    /// on each of its corners: 0 for on top.
    fn twists(&self) -> Option<[u8; 8]> {
        let colour = self.cross.opposite();
        let facing = |shown: &[Face]| shown.iter().position(|&shown| shown == colour).map(|at| at as u8);
        let mut seen = [0; 8];
        for at in 0..4 {
            seen[at] = facing(&self.top_edge(at))?;
            seen[4 + at] = facing(&self.corner(self.top, at))?;
        }
        Some(seen)
    }

    /// Which of the last layer's edges is on each side, then which of its
    /// corners is at each corner, each numbered by where it belongs.
    fn places(&self) -> Option<[u8; 8]> {
        let colour = self.cross.opposite();
        let side_of = |colour: Face| self.ring.iter().position(|&side| side == colour);
        let mut seen = [0; 8];
        for at in 0..4 {
            let [up, side] = self.top_edge(at);
            let [top, this, next] = self.corner(self.top, at);
            let (edge, corner) = (side_of(side)?, side_of(this)?);
            if up != colour || top != colour || next != self.ring[(corner + 1) % 4] {
                return None;
            }
            (seen[at], seen[4 + at]) = (edge as u8, corner as u8);
        }
        Some(seen)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::solution::{Step, parse};

    /// The cube that `algorithm` solves, having first been turned and
    /// rotated by `before` from solved.
    fn solved_by(before: &str, algorithm: &str) -> Stickers {
        let mut cube = Stickers::solved();
        parse(before).unwrap().into_iter().for_each(|step| cube.apply(step));
        parse(algorithm).unwrap().into_iter().rev().for_each(|step| cube.apply(Step::inverse(step)));
        cube
    }

    /// The colour on the bottom, taken for the cross.
    fn bottom(cube: &Stickers) -> Face {
        cube.centre(Face::D)
    }

    /// The one pair that is not home, as a case.
    fn the_pair(cube: &Stickers) -> Option<Case> {
        let mut found = (0..4).filter_map(|slot| f2l(cube, bottom(cube), slot));
        let case = found.next();
        assert_eq!(found.next(), None, "one pair at most is out");
        case
    }

    #[test]
    fn every_case_is_listed_once() {
        for set in Set::ALL {
            let cases = set.cases();
            assert_eq!(cases.len(), [41, 57, 21][set as usize]);
            assert_eq!(cases.iter().collect::<BTreeSet<_>>().len(), cases.len());
            assert!(cases.iter().all(|case| case.set() == set));
        }
        // No two the same to look at, and none the same as having nothing
        // to do: so every way there is has one name, there being just as
        // many ways as names.
        let solved = Stickers::solved();
        assert_eq!((f2l(&solved, Face::D, 0), oll(&solved, Face::D), pll(&solved, Face::D)), (None, None, None));
        assert_eq!(F2L_SEEN.get().unwrap().iter().collect::<BTreeSet<_>>().len(), 41);
        assert_eq!(OLL_SEEN.get().unwrap().iter().collect::<BTreeSet<_>>().len(), 57);
        assert_eq!(PLL_SEEN.get().unwrap().iter().collect::<BTreeSet<_>>().len(), 21);
    }

    #[test]
    fn every_case_can_be_shown_and_found_again_by_name() {
        for set in Set::ALL {
            assert_eq!(Set::named(set.name()), Some(set));
            for case in set.cases() {
                assert_eq!(Case::named(set, &case.short()), Some(case));
                let cube = case.example();
                // Looked at with the cube as it starts: white on top, green in front.
                assert_eq!(cube.centres(), Face::ALL, "{case}");
                let read = match set {
                    Set::F2l => f2l(&cube, Face::D, 0),
                    Set::Oll => oll(&cube, Face::D),
                    Set::Pll => pll(&cube, Face::D),
                };
                assert_eq!(read, Some(case));
            }
        }
        assert_eq!((Set::named("ZBLL"), Case::named(Set::Oll, "58"), Case::named(Set::Pll, "12"), Case::named(Set::F2l, "0")), (None, None, None, None));
    }

    #[test]
    fn permutations_are_drawn_with_as_much_in_place_as_can_be() {
        for (pll, edges, corners) in [
            (Pll::Aa, 0, 3),
            (Pll::Ab, 0, 3),
            (Pll::E, 0, 4),
            (Pll::F, 2, 2),
            // Three edges and three corners going round, never two and four.
            (Pll::Ga, 3, 3),
            (Pll::Gb, 3, 3),
            (Pll::Gc, 3, 3),
            (Pll::Gd, 3, 3),
            // The edges change places, not the corners.
            (Pll::H, 4, 0),
            (Pll::Ja, 2, 2),
            (Pll::Jb, 2, 2),
            (Pll::Na, 2, 2),
            (Pll::Nb, 2, 2),
            // Two edges and two corners changing places, never three and three.
            (Pll::Ra, 2, 2),
            (Pll::Rb, 2, 2),
            (Pll::T, 2, 2),
            (Pll::Ua, 3, 0),
            (Pll::Ub, 3, 0),
            (Pll::V, 2, 2),
            (Pll::Y, 2, 2),
            (Pll::Z, 4, 0),
        ] {
            let cube = Case::Pll(pll).example();
            let places = Frame::new(&cube, Face::D).places().unwrap();
            let moved = |pieces: &[u8]| pieces.iter().enumerate().filter(|&(at, &piece)| at != piece as usize).count();
            assert_eq!((moved(&places[..4]), moved(&places[4..])), (edges, corners), "{pll:?}");
        }
        // It looks the same from the same side as before its usual way of
        // solving it: the same stickers alike on the rim, whatever their colours.
        let (.., usual) = PLL.iter().find(|(pll, ..)| *pll == Pll::Gd).unwrap();
        let before = solved_by("", usual);
        let drawn = Case::Pll(Pll::Gd).example();
        let rim = |cube: &Stickers| -> Vec<Face> {
            let frame = Frame::new(cube, Face::D);
            (0..4).flat_map(|at| [frame.corner(Face::U, (at + 3) % 4)[2], frame.top_edge(at)[1], frame.corner(Face::U, at)[1]]).collect()
        };
        let alike = |rim: Vec<Face>| -> Vec<usize> { rim.iter().map(|colour| rim.iter().position(|other| other == colour).unwrap()).collect() };
        assert_ne!(rim(&before), rim(&drawn), "this one's usual way ends with the layer turned");
        assert_eq!(alike(rim(&before)), alike(rim(&drawn)));
    }

    #[test]
    fn cases_are_written_as_they_are_spoken_of() {
        assert_eq!(Case::F2l(12).to_string(), "F2L 12");
        assert_eq!(Case::Oll(37).to_string(), "OLL 37");
        assert_eq!(Case::Pll(Pll::Ga).to_string(), "PLL Ga");
        assert_eq!((Case::Oll(37).short(), Case::Pll(Pll::Ga).short()), ("37".to_owned(), "Ga".to_owned()));
    }

    #[test]
    fn pairs_are_known_by_what_puts_them_in() {
        for (number, algorithm) in [
            (1, "U R U' R'"),
            (2, "U' F' U F"),
            (3, "F' U' F"),
            (4, "R U R'"),
            (5, "U' R U R' U2 R U' R'"),
            (6, "U F' U' F U2 F' U F"),
            (7, "U' R U2 R' U2 R U' R'"),
            (8, "U F' U2 F U2 F' U F"),
            (32, "R U R' U' R U R' U' R U R'"),
            (37, "R2 U2 F R2 F' U2 R' U R'"),
        ] {
            // Whichever slot it is, however the top is turned, however the cube is held.
            for before in ["", "U", "y", "y2 U'", "y' U2", "x2", "z y", "x' U"] {
                let cube = solved_by(before, algorithm);
                assert_eq!(the_pair(&cube), Some(Case::F2l(number)), "{algorithm} after {before}");
            }
        }
        // The same in each of the four slots, going by what they are in the first.
        for (number, algorithm) in [(4, "L U L'"), (3, "L' U' L"), (4, "B U B'"), (3, "R' U' R"), (1, "U L U' L'"), (2, "U' L' U L")] {
            assert_eq!(the_pair(&solved_by("", algorithm)), Some(Case::F2l(number)), "{algorithm}");
        }
    }

    #[test]
    fn a_pair_with_a_piece_in_another_slot_has_no_name() {
        // The pair of the front right, put away at the back left, which
        // leaves the pair of the back left out on top.
        let cube = solved_by("", "L U2 L' U R U' R'");
        let named: Vec<bool> = (0..4).map(|slot| f2l(&cube, Face::D, slot).is_some()).collect();
        assert_eq!(solution::ring(Face::D), [Face::F, Face::R, Face::B, Face::L]);
        assert_eq!(named, [false, false, true, false]);
        // Taken out again, it is a pair like any other.
        let cube = solved_by("", "U R U' R'");
        assert_eq!(f2l(&cube, Face::D, 0), Some(Case::F2l(1)));
    }

    #[test]
    fn orientations_are_known_by_what_solves_them() {
        for (number, algorithm) in [
            (1, "R U2 R2 F R F' U2 R' F R F'"),
            (2, "F R U R' U' F' f R U R' U' f'"),
            (5, "r' U2 R U R' U r"),
            (6, "r U2 R' U' R U' r'"),
            (7, "r U R' U R U2 r'"),
            (8, "r' U' R U' R' U2 r"),
            (21, "R U2 R' U' R U R' U' R U' R'"),
            (22, "R U2 R2 U' R2 U' R2 U2 R"),
            (23, "R2 D R' U2 R D' R' U2 R'"),
            (24, "r U R' U' r' F R F'"),
            (25, "F' r U R' U' r' F R"),
            (26, "R U2 R' U' R U' R'"),
            (27, "R U R' U R U2 R'"),
            (33, "R U R' U' R' F R F'"),
            (37, "F R' F' R U R U' R'"),
            (43, "f' L' U' L U f"),
            (44, "f R U R' U' f'"),
            (45, "F R U R' U' F'"),
            (48, "F R U R' U' R U R' U' F'"),
            (51, "f R U R' U' R U R' U' f'"),
            (57, "R U R' U' M' U R U' r'"),
        ] {
            for before in ["", "U", "U2 y", "y' U'", "z2", "x U2"] {
                let cube = solved_by(before, algorithm);
                assert_eq!(oll(&cube, bottom(&cube)), Some(Case::Oll(number)), "{algorithm} after {before}");
            }
        }
    }

    #[test]
    fn permutations_are_known_by_what_solves_them() {
        // Each by its usual way, which the list of them has from another
        // source than it has what the case looks like.
        for (name, _, _, algorithm) in PLL {
            // However the top is turned before and after, however the cube is held.
            for (before, after) in [("", ""), ("U", ""), ("", "U'"), ("U2 y", "U"), ("z2 U'", "U2"), ("x' y", "U'")] {
                let cube = solved_by(before, &format!("{algorithm} {after}"));
                assert_eq!(pll(&cube, bottom(&cube)), Some(Case::Pll(name)), "{algorithm} {after} after {before}");
                assert_eq!(oll(&cube, bottom(&cube)), None);
            }
        }
        // A turn of the top is not a case.
        let cube = solved_by("", "U");
        assert_eq!(pll(&cube, Face::D), None);
    }

    #[test]
    fn what_is_not_there_to_read_has_no_name() {
        // The last layer's pieces not all in the last layer.
        let cube = solved_by("", "R U R'");
        assert_eq!((oll(&cube, Face::D), pll(&cube, Face::D)), (None, None));
        // Not oriented yet, so not to be permuted.
        let cube = solved_by("", "R U R' U R U2 R'");
        assert_eq!(pll(&cube, Face::D), None);
    }
}
