//! The logbook against a real file: solving, closing, and opening again.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use cube::analysis::READING;
use cube::cases::{Case, Pll, Set};
use cube::logbook::Logbook;
use cube::moves::{Face, Move};
use cube::orientation::Orientation;
use cube::penalty::Problem;
use cube::state::CubeState;
use cube::store::Store;

/// A file name of this test's own, in a directory that is not there yet.
fn fresh(name: &str) -> PathBuf {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("logbook-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&directory).ok();
    directory.join("solves.db")
}

fn open(path: &Path) -> Logbook {
    let book = Logbook::open(Some(path.to_path_buf()));
    assert_eq!(book.error(), None);
    book
}

/// Times a solve of `ms` milliseconds the way the window does: keys, then saving.
fn solve(book: &mut Logbook, now: &mut Instant, ms: u64) {
    book.session.key_down(true, *now, SystemTime::now());
    *now += Duration::from_millis(400);
    assert!(book.session.start_key_up(*now));
    *now += Duration::from_millis(ms);
    assert!(book.session.key_down(false, *now, SystemTime::now()));
    book.save_changes();
    *now += Duration::from_secs(3);
}

fn times(book: &Logbook) -> Vec<u128> {
    book.session.solves().iter().map(|solve| solve.time.as_millis()).collect()
}

fn names(book: &Logbook) -> Vec<&str> {
    book.sessions().iter().map(|session| session.name.as_str()).collect()
}

#[test]
fn solves_and_their_figures_are_there_next_time() {
    let path = fresh("solves");
    let mut now = Instant::now();
    {
        let mut book = open(&path);
        assert_eq!(names(&book), ["Session 1"], "a new file starts with a session to solve into");
        for ms in [10_000, 12_000, 11_000, 30_000, 5_000, 11_000] {
            solve(&mut book, &mut now, ms);
        }
        assert_eq!(book.stats().ao5.last().unwrap().unwrap().to_string(), "11.33");
    }
    let book = open(&path);
    assert_eq!(times(&book), [10_000, 12_000, 11_000, 30_000, 5_000, 11_000]);
    assert_eq!(book.stats().best, Some(Duration::from_secs(5)));
    assert_eq!(book.stats().best_ao5, Some(Duration::from_secs(11)));
    assert_eq!(book.stats().mean, Some(Duration::from_millis(13_170)));
    assert_eq!(book.stats().ao5.iter().flatten().count(), 2);
}

#[test]
fn a_deleted_solve_stays_deleted() {
    let path = fresh("delete");
    let mut now = Instant::now();
    {
        let mut book = open(&path);
        for ms in [10_000, 99_000, 12_000] {
            solve(&mut book, &mut now, ms);
        }
        assert!(book.delete_solve(1));
        assert!(!book.delete_solve(7));
        assert_eq!(times(&book), [10_000, 12_000]);
        assert_eq!(book.stats().mean, Some(Duration::from_secs(11)));
        // The list and the file still agree about which solve is which.
        solve(&mut book, &mut now, 14_000);
        assert!(book.delete_solve(0));
    }
    assert_eq!(times(&open(&path)), [12_000, 14_000]);
}

#[test]
fn sessions_are_kept_apart_and_the_one_on_show_is_remembered() {
    let path = fresh("sessions");
    let mut now = Instant::now();
    {
        let mut book = open(&path);
        solve(&mut book, &mut now, 10_000);
        assert!(book.new_session());
        assert_eq!((names(&book), book.current()), (vec!["Session 1", "Session 2"], 1));
        assert_eq!(times(&book), [0u128; 0], "a new session starts empty");
        solve(&mut book, &mut now, 20_000);
        solve(&mut book, &mut now, 21_000);
        book.rename_session("  One-handed ");
        book.rename_session("   ");
        assert_eq!(names(&book), ["Session 1", "One-handed"]);

        assert!(book.show_session(0));
        assert_eq!(times(&book), [10_000]);
        assert_eq!(book.stats().counted, 1);
        solve(&mut book, &mut now, 11_000);
        assert!(book.show_session(1));
        assert_eq!(times(&book), [20_000, 21_000]);
        assert!(!book.show_session(5));
    }
    let mut book = open(&path);
    assert_eq!((names(&book), book.current()), (vec!["Session 1", "One-handed"], 1));
    assert_eq!(times(&book), [20_000, 21_000]);
    assert!(book.show_session(0));
    assert_eq!(times(&book), [10_000, 11_000]);
    // A name that is free again is not handed out twice.
    assert!(book.new_session());
    assert_eq!(names(&book)[2], "Session 3");
}

#[test]
fn a_solve_altered_just_after_the_stop_is_stored_as_altered() {
    let path = fresh("altered");
    let mut now = Instant::now();
    {
        let mut book = open(&path);
        book.session.cube_synced(CubeState::SOLVED, now);
        solve(&mut book, &mut now, 8_000);
        assert_eq!(book.session.solves()[0].problems, []);
        // A turn 200 ms after the stop: the cube was not at rest. (`solve` moved the clock on three seconds.)
        let mut cube = CubeState::SOLVED;
        let turn = Move::new(Face::U, false);
        cube.apply(turn);
        book.session.cube_turned(turn, cube, Orientation::HOME, now - Duration::from_millis(2_800));
        book.save_changes();
        assert_eq!(book.session.solves()[0].problems, [Problem::TurnedAfterStop { one_turn_off: true }]);
    }
    let book = open(&path);
    assert_eq!(times(&book), [8_000]);
    assert_eq!(book.session.solves()[0].problems, [Problem::TurnedAfterStop { one_turn_off: true }]);
    assert_eq!(book.session.solves()[0].after_stop.len(), 1);
    assert_eq!(book.stats().best, Some(Duration::from_secs(10)), "the penalty is part of the time");
}

#[test]
fn the_session_cannot_be_changed_under_a_running_solve() {
    let path = fresh("running");
    let mut now = Instant::now();
    let mut book = open(&path);
    solve(&mut book, &mut now, 10_000);
    assert!(book.new_session());
    book.session.key_down(true, now, SystemTime::now());
    now += Duration::from_millis(400);
    assert!(book.session.start_key_up(now));
    assert!(!book.show_session(0));
    assert!(!book.new_session() && book.current() == 1);
}

#[test]
fn without_a_usable_file_the_timer_still_works_and_says_so() {
    // A directory cannot be made underneath a file.
    let blocker = fresh("blocked").with_file_name("blocker");
    std::fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    std::fs::write(&blocker, "in the way").unwrap();
    let mut book = Logbook::open(Some(blocker.join("solves.db")));
    assert!(book.error().is_some());
    assert!(book.sessions().is_empty());

    let mut now = Instant::now();
    solve(&mut book, &mut now, 10_000);
    solve(&mut book, &mut now, 12_000);
    assert_eq!(times(&book), [10_000, 12_000]);
    assert_eq!(book.stats().mean, Some(Duration::from_secs(11)));
    assert!(book.delete_solve(0));
    assert!(!book.new_session());
    assert!(book.error().is_some(), "and goes on saying so");
}

/// Times a solve made on a cube: these face turns, a tenth of a second
/// apart, from wherever they have to start to end solved.
fn solve_on_cube(book: &mut Logbook, now: &mut Instant, turns: &str) {
    let turns: Vec<Move> = turns
        .split_whitespace()
        .flat_map(|word| {
            let face = Face::ALL.into_iter().find(|face| word.starts_with(face.letter())).unwrap();
            std::iter::repeat_n(Move::new(face, word.ends_with('\'')), if word.ends_with('2') { 2 } else { 1 })
        })
        .collect();
    let mut cube = CubeState::SOLVED;
    turns.iter().rev().for_each(|turn| cube.apply(Move::new(turn.face, !turn.prime)));
    book.session.cube_synced(cube, *now);

    book.session.key_down(true, *now, SystemTime::now());
    *now += Duration::from_millis(400);
    assert!(book.session.start_key_up(*now));
    for turn in turns {
        *now += Duration::from_millis(100);
        cube.apply(turn);
        book.session.cube_turned(turn, cube, Orientation::HOME, *now);
    }
    assert!(cube.is_solved());
    *now += Duration::from_millis(200);
    assert!(book.session.key_down(false, *now, SystemTime::now()));
    book.save_changes();
    *now += Duration::from_secs(3);
}

/// A cross, four pairs each of a different case, an orientation and a T permutation.
const SOLVE: &str = "R' F D2 L U R U' R' U' L' U L U R' U' R U2 L U L' U F R U R' U' F' R U R' U' R' F R2 U' R' U' R U R' F' U2";
const T_PERM: &str = "R U R' U' R' F R2 U' R' U' R U R' F'";

#[test]
fn the_cases_solves_meet_are_kept_to_be_looked_up() {
    let path = fresh("cases");
    let mut now = Instant::now();
    let counts = |book: &mut Logbook| -> Vec<(Set, Option<Case>, usize)> {
        book.case_totals().into_iter().map(|totals| (totals.set, totals.case, totals.count)).collect()
    };
    let once = [
        (Set::F2l, Some(Case::F2l(1)), 1),
        (Set::F2l, Some(Case::F2l(2)), 1),
        (Set::F2l, Some(Case::F2l(3)), 1),
        (Set::F2l, Some(Case::F2l(4)), 1),
        (Set::Oll, Some(Case::Oll(45)), 1),
        (Set::Pll, Some(Case::Pll(Pll::T)), 1),
    ];
    {
        let mut book = open(&path);
        assert_eq!(counts(&mut book), []);
        solve_on_cube(&mut book, &mut now, SOLVE);
        assert_eq!(counts(&mut book), once);
        let found = book.occurrences(Set::Pll, Some(Case::Pll(Pll::T)), None, 10);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].session.as_str(), found[0].met.moves.as_str()), ("Session 1", "R U R' U' R' F R2 U' R' U' R U R' F' U2"));
        // Fifteen turns, two of them half turns that the cube reports as two each.
        assert_eq!((found[0].met.turns, found[0].met.time), (15, Duration::from_millis(1_700)));

        // A solve in another session counts too; a deleted one no longer does.
        assert!(book.new_session());
        solve_on_cube(&mut book, &mut now, SOLVE);
        solve_on_cube(&mut book, &mut now, SOLVE);
        assert_eq!(counts(&mut book)[5], (Set::Pll, Some(Case::Pll(Pll::T)), 3));
        assert!(book.delete_solve(0));
        assert_eq!(counts(&mut book)[5], (Set::Pll, Some(Case::Pll(Pll::T)), 2));
        assert_eq!(book.occurrences(Set::Pll, Some(Case::Pll(Pll::T)), None, 10).iter().map(|found| found.session.as_str()).collect::<Vec<_>>(), ["Session 2", "Session 1"]);
        assert!(book.delete_solve(0));
    }
    // There next time, without being worked out again.
    assert_eq!(counts(&mut open(&path)), once);

    // What was kept by an earlier way of reading, or never kept at all, is
    // made anew on opening.
    {
        let store = Store::open(&path).unwrap();
        let stale: Vec<_> = store.unread(READING - 1).unwrap().into_iter().map(|(id, _)| (id, Vec::new())).collect();
        assert_eq!(stale.len(), 1);
        store.keep_readings(READING - 1, &stale).unwrap();
        assert_eq!(store.case_totals().unwrap(), []);
    }
    assert_eq!(counts(&mut open(&path)), once);
}

#[test]
fn what_was_done_about_a_case_is_kept_and_can_be_written_down() {
    let path = fresh("algorithms");
    let mut now = Instant::now();
    let t_perm = Case::Pll(Pll::T);
    let shown = |book: &mut Logbook| -> Vec<(String, bool, usize)> {
        book.algorithms(t_perm).into_iter().map(|used| (used.text().to_owned(), used.yours.is_some(), used.count)).collect()
    };
    {
        let mut book = open(&path);
        solve_on_cube(&mut book, &mut now, SOLVE);
        assert!(book.new_session());
        solve_on_cube(&mut book, &mut now, SOLVE);
        // Without the turn of the top that finished the solve: that is no part of it.
        assert_eq!(shown(&mut book), [(T_PERM.to_owned(), false, 2)]);
        let turns = book.algorithms(t_perm)[0].turns.clone();
        let found = book.occurrences(Set::Pll, Some(t_perm), Some(&turns), 10);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].met.algorithm.as_ref().map(|made| made.written.as_str()), Some(T_PERM));
        // Each pair was put in in its own way, too.
        for pair in 1..=4 {
            let used = book.algorithms(Case::F2l(pair));
            assert_eq!((used.len(), used[0].count, used[0].turns.is_empty()), (1, 2, false), "pair {pair}");
        }

        // Written the user's way it is the same algorithm, shown their way.
        let grouped = "(R U R' U') R' F R2 U' R' U' (R U R' F')";
        assert_eq!(book.write_algorithm(t_perm, &format!("  y {grouped} U "), Some(&turns)), Ok(turns.clone()));
        assert_eq!(shown(&mut book), [(format!("y {grouped} U"), true, 2)]);
        assert_eq!(book.write_algorithm(t_perm, grouped, Some(&turns)), Ok(turns.clone()));
        assert_eq!(shown(&mut book), [(grouped.to_owned(), true, 2)]);

        // What does not solve the case is not written down, and says why.
        assert!(book.write_algorithm(t_perm, "R U R' U'", None).unwrap_err().contains("does not solve"));
        assert!(book.write_algorithm(t_perm, "R U R' W", None).unwrap_err().contains("\"W\""));
        // Another algorithm for the case goes beside it, never used so far.
        let other = "R2 U R2 U' R2 U' D R2 U' R2 U R2 D'";
        let others = book.write_algorithm(t_perm, other, None).unwrap();
        assert_ne!(others, turns);
        assert_eq!(shown(&mut book), [(grouped.to_owned(), true, 2), (other.to_owned(), true, 0)]);
        // Written over as something else, it is that instead.
        assert_eq!(book.write_algorithm(t_perm, T_PERM, Some(&others)), Ok(turns.clone()));
        assert_eq!(shown(&mut book), [(T_PERM.to_owned(), true, 2)]);
        book.write_algorithm(t_perm, other, None).unwrap();

        // A time it came up leads back to its solve, whichever session that is in.
        assert_eq!((book.current(), found[1].session.as_str()), (1, "Session 1"));
        assert_eq!(book.find_solve(found[1].session_id, found[1].solve), Some(0));
        assert_eq!(book.current(), 0);
        assert_eq!(book.find_solve(found[0].session_id, found[0].solve), Some(0));
        assert_eq!(book.current(), 1);
        assert!(book.delete_solve(0));
        assert_eq!(book.find_solve(found[0].session_id, found[0].solve), None);
    }
    // All still there next time; forgetting what was written leaves what was done.
    let mut book = open(&path);
    let other = "R2 U R2 U' R2 U' D R2 U' R2 U R2 D'";
    assert_eq!(shown(&mut book), [(T_PERM.to_owned(), true, 1), (other.to_owned(), true, 0)]);
    for used in book.algorithms(t_perm) {
        book.forget_algorithm(t_perm, &used.turns);
    }
    assert_eq!(shown(&mut book), [(T_PERM.to_owned(), false, 1)]);
}
