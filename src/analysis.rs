//! Breaking a solve down into the stages of the method it was solved by.
//!
//! The solution is replayed on a cube of stickers and each stage is found
//! from what the cube looked like along the way, never from which turns were
//! made: the cross is done when four edges around one centre are home, a
//! pair when its corner and edge are, and so on. That makes the reading
//! indifferent to how the cube was held, which colour was started on, and
//! what was used to get there.
//!
//! A stage ends with the turn that completed it, and the next begins at
//! once: the time spent looking for what to do next belongs to the stage it
//! was spent on.
//!
//! The method is [`Method::Unknown`] unless the solve reads convincingly as
//! one that is known. So far that is CFOP alone.

use std::cmp::Reverse;
use std::time::Duration;

use crate::algorithm::Algorithm;
use crate::cases::{self, Case, Set};
use crate::moves::Face;
use crate::penalty::Problem;
use crate::session::{LATE_ARRIVAL, Solve};
use crate::solution::{self, Step};
use crate::stickers::{Place, Stickers, normal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Unknown,
    /// Cross, first two layers, orienting the last layer, permuting it.
    Cfop,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::Unknown => "Unknown",
            Method::Cfop => "CFOP",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    pub method: Method,
    /// What there is to say next to the method's name: the colour of the
    /// cross, or why the method is unknown.
    pub note: String,
    /// The stages, in order, covering the solve from start to stop.
    pub phases: Vec<Phase>,
}

/// Which way of reading solves this is. Raised whenever a solve may read
/// differently than it did, so that what is kept of earlier readings is
/// made again.
pub const READING: i64 = 2;

/// One time a stage whose cases have names came up in a solve and was dealt
/// with: what is kept of a solve for looking things up by case.
#[derive(Clone, Debug, PartialEq)]
pub struct Met {
    pub set: Set,
    /// `None` if there was nothing to do: a skip.
    pub case: Option<Case>,
    pub how: How,
    /// Since the start of the solve.
    pub start: Duration,
    pub time: Duration,
    pub turns: usize,
    /// As written in the solution.
    pub moves: String,
    /// What was done about the case, where that can be told: not for a
    /// skip, nor for a case dealt with in two looks.
    pub algorithm: Option<Algorithm>,
}

/// How a case was dealt with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// In one go.
    OneLook,
    /// In two looks. The second has a [`Met`] of its own, after this one.
    TwoLooks,
    /// It was what the first of two looks left.
    SecondLook,
}

impl Analysis {
    /// Every time a case was met and dealt with, in the order it happened.
    /// A pair that had no name is left out, and so is a stage the timer was
    /// stopped during.
    pub fn met(&self) -> Vec<Met> {
        let of = |set: Set, stage: &Phase, how: How| Met {
            set,
            case: stage.case,
            how,
            start: stage.start,
            time: stage.time(),
            turns: stage.turns(),
            moves: solution::notation(&stage.steps),
            algorithm: stage.algorithm.clone(),
        };
        let dealt_with = |stage: &&Phase| stage.status == Status::Done && stage.case.is_some();
        let mut met = Vec::new();
        for stage in &self.phases {
            match Set::named(&stage.name) {
                Some(Set::F2l) => met.extend(stage.parts.iter().filter(dealt_with).map(|pair| of(Set::F2l, pair, How::OneLook))),
                Some(set) if stage.status == Status::Skipped => met.push(of(set, stage, How::OneLook)),
                Some(set) if dealt_with(&stage) => {
                    let seconds: Vec<&Phase> = stage.parts.iter().filter(dealt_with).collect();
                    met.push(of(set, stage, if stage.parts.is_empty() { How::OneLook } else { How::TwoLooks }));
                    met.extend(seconds.into_iter().map(|second| of(set, second, How::SecondLook)));
                }
                _ => {}
            }
        }
        met
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Done,
    /// Nothing had to be done: it was already so when its turn came.
    Skipped,
    /// The timer was stopped during it.
    Unfinished,
}

/// One stage of a solve, or one part of a stage.
#[derive(Clone, Debug, PartialEq)]
pub struct Phase {
    pub name: String,
    /// Which one, where there are several alike: a pair's colours.
    pub detail: Option<String>,
    /// The case it had to deal with, if it is a stage whose cases have names
    /// and this was one of them.
    pub case: Option<Case>,
    /// What was done about that case, if this stage is all of it: the
    /// first of two looks is at one case and the second at another.
    pub algorithm: Option<Algorithm>,
    pub status: Status,
    /// Since the start of the solve.
    pub start: Duration,
    pub end: Duration,
    /// Where in the solution its steps begin.
    pub first: usize,
    /// Every step made during it, its parts' included.
    pub steps: Vec<Step>,
    /// The smaller stages it was done in, if it can be told apart into any.
    pub parts: Vec<Phase>,
}

impl Phase {
    pub fn time(&self) -> Duration {
        self.end.saturating_sub(self.start)
    }

    /// How many turns it took. Rotations of the whole cube are not turns.
    pub fn turns(&self) -> usize {
        solution::turns(&self.steps)
    }

    /// Turns a second, over the whole of it: the looking as well as the turning.
    pub fn tps(&self) -> Option<f32> {
        tps(self.turns(), self.time())
    }
}

/// Turns a second. `None` where there is nothing to go by: no turns, or no time.
pub fn tps(turns: usize, time: Duration) -> Option<f32> {
    (turns > 0 && !time.is_zero()).then_some(turns as f32 / time.as_secs_f32())
}

/// The name of the colour that starts on `face`: white on top, green in front.
pub fn colour_name(face: Face) -> &'static str {
    match face {
        Face::U => "white",
        Face::R => "red",
        Face::F => "green",
        Face::D => "yellow",
        Face::L => "orange",
        Face::B => "blue",
    }
}

/// Reads a solve. Never fails: what cannot be read is [`Method::Unknown`],
/// with the reason.
pub fn analyse(solve: &Solve) -> Analysis {
    match start(solve) {
        Ok(start) => read(&start, &solve.solution, solve.time),
        Err(why) => unknown(why),
    }
}

/// Reads a solution made on a cube that looked like `start` when the timer
/// started and was stopped at `time`.
pub fn read(start: &Stickers, steps: &[Step], time: Duration) -> Analysis {
    let line = Timeline::new(start, steps, time);
    match cfop(&line) {
        Ok((cross, phases)) => Analysis { method: Method::Cfop, note: format!("{} cross", colour_name(cross)), phases },
        Err(why) => unknown(why),
    }
}

fn unknown(why: &str) -> Analysis {
    Analysis { method: Method::Unknown, note: why.to_owned(), phases: Vec::new() }
}

/// How the cube looked when the timer started, before the rotations the
/// solution opens with: as scrambled. Or why that cannot be told.
pub fn start(solve: &Solve) -> Result<Stickers, &'static str> {
    if solve.solution.is_empty() {
        return Err("No moves were recorded.");
    }
    if solve.lost_moves {
        return Err("Some moves were lost on the way from the cube.");
    }
    let has = |wanted: fn(&Problem) -> bool| solve.problems.iter().any(wanted);
    let ended_solved = !has(|problem| matches!(problem, Problem::StoppedEarly { .. }));
    let as_scrambled = !has(|problem| matches!(problem, Problem::TurnedBeforeStart | Problem::NotScrambled));
    let after = |mut cube: Stickers| {
        solve.solution.iter().for_each(|&step| cube.apply(step));
        cube
    };

    if let Some(scramble) = solve.scramble.as_ref().filter(|_| as_scrambled) {
        let start = Stickers::from(&scramble.state());
        // If the cube is known to have ended solved, the scramble has to
        // agree. It will not if the cube was connected partway through.
        if !ended_solved || after(start.clone()).is_solved() {
            return Ok(start);
        }
    }
    if ended_solved {
        // Backwards from the solved cube. Which way up that was is told by
        // the centres, which go where the steps take them from any start.
        let mut cube = Stickers::solved_showing(after(Stickers::solved()).centres());
        solve.solution.iter().rev().for_each(|step| cube.apply(step.inverse()));
        return Ok(cube);
    }
    Err("The cube was neither as scrambled at the start nor solved at the stop, so how it stood is not known.")
}

/// A solution laid out step by step: what the cube looked like after each,
/// and when.
struct Timeline<'a> {
    steps: &'a [Step],
    /// `states[n]` is the cube after `n` steps.
    states: Vec<Stickers>,
    /// `ends[n]` is when the first `n` steps were done with.
    ends: Vec<Duration>,
    time: Duration,
}

impl<'a> Timeline<'a> {
    fn new(start: &Stickers, steps: &'a [Step], time: Duration) -> Self {
        let mut states = vec![start.clone()];
        let mut ends = vec![Duration::ZERO];
        for &step in steps {
            let mut cube = states.last().unwrap().clone();
            cube.apply(step);
            states.push(cube);
            // A turn reported just after the stop was made just before it.
            ends.push(step.until.min(time).max(*ends.last().unwrap()));
        }
        Self { steps, states, ends, time }
    }

    fn len(&self) -> usize {
        self.steps.len()
    }

    /// The cube halfway through step `index`, if that is a half turn, and
    /// the half of it still to come: gone round one way or the other,
    /// which the step no longer tells.
    fn halfway(&self, index: usize) -> impl Iterator<Item = (Stickers, Step)> {
        let step = self.steps[index];
        [1, 3].into_iter().filter(move |_| step.quarters == 2).map(move |quarters| {
            let half = Step { quarters, ..step };
            let mut cube = self.states[index].clone();
            cube.apply(half);
            (cube, half)
        })
    }

    /// What steps `from..to` did about the case met when they began.
    fn algorithm(&self, case: Option<Case>, cross: Face, from: usize, to: usize) -> Option<Algorithm> {
        Algorithm::of(case?, cross, &self.states[from], &self.steps[from..to], [true; 4])
    }

    /// The stage made of steps `from..to`.
    fn span(&self, name: &str, from: usize, to: usize) -> Phase {
        Phase {
            name: name.to_owned(),
            detail: None,
            case: None,
            algorithm: None,
            status: Status::Done,
            start: self.ends[from],
            end: self.ends[to],
            first: from,
            steps: self.steps[from..to].to_vec(),
            parts: Vec::new(),
        }
    }

    /// Everything from step `from` until the timer stopped.
    fn rest(&self, name: &str, from: usize, status: Status) -> Phase {
        Phase { end: self.time, status, ..self.span(name, from, self.len()) }
    }

    /// A stage with nothing to do, when `at` steps had been made.
    fn skipped(&self, name: &str, at: usize) -> Phase {
        Phase { status: Status::Skipped, ..self.span(name, at, at) }
    }
}

/// What matters to CFOP about a cube, for a cross of one colour.
#[derive(Clone, Copy, Debug)]
struct Look {
    cross: bool,
    /// The four pairs, each home or not, in the order of [`slot_name`].
    slots: [bool; 4],
    /// Last layer: all four edges show its colour on top.
    edges_up: bool,
    /// The whole top is one colour.
    all_up: bool,
    /// The top corners are right by each other, once the top is one colour.
    corners_placed: bool,
    /// Each side of the last layer is one colour: it is a turn of that
    /// layer away from done at most.
    sides_whole: bool,
}

impl Look {
    fn of(cube: &Stickers, colour: Face) -> Self {
        // Everything is found by colour: centres move in slices, wide turns
        // and rotations, and the cross goes where its centre is.
        let down = normal(cube.side_of(colour));
        let top = cube.side_of(colour.opposite());
        let up = normal(top);
        let sides = solution::ring(colour).map(|side| cube.side_of(side));
        let out = sides.map(normal);
        let next = |slot: usize| (slot + 1) % 4;
        let add = |a: Place, b: Place| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        let corner = |layer: Place, slot: usize| add(layer, add(out[slot], out[next(slot)]));

        let top_colour = cube.centre(top);
        let edges_up = (0..4).all(|side| cube.at(add(up, out[side]), top) == top_colour);
        // On each side, the corner to one hand and the corner to the other.
        let shows = |side: usize, slot: usize| cube.at(corner(up, slot), sides[side]);
        let corners_placed = (0..4).all(|side| shows(side, side) == shows(side, (side + 3) % 4));
        Self {
            cross: (0..4).all(|side| cube.is_home(add(down, out[side]))),
            slots: std::array::from_fn(|slot| cube.is_home(add(out[slot], out[next(slot)])) && cube.is_home(corner(down, slot))),
            edges_up,
            all_up: edges_up && (0..4).all(|slot| cube.at(corner(up, slot), top) == top_colour),
            corners_placed,
            sides_whole: corners_placed && (0..4).all(|side| cube.at(add(up, out[side]), sides[side]) == shows(side, side)),
        }
    }

    fn pairs(&self) -> usize {
        self.slots.iter().filter(|&&home| home).count()
    }

    fn f2l(&self) -> bool {
        self.cross && self.pairs() == 4
    }

    /// The first two layers done and the top one colour.
    fn oriented(&self) -> bool {
        self.f2l() && self.all_up
    }
}

/// A pair by its colours, for a cross of `cross`: `red-green`.
fn slot_name(cross: Face, slot: usize) -> String {
    let sides = solution::ring(cross);
    format!("{}-{}", colour_name(sides[slot]), colour_name(sides[(slot + 1) % 4]))
}

/// The solve as it reads for a cross of one colour.
struct Reading {
    colour: Face,
    looks: Vec<Look>,
    cross_at: usize,
    f2l_at: Option<usize>,
    /// The most pairs that were ever home around a finished cross.
    most_pairs: usize,
}

/// Reads the solve as CFOP: the colour of the cross and the stages, or why
/// it does not read as CFOP.
fn cfop(line: &Timeline) -> Result<(Face, Vec<Phase>), &'static str> {
    if line.states[0].is_solved() {
        return Err("The cube was solved to begin with.");
    }
    // The cross was whichever colour got its first two layers done first.
    // Every other colour's are only done when the whole cube all but is.
    let Reading { colour, looks, cross_at, f2l_at, .. } = Face::ALL
        .into_iter()
        .filter_map(|colour| {
            let looks: Vec<Look> = line.states.iter().map(|cube| Look::of(cube, colour)).collect();
            let cross_at = looks.iter().position(|look| look.cross)?;
            let f2l_at = looks.iter().position(Look::f2l);
            let most_pairs = looks.iter().filter(|look| look.cross).map(Look::pairs).max().unwrap_or(0);
            Some(Reading { colour, looks, cross_at, f2l_at, most_pairs })
        })
        .min_by_key(|reading| (reading.f2l_at.unwrap_or(usize::MAX), Reverse(reading.most_pairs), reading.cross_at))
        .ok_or("No cross was finished on any side.")?;

    let with_cross: Vec<usize> = (0..4).filter(|&slot| looks[cross_at].slots[slot]).collect();
    // Pairs that were home in the scramble and left alone are luck, not work.
    let built: Vec<usize> = with_cross.iter().copied().filter(|&slot| !looks[0].slots[slot]).collect();
    if built.len() >= 3 {
        return Err("Most of the first two layers was built before the cross was finished.");
    }
    if f2l_at.is_some_and(|at| line.states[at].is_solved()) {
        return Err("The last layer was done by the time the first two were.");
    }

    let mut phases = Vec::new();
    let pair_names = |slots: &[usize]| slots.iter().map(|&slot| slot_name(colour, slot)).collect::<Vec<_>>().join(", ");

    // Cross. With pairs built along with it, it is an X-cross: one X a pair.
    if cross_at == 0 {
        phases.push(line.skipped("Cross", 0));
    } else {
        let name = if built.is_empty() { "Cross".to_owned() } else { format!("{}-cross", "X".repeat(built.len())) };
        let detail = (!built.is_empty()).then(|| pair_names(&built));
        phases.push(Phase { detail, ..line.span(&name, 0, cross_at) });
    }

    // First two layers. A pair is done when one more than before is home
    // around a whole cross: while a pair goes in the cross is broken, and
    // another pair may be taken out for a moment.
    let f2l_end = f2l_at.unwrap_or(line.len());
    let mut credited = with_cross;
    let mut pairs = Vec::new();
    let mut from = cross_at;
    for (at, look) in looks.iter().enumerate().take(f2l_end + 1).skip(cross_at + 1) {
        if !look.cross {
            continue;
        }
        while credited.len() < look.pairs() {
            let slot = (0..4).find(|slot| look.slots[*slot] && !credited.contains(slot)).expect("more home than counted");
            credited.push(slot);
            let detail = Some(slot_name(colour, slot));
            // The case is how the pair lay when it was first free to go in:
            // at once, unless a piece of it had to be got out of another
            // pair's slot first, which leaves the rest as it was.
            let named = |cube: &Stickers, look: &Look| {
                let settled = look.cross && credited.iter().all(|&done| done == slot || look.slots[done]);
                settled.then(|| cases::f2l(cube, colour, slot)).flatten()
            };
            // What was done about it is everything from then on, leaving
            // the pairs before it as they were.
            let keep = std::array::from_fn(|other| credited.contains(&other));
            let found = (from..at).find_map(|then| {
                let whole = || {
                    let case = named(&line.states[then], &looks[then])?;
                    Some((case, Algorithm::of(case, colour, &line.states[then], &line.steps[then..at], keep)))
                };
                // Getting it out and putting it in can share a turn, which
                // is then written as one: R U' R' and R' U R as R U' R2 U R.
                let halfway = || {
                    line.halfway(then).find_map(|(cube, half)| {
                        let case = named(&cube, &Look::of(&cube, colour))?;
                        let steps: Vec<Step> = [half].into_iter().chain(line.steps[then + 1..at].iter().copied()).collect();
                        Some((case, Algorithm::of(case, colour, &cube, &steps, keep)))
                    })
                };
                whole().or_else(halfway)
            });
            let (case, algorithm) = found.map_or((None, None), |(case, algorithm)| (Some(case), algorithm));
            pairs.push(Phase { detail, case, algorithm, ..line.span(&format!("Pair {}", pairs.len() + 1), from, at) });
            from = at;
        }
    }
    let Some(f2l_at) = f2l_at else {
        pairs.push(line.rest("Next pair", from, Status::Unfinished));
        phases.push(Phase { parts: pairs, ..line.rest("F2L", cross_at, Status::Unfinished) });
        return Ok((colour, phases));
    };
    if pairs.is_empty() {
        phases.push(line.skipped("F2L", f2l_at));
    } else {
        phases.push(Phase { parts: pairs, ..line.span("F2L", cross_at, f2l_at) });
    }

    // Orienting the last layer: until its top is one colour again with the
    // first two layers in place. In two looks if the edges were done first.
    let oll_case = |at: usize| cases::oll(&line.states[at], colour);
    let pll_case = |at: usize| cases::pll(&line.states[at], colour);
    let Some(oll_at) = (f2l_at..=line.len()).find(|&at| looks[at].oriented()) else {
        phases.push(Phase { case: oll_case(f2l_at), ..line.rest("OLL", f2l_at, Status::Unfinished) });
        return Ok((colour, phases));
    };
    if oll_at == f2l_at {
        phases.push(line.skipped("OLL", oll_at));
    } else {
        // The case is the one met, in however many looks it was dealt with.
        let mut oll = Phase { case: oll_case(f2l_at), ..line.span("OLL", f2l_at, oll_at) };
        let edges_at = (f2l_at + 1..oll_at).find(|&at| looks[at].f2l() && looks[at].edges_up);
        if let Some(edges_at) = edges_at.filter(|_| !looks[f2l_at].edges_up) {
            // The second look is at a case of its own.
            let case = oll_case(edges_at);
            let corners = Phase { case, algorithm: line.algorithm(case, colour, edges_at, oll_at), ..line.span("Corners", edges_at, oll_at) };
            oll.parts = vec![line.span("Edges", f2l_at, edges_at), corners];
        } else {
            oll.algorithm = line.algorithm(oll.case, colour, f2l_at, oll_at);
        }
        phases.push(oll);
    }

    // Permuting it: until the cube is solved, the last turn of the top
    // included. In two looks if the corners were done first.
    let solved_at = (oll_at..=line.len()).find(|&at| line.states[at].is_solved());
    let pll = |until: usize| {
        let mut pll = Phase { case: pll_case(oll_at), ..line.span("PLL", oll_at, until) };
        let corners_at = (oll_at + 1..until).find(|&at| looks[at].oriented() && looks[at].corners_placed);
        if let Some(corners_at) = corners_at.filter(|&at| !looks[oll_at].corners_placed && !looks[at].sides_whole) {
            let case = pll_case(corners_at);
            let edges = Phase { case, algorithm: line.algorithm(case, colour, corners_at, until), ..line.span("Edges", corners_at, until) };
            pll.parts = vec![line.span("Corners", oll_at, corners_at), edges];
        } else {
            pll.algorithm = line.algorithm(pll.case, colour, oll_at, until);
        }
        pll
    };
    // Never solved, but did the last layer get as far as a turn of the top from it?
    let placed_at = (oll_at..=line.len()).find(|&at| looks[at].oriented() && looks[at].sides_whole);
    match (solved_at, placed_at) {
        (_, Some(placed_at)) if placed_at == oll_at => {
            phases.push(line.skipped("PLL", oll_at));
            match solved_at {
                Some(solved_at) if solved_at > oll_at => phases.push(line.span("AUF", oll_at, solved_at)),
                Some(_) => {}
                None => phases.push(line.rest("AUF", oll_at, Status::Unfinished)),
            }
        }
        (Some(solved_at), _) => phases.push(pll(solved_at)),
        (None, Some(placed_at)) => {
            phases.push(pll(placed_at));
            phases.push(line.rest("AUF", placed_at, Status::Unfinished));
        }
        (None, None) => phases.push(Phase { case: pll_case(oll_at), ..line.rest("PLL", oll_at, Status::Unfinished) }),
    }

    if let Some(solved_at) = solved_at {
        // Solved, and the hands still have to get to the timer.
        let stop = line.rest("Stopping the timer", solved_at, Status::Done);
        if !stop.steps.is_empty() || stop.time() > LATE_ARRIVAL {
            phases.push(stop);
        } else {
            // Unless they were there already: the last turn and the stop
            // were one moment, told apart only by how long each took to arrive.
            end_at(&mut phases, line.time);
        }
    }
    Ok((colour, phases))
}

/// Makes the last of these stages last until `time`.
fn end_at(phases: &mut [Phase], time: Duration) {
    for phase in phases.iter_mut().rev() {
        phase.end = time;
        if phase.status == Status::Skipped {
            // Nothing was done in it, so it comes after what was.
            phase.start = time;
        } else {
            end_at(&mut phase.parts, time);
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::moves::Move;
    use crate::orientation::{Axis, Rotation};
    use crate::scramble::Scramble;
    use crate::session::SolveRecord;
    use crate::solution::{Action, Layers, Recorded, notation};

    const CROSS: &str = "R' F D2 L";
    /// The cube ends white on top and green in front, so after the `y'`
    /// the pairs are those at front right, front left and back left, and
    /// the one before it went in at what is by then the back right.
    const PAIRS: [&str; 4] = ["U R U' R'", "y' U R U' R'", "L' U' L", "U2 L U L'"];
    const OLL: &str = "U F R U R' U' F'";
    const T_PERM: &str = "R U R' U' R' F R2 U' R' U' R U R' F'";
    const U_PERM: &str = "R U' R U R U R U' R' U' R2";
    const H_PERM: &str = "M2 U M2 U2 M2 U M2";
    const SUNE: &str = "R U R' U R U2 R'";

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// Reads written steps, `r U2 M' x`, each made 100 ms after the last.
    fn steps(text: &str) -> Vec<Step> {
        text.split_whitespace()
            .enumerate()
            .map(|(index, word)| {
                let letter = word.chars().next().unwrap();
                let quarters = match &word[1..] {
                    "" => 1,
                    "2" => 2,
                    "'" => 3,
                    other => panic!("bad suffix {other}"),
                };
                let face = |letter: char| Face::ALL.into_iter().find(|face| face.letter() == letter.to_ascii_uppercase()).unwrap();
                let (layers, face) = match letter {
                    'M' => (Layers::Slice, Face::L),
                    'E' => (Layers::Slice, Face::D),
                    'S' => (Layers::Slice, Face::F),
                    'x' => (Layers::Whole, Face::R),
                    'y' => (Layers::Whole, Face::U),
                    'z' => (Layers::Whole, Face::F),
                    letter if letter.is_ascii_lowercase() => (Layers::Wide, face(letter)),
                    letter => (Layers::Face, face(letter)),
                };
                Step::new(layers, face, quarters, ms(100 * (index as u64 + 1)))
            })
            .collect()
    }

    /// The cube that `steps` solve, leaving it looking like `end`.
    fn start_for(end: &Stickers, steps: &[Step]) -> Stickers {
        let mut cube = end.clone();
        steps.iter().rev().for_each(|step| cube.apply(step.inverse()));
        cube
    }

    /// Reads a solve made of these stages one after the other, which ends
    /// solved with white on top, 300 ms before the timer is stopped.
    fn read_stages(stages: &[&str]) -> Analysis {
        let steps = steps(&stages.join(" "));
        read(&start_for(&Stickers::solved(), &steps), &steps, ms(100 * steps.len() as u64 + 300))
    }

    /// An analysis on one line: `Cross [R' F]; F2L {Pair 1 (red-green) [R U R']}`.
    /// A skipped stage is marked `-`, an unfinished one `?`.
    fn outline(analysis: &Analysis) -> String {
        fn line(phase: &Phase) -> String {
            let mut text = phase.name.clone();
            if let Some(detail) = &phase.detail {
                text += &format!(" ({detail})");
            }
            text += match phase.status {
                Status::Done => "",
                Status::Skipped => " -",
                Status::Unfinished => " ?",
            };
            if !phase.parts.is_empty() {
                text += &format!(" {{{}}}", phase.parts.iter().map(line).collect::<Vec<_>>().join("; "));
            } else if !phase.steps.is_empty() {
                text += &format!(" [{}]", notation(&phase.steps));
            }
            text
        }
        match analysis.method {
            Method::Unknown => "Unknown".to_owned(),
            Method::Cfop => format!("{}: {}", analysis.note, analysis.phases.iter().map(line).collect::<Vec<_>>().join("; ")),
        }
    }

    /// The stages have no gaps between them and cover the whole solve.
    fn assert_covers(phases: &[Phase], start: Duration, end: Duration) {
        let mut at = start;
        for phase in phases {
            assert_eq!(phase.start, at, "{} starts where the one before ended", phase.name);
            assert!(phase.end >= phase.start);
            if !phase.parts.is_empty() {
                assert_covers(&phase.parts, phase.start, phase.end);
                assert_eq!(phase.steps.len(), phase.parts.iter().map(|part| part.steps.len()).sum::<usize>());
            }
            at = phase.end;
        }
        assert_eq!(at, end);
    }

    #[test]
    fn a_plain_solve_is_broken_into_its_stages() {
        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, "U'", T_PERM, "U2"]);
        assert_eq!(
            outline(&analysis),
            "yellow cross: Cross [R' F D2 L]; \
             F2L {Pair 1 (red-blue) [U R U' R']; Pair 2 (green-red) [y' U R U' R']; \
             Pair 3 (orange-green) [L' U' L]; Pair 4 (blue-orange) [U2 L U L']}; \
             OLL [U F R U R' U' F']; PLL [U' R U R' U' R' F R2 U' R' U' R U R' F' U2]; Stopping the timer"
        );
        assert_covers(&analysis.phases, Duration::ZERO, ms(4600));

        let times: Vec<(u64, u64)> = analysis.phases.iter().map(|phase| (phase.start.as_millis() as u64, phase.end.as_millis() as u64)).collect();
        // A stage runs from the last turn of the one before to its own last.
        assert_eq!(times, [(0, 400), (400, 2000), (2000, 2700), (2700, 4300), (4300, 4600)]);
        let f2l = &analysis.phases[1];
        assert_eq!(f2l.time(), ms(1600));
        // The rotation before the second pair is not a turn.
        assert_eq!(f2l.parts.iter().map(Phase::turns).collect::<Vec<_>>(), [4, 4, 3, 4]);
        assert_eq!(f2l.turns(), 15);
        // Fifteen turns in 1.6 seconds, the pauses between pairs included.
        assert_eq!(f2l.tps(), Some(15.0 / 1.6));
        assert_eq!(f2l.parts[2].tps(), Some(3.0 / 0.3));
        // Nothing is turned while reaching for the timer.
        assert_eq!(analysis.phases[4].tps(), None);
        assert_eq!((tps(10, Duration::ZERO), tps(0, ms(500)), tps(3, ms(1500))), (None, None, Some(2.0)));
    }

    /// The cases of these stages, as they are written: `F2L 1`, `PLL T`.
    fn cases_of(phases: &[Phase]) -> Vec<String> {
        phases.iter().map(|phase| phase.case.map_or("-".to_owned(), |case| case.to_string())).collect()
    }

    #[test]
    fn the_cases_met_are_named() {
        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, "U'", T_PERM, "U2"]);
        assert_eq!(cases_of(&analysis.phases), ["-", "-", "OLL 45", "PLL T", "-"]);
        // The same way in, whichever slot and however the cube is held.
        assert_eq!(cases_of(&analysis.phases[1].parts), ["F2L 1", "F2L 1", "F2L 3", "F2L 4"]);

        // Stopped partway, the case is known from the moment it is met.
        let whole = steps(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, T_PERM, "U"].join(" "));
        let start = start_for(&Stickers::solved(), &whole);
        let stopped_after = |count: usize| read(&start, &whole[..count], ms(100 * count as u64 + 300)).phases;
        assert_eq!(cases_of(&stopped_after(22)), ["-", "-", "OLL 45"]);
        assert_eq!(cases_of(&stopped_after(27)), ["-", "-", "OLL 45", "PLL T"]);
        // But not of a pair that never went in: which pair it was is not known.
        assert_eq!(cases_of(&stopped_after(11)[1].parts), ["F2L 1", "-"]);

        // Nothing to do is no case.
        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], "U2"]);
        assert_eq!(cases_of(&analysis.phases), ["-", "-", "-", "-", "-", "-"]);
    }

    #[test]
    fn what_is_kept_of_a_solve_is_each_case_it_met() {
        let line = |met: &Met| {
            let case = met.case.map_or(format!("{} skip", met.set.name()), |case| case.to_string());
            format!("{case} {:?} {}+{} {} [{}]", met.how, met.start.as_millis(), met.time.as_millis(), met.turns, met.moves)
        };
        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, "U'", T_PERM, "U2"]);
        assert_eq!(
            analysis.met().iter().map(line).collect::<Vec<_>>(),
            [
                "F2L 1 OneLook 400+400 4 [U R U' R']",
                "F2L 1 OneLook 800+500 4 [y' U R U' R']",
                "F2L 3 OneLook 1300+300 3 [L' U' L]",
                "F2L 4 OneLook 1600+400 4 [U2 L U L']",
                "OLL 45 OneLook 2000+700 7 [U F R U R' U' F']",
                "PLL T OneLook 2700+1600 16 [U' R U R' U' R' F R2 U' R' U' R U R' F' U2]",
            ]
        );

        // Two looks: the case that was met, then the one the first look left.
        let f2l = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3]];
        let last_layer = |rest: &[&str]| read_stages(&[&f2l[..], rest].concat()).met()[4..].iter().map(line).collect::<Vec<_>>();
        let met = last_layer(&[SUNE, T_PERM, "U", U_PERM, "U'"]);
        assert_eq!(met.len(), 3);
        assert_eq!(met[0], "OLL 27 OneLook 2000+700 7 [R U R' U R U2 R']");
        assert!(met[1].contains(" TwoLooks 2700+2700 27 [R U R' U' R' F R2 U' R' U' R U R' F' U R U' R U R U R U' R' U' R2 U']"), "{}", met[1]);
        assert_eq!(met[2], "PLL Ua SecondLook 4100+1300 13 [U R U' R U R U R U' R' U' R2 U']");

        // Nothing to do is kept as that; a stage never finished is not kept.
        assert_eq!(last_layer(&["U", U_PERM, "U"])[0], "OLL skip OneLook 2000+0 0 []");
        assert_eq!(last_layer(&[SUNE, "U'"]), ["OLL 27 OneLook 2000+700 7 [R U R' U R U2 R']", "PLL skip OneLook 2700+0 0 []"]);
        let whole = steps(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, T_PERM, "U"].join(" "));
        let stopped = read(&start_for(&Stickers::solved(), &whole), &whole[..30], ms(3300));
        assert_eq!(stopped.met().len(), 5);
        assert_eq!(unknown("no reason").met(), []);
    }

    #[test]
    fn each_look_of_two_has_its_own_case() {
        let f2l = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3]];
        let last_layer = |rest: &[&str]| read_stages(&[&f2l[..], rest].concat()).phases[2..4].to_vec();

        // Edges then corners: the stage has the case that was met, the
        // second look the one the first left.
        let stages = last_layer(&["F R U R' U' F'", "U2", SUNE, H_PERM]);
        assert!(matches!(stages[0].case, Some(Case::Oll(number)) if !(21..=27).contains(&number)), "{:?}", stages[0].case);
        assert_eq!(cases_of(&stages[0].parts), ["-", "OLL 27"]);
        assert_eq!(cases_of(&stages), [stages[0].case.unwrap().to_string(), "PLL H".to_owned()]);

        // Corners then edges.
        let stages = last_layer(&[SUNE, T_PERM, "U", U_PERM, "U'"]);
        assert_eq!(cases_of(&stages[..1]), ["OLL 27"]);
        assert!(stages[1].case.is_some_and(|case| case != Case::Pll(cases::Pll::Ua)), "{:?}", stages[1].case);
        assert_eq!(cases_of(&stages[1].parts), ["-", "PLL Ua"]);
    }

    #[test]
    fn a_pair_got_out_of_another_slot_is_named_once_it_is_out() {
        // The second pair starts put away at the back left, where the last
        // pair will go, and is taken out before it goes in like the first.
        let analysis = read_stages(&[CROSS, "R' U R", "L U2 L' U R U' R'", "L' U' L", "U2 L U L'", SUNE, T_PERM]);
        let pairs = &analysis.phases[1].parts;
        assert_eq!(pairs.iter().map(|pair| notation(&pair.steps)).collect::<Vec<_>>(), ["R' U R", "L U2 L' U R U' R'", "L' U' L", "U2 L U L'"]);
        assert_eq!(cases_of(&pairs[1..]), ["F2L 1", "F2L 3", "F2L 4"]);
        assert!(pairs[0].case.is_some());

        // Taken out with the turn that then puts it in: R U' R' and R' U R,
        // written as they are recorded, with a half turn in the middle.
        // Here out of the slot in front of its own, whose pair goes in next.
        let together = read_stages(&[CROSS, "L' U' L", "U' R U' R2 U R", "U R U' R'", "U2 L U L'", SUNE, T_PERM]);
        let apart = read_stages(&[CROSS, "L' U' L", "U' R U' R' R' U R", "U R U' R'", "U2 L U L'", SUNE, T_PERM]);
        assert_eq!(notation(&together.phases[1].parts[1].steps), "U' R U' R2 U R");
        assert!(together.phases[1].parts[1].case.is_some());
        assert_eq!(cases_of(&together.phases[1].parts), cases_of(&apart.phases[1].parts));
        assert_eq!(cases_of(&together.phases[1].parts[2..]), ["F2L 1", "F2L 4"]);
    }

    /// What was done in each of these stages, as it was made and as the
    /// turns it comes to: `-` where there is no telling.
    fn made_in(phases: &[Phase]) -> Vec<(String, String)> {
        let none = || ("-".to_owned(), "-".to_owned());
        phases.iter().map(|phase| phase.algorithm.clone().map_or_else(none, |made| (made.written, made.turns))).collect()
    }

    #[test]
    fn what_was_done_about_each_case_is_told() {
        let pair = |written: &str, turns: &str| (written.to_owned(), turns.to_owned());
        let same = |written: &str| pair(written, written);
        let none = || pair("-", "-");
        let of = |case: Case, written: &str| pair(written, &crate::algorithm::of_text(case, written).unwrap());

        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, "U'", T_PERM, "U2"]);
        // Without the turns of the top before and after, and as the turns
        // it comes to on the case's picture, whatever side that is seen from.
        assert_eq!(made_in(&analysis.phases), [none(), none(), of(Case::Oll(45), "F R U R' U' F'"), same(T_PERM), none()]);
        // A pair the same however the cube was held and whichever slot it
        // went in, the top turned from where its picture has it.
        assert_eq!(made_in(&analysis.phases[1].parts), [same("U R U' R'"), same("U R U' R'"), pair("L' U' L", "F' U' F"), pair("L U L'", "R U R'")]);
        assert_eq!(analysis.met().iter().map(|met| met.algorithm.clone()).collect::<Vec<_>>(), analysis.phases[1].parts.iter().chain(&analysis.phases[2..4]).map(|stage| stage.algorithm.clone()).collect::<Vec<_>>());

        // In two looks, what was done is told of the second look only: the
        // first is no way of solving the case that was met.
        let f2l = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3]];
        let last_layer = |rest: &[&str]| read_stages(&[&f2l[..], rest].concat()).phases[2..4].to_vec();
        let stages = last_layer(&["F R U R' U' F'", "U2", SUNE, H_PERM]);
        assert_eq!(made_in(&stages), [none(), of(Case::Pll(cases::Pll::H), H_PERM)]);
        assert_eq!(made_in(&stages[0].parts), [none(), of(Case::Oll(27), SUNE)]);
        let stages = last_layer(&[SUNE, T_PERM, "U", U_PERM, "U'"]);
        assert_eq!(made_in(&stages), [of(Case::Oll(27), SUNE), none()]);
        assert_eq!(made_in(&stages[1].parts), [none(), same(U_PERM)]);

        // The cube tipped back partway and set straight after: the same
        // algorithm, written as it was made, and the next one as from a
        // cube held straight.
        let stages = last_layer(&["y R U R' U l F2 R' x", T_PERM]);
        assert_eq!(made_in(&stages), [pair("R U R' U l F2 R'", &of(Case::Oll(27), SUNE).1), same(T_PERM)]);

        // A pair taken out with the turn that then puts it in: what was
        // done about it begins halfway through that turn.
        let together = read_stages(&[CROSS, "L' U' L", "U' R U' R2 U R", "U R U' R'", "U2 L U L'", SUNE, T_PERM]);
        let apart = read_stages(&[CROSS, "L' U' L", "U' R U' R' R' U R", "U R U' R'", "U2 L U L'", SUNE, T_PERM]);
        assert_eq!(made_in(&together.phases[1].parts)[1], pair("U' R' U R", "U' F' U F"));
        assert_eq!(made_in(&together.phases[1].parts), made_in(&apart.phases[1].parts));
    }

    #[test]
    fn pairs_built_with_the_cross_make_it_an_x_cross() {
        // The first pair is never taken out, so the cross's last turn finishes both.
        let analysis = read_stages(&[CROSS, PAIRS[1], PAIRS[2], PAIRS[3], OLL, T_PERM]);
        assert_eq!(
            outline(&analysis),
            "yellow cross: X-cross (red-blue) [R' F D2 L]; \
             F2L {Pair 1 (green-red) [y' U R U' R']; Pair 2 (orange-green) [L' U' L]; Pair 3 (blue-orange) [U2 L U L']}; \
             OLL [U F R U R' U' F']; PLL [R U R' U' R' F R2 U' R' U' R U R' F']; Stopping the timer"
        );
        let analysis = read_stages(&[CROSS, PAIRS[1], PAIRS[2], SUNE, U_PERM]);
        assert!(outline(&analysis).starts_with("yellow cross: XX-cross (red-blue, blue-orange) [R' F D2 L]; F2L {Pair 1 (green-red)"));
        assert_eq!(analysis.phases[1].parts.len(), 2);
    }

    #[test]
    fn a_last_layer_stage_with_nothing_to_do_is_skipped() {
        let f2l = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3]];
        let last_layer = |rest: &[&str]| {
            let text = outline(&read_stages(&[&f2l[..], rest].concat()));
            text.split_once("[U2 L U L']}; ").expect("the first two layers read as usual").1.to_owned()
        };
        assert_eq!(last_layer(&["U", U_PERM, "U"]), "OLL -; PLL [U R U' R U R U R U' R' U' R2 U]; Stopping the timer");
        assert_eq!(last_layer(&[SUNE, "U'"]), "OLL [R U R' U R U2 R']; PLL -; AUF [U']; Stopping the timer");
        assert_eq!(last_layer(&[SUNE]), "OLL [R U R' U R U2 R']; PLL -; Stopping the timer");
        assert_eq!(last_layer(&["U2"]), "OLL -; PLL -; AUF [U2]; Stopping the timer");
    }

    #[test]
    fn two_looks_at_the_last_layer_are_told_apart() {
        let f2l = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3]];
        let last_layer = |rest: &[&str]| {
            let text = outline(&read_stages(&[&f2l[..], rest].concat()));
            text.split_once("[U2 L U L']}; ").expect("the first two layers read as usual").1.to_owned()
        };
        // Edges, then corners.
        assert_eq!(
            last_layer(&["F R U R' U' F'", "U2", SUNE, H_PERM]),
            "OLL {Edges [F R U R' U' F']; Corners [U2 R U R' U R U2 R']}; PLL [M2 U M2 U2 M2 U M2]; Stopping the timer"
        );
        // Corners alone, the edges being right already, is one look.
        assert_eq!(last_layer(&[SUNE, "U"]), "OLL [R U R' U R U2 R']; PLL -; AUF [U]; Stopping the timer");
        // Corners, then edges.
        assert_eq!(
            last_layer(&[SUNE, T_PERM, "U", U_PERM, "U'"]),
            "OLL [R U R' U R U2 R']; \
             PLL {Corners [R U R' U' R' F R2 U' R' U' R U R' F']; Edges [U R U' R U R U R U' R' U' R2 U']}; Stopping the timer"
        );
        // Edges alone is one look.
        assert_eq!(last_layer(&[SUNE, "U", U_PERM]), "OLL [R U R' U R U2 R']; PLL [U R U' R U R U R U' R' U' R2]; Stopping the timer");
    }

    #[test]
    fn centres_carried_round_by_wide_turns_and_slices_do_not_confuse_it() {
        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], "U r U R' U' r' F R F'", "U'", H_PERM, "U"]);
        let text = outline(&analysis);
        assert!(
            text.ends_with("[U2 L U L']}; OLL [U r U R' U' r' F R F']; PLL [U' M2 U M2 U2 M2 U M2 U]; Stopping the timer"),
            "{text}"
        );
        // A rotation at the end of the last algorithm is part of putting the cube down.
        let analysis = read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], SUNE, "x R' U R' D2 R U' R' D2 R2 x'"]);
        let text = outline(&analysis);
        assert!(text.ends_with("PLL [x R' U R' D2 R U' R' D2 R2]; Stopping the timer [x']"), "{text}");
    }

    #[test]
    fn the_cross_can_be_any_colour_on_any_side() {
        let text = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, T_PERM, "U"].join(" ");
        let written = steps(&text);

        // The same turns on the same cube held six ways: the cross is on the
        // bottom each time, and the bottom is a different colour each time.
        for (held, cross, other) in
            [("", "yellow", "white"), ("z2", "white", "yellow"), ("x", "blue", "green"), ("x'", "green", "blue"), ("z", "red", "orange"), ("z'", "orange", "red")]
        {
            let mut end = Stickers::solved();
            steps(held).iter().for_each(|&step| end.apply(step));
            let analysis = read(&start_for(&end, &written), &written, ms(5000));
            assert_eq!(analysis.note, format!("{cross} cross"));
            assert_eq!(analysis.phases.len(), 5);
            // Four pairs, each of two of the colours around the cross.
            let mut pairs: Vec<String> = analysis.phases[1].parts.iter().map(|pair| pair.detail.clone().unwrap()).collect();
            assert!(pairs.iter().all(|pair| !pair.contains(cross) && !pair.contains(other)), "held {held}: {pairs:?}");
            pairs.sort();
            pairs.dedup();
            assert_eq!(pairs.len(), 4, "held {held}");
        }

        // And the same solve with the cross built on the front, with no
        // rotation anywhere to say so: every turn renamed as if the cube
        // had been tipped back.
        let tipped: Vec<Step> = written
            .iter()
            .map(|&step| {
                let face = match step.face {
                    Face::D => Face::F,
                    Face::F => Face::U,
                    Face::U => Face::B,
                    Face::B => Face::D,
                    side => side,
                };
                Step { face, ..step }
            })
            .collect();
        let analysis = read(&start_for(&Stickers::solved(), &tipped), &tipped, ms(5000));
        assert_eq!(analysis.note, "green cross");
        assert_eq!(analysis.phases.iter().map(|phase| phase.name.as_str()).collect::<Vec<_>>(), ["Cross", "F2L", "OLL", "PLL", "Stopping the timer"]);
        assert_eq!(analysis.phases[1].parts.len(), 4);
        assert_eq!(analysis.phases[0].steps.len(), 4);
        assert_eq!(analysis.phases[3].steps.len(), 15);
    }

    #[test]
    fn a_solve_stopped_early_shows_how_far_it_got() {
        let text = [CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], OLL, T_PERM, "U"].join(" ");
        let whole = steps(&text);
        let start = start_for(&Stickers::solved(), &whole);
        let stopped_after = |count: usize| outline(&read(&start, &whole[..count], ms(100 * count as u64 + 300)));

        assert_eq!(stopped_after(2), "Unknown");
        assert_eq!(stopped_after(4), "yellow cross: Cross [R' F D2 L]; F2L ? {Next pair ?}");
        assert_eq!(
            stopped_after(11),
            "yellow cross: Cross [R' F D2 L]; F2L ? {Pair 1 (red-blue) [U R U' R']; Next pair ? [y' U R]}"
        );
        assert!(stopped_after(22).ends_with("Pair 4 (blue-orange) [U2 L U L']}; OLL ? [U F]"));
        assert!(stopped_after(27).ends_with("OLL [U F R U R' U' F']; PLL ?"));
        assert!(stopped_after(30).ends_with("OLL [U F R U R' U' F']; PLL ? [R U R']"));
        // One turn of the top short: a +2.
        assert!(stopped_after(41).ends_with("PLL [R U R' U' R' F R2 U' R' U' R U R' F']; AUF ?"));
        assert!(stopped_after(40).ends_with("PLL ? [R U R' U' R' F R2 U' R' U' R U R']"));
        assert!(stopped_after(42).ends_with("PLL [R U R' U' R' F R2 U' R' U' R U R' F' U]; Stopping the timer"));

        // The top left a turn off after a skipped last look.
        let whole = steps(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], SUNE, "U"].join(" "));
        let start = start_for(&Stickers::solved(), &whole);
        let analysis = read(&start, &whole[..whole.len() - 1], ms(5000));
        assert!(outline(&analysis).ends_with("OLL [R U R' U R U2 R']; PLL -; AUF ?"));
        assert_covers(&analysis.phases, Duration::ZERO, ms(5000));
    }

    #[test]
    fn a_stop_right_on_the_last_turn_is_no_stage_of_its_own() {
        let written = steps(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], SUNE, T_PERM, "U", U_PERM].join(" "));
        let start = start_for(&Stickers::solved(), &written);
        let last = ms(100 * written.len() as u64);
        let stages = |time: Duration| {
            let analysis = read(&start, &written, time);
            assert_covers(&analysis.phases, Duration::ZERO, time);
            analysis.phases
        };
        let names = |phases: &[Phase]| phases.iter().map(|phase| phase.name.clone()).collect::<Vec<_>>();

        // The stop and the turn arrive in either order, a moment apart.
        for time in [last + ms(60), last, last - ms(40)] {
            let phases = stages(time);
            assert_eq!(names(&phases), ["Cross", "F2L", "OLL", "PLL"]);
            assert_eq!(phases[3].parts.last().unwrap().end, time);
        }
        assert_eq!(names(&stages(last + ms(101))), ["Cross", "F2L", "OLL", "PLL", "Stopping the timer"]);

        // With the last look skipped, the look before it is the one that lasts till the stop.
        let written = steps(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3], SUNE].join(" "));
        let time = ms(100 * written.len() as u64 + 50);
        let analysis = read(&start_for(&Stickers::solved(), &written), &written, time);
        assert_covers(&analysis.phases, Duration::ZERO, time);
        assert_eq!(names(&analysis.phases), ["Cross", "F2L", "OLL", "PLL"]);
        assert_eq!((analysis.phases[2].end, analysis.phases[3].status, analysis.phases[3].time()), (time, Status::Skipped, Duration::ZERO));
    }

    #[test]
    fn practising_part_of_a_solve_reads_as_the_rest_skipped() {
        assert_eq!(
            outline(&read_stages(&[OLL, T_PERM])),
            "yellow cross: Cross -; F2L -; OLL [U F R U R' U' F']; PLL [R U R' U' R' F R2 U' R' U' R U R' F']; Stopping the timer"
        );
        assert_eq!(
            outline(&read_stages(&[PAIRS[0], SUNE, "U"])),
            "yellow cross: Cross -; F2L {Pair 1 (green-red) [U R U' R']}; OLL [R U R' U R U2 R']; PLL -; AUF [U]; Stopping the timer"
        );
        assert_eq!(
            outline(&read_stages(&["F'", SUNE, "U"])),
            "yellow cross: XX-cross (green-red, orange-green) [F']; F2L -; OLL [R U R' U R U2 R']; PLL -; AUF [U]; Stopping the timer"
        );
    }

    #[test]
    fn what_does_not_read_as_cfop_is_unknown() {
        // Nothing to solve.
        assert_eq!(outline(&read_stages(&["R U R' U'", "U R U' R'"])), "Unknown");
        // No cross, ever.
        let scrambled = Stickers::from(&Scramble::parse("R U2 F' L D B2 R' U F2 D' L2 B").unwrap().state());
        assert_eq!(outline(&read(&scrambled, &steps("R U R' F D L"), ms(2000))), "Unknown");
        // The first two layers falling into place all at once, as they do
        // when blocks are built and the cross comes last.
        assert_eq!(outline(&read_stages(&["D", SUNE, T_PERM])), "Unknown");
        // And the whole cube falling into place with them.
        assert_eq!(outline(&read_stages(&[CROSS, PAIRS[0], PAIRS[1], PAIRS[2], PAIRS[3]])), "Unknown");
        let analysis = read_stages(&["D", SUNE, T_PERM]);
        assert_eq!((analysis.method, analysis.phases.len()), (Method::Unknown, 0));
        assert!(!analysis.note.is_empty());
    }

    #[test]
    fn made_up_solves_read_the_way_they_were_put_together() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let crosses = [CROSS, "F D' R", "L2 B D", "D' F' L D2 B", "R F' D", "B D2 R' F"];
        // Putting a pair into the slot at front right, back right, back left, front left.
        let inserts = [["R", "R'"], ["R'", "R"], ["L", "L'"], ["L'", "L"]];
        let turns_of_top = ["", "U", "U2", "U'"];
        let orientations = [OLL, SUNE, "F R U R' U' F'", "f R U R' U' f'", "r U R' U' r' F R F'", "R U2 R' U' R U' R'"];
        let permutations = [T_PERM, U_PERM, H_PERM, "R2 U R U R' U' R' U' R' U R'"];

        for round in 0..300 {
            // Each stage as (name, steps), the way the solve is meant.
            let mut stages: Vec<(String, String)> = vec![("Cross".into(), crosses[random(crosses.len())].into())];
            let mut slots = [0, 1, 2, 3];
            for last in (1..4).rev() {
                slots.swap(last, random(last + 1));
            }
            // How many quarter turns the cube has been rotated by: after a
            // y, what was at front right is at front left.
            let mut rotated = 0;
            for (number, slot) in slots.into_iter().enumerate() {
                let mut words = Vec::new();
                let rotation = random(6);
                if rotation < 3 {
                    words.push(["y", "y2", "y'"][rotation]);
                    rotated += rotation + 1;
                }
                let [out, back] = inserts[(slot + 4 * 4 - rotated % 4) % 4];
                words.extend([turns_of_top[random(4)], out, turns_of_top[1 + random(3)], back]);
                stages.push((format!("Pair {}", number + 1), words.join(" ")));
            }
            let join = |words: [&str; 3]| words.into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
            let (skip_oll, skip_pll) = (random(5) == 0, random(5) == 0);
            if !skip_oll {
                stages.push(("OLL".into(), join([turns_of_top[random(4)], orientations[random(orientations.len())], ""])));
            }
            let last_turn = turns_of_top[if skip_oll && skip_pll { 1 + random(3) } else { random(4) }];
            if !skip_pll {
                stages.push(("PLL".into(), join([turns_of_top[random(4)], permutations[random(permutations.len())], last_turn])));
            } else if !last_turn.is_empty() {
                stages.push(("AUF".into(), last_turn.into()));
            }

            let text = stages.iter().map(|(_, steps)| steps.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" ");
            let written = steps(&text);
            let time = ms(100 * written.len() as u64 + 250);
            let analysis = read(&start_for(&Stickers::solved(), &written), &written, time);
            assert_eq!(analysis.method, Method::Cfop, "round {round}: {text}: {}", analysis.note);
            assert_eq!(analysis.note, "yellow cross", "round {round}: {text}");
            assert_covers(&analysis.phases, Duration::ZERO, time);

            // The same stages come back out, with the same steps in each.
            let mut found = Vec::new();
            for phase in &analysis.phases {
                let leaves = if phase.name == "F2L" { &phase.parts[..] } else { std::slice::from_ref(phase) };
                found.extend(leaves.iter().filter(|leaf| leaf.status == Status::Done).map(|leaf| (leaf.name.clone(), notation(&leaf.steps))));
            }
            assert_eq!(found.pop(), Some(("Stopping the timer".into(), String::new())), "round {round}: {text}");
            let meant: Vec<(String, String)> = stages.iter().map(|(name, steps)| (name.clone(), notation(&self::steps(steps)))).collect();
            assert_eq!(found, meant, "round {round}: {text}\n{}", outline(&analysis));
            let skipped: Vec<&str> = analysis.phases.iter().filter(|phase| phase.status == Status::Skipped).map(|phase| phase.name.as_str()).collect();
            assert_eq!(skipped, [("OLL", skip_oll), ("PLL", skip_pll)].into_iter().filter(|&(_, skip)| skip).map(|(name, _)| name).collect::<Vec<_>>());
            // Four different pairs.
            let mut colours: Vec<_> = analysis.phases[1].parts.iter().map(|pair| pair.detail.clone().unwrap()).collect();
            colours.sort();
            colours.dedup();
            assert_eq!(colours.len(), 4, "round {round}: {text}");
        }
    }

    /// What a cube would report for face turns written `R U2 F'`, one
    /// report every 100 ms.
    fn reported(text: &str) -> Vec<Recorded> {
        let mut events = Vec::new();
        for step in steps(text) {
            assert_eq!(step.layers, Layers::Face, "a cube reports face turns only");
            for _ in 0..if step.quarters == 2 { 2 } else { 1 } {
                let at = ms(100 * (events.len() as u64 + 1));
                events.push(Recorded { at, action: Action::Turn(Move::new(step.face, step.quarters == 3)) });
            }
        }
        events
    }

    const FACE_TURNS: &str = "R' F D2 L U R U' R' U' L' U L U R' U' R U2 L U L' U F R U R' U' F' R U R' U' R' F R2 U' R' U' R U R' F' U2";

    fn record(scramble: Option<Scramble>, events: Vec<Recorded>, problems: Vec<Problem>) -> SolveRecord {
        let time = events.last().map_or(ms(5000), |last| last.at + ms(300));
        SolveRecord {
            finished: SystemTime::UNIX_EPOCH,
            time,
            scramble,
            events,
            lost_moves: false,
            problems,
            after_stop: Vec::new(),
            picked_up: Vec::new(),
        }
    }

    #[test]
    fn a_recorded_solve_is_read_from_its_scramble_or_back_from_solved() {
        let scramble = Scramble::parse(FACE_TURNS).unwrap().inverse();
        let wrong = Scramble::parse("R U F").unwrap();
        let expected = "yellow cross: Cross [R' F D2 L]; \
             F2L {Pair 1 (green-red) [U R U' R']; Pair 2 (orange-green) [U' L' U L]; Pair 3 (red-blue) [U R' U' R]; \
             Pair 4 (blue-orange) [U2 L U L']}; \
             OLL [U F R U R' U' F']; PLL [R U R' U' R' F R2 U' R' U' R U R' F' U2]; Stopping the timer";

        let from_scramble = Solve::restored(record(Some(scramble.clone()), reported(FACE_TURNS), Vec::new()));
        assert_eq!(outline(&analyse(&from_scramble)), expected);
        assert_eq!(outline(from_scramble.analysis()), expected);
        // A half turn ends with its second quarter: D2 is reported at 300 and 400 ms.
        assert_eq!(from_scramble.analysis().phases[0].end, ms(500));

        // Without a scramble, or with one the cube was not in, it is read
        // back from the solved cube it ended as, and comes out the same.
        let no_scramble = Solve::restored(record(None, reported(FACE_TURNS), Vec::new()));
        assert_eq!(analyse(&no_scramble), analyse(&from_scramble));
        for problem in [Problem::NotScrambled, Problem::TurnedBeforeStart] {
            let solve = Solve::restored(record(Some(wrong.clone()), reported(FACE_TURNS), vec![problem]));
            assert_eq!(analyse(&solve), analyse(&from_scramble));
        }
        // So it is when the scramble turns out not to lead to a solved cube.
        let solve = Solve::restored(record(Some(wrong.clone()), reported(FACE_TURNS), Vec::new()));
        assert_eq!(analyse(&solve), analyse(&from_scramble));

        // Stopped early, only the scramble says how it started.
        let mut events = reported(FACE_TURNS);
        events.truncate(30);
        let stopped_early = vec![Problem::StoppedEarly { one_turn_left: false }];
        let solve = Solve::restored(record(Some(scramble), events.clone(), stopped_early.clone()));
        assert!(outline(&analyse(&solve)).ends_with("OLL [U F R U R' U' F']; PLL ? [R]"), "{}", outline(&analyse(&solve)));
        for scramble in [None, Some(wrong)] {
            let mut problems = stopped_early.clone();
            problems.extend(scramble.as_ref().map(|_| Problem::NotScrambled));
            let solve = Solve::restored(record(scramble, events.clone(), problems));
            assert_eq!(analyse(&solve).method, Method::Unknown);
        }
    }

    #[test]
    fn how_the_cube_was_picked_up_decides_the_colour() {
        let mut picked_up = record(None, reported(FACE_TURNS), Vec::new());
        picked_up.picked_up = vec![Rotation::new(Axis::Z, 2)];
        let analysis = analyse(&Solve::restored(picked_up));
        assert_eq!(analysis.note, "white cross");
        // The rotation is the first step of the solution, so of the cross.
        assert_eq!(notation(&analysis.phases[0].steps), "z2 R' F D2 L");
        assert_eq!(analysis.phases[0].turns(), 4);
    }

    #[test]
    fn a_solve_with_nothing_to_go_by_is_unknown() {
        let nothing = Solve::restored(record(Some(Scramble::parse("R U F").unwrap()), Vec::new(), Vec::new()));
        assert_eq!(analyse(&nothing).method, Method::Unknown);
        assert!(analyse(&nothing).note.contains("No moves"));

        let mut holed = record(None, reported(FACE_TURNS), Vec::new());
        holed.lost_moves = true;
        let analysis = analyse(&Solve::restored(holed));
        assert_eq!(analysis.method, Method::Unknown);
        assert!(analysis.note.contains("lost"));
    }
}
