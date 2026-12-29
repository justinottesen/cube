//! What was done about a case, told so that it is the same every time the
//! same thing was done.
//!
//! A solution as it is written depends on how the cube was held: the same
//! turns of the same layers read `R U' R'` in the hands and `l F' l'` with
//! the cube tipped back a little. What does not depend on it is which
//! layers were turned, each known by the centre it turns about. An
//! algorithm is kept as that: turns of single faces, named as they would be
//! with the case lying the way its picture has it ([`Case::example`]) and
//! the cube never rotated. Whatever comes to the same turns is the same
//! algorithm, however it was held, tipped or written.
//!
//! Turning the top before starting is choosing where to start from, not
//! part of the algorithm, and for the last layer neither is turning it to
//! finish. For a pair it matters how far round the top the pair lies, so
//! there the turns of the top that begin it are counted from where the
//! picture has the pair.

use std::time::Duration;

use crate::cases::{self, Case, Set};
use crate::moves::Face;
use crate::solution::{self, Layers, Step};
use crate::stickers::Stickers;

/// A turn of one face: which, and how many quarters clockwise.
pub type Turn = (Face, u8);

/// What was done about a case one time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Algorithm {
    /// The turns of single faces it comes to, from the case's picture:
    /// what makes it the algorithm it is.
    pub turns: String,
    /// As it was made, how the cube was held and all, without what came
    /// before it began and after it ended.
    pub written: String,
}

impl Algorithm {
    /// What `steps`, made on `cube`, did about `case` on a cube whose cross
    /// is `cross`, leaving the pairs marked in `keep` as they were. `None`
    /// if they did not deal with it.
    pub fn of(case: Case, cross: Face, cube: &Stickers, steps: &[Step], keep: [bool; 4]) -> Option<Self> {
        let turns = of_turns(case, cross, &face_turns(cube, steps), keep)?;
        let written = written(cube, steps, case, cross, &turns);
        Some(Self { turns, written })
    }
}

/// Why something typed in is not an algorithm for a case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mistake {
    /// This word of it is not a step.
    NotAStep(String),
    Empty,
    /// Done on the case, from no side does it leave it dealt with.
    DoesNotSolve,
}

impl std::fmt::Display for Mistake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mistake::NotAStep(word) => write!(f, "\"{word}\" is not a turn or a rotation."),
            Mistake::Empty => write!(f, "There is nothing there."),
            Mistake::DoesNotSolve => write!(f, "That does not solve this case, from any side of it."),
        }
    }
}

/// The turns of single faces these steps come to on `cube`, each face
/// named by the colour of its centre. A wide turn is a turn of the face
/// across from it, a slice a turn of both faces beside it, and a rotation
/// no turn at all: the rest is the whole cube going round.
pub fn face_turns(cube: &Stickers, steps: &[Step]) -> Vec<Turn> {
    let mut cube = cube.clone();
    let mut turns = Vec::new();
    for &step in steps {
        let across = step.face.opposite();
        match step.layers {
            Layers::Face => turns.push((cube.centre(step.face), step.quarters)),
            Layers::Wide => turns.push((cube.centre(across), step.quarters)),
            Layers::Slice => turns.extend([(cube.centre(across), step.quarters), (cube.centre(step.face), (4 - step.quarters) % 4)]),
            Layers::Whole => {}
        }
        cube.apply(step);
    }
    turns
}

/// The algorithm that turns named by colour come to for `case`, on a cube
/// whose cross is `cross`. Other pairs marked in `keep` (counted as the
/// sides around the cross are) have to be left as they were; a pair's own
/// slot always is, and for the last layer all four are.
///
/// `None` if they do not deal with the case, seen from any side.
pub fn of_turns(case: Case, cross: Face, turns: &[Turn], keep: [bool; 4]) -> Option<String> {
    let ring = solution::ring(cross);
    let (set, example) = (case.set(), case.example());
    // The case is the same from four sides, and so each turn has four
    // names. The names that solve the picture are the ones meant; where
    // the case looks the same from more sides than one, the first in order.
    (0..4)
        .flat_map(|round| {
            let face = |colour: Face| match ring.iter().position(|&side| side == colour) {
                Some(side) => SIDES[(side + round) % 4],
                None if colour == cross => Face::D,
                None => Face::U,
            };
            let named: Vec<Turn> = turns.iter().map(|&(colour, quarters)| (face(colour), quarters)).collect();
            let keep: [bool; 4] = std::array::from_fn(|slot| slot == 0 || set != Set::F2l || keep[(slot + 4 - round) % 4]);
            let mut tidy = tidied(&named);
            strip(&mut tidy, true);
            if set != Set::F2l {
                strip(&mut tidy, false);
                return solves(&example, case, &tidy, keep).then(|| text(&tidy)).into_iter().collect::<Vec<_>>();
            }
            // A pair: the top turned as far as it takes from the picture.
            (0..4)
                .filter_map(|top| {
                    let whole = tidied(&[(Face::U, top)].into_iter().chain(tidy.iter().copied()).collect::<Vec<_>>());
                    solves(&example, case, &whole, keep).then(|| text(&whole))
                })
                .collect()
        })
        .min()
}

/// The steps that something written out is, grouped with brackets or not.
fn read(written: &str) -> Result<Vec<Step>, Mistake> {
    let steps: Vec<Step> = written
        .split_whitespace()
        .map(|word| (word, word.trim_matches(|letter| "()[],".contains(letter))))
        .filter(|(_, step)| !step.is_empty())
        .map(|(word, step)| Step::parse(step).ok_or_else(|| Mistake::NotAStep(word.to_owned())))
        .collect::<Result<_, _>>()?;
    if steps.is_empty() { Err(Mistake::Empty) } else { Ok(steps) }
}

/// The algorithm that something written out is for `case`.
pub fn of_text(case: Case, written: &str) -> Result<String, Mistake> {
    // Written for a cube with the last layer on top: the cross is down.
    let turns = face_turns(&Stickers::solved(), &read(written)?);
    of_turns(case, Face::D, &turns, [case.set() != Set::F2l; 4]).ok_or(Mistake::DoesNotSolve)
}

/// The pairs that something written out has to leave home, or bring home,
/// on a cube that has its case on it. For the last layer that is all four.
/// For a pair it is that pair alone, the one that is not home yet: there
/// are ways of putting a pair in that go through another slot, for when
/// that slot is still empty.
fn kept_by_writing(case: Case, cube: &Stickers) -> [bool; 4] {
    std::array::from_fn(|slot| case.set() != Set::F2l || !cases::built(cube, Face::D, std::array::from_fn(|other| other == slot)))
}

/// The side of its picture that something written out solves `case` from:
/// how far the picture has to be turned for it, as [`Case::example_from`]
/// counts. `None` if it does not solve the case from any.
pub fn seen_from(case: Case, written: &str) -> Option<u8> {
    let steps = read(written).ok()?;
    (0..4).find(|&quarters| {
        let mut cube = case.example_from(quarters);
        let keep = kept_by_writing(case, &cube);
        steps.iter().for_each(|&step| cube.apply(step));
        dealt_with(cube, case, keep)
    })
}

/// Something written out for `case`, written again as it is made on the
/// case's picture: the same layers turned, under the names they have with
/// the cube turned round to how the picture has it. For a pair, that is
/// with its slot at front right. `None` if it does not solve the case.
pub fn on_picture(case: Case, written: &str) -> Option<String> {
    let steps = read(written).ok()?;
    (0..4).find_map(|quarters| {
        let round = Step::new(Layers::Whole, Face::U, quarters, Duration::ZERO);
        let turned: Vec<Step> = steps.iter().map(|step| step.seen_after(round)).collect();
        let mut cube = case.example();
        let keep = kept_by_writing(case, &cube);
        turned.iter().for_each(|&step| cube.apply(step));
        dealt_with(cube, case, keep).then(|| solution::notation(&turned))
    })
}

/// Turns that bring up what something written out solves: made on a solved
/// cube held the way the algorithm starts from, they leave it held the
/// same way with the case on it, ready for the algorithm to be tried.
///
/// They are the turns of single faces that undo the algorithm, which leave
/// the cube as it is held whatever rotations and wide turns the algorithm
/// is made with. Unless undoing it step by step as it is written does
/// that too and is shorter, as it is for one made of slices.
pub fn setup(written: &str) -> Option<String> {
    let steps = read(written).ok()?;
    // On a solved cube held straight, each colour is the side it is on.
    let undone: Vec<Turn> = face_turns(&Stickers::solved(), &steps).into_iter().rev().map(|(face, quarters)| (face, (4 - quarters) % 4)).collect();
    let plain = tidied(&undone);
    let mut cube = Stickers::solved();
    steps.iter().for_each(|&step| cube.apply(step));
    if cube.centres() == Stickers::solved().centres() && steps.len() < plain.len() {
        return Some(solution::notation(&steps.iter().rev().map(|step| step.inverse()).collect::<Vec<_>>()));
    }
    Some(text(&plain))
}

/// How far something written out is from plain turns of single faces: how
/// many of its steps are wide turns, slices or rotations. Read off a cube,
/// those are as often as not a face turned while the cube was being tipped.
pub fn roundabout(written: &str) -> usize {
    written.split_whitespace().filter(|word| !Step::parse(word).is_some_and(Step::is_plain)).count()
}

/// How steps made on `cube` for a case read as an algorithm, written for
/// a cube held with the cross down. What is no part of an algorithm is
/// left off: before it begins, turns of the top and of the whole cube;
/// after it ends, rotations, and for the last layer the turns of the top
/// that finish it. If the cube was tipped over when it began, it begins
/// with the rotation that tips it so. `turns` is the algorithm they come
/// to, which for a pair says how the top is turned to begin with.
pub fn written(cube: &Stickers, steps: &[Step], case: Case, cross: Face, turns: &str) -> String {
    let (top, of_pair) = (cross.opposite(), case.set() == Set::F2l);
    let mut cube = cube.clone();
    // Before the first turn of a side, everything goes round the same
    // way: of all that only how far the bottom was turned matters.
    let mut down = 0;
    // The cube as it was when the first turn of a side was made, and from
    // then on each step with whether it can be left off the end.
    let mut began: Option<Stickers> = None;
    let mut kept: Vec<(Step, bool)> = Vec::new();
    for &step in steps {
        let rotation = step.layers == Layers::Whole;
        // A wide turn of the bottom is one of the top, with the cube turned under it.
        let turned = face_turns(&cube, &[step]);
        let of_top = !rotation && turned.iter().all(|&(colour, _)| colour == top);
        let of_bottom = !rotation && turned.iter().all(|&(colour, _)| colour == cross);
        if began.is_none() && of_bottom {
            down = (down + turned[0].1) % 4;
        } else if began.is_none() && !rotation && !of_top {
            began = Some(cube.clone());
        }
        if began.is_some() {
            kept.push((step, rotation || (of_top && !of_pair)));
        }
        cube.apply(step);
    }
    let Some(began) = began else {
        return String::new();
    };
    while kept.pop_if(|&mut (_, left_off)| left_off).is_some() {}

    let whole = |about: Face, quarters: u8| Step::new(Layers::Whole, about, quarters, Duration::ZERO);
    let face = |face: Face, quarters: u8| (quarters > 0).then(|| Step::new(Layers::Face, face, quarters, Duration::ZERO));
    // What takes the cross from underneath to where it was by then.
    let tipped = match began.side_of(cross) {
        Face::D => None,
        Face::F => Some(whole(Face::R, 1)),
        Face::B => Some(whole(Face::R, 3)),
        Face::U => Some(whole(Face::R, 2)),
        Face::L => Some(whole(Face::F, 1)),
        Face::R => Some(whole(Face::F, 3)),
    };
    let lead = match (of_pair, turns.split_whitespace().next()) {
        (true, Some("U")) => 1,
        (true, Some("U2")) => 2,
        (true, Some("U'")) => 3,
        _ => 0,
    };
    let before = face(Face::U, lead).into_iter().chain(face(Face::D, down)).chain(tipped);
    solution::notation(&before.chain(kept.into_iter().map(|(step, _)| step)).collect::<Vec<_>>())
}

/// The sides around a cross that is down, in the order they are counted in.
const SIDES: [Face; 4] = [Face::F, Face::R, Face::B, Face::L];

/// The same turns with nothing in them that undoes itself: turns of one
/// face run together, and those of two faces across from each other, which
/// come to the same in either order, put in one order.
fn tidied(turns: &[Turn]) -> Vec<Turn> {
    // Runs of turns about one axis: the face that x, y or z follows, how
    // far it is turned in all, and how far the face across from it is.
    let mut runs: Vec<(Face, u8, u8)> = Vec::new();
    for &(face, quarters) in turns {
        let first = if matches!(face, Face::U | Face::R | Face::F) { face } else { face.opposite() };
        if runs.last().is_none_or(|run| run.0 != first) {
            runs.push((first, 0, 0));
        }
        let run = runs.last_mut().expect("just made sure of one");
        if face == first {
            run.1 = (run.1 + quarters) % 4;
        } else {
            run.2 = (run.2 + quarters) % 4;
        }
        if (run.1, run.2) == (0, 0) {
            // Nothing left of it, and what follows may run on from what came before.
            runs.pop();
        }
    }
    runs.into_iter().flat_map(|(face, near, far)| [(face, near), (face.opposite(), far)]).filter(|turn| turn.1 != 0).collect()
}

/// Takes the turn of the top off the beginning, or off the end.
fn strip(turns: &mut Vec<Turn>, beginning: bool) {
    // With a turn of the bottom beside it, the top's comes first of the two.
    let at = if beginning { Some(0) } else { turns.len().checked_sub(1).map(|last| if turns[last].0 == Face::D { last.saturating_sub(1) } else { last }) };
    if let Some(at) = at.filter(|&at| turns.get(at).is_some_and(|turn| turn.0 == Face::U)) {
        turns.remove(at);
    }
}

fn text(turns: &[Turn]) -> String {
    turns.iter().map(|&(face, quarters)| format!("{}{}", face.letter(), ["", "", "2", "'"][quarters as usize % 4])).collect::<Vec<_>>().join(" ")
}

/// Whether these turns, made on the case's picture, deal with the case and
/// leave the cross and the pairs marked in `keep` as they were.
fn solves(example: &Stickers, case: Case, turns: &[Turn], keep: [bool; 4]) -> bool {
    let mut cube = example.clone();
    turns.iter().for_each(|&(face, quarters)| cube.apply(Step::new(Layers::Face, face, quarters, Duration::ZERO)));
    dealt_with(cube, case, keep)
}

/// Whether a cube that had `case` on it, the cross being the colour that
/// starts underneath, has it no longer, with the cross whole and the pairs
/// marked in `keep` home.
fn dealt_with(mut cube: Stickers, case: Case, keep: [bool; 4]) -> bool {
    cases::built(&cube, Face::D, keep)
        && match case.set() {
            Set::F2l => true,
            Set::Oll => cases::oriented(&cube, Face::D),
            // Done but for a turn of the top.
            Set::Pll => (0..4).any(|_| {
                cube.apply(Step::new(Layers::Face, cube.side_of(Face::U), 1, Duration::ZERO));
                cube.is_solved()
            }),
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cases::Pll;
    use crate::solution::parse;

    /// The algorithm that these steps come to for the case they solve,
    /// made on a cube that `before` was done to first.
    fn seen(case: Case, before: &str, steps: &str) -> Option<String> {
        let steps = parse(steps).unwrap();
        let mut cube = Stickers::solved();
        parse(before).unwrap().into_iter().for_each(|step| cube.apply(step));
        steps.iter().rev().for_each(|step| cube.apply(step.inverse()));
        let cross = cube.centre(Face::D);
        of_turns(case, cross, &face_turns(&cube, &steps), [true; 4])
    }

    #[test]
    fn every_step_comes_to_turns_of_faces_and_a_rotation() {
        for layers in [Layers::Face, Layers::Wide, Layers::Slice, Layers::Whole] {
            for face in Face::ALL {
                for quarters in 1..4 {
                    let step = Step::new(layers, face, quarters, Duration::ZERO);
                    let mut start = Stickers::solved();
                    parse("R U2 F' D L B2 x y'").unwrap().into_iter().for_each(|step| start.apply(step));
                    let (mut whole, mut apart) = (start.clone(), start.clone());
                    whole.apply(step);
                    for (colour, quarters) in face_turns(&start, &[step]) {
                        apart.apply(Step::new(Layers::Face, start.side_of(colour), quarters, Duration::ZERO));
                    }
                    if layers != Layers::Face {
                        apart.apply(Step::new(Layers::Whole, face, quarters, Duration::ZERO));
                    }
                    assert_eq!(whole, apart, "{step}");
                }
            }
        }
    }

    #[test]
    fn turns_that_undo_each_other_are_left_out() {
        let tidy = |written: &str| text(&tidied(&face_turns(&Stickers::solved(), &parse(written).unwrap())));
        assert_eq!(tidy("R R U U' F2 F"), "R2 F'");
        // Faces across from each other in one order, whichever came first.
        assert_eq!(tidy("L R U D' B F"), "R L U D' F B");
        assert_eq!(tidy("R L R' U"), "L U");
        // What is left may then run on: R (L L') R is R2.
        assert_eq!(tidy("R U U' R"), "R2");
        assert_eq!(tidy("R L U D D' U' L' R'"), "");
        // A slice is the two faces beside it; a wide turn the one across.
        assert_eq!(tidy("M"), "R L'");
        assert_eq!(tidy("r"), "L");
        assert_eq!(tidy("r U r'"), "L F L'");
    }

    #[test]
    fn the_same_thing_done_is_the_same_algorithm_however_it_was_held() {
        const SUNE: &str = "R U R' U R U2 R'";
        let sune = seen(Case::Oll(27), "", SUNE).unwrap();
        // From the picture's own side it reads as it is written.
        assert_eq!(of_text(Case::Oll(27), SUNE).unwrap(), sune);
        for (before, steps) in [
            ("U", SUNE),
            ("", "U2 R U R' U R U2 R'"),
            ("y", "U' U2 R U R' U R U2 R'"),
            ("x2 y'", SUNE),
            // The cube tipped back for the last turns, and forward again.
            ("", "R U R' U l F2 l'"),
            ("", "y R U R' U R U2 R' y'"),
            // The same turns from the other side of the cube.
            ("", "y2 L U L' U L U2 L'"),
        ] {
            assert_eq!(seen(Case::Oll(27), before, steps), Some(sune.clone()), "{steps} after {before}");
        }
        // Another way of solving the same case is another algorithm.
        let other = seen(Case::Oll(27), "", "L' U2 L U L' U L").unwrap();
        assert_ne!(other, sune);
        assert_eq!(of_text(Case::Oll(27), "y' R' U2 R U R' U R"), Ok(other));
    }

    #[test]
    fn an_algorithm_reads_as_written_from_the_side_its_case_is_drawn_from() {
        assert_eq!(of_text(Case::Pll(Pll::T), "R U R' U' R' F R2 U' R' U' R U R' F'").unwrap(), "R U R' U' R' F R2 U' R' U' R U R' F'");
        assert_eq!(of_text(Case::F2l(1), "U R U' R'").unwrap(), "U R U' R'");
        assert_eq!(of_text(Case::F2l(4), "(R U R')").unwrap(), "R U R'");
        // With rotations and wide turns it is the turns of faces they come to.
        let a_perm = of_text(Case::Pll(Pll::Aa), "x R' U R' D2 R U' R' D2 R2 x'").unwrap();
        assert_eq!(a_perm, "R' F R' B2 R F' R' B2 R2");
        assert_eq!(of_text(Case::Pll(Pll::Aa), "R' F R' B2 R F' R' B2 R2"), Ok(a_perm.clone()));
        assert_eq!(of_text(Case::Pll(Pll::Aa), "l' U R' D2 R U' R' D2 R2"), Ok(a_perm));
    }

    #[test]
    fn turning_the_top_first_or_last_is_no_part_of_a_last_layer_algorithm() {
        let t_perm = of_text(Case::Pll(Pll::T), "R U R' U' R' F R2 U' R' U' R U R' F'").unwrap();
        for written in ["U R U R' U' R' F R2 U' R' U' R U R' F' U2", "U2 R U R' U' R' F R2 U' R' U' R U R' F'", "y U' R U R' U' R' F R2 U' R' U' R U R' F' U"] {
            assert_eq!(of_text(Case::Pll(Pll::T), written), Ok(t_perm.clone()), "{written}");
        }
        // But a turn of the top in the middle is.
        assert_eq!(of_text(Case::Pll(Pll::T), "R U R' U' R' F R2 U R' U' R U R' F'"), Err(Mistake::DoesNotSolve));
    }

    #[test]
    fn for_a_pair_the_top_is_turned_from_where_the_picture_has_it() {
        // The pair of the first case lies a turn of the top from going in.
        let first = of_text(Case::F2l(1), "U R U' R'").unwrap();
        assert_eq!(first, "U R U' R'");
        // Met further round the top, it is the same algorithm begun elsewhere.
        for (before, steps) in [("", "U R U' R'"), ("U", "U R U' R'"), ("y U2", "U R U' R'")] {
            assert_eq!(seen(Case::F2l(1), before, steps), Some(first.clone()), "{steps} after {before}");
        }
        let mut cube = Stickers::from(&crate::state::CubeState::SOLVED);
        parse("R U R' U' U'").unwrap().into_iter().for_each(|step| cube.apply(step));
        let steps = parse("U2 R U' R'").unwrap();
        assert_eq!(of_turns(Case::F2l(1), Face::D, &face_turns(&cube, &steps), [true; 4]), Some(first.clone()));
        // In another slot, with the cube held as it was, it is still that.
        assert_eq!(seen(Case::F2l(1), "", "U L U' L'"), Some(first.clone()));
        assert_eq!(seen(Case::F2l(1), "", "d R U' R'"), Some(first.clone()));

        // Leaving another pair out, it is an algorithm only if that pair need not be kept.
        let turns = face_turns(&Stickers::solved(), &parse("U R U' R' L U L'").unwrap());
        assert_eq!(of_turns(Case::F2l(1), Face::D, &turns, [true; 4]), None);
        // Slots are counted front-right, right-back, back-left, left-front.
        let breaking = of_turns(Case::F2l(1), Face::D, &turns, [true, true, false, true]);
        assert_eq!(breaking.as_deref(), Some("U R U' R' L U L'"));
        // The same from the next side round: into right-back, out of left-front.
        let turns = face_turns(&Stickers::solved(), &parse("U B U' B' F U F'").unwrap());
        assert_eq!(of_turns(Case::F2l(1), Face::D, &turns, [true; 4]), None);
        assert_eq!(of_turns(Case::F2l(1), Face::D, &turns, [true, true, false, true]), None);
        assert_eq!(of_turns(Case::F2l(1), Face::D, &turns, [true, true, true, false]), breaking);
    }

    #[test]
    fn what_is_typed_wrong_is_said_to_be() {
        assert_eq!(of_text(Case::Oll(27), "R U R' Q"), Err(Mistake::NotAStep("Q".to_owned())));
        assert_eq!(of_text(Case::Oll(27), "   "), Err(Mistake::Empty));
        assert_eq!(of_text(Case::Oll(27), "R U R' U'"), Err(Mistake::DoesNotSolve));
        assert_eq!(of_text(Case::Oll(26), "R U R' U R U2 R'"), Err(Mistake::DoesNotSolve));
        assert!(Mistake::DoesNotSolve.to_string().contains("does not solve"));
    }

    #[test]
    fn what_was_made_is_written_without_what_came_before_and_after() {
        let made = |case: Case, steps: &str| {
            let steps = parse(steps).unwrap();
            let mut cube = Stickers::solved();
            steps.iter().rev().for_each(|step| cube.apply(step.inverse()));
            let turns = of_turns(case, Face::D, &face_turns(&cube, &steps), [true; 4]).unwrap_or_else(|| panic!("{case}: {}", solution::notation(&steps)));
            written(&cube, &steps, case, Face::D, &turns)
        };
        assert_eq!(made(Case::Oll(27), "y U2 U' R U R' U R U2 R'"), "R U R' U R U2 R'");
        // As it was held: tipped back for the end and forward again after.
        assert_eq!(made(Case::Oll(27), "U R U R' U l F2 R' x"), "R U R' U l F2 R'");
        assert_eq!(made(Case::Pll(Pll::T), "U' y R U R' U' R' F R2 U' R' U' R U R' F' U2 y'"), "R U R' U' R' F R2 U' R' U' R U R' F'");
        // Tipping the cube over to begin is part of it, and stays.
        assert_eq!(made(Case::Pll(Pll::Aa), "y U x R' U R' D2 R U' R' D2 R2 x' U"), "x R' U R' D2 R U' R' D2 R2");
        assert_eq!(of_text(Case::Pll(Pll::Aa), "x R' U R' D2 R U' R' D2 R2"), of_text(Case::Pll(Pll::Aa), "l' U R' D2 R U' R' D2 R2"));
        // The top turned to finish an orientation is left off as well.
        assert_eq!(made(Case::Oll(27), "R U R' U R U2 R' U'"), "R U R' U R U2 R'");
        // A pair begins with the top turned from where its picture has it.
        assert_eq!(made(Case::F2l(1), "U2 U' R U' R'"), "U R U' R'");
        assert_eq!(made(Case::F2l(4), "y U' U R U R'"), "R U R'");

        // A wide turn of the bottom turns the top, and is left off like
        // one; a turn of the bottom itself stays, wherever among them it came.
        assert_eq!(made(Case::F2l(1), "d' U2 R U' R'"), "U R U' R'");
        assert_eq!(made(Case::F2l(1), "U' d y' R U' R' y"), "U R U' R'");
        // (Under another slot, which is left with something else in it.)
        let under = written(&Stickers::solved(), &parse("y D U d R U' R' u'").unwrap(), Case::F2l(25), Face::D, "U D R U' R' D'");
        assert_eq!(under, "U D R U' R' u'");
        assert_eq!(of_text(Case::F2l(25), &under), of_text(Case::F2l(25), "U D R U' R' D'"));

        // Begun on a cube left tipped over by what came before, it is
        // written as from a cube held straight: here the cube is tipped
        // back, set straight, and the algorithm made after that.
        let steps = parse("x R U R' U R U2 R'").unwrap();
        let mut cube = Stickers::solved();
        steps.iter().rev().for_each(|step| cube.apply(step.inverse()));
        assert_eq!(written(&cube, &steps, Case::Oll(27), Face::D, ""), "R U R' U R U2 R'");
        // And made while it was still tipped, as tipped to begin with.
        let tipped = written(&cube, &parse("R F R' F R F2 R'").unwrap(), Case::Oll(27), Face::D, "");
        assert_eq!(tipped, "x' R F R' F R F2 R'");
        assert_eq!(of_text(Case::Oll(27), &tipped), of_text(Case::Oll(27), "R U R' U R U2 R'"));
    }

    #[test]
    fn a_case_is_brought_up_by_undoing_what_solves_it() {
        assert_eq!(setup("R U R' U R U2 R'").as_deref(), Some("R U2 R' U' R U' R'"));
        assert_eq!(setup("(U R U' R')").as_deref(), Some("R U R' U'"));
        // By turns of faces alone, whatever it is made with: the cube stays as it is held.
        assert_eq!(setup("x R' U R' D2 R U' R' D2 R2").as_deref(), Some("R2 B2 R F R' B2 R F' R"));
        assert_eq!(setup("R U R' U l F2 R'").as_deref(), Some("R U2 R' U' R U' R'"));
        assert_eq!(setup("R U2 R' U' l F' l'").as_deref(), Some("R U R' U R U2 R'"));
        // But slices are undone as slices, which is shorter.
        assert_eq!(setup("M2 U M2 U2 M2 U M2").as_deref(), Some("M2 U' M2 U2 M2 U' M2"));
        assert_eq!(setup("M2 U M U2 M' U M2").as_deref(), Some("M2 U' M U2 M' U' M2"));
        assert_eq!((setup("R U Q"), setup("")), (None, None));

        // Made on a solved cube, they leave it held as it was with the
        // case on it, from the side the algorithm solves it from.
        type Named = fn(&Stickers) -> Option<Case>;
        let cases: [(&str, Named, Case); 8] = [
            ("R U R' U R U2 R'", |cube| cases::oll(cube, Face::D), Case::Oll(27)),
            ("R U R' U l F2 R'", |cube| cases::oll(cube, Face::D), Case::Oll(27)),
            ("y' r U R' U' r' F R F'", |cube| cases::oll(cube, Face::D), Case::Oll(of_oll("r U R' U' r' F R F'"))),
            ("R U R' U' R' F R2 U' R' U' R U R' F'", |cube| cases::pll(cube, Face::D), Case::Pll(Pll::T)),
            ("x R' U R' D2 R U' R' D2 R2", |cube| cases::pll(cube, Face::D), Case::Pll(Pll::Aa)),
            ("M2 U M2 U2 M2 U M2", |cube| cases::pll(cube, Face::D), Case::Pll(Pll::H)),
            ("U R U' R'", |cube| cases::f2l(cube, Face::D, 0), Case::F2l(1)),
            ("U F' U2 F d' F U F'", |cube| cases::f2l(cube, Face::D, 0), Case::F2l(12)),
        ];
        for (written, named, case) in cases {
            let mut cube = Stickers::solved();
            parse(&setup(written).unwrap()).unwrap().into_iter().for_each(|step| cube.apply(step));
            assert_eq!(cube.centres(), Stickers::solved().centres(), "{written}");
            assert_eq!(named(&cube), Some(case), "{written}");
            parse(written).unwrap().into_iter().for_each(|step| cube.apply(step));
            assert!(dealt_with(cube, case, [true; 4]), "{written}");
        }
    }

    /// Which orientation something written out solves.
    fn of_oll(written: &str) -> u8 {
        (1..=57).find(|&number| of_text(Case::Oll(number), written).is_ok()).expect("it solves one of them")
    }

    #[test]
    fn what_is_written_solves_its_case_from_one_side_of_the_picture() {
        for case in Set::ALL.into_iter().flat_map(Set::cases) {
            // The four sides are told apart: each is the picture turned once more.
            let sides: Vec<Stickers> = (0..4).map(|quarters| case.example_from(quarters)).collect();
            assert_eq!(sides[0], case.example(), "{case}");
            assert!(sides.iter().all(|side| side.centres() == Stickers::solved().centres()), "{case}");
        }
        const SUNE: &str = "R U R' U R U2 R'";
        let from = seen_from(Case::Oll(27), SUNE).expect("it solves the case");
        // From the next side round, it is the same with the cube turned first.
        assert_eq!(seen_from(Case::Oll(27), &format!("y {SUNE}")), Some((from + 3) % 4));
        assert_eq!(seen_from(Case::Oll(27), &format!("y' {SUNE}")), Some((from + 1) % 4));
        assert_eq!(seen_from(Case::Oll(27), "(R U R' U) (R U2 R') U2"), Some(from));
        assert_eq!(seen_from(Case::Oll(26), SUNE), None);
        assert_eq!(seen_from(Case::Oll(27), "R U R' Q"), None);
        // The usual way of solving a permutation is from the side it is drawn from.
        assert_eq!(seen_from(Case::Pll(Pll::T), "R U R' U' R' F R2 U' R' U' R U R' F'"), Some(0));
        // A pair is drawn with its slot at front right, which the cube turned once brings to front left.
        assert_eq!(seen_from(Case::F2l(1), "U R U' R'"), Some(0));
        assert_eq!(seen_from(Case::F2l(1), "y' U R U' R'"), Some(1));
        assert_eq!(seen_from(Case::F2l(1), "U F U' F'"), Some(1));
        assert_eq!(seen_from(Case::F2l(1), "U L U' L'"), Some(2));

        // Written again for the picture, it solves the case from there:
        // the same turns, named as they are with the slot at front right.
        assert_eq!(on_picture(Case::F2l(1), "U L U' L'").as_deref(), Some("U R U' R'"));
        // Turned first, it goes in at the back right of the picture.
        assert_eq!(on_picture(Case::F2l(1), "y' U R U' R'").as_deref(), Some("y' U B U' B'"));
        assert_eq!(on_picture(Case::F2l(3), "L' U' L").as_deref(), Some("F' U' F"));
        assert_eq!(on_picture(Case::F2l(4), "L U r'").as_deref(), Some("R U l'"));
        assert_eq!(on_picture(Case::F2l(1), "U R U' R'").as_deref(), Some("U R U' R'"));
        assert_eq!(on_picture(Case::F2l(1), "R U R'"), None);
        for (case, written) in [(Case::Oll(27), SUNE), (Case::Oll(27), "y2 L U L' U L U2 L'"), (Case::Pll(Pll::Aa), "x R' U R' D2 R U' R' D2 R2"), (Case::Pll(Pll::H), "M2 U M2 U2 M2 U M2"), (Case::F2l(1), "d R U' R'"), (Case::F2l(12), "U L' U2 L d' L U L'")] {
            let shown = on_picture(case, written).unwrap();
            assert_eq!((seen_from(case, &shown), of_text(case, &shown)), (Some(0), of_text(case, written)), "{written} as {shown}");
        }

        // A pair may go in through another slot, which is then not as it was.
        let through = "U2 R U R' U' F U' F'";
        assert_eq!(seen_from(Case::F2l(5), through), Some(1));
        assert_eq!(of_text(Case::F2l(5), through).as_deref(), Ok("U2 B U B' U' R U' R'"));
        // But what is written for the last layer has to leave them all alone.
        assert_eq!(of_text(Case::Oll(27), "R U R' U R U2 R' L U L'"), Err(Mistake::DoesNotSolve));

        assert_eq!([SUNE, "R U R' U l F2 R'", "M2 U M2 x", "L U r'"].map(roundabout), [0, 1, 3, 1]);
    }
}
