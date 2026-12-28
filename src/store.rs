//! Solves kept between sittings, in one SQLite file.
//!
//! What is stored of a solve is what was observed: the time, the scramble,
//! every turn and rotation the cube reported with its timestamp, and the
//! problems as judged on the spot. Anything that can be worked out from
//! those, such as the written solution, is worked out again on loading, so
//! it improves as the working-out does.
//!
//! One thing that is worked out is kept all the same: which cases each
//! solve met, a row for each in `stages`, so that every time a case came up
//! can be found without reading every solve again. A solve's rows are made
//! again whenever the way of reading solves has changed since they were.
//!
//! The file is ordinary SQLite and meant to be readable with other tools.
//! Times are integers: microseconds for durations, milliseconds since 1970
//! for dates. Lists are JSON text.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::Error;
use crate::analysis::{How, Met};
use crate::cases::{Case, Set};
use crate::orientation::Rotation;
use crate::penalty::{self, Outcome, Problem};
use crate::scramble::Scramble;
use crate::session::SolveRecord;
use crate::solution::{Action, Recorded};

/// The layout of the file. Raised whenever the tables change shape, with a
/// step added to [`Store::prepare`] that brings an older file up to date.
const VERSION: i64 = 2;

const TABLES: &str = "
CREATE TABLE sessions (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    created_ms  INTEGER NOT NULL
);
CREATE TABLE solves (
    id            INTEGER PRIMARY KEY,
    session_id    INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    -- When the timer stopped.
    finished_ms   INTEGER NOT NULL,
    -- As timed, before penalties.
    time_us       INTEGER NOT NULL,
    -- The penalties that `problems` adds up to, repeated here for querying.
    plus_seconds  INTEGER NOT NULL,
    dnf           INTEGER NOT NULL,
    scramble      TEXT,
    -- Rotations from the scrambling position to how the cube was held at the start.
    picked_up     TEXT NOT NULL,
    -- JSON: [{\"problem\": \"stopped_early\", \"one_turn_left\": true}, ...]
    problems      TEXT NOT NULL,
    -- JSON: [[microseconds since the start, \"R'\"], ...] as the cube reported them.
    events        TEXT NOT NULL,
    -- The same, for turns made in the moment after the stop.
    after_stop    TEXT NOT NULL,
    lost_moves    INTEGER NOT NULL
);
CREATE INDEX solves_by_session ON solves (session_id, id);
CREATE TABLE settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);
";

/// What layout 2 adds to layout 1.
const STAGES: &str = "
-- The cases the solves met: a row for each time a stage whose cases have
-- names came up and was dealt with. All of it follows from `solves`.
CREATE TABLE stages (
    solve_id  INTEGER NOT NULL REFERENCES solves(id) ON DELETE CASCADE,
    -- Its place among the solve's rows, in the order things happened.
    position  INTEGER NOT NULL,
    -- 'F2L', 'OLL' or 'PLL'.
    stage     TEXT NOT NULL,
    -- The case, by its number or its letters; 'skip' if there was nothing to do.
    name      TEXT NOT NULL,
    -- 'one_look'; or 'two_looks', and then the second look has the next
    -- row, marked 'second_look', for the case the first look left.
    how       TEXT NOT NULL,
    -- Since the start of the solve.
    start_us  INTEGER NOT NULL,
    time_us   INTEGER NOT NULL,
    turns     INTEGER NOT NULL,
    -- As written in the solution.
    moves     TEXT NOT NULL,
    PRIMARY KEY (solve_id, position)
);
CREATE INDEX stages_by_case ON stages (stage, name);
-- Which way of reading solves a solve's rows in `stages` come from. 0 if none.
ALTER TABLE solves ADD COLUMN reading INTEGER NOT NULL DEFAULT 0;
";

/// What a skip is called in `stages.name`.
const SKIP: &str = "skip";

/// A named list of solves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSession {
    pub id: i64,
    pub name: String,
}

/// The figures for one case, over every time it was met.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaseTotals {
    pub set: Set,
    /// `None` for the times there was nothing to do.
    pub case: Option<Case>,
    pub count: usize,
    /// All the times added up.
    pub time: Duration,
    pub best: Duration,
    /// All the turns added up.
    pub turns: usize,
}

impl CaseTotals {
    pub fn mean(&self) -> Duration {
        self.time / self.count.max(1) as u32
    }

    pub fn mean_turns(&self) -> f32 {
        self.turns as f32 / self.count.max(1) as f32
    }

    /// Turns a second over all of them together.
    pub fn tps(&self) -> Option<f32> {
        crate::analysis::tps(self.turns, self.time)
    }
}

/// One time a case was met, and the solve it was met in.
#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub solve: i64,
    pub session: String,
    /// When that solve's timer stopped.
    pub finished: SystemTime,
    /// That solve's time as timed, before penalties.
    pub solve_time: Duration,
    pub met: Met,
}

pub struct Store {
    db: Connection,
}

impl Store {
    /// Where the file goes unless told otherwise: the user's data directory.
    pub fn default_path() -> Option<PathBuf> {
        let from = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let data = from("XDG_DATA_HOME").or_else(|| Some(from("HOME")?.join(".local/share")))?;
        Some(data.join("cube").join("solves.db"))
    }

    /// Opens the file, making it and the directories above it if need be.
    pub fn open(path: &Path) -> Result<Self, Error> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let db = Connection::open(path)?;
        // Survive a crash without waiting on the disk for every solve.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        Self::prepare(db)
    }

    /// A store that lives and dies with the program, for trying things out.
    pub fn in_memory() -> Result<Self, Error> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self, Error> {
        db.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        // What it takes to bring a file of each layout up to date.
        let steps: &[&str] = match version {
            0 => &[TABLES, STAGES],
            1 => &[STAGES],
            VERSION => &[],
            newer => return Err(format!("the file was written by a newer version of this program (layout {newer}, this one knows {VERSION})").into()),
        };
        if !steps.is_empty() {
            let setup = db.unchecked_transaction()?;
            steps.iter().try_for_each(|step| setup.execute_batch(step))?;
            setup.pragma_update(None, "user_version", VERSION)?;
            setup.commit()?;
        }
        Ok(Self { db })
    }

    /// Oldest first.
    pub fn sessions(&self) -> Result<Vec<StoredSession>, Error> {
        let mut query = self.db.prepare("SELECT id, name FROM sessions ORDER BY id")?;
        let sessions = query.query_map([], |row| Ok(StoredSession { id: row.get(0)?, name: row.get(1)? }))?;
        Ok(sessions.collect::<Result<_, _>>()?)
    }

    pub fn create_session(&self, name: &str, now: SystemTime) -> Result<StoredSession, Error> {
        self.db.execute("INSERT INTO sessions (name, created_ms) VALUES (?1, ?2)", params![name, unix_ms(now)])?;
        Ok(StoredSession { id: self.db.last_insert_rowid(), name: name.to_owned() })
    }

    pub fn rename_session(&self, id: i64, name: &str) -> Result<(), Error> {
        self.db.execute("UPDATE sessions SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    /// The session that was on show last time, if it still exists.
    pub fn current_session(&self) -> Result<Option<i64>, Error> {
        let sql = "SELECT id FROM sessions WHERE id = (SELECT value FROM settings WHERE key = 'current_session')";
        Ok(self.db.query_row(sql, [], |row| row.get(0)).optional()?)
    }

    pub fn set_current_session(&self, id: i64) -> Result<(), Error> {
        self.db.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('current_session', ?1)", params![id.to_string()])?;
        Ok(())
    }

    /// A session's solves, oldest first, each with the id it is stored under.
    pub fn solves(&self, session: i64) -> Result<Vec<(i64, SolveRecord)>, Error> {
        self.solves_where("session_id = ?1", session)
    }

    /// The solves of every session that are not kept as read in this way:
    /// read in an earlier way, or not at all.
    pub fn unread(&self, reading: i64) -> Result<Vec<(i64, SolveRecord)>, Error> {
        self.solves_where("reading != ?1", reading)
    }

    /// The solves for which `condition` holds of `value`, oldest first.
    fn solves_where(&self, condition: &str, value: i64) -> Result<Vec<(i64, SolveRecord)>, Error> {
        let mut query = self.db.prepare(&format!(
            "SELECT id, finished_ms, time_us, scramble, picked_up, problems, events, after_stop, lost_moves
             FROM solves WHERE {condition} ORDER BY id"
        ))?;
        let mut rows = query.query(params![value])?;
        let mut solves = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let read = || -> Result<SolveRecord, Error> {
                let scramble: Option<String> = row.get(3)?;
                let picked_up: String = row.get(4)?;
                Ok(SolveRecord {
                    finished: UNIX_EPOCH + Duration::from_millis(row.get::<_, i64>(1)?.max(0) as u64),
                    time: Duration::from_micros(row.get::<_, i64>(2)?.max(0) as u64),
                    scramble: scramble.map(|text| Scramble::parse(&text).ok_or(format!("bad scramble: {text}"))).transpose()?,
                    picked_up: picked_up
                        .split_whitespace()
                        .map(|word| Rotation::parse(word).ok_or(format!("bad rotation: {word}")))
                        .collect::<Result<_, _>>()?,
                    problems: problems_from_json(&row.get::<_, String>(5)?)?,
                    events: events_from_json(&row.get::<_, String>(6)?)?,
                    after_stop: events_from_json(&row.get::<_, String>(7)?)?,
                    lost_moves: row.get(8)?,
                })
            };
            solves.push((id, read().map_err(|error| format!("stored solve {id} cannot be read: {error}"))?));
        }
        Ok(solves)
    }

    /// Stores a solve at the end of a session. Returns the id to alter or delete it by.
    pub fn add_solve(&self, session: i64, solve: &SolveRecord) -> Result<i64, Error> {
        let (plus_seconds, dnf) = penalties(solve);
        self.db.execute(
            "INSERT INTO solves (session_id, finished_ms, time_us, plus_seconds, dnf, scramble, picked_up, problems, events, after_stop, lost_moves)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                session,
                unix_ms(solve.finished),
                solve.time.as_micros() as i64,
                plus_seconds,
                dnf,
                solve.scramble.as_ref().map(Scramble::to_string),
                rotations_text(&solve.picked_up),
                problems_json(&solve.problems),
                events_json(&solve.events),
                events_json(&solve.after_stop),
                solve.lost_moves,
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// Stores a solve again, in place of what is there under `id`. What was
    /// kept of how it read no longer holds, and is marked so.
    ///
    pub fn update_solve(&self, id: i64, solve: &SolveRecord) -> Result<(), Error> {
        let (plus_seconds, dnf) = penalties(solve);
        let changed = self.db.execute(
            "UPDATE solves SET finished_ms = ?2, time_us = ?3, plus_seconds = ?4, dnf = ?5, scramble = ?6, picked_up = ?7,
                               problems = ?8, events = ?9, after_stop = ?10, lost_moves = ?11, reading = 0
             WHERE id = ?1",
            params![
                id,
                unix_ms(solve.finished),
                solve.time.as_micros() as i64,
                plus_seconds,
                dnf,
                solve.scramble.as_ref().map(Scramble::to_string),
                rotations_text(&solve.picked_up),
                problems_json(&solve.problems),
                events_json(&solve.events),
                events_json(&solve.after_stop),
                solve.lost_moves,
            ],
        )?;
        if changed == 0 {
            return Err(format!("there is no stored solve {id}").into());
        }
        Ok(())
    }

    /// Takes a solve out, and what was kept of it with it.
    pub fn delete_solve(&self, id: i64) -> Result<(), Error> {
        self.db.execute("DELETE FROM solves WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Keeps the cases these solves met, in place of whatever was kept of
    /// them before, as read in the way numbered `reading`. All or nothing.
    pub fn keep_readings(&self, reading: i64, solves: &[(i64, Vec<Met>)]) -> Result<(), Error> {
        let all = self.db.unchecked_transaction()?;
        for (id, met) in solves {
            all.execute("DELETE FROM stages WHERE solve_id = ?1", params![id])?;
            for (position, met) in met.iter().enumerate() {
                all.execute(
                    "INSERT INTO stages (solve_id, position, stage, name, how, start_us, time_us, turns, moves)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        id,
                        position as i64,
                        met.set.name(),
                        met.case.map_or(SKIP.to_owned(), Case::short),
                        how_text(met.how),
                        met.start.as_micros() as i64,
                        met.time.as_micros() as i64,
                        met.turns as i64,
                        met.moves,
                    ],
                )?;
            }
            all.execute("UPDATE solves SET reading = ?2 WHERE id = ?1", params![id, reading])?;
        }
        all.commit()?;
        Ok(())
    }

    /// The figures for every case that was ever met, over all sessions.
    pub fn case_totals(&self) -> Result<Vec<CaseTotals>, Error> {
        let mut query = self.db.prepare(
            "SELECT stage, name, COUNT(*), SUM(time_us), MIN(time_us), SUM(turns) FROM stages GROUP BY stage, name ORDER BY stage, name",
        )?;
        let mut rows = query.query([])?;
        let mut totals = Vec::new();
        while let Some(row) = rows.next()? {
            let (set, case) = case_from_text(&row.get::<_, String>(0)?, &row.get::<_, String>(1)?)?;
            totals.push(CaseTotals {
                set,
                case,
                count: row.get::<_, i64>(2)? as usize,
                time: micros(row.get(3)?),
                best: micros(row.get(4)?),
                turns: row.get::<_, i64>(5)? as usize,
            });
        }
        Ok(totals)
    }

    /// The times a case was met, or with `None` the times its stage was
    /// skipped: the latest first, and `most` of them at most.
    pub fn occurrences(&self, set: Set, case: Option<Case>, most: usize) -> Result<Vec<Occurrence>, Error> {
        let mut query = self.db.prepare(
            "SELECT solves.id, sessions.name, solves.finished_ms, solves.time_us,
                    stages.how, stages.start_us, stages.time_us, stages.turns, stages.moves
             FROM stages JOIN solves ON solves.id = stages.solve_id JOIN sessions ON sessions.id = solves.session_id
             WHERE stages.stage = ?1 AND stages.name = ?2
             ORDER BY solves.finished_ms DESC, solves.id DESC, stages.position DESC LIMIT ?3",
        )?;
        let mut rows = query.query(params![set.name(), case.map_or(SKIP.to_owned(), Case::short), most as i64])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(Occurrence {
                solve: row.get(0)?,
                session: row.get(1)?,
                finished: UNIX_EPOCH + Duration::from_millis(row.get::<_, i64>(2)?.max(0) as u64),
                solve_time: micros(row.get(3)?),
                met: Met {
                    set,
                    case,
                    how: how_from_text(&row.get::<_, String>(4)?)?,
                    start: micros(row.get(5)?),
                    time: micros(row.get(6)?),
                    turns: row.get::<_, i64>(7)? as usize,
                    moves: row.get(8)?,
                },
            });
        }
        Ok(found)
    }
}

fn micros(stored: i64) -> Duration {
    Duration::from_micros(stored.max(0) as u64)
}

fn how_text(how: How) -> &'static str {
    match how {
        How::OneLook => "one_look",
        How::TwoLooks => "two_looks",
        How::SecondLook => "second_look",
    }
}

fn how_from_text(text: &str) -> Result<How, Error> {
    [How::OneLook, How::TwoLooks, How::SecondLook].into_iter().find(|&how| how_text(how) == text).ok_or_else(|| format!("bad look: {text}").into())
}

fn case_from_text(stage: &str, name: &str) -> Result<(Set, Option<Case>), Error> {
    let bad = || format!("bad case: {stage} {name}");
    let set = Set::named(stage).ok_or_else(bad)?;
    let case = if name == SKIP { None } else { Some(Case::named(set, name).ok_or_else(bad)?) };
    Ok((set, case))
}

fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

fn penalties(solve: &SolveRecord) -> (i64, bool) {
    match penalty::outcome(solve.time, &solve.problems) {
        Outcome::Time { added, .. } => (added as i64, false),
        Outcome::Dnf => (0, true),
    }
}

fn rotations_text(rotations: &[Rotation]) -> String {
    rotations.iter().map(Rotation::to_string).collect::<Vec<_>>().join(" ")
}

fn events_json(events: &[Recorded]) -> String {
    Value::from_iter(events.iter().map(|event| json!([event.at.as_micros() as u64, event.action.to_string()]))).to_string()
}

fn events_from_json(text: &str) -> Result<Vec<Recorded>, Error> {
    let bad = |what: &Value| format!("bad event: {what}");
    let list: Vec<Value> = serde_json::from_str(text)?;
    let event = |item: &Value| {
        let (at, action) = (item.get(0)?.as_u64()?, item.get(1)?.as_str()?);
        Some(Recorded { at: Duration::from_micros(at), action: Action::parse(action)? })
    };
    list.iter().map(|item| event(item).ok_or_else(|| bad(item).into())).collect()
}

fn problems_json(problems: &[Problem]) -> String {
    let problem = |problem: &Problem| match *problem {
        Problem::LongInspection { took } => json!({"problem": "long_inspection", "took_ms": took.as_millis() as u64}),
        Problem::TurnedBeforeStart => json!({"problem": "turned_before_start"}),
        Problem::NotScrambled => json!({"problem": "not_scrambled"}),
        Problem::StoppedEarly { one_turn_left } => json!({"problem": "stopped_early", "one_turn_left": one_turn_left}),
        Problem::TurnedAfterStop { one_turn_off } => json!({"problem": "turned_after_stop", "one_turn_off": one_turn_off}),
    };
    Value::from_iter(problems.iter().map(problem)).to_string()
}

fn problems_from_json(text: &str) -> Result<Vec<Problem>, Error> {
    let list: Vec<Value> = serde_json::from_str(text)?;
    let problem = |item: &Value| {
        Some(match item.get("problem")?.as_str()? {
            "long_inspection" => Problem::LongInspection { took: Duration::from_millis(item.get("took_ms")?.as_u64()?) },
            "turned_before_start" => Problem::TurnedBeforeStart,
            "not_scrambled" => Problem::NotScrambled,
            "stopped_early" => Problem::StoppedEarly { one_turn_left: item.get("one_turn_left")?.as_bool()? },
            "turned_after_stop" => Problem::TurnedAfterStop { one_turn_off: item.get("one_turn_off")?.as_bool()? },
            _ => return None,
        })
    };
    list.iter().map(|item| problem(item).ok_or_else(|| format!("bad problem: {item}").into())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moves::{Face, Move};
    use crate::orientation::Axis;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// A solve with something in every field.
    fn solve(seconds: f64) -> SolveRecord {
        let event = |micros, action| Recorded { at: Duration::from_micros(micros), action };
        SolveRecord {
            finished: at(1_800_000_000) + Duration::from_millis(123),
            time: Duration::from_secs_f64(seconds),
            scramble: Scramble::parse("R U2 F' D B2 L'"),
            events: vec![
                event(120_456, Action::Turn(Move::new(Face::R, true))),
                event(250_001, Action::Rotation(Rotation::new(Axis::X, 3))),
                event(9_999_999, Action::Turn(Move::new(Face::U, false))),
            ],
            lost_moves: true,
            problems: vec![
                Problem::LongInspection { took: Duration::from_millis(16_250) },
                Problem::StoppedEarly { one_turn_left: true },
            ],
            after_stop: vec![event(12_500_000, Action::Turn(Move::new(Face::B, false)))],
            picked_up: vec![Rotation::new(Axis::Z, 2), Rotation::new(Axis::Y, 1)],
        }
    }

    fn plain(seconds: f64) -> SolveRecord {
        SolveRecord {
            finished: at(1_800_000_000),
            time: Duration::from_secs_f64(seconds),
            scramble: None,
            events: Vec::new(),
            lost_moves: false,
            problems: Vec::new(),
            after_stop: Vec::new(),
            picked_up: Vec::new(),
        }
    }

    #[test]
    fn a_solve_comes_back_exactly_as_it_went_in() {
        let store = Store::in_memory().unwrap();
        let session = store.create_session("Main", at(1)).unwrap();
        let (full, bare) = (solve(12.345678), plain(9.87));
        let ids = [store.add_solve(session.id, &full).unwrap(), store.add_solve(session.id, &bare).unwrap()];
        assert_eq!(store.solves(session.id).unwrap(), [(ids[0], full), (ids[1], bare)]);
    }

    #[test]
    fn every_kind_of_problem_can_be_stored() {
        let problems = vec![
            Problem::LongInspection { took: Duration::from_millis(17_001) },
            Problem::TurnedBeforeStart,
            Problem::NotScrambled,
            Problem::StoppedEarly { one_turn_left: false },
            Problem::StoppedEarly { one_turn_left: true },
            Problem::TurnedAfterStop { one_turn_off: false },
            Problem::TurnedAfterStop { one_turn_off: true },
        ];
        assert_eq!(problems_from_json(&problems_json(&problems)).unwrap(), problems);
        assert!(problems_from_json(r#"[{"problem": "bad_weather"}]"#).is_err());
        assert!(events_from_json(r#"[[12, "R2"]]"#).is_err());
    }

    #[test]
    fn sessions_keep_their_solves_apart() {
        let store = Store::in_memory().unwrap();
        let (first, second) = (store.create_session("One", at(1)).unwrap(), store.create_session("Two", at(2)).unwrap());
        store.add_solve(first.id, &plain(10.0)).unwrap();
        store.add_solve(second.id, &plain(20.0)).unwrap();
        store.add_solve(first.id, &plain(11.0)).unwrap();
        let times = |session: &StoredSession| -> Vec<u64> {
            store.solves(session.id).unwrap().iter().map(|(_, solve)| solve.time.as_secs()).collect()
        };
        assert_eq!((times(&first), times(&second)), (vec![10, 11], vec![20]));

        store.rename_session(second.id, "Second").unwrap();
        let names: Vec<String> = store.sessions().unwrap().into_iter().map(|session| session.name).collect();
        assert_eq!(names, ["One", "Second"]);
    }

    #[test]
    fn solves_can_be_altered_and_deleted() {
        let store = Store::in_memory().unwrap();
        let session = store.create_session("Main", at(1)).unwrap();
        let ids: Vec<i64> = [10.0, 11.0, 12.0].iter().map(|&time| store.add_solve(session.id, &plain(time)).unwrap()).collect();

        let mut altered = plain(11.0);
        altered.problems.push(Problem::TurnedAfterStop { one_turn_off: true });
        store.update_solve(ids[1], &altered).unwrap();
        assert_eq!(store.solves(session.id).unwrap()[1], (ids[1], altered));
        assert!(store.update_solve(9999, &plain(1.0)).is_err());

        store.delete_solve(ids[0]).unwrap();
        let left: Vec<i64> = store.solves(session.id).unwrap().iter().map(|(id, _)| *id).collect();
        assert_eq!(left, ids[1..]);
    }

    fn met(case: Case, how: How, ms: u64, turns: usize, moves: &str) -> Met {
        Met { set: case.set(), case: Some(case), how, start: Duration::from_millis(2_000), time: Duration::from_millis(ms), turns, moves: moves.to_owned() }
    }

    #[test]
    fn the_cases_solves_met_are_kept_and_found_by_case() {
        let store = Store::in_memory().unwrap();
        let session = store.create_session("Main", at(1)).unwrap();
        let mut later = plain(11.0);
        later.finished += Duration::from_secs(60);
        let ids = [store.add_solve(session.id, &plain(10.0)).unwrap(), store.add_solve(session.id, &later).unwrap()];
        assert_eq!(store.unread(3).unwrap().len(), 2);
        assert_eq!(store.case_totals().unwrap(), []);

        let sune = met(Case::Oll(27), How::OneLook, 1_000, 7, "R U R' U R U2 R'");
        let skip = Met { set: Set::Pll, case: None, how: How::OneLook, start: Duration::from_secs(3), time: Duration::ZERO, turns: 0, moves: String::new() };
        let first = vec![met(Case::F2l(4), How::OneLook, 800, 3, "R U R'"), sune.clone(), skip.clone()];
        let slower = met(Case::Oll(27), How::SecondLook, 2_000, 9, "U2 R U R' U R U2 R'");
        let second = vec![met(Case::Oll(3), How::TwoLooks, 3_500, 16, "F R U R' U' F' U2 R U R' U R U2 R'"), slower.clone(), met(Case::Pll(crate::cases::Pll::Ga), How::OneLook, 2_500, 15, "x")];
        store.keep_readings(3, &[(ids[0], first), (ids[1], second.clone())]).unwrap();
        assert_eq!(store.unread(3).unwrap(), []);
        assert_eq!(store.unread(4).unwrap().len(), 2, "a newer way of reading leaves them all to be read again");

        let totals = store.case_totals().unwrap();
        let of = |set: Set, case: Option<Case>| *totals.iter().find(|totals| (totals.set, totals.case) == (set, case)).unwrap();
        assert_eq!(totals.len(), 5);
        let sunes = of(Set::Oll, Some(Case::Oll(27)));
        assert_eq!((sunes.count, sunes.time, sunes.best, sunes.turns), (2, Duration::from_secs(3), Duration::from_secs(1), 16));
        assert_eq!((sunes.mean(), sunes.mean_turns(), sunes.tps()), (Duration::from_millis(1_500), 8.0, Some(16.0 / 3.0)));
        assert_eq!((of(Set::Pll, None).count, of(Set::Pll, None).tps()), (1, None));

        // The latest first, each with the solve it was in.
        let found = store.occurrences(Set::Oll, Some(Case::Oll(27)), 10).unwrap();
        assert_eq!(found.iter().map(|found| (found.solve, found.solve_time.as_secs(), found.met.clone())).collect::<Vec<_>>(), [(ids[1], 11, slower), (ids[0], 10, sune)]);
        assert_eq!((found[0].session.as_str(), found[0].finished), ("Main", later.finished));
        assert_eq!(store.occurrences(Set::Oll, Some(Case::Oll(27)), 1).unwrap().len(), 1);
        assert_eq!(store.occurrences(Set::Pll, None, 10).unwrap()[0].met, skip);
        assert_eq!(store.occurrences(Set::Oll, Some(Case::Oll(1)), 10).unwrap(), []);

        // Kept again, it replaces what was kept. Altered, it is to be read again. Deleted, it is gone.
        store.keep_readings(3, &[(ids[0], Vec::new())]).unwrap();
        assert_eq!(store.case_totals().unwrap().len(), 3);
        store.update_solve(ids[0], &plain(10.5)).unwrap();
        assert_eq!(store.unread(3).unwrap().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [ids[0]]);
        store.delete_solve(ids[1]).unwrap();
        assert_eq!(store.case_totals().unwrap(), []);
    }

    #[test]
    fn a_file_of_an_earlier_layout_is_brought_up_to_date() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(TABLES).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db.execute_batch(
            "INSERT INTO sessions (id, name, created_ms) VALUES (1, 'Old', 5);
             INSERT INTO solves (session_id, finished_ms, time_us, plus_seconds, dnf, scramble, picked_up, problems, events, after_stop, lost_moves)
             VALUES (1, 1000, 9870000, 0, 0, NULL, 'x2 y', '[]', '[[100, \"R\"]]', '[]', 0);",
        )
        .unwrap();

        let store = Store::prepare(db).unwrap();
        let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, VERSION);
        // What was there is still there, and waiting to be read.
        let solves = store.solves(1).unwrap();
        assert_eq!((solves.len(), solves[0].1.time, solves[0].1.events.len(), solves[0].1.picked_up.len()), (1, Duration::from_millis(9_870), 1, 2));
        assert_eq!(store.unread(1).unwrap(), solves);
        store.keep_readings(1, &[(solves[0].0, vec![met(Case::F2l(1), How::OneLook, 500, 4, "U R U' R'")])]).unwrap();
        assert_eq!((store.unread(1).unwrap().len(), store.case_totals().unwrap().len()), (0, 1));
    }

    #[test]
    fn penalties_are_also_stored_as_plain_numbers() {
        let store = Store::in_memory().unwrap();
        let session = store.create_session("Main", at(1)).unwrap();
        store.add_solve(session.id, &solve(12.0)).unwrap();
        let mut dnf = plain(8.0);
        dnf.problems.push(Problem::TurnedBeforeStart);
        store.add_solve(session.id, &dnf).unwrap();
        let mut query = store.db.prepare("SELECT time_us, plus_seconds, dnf FROM solves ORDER BY id").unwrap();
        let rows: Vec<(i64, i64, bool)> =
            query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap().map(Result::unwrap).collect();
        // The long inspection and the early stop are two seconds each.
        assert_eq!(rows, [(12_000_000, 4, false), (8_000_000, 0, true)]);
    }

    #[test]
    fn the_session_on_show_is_remembered() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.current_session().unwrap(), None);
        let (first, second) = (store.create_session("One", at(1)).unwrap(), store.create_session("Two", at(2)).unwrap());
        store.set_current_session(second.id).unwrap();
        assert_eq!(store.current_session().unwrap(), Some(second.id));
        store.set_current_session(first.id).unwrap();
        assert_eq!(store.current_session().unwrap(), Some(first.id));
        // One that is not there any more does not count.
        store.set_current_session(999).unwrap();
        assert_eq!(store.current_session().unwrap(), None);
    }

    #[test]
    fn a_file_from_a_newer_version_is_left_alone() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", VERSION + 1).unwrap();
        let error = Store::prepare(db).err().unwrap().to_string();
        assert!(error.contains("newer version"), "{error}");
    }

    #[test]
    fn a_damaged_solve_is_reported_not_skipped() {
        let store = Store::in_memory().unwrap();
        let session = store.create_session("Main", at(1)).unwrap();
        let id = store.add_solve(session.id, &plain(10.0)).unwrap();
        store.db.execute("UPDATE solves SET events = '[[1, \"Q\"]]' WHERE id = ?1", params![id]).unwrap();
        let error = store.solves(session.id).unwrap_err().to_string();
        assert!(error.contains(&format!("stored solve {id}")) && error.contains("bad event"), "{error}");
    }
}
