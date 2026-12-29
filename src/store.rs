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
//! And one thing is not observed at all but written down by the user: how
//! they write the algorithms they use, in `algorithms`.
//!
//! The file is ordinary SQLite and meant to be readable with other tools.
//! Times are integers: microseconds for durations, milliseconds since 1970
//! for dates. Lists are JSON text.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::Error;
use crate::algorithm::{self, Algorithm};
use crate::analysis::{How, Met};
use crate::cases::{Case, Set};
use crate::orientation::Rotation;
use crate::penalty::{self, Outcome, Problem};
use crate::scramble::Scramble;
use crate::session::SolveRecord;
use crate::solution::{Action, Recorded};

/// The layout of the file. Raised whenever the tables change shape, with a
/// step added to [`Store::prepare`] that brings an older file up to date.
const VERSION: i64 = 3;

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

/// What layout 3 adds to layout 2.
const ALGORITHMS: &str = "
-- What was done about the case: the turns of single faces it comes to, as
-- they would be made on the case's picture with the cube never rotated.
-- The same turns are the same algorithm, however the cube was held. Empty
-- where there is no telling: a skip, or a case dealt with in two looks.
ALTER TABLE stages ADD COLUMN algorithm TEXT NOT NULL DEFAULT '';
-- The same as it was made that time, rotations and wide turns and all.
ALTER TABLE stages ADD COLUMN written TEXT NOT NULL DEFAULT '';
-- How the user writes the algorithms they use. Not worked out from anything.
CREATE TABLE algorithms (
    -- The case, as in `stages`.
    stage      TEXT NOT NULL,
    name       TEXT NOT NULL,
    -- The turns of single faces it comes to, as in `stages.algorithm`.
    algorithm  TEXT NOT NULL,
    -- As the user wrote it.
    written    TEXT NOT NULL,
    PRIMARY KEY (stage, name, algorithm)
);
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

/// The figures for one way a case was dealt with, over every time it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlgorithmTotals {
    /// The turns of single faces it comes to: what makes it the algorithm
    /// it is. Empty for the times there is no telling what was done as one
    /// algorithm, all of them together.
    pub turns: String,
    /// As it was made, the plainest way it ever was. Empty if it never was.
    pub written: String,
    /// As the user wrote it down, if they did.
    pub yours: Option<String>,
    pub count: usize,
    /// All the times added up.
    pub time: Duration,
    pub best: Duration,
    /// All the turns added up, as they were made.
    pub made: usize,
}

impl AlgorithmTotals {
    /// How it is best shown: the user's writing of it before the cube's.
    pub fn text(&self) -> &str {
        self.yours.as_deref().unwrap_or(&self.written)
    }

    pub fn mean(&self) -> Duration {
        self.time / self.count.max(1) as u32
    }

    /// Turns a second over all of them together.
    pub fn tps(&self) -> Option<f32> {
        crate::analysis::tps(self.made, self.time)
    }
}

/// One time a case was met, and the solve it was met in.
#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub solve: i64,
    /// The session that solve is in, and what it is called.
    pub session_id: i64,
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
            0 => &[TABLES, STAGES, ALGORITHMS],
            1 => &[STAGES, ALGORITHMS],
            2 => &[ALGORITHMS],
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
                    "INSERT INTO stages (solve_id, position, stage, name, how, start_us, time_us, turns, moves, algorithm, written)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
                        met.algorithm.as_ref().map_or("", |algorithm| &algorithm.turns),
                        met.algorithm.as_ref().map_or("", |algorithm| &algorithm.written),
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
    /// skipped: the latest first, and `most` of them at most. With
    /// `algorithm`, only the times it was dealt with by those turns.
    pub fn occurrences(&self, set: Set, case: Option<Case>, algorithm: Option<&str>, most: usize) -> Result<Vec<Occurrence>, Error> {
        let mut query = self.db.prepare(
            "SELECT solves.id, sessions.id, sessions.name, solves.finished_ms, solves.time_us,
                    stages.how, stages.start_us, stages.time_us, stages.turns, stages.moves, stages.algorithm, stages.written
             FROM stages JOIN solves ON solves.id = stages.solve_id JOIN sessions ON sessions.id = solves.session_id
             WHERE stages.stage = ?1 AND stages.name = ?2 AND (?3 IS NULL OR stages.algorithm = ?3)
             ORDER BY solves.finished_ms DESC, solves.id DESC, stages.position DESC LIMIT ?4",
        )?;
        let mut rows = query.query(params![set.name(), case.map_or(SKIP.to_owned(), Case::short), algorithm, most as i64])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let turns: String = row.get(10)?;
            found.push(Occurrence {
                solve: row.get(0)?,
                session_id: row.get(1)?,
                session: row.get(2)?,
                finished: UNIX_EPOCH + Duration::from_millis(row.get::<_, i64>(3)?.max(0) as u64),
                solve_time: micros(row.get(4)?),
                met: Met {
                    set,
                    case,
                    how: how_from_text(&row.get::<_, String>(5)?)?,
                    start: micros(row.get(6)?),
                    time: micros(row.get(7)?),
                    turns: row.get::<_, i64>(8)? as usize,
                    moves: row.get(9)?,
                    algorithm: if turns.is_empty() { None } else { Some(Algorithm { turns, written: row.get(11)? }) },
                },
            });
        }
        Ok(found)
    }

    /// The ways a case was dealt with, the most used first, and after them
    /// the algorithms the user wrote down for it that were never used. The
    /// times there is no telling what was done come last, as one.
    pub fn algorithm_totals(&self, case: Case) -> Result<Vec<AlgorithmTotals>, Error> {
        let of_case = params![case.set().name(), case.short()];
        let mut totals: Vec<AlgorithmTotals> = Vec::new();
        // Each way each algorithm was made, the most usual first.
        let mut query = self.db.prepare(
            "SELECT algorithm, written, COUNT(*), SUM(time_us), MIN(time_us), SUM(turns) FROM stages
             WHERE stage = ?1 AND name = ?2 GROUP BY algorithm, written ORDER BY algorithm, COUNT(*) DESC, written",
        )?;
        let mut rows = query.query(of_case)?;
        while let Some(row) = rows.next()? {
            let (turns, written): (String, String) = (row.get(0)?, row.get(1)?);
            let (count, time, best, made) = (row.get::<_, i64>(2)? as usize, micros(row.get(3)?), micros(row.get(4)?), row.get::<_, i64>(5)? as usize);
            match totals.last_mut().filter(|last| last.turns == turns) {
                Some(last) => {
                    (last.count, last.time, last.best, last.made) = (last.count + count, last.time + time, last.best.min(best), last.made + made);
                    // It is shown as the plainest way it was made, and of
                    // those the most usual: a wide turn or a rotation in
                    // it is as likely the cube being tipped as meant.
                    if algorithm::roundabout(&written) < algorithm::roundabout(&last.written) {
                        last.written = written;
                    }
                }
                None => totals.push(AlgorithmTotals { turns, written, yours: None, count, time, best, made }),
            }
        }
        for (turns, written) in self.written_algorithms(case)? {
            match totals.iter_mut().find(|totals| totals.turns == turns) {
                Some(totals) => totals.yours = Some(written),
                None => totals.push(AlgorithmTotals { turns, written: String::new(), yours: Some(written), count: 0, time: Duration::ZERO, best: Duration::ZERO, made: 0 }),
            }
        }
        totals.sort_by_key(|totals| (totals.turns.is_empty(), std::cmp::Reverse(totals.count)));
        Ok(totals)
    }

    /// The algorithms the user wrote down for a case: the turns each comes
    /// to, and as written.
    fn written_algorithms(&self, case: Case) -> Result<Vec<(String, String)>, Error> {
        let mut query = self.db.prepare("SELECT algorithm, written FROM algorithms WHERE stage = ?1 AND name = ?2 ORDER BY rowid")?;
        let rows = query.query_map(params![case.set().name(), case.short()], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every algorithm the user wrote down: its case, the turns it comes
    /// to, and as written.
    pub fn all_written_algorithms(&self) -> Result<Vec<(Case, String, String)>, Error> {
        let mut query = self.db.prepare("SELECT stage, name, algorithm, written FROM algorithms ORDER BY rowid")?;
        let mut rows = query.query([])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let (stage, name): (String, String) = (row.get(0)?, row.get(1)?);
            let case = case_from_text(&stage, &name)?.1.ok_or_else(|| format!("an algorithm for no case: {stage} {name}"))?;
            found.push((case, row.get(2)?, row.get(3)?));
        }
        Ok(found)
    }

    /// Writes down how the user writes the algorithm for `case` that comes
    /// to `turns`, in place of how they wrote it before.
    pub fn write_algorithm(&self, case: Case, turns: &str, written: &str) -> Result<(), Error> {
        self.db.execute(
            "INSERT INTO algorithms (stage, name, algorithm, written) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (stage, name, algorithm) DO UPDATE SET written = excluded.written",
            params![case.set().name(), case.short(), turns, written],
        )?;
        Ok(())
    }

    /// Forgets what the user wrote down for the algorithm for `case` that
    /// comes to `turns`. The times it was used are solves, and stay.
    pub fn forget_algorithm(&self, case: Case, turns: &str) -> Result<(), Error> {
        self.db.execute("DELETE FROM algorithms WHERE stage = ?1 AND name = ?2 AND algorithm = ?3", params![case.set().name(), case.short(), turns])?;
        Ok(())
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
        // Made as written, unless it took two looks.
        let algorithm = (how != How::TwoLooks).then(|| Algorithm { turns: moves.trim_start_matches("U2 ").to_owned(), written: moves.to_owned() });
        Met { set: case.set(), case: Some(case), how, start: Duration::from_millis(2_000), time: Duration::from_millis(ms), turns, moves: moves.to_owned(), algorithm }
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
        let skip = Met { set: Set::Pll, case: None, how: How::OneLook, start: Duration::from_secs(3), time: Duration::ZERO, turns: 0, moves: String::new(), algorithm: None };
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
        let found = store.occurrences(Set::Oll, Some(Case::Oll(27)), None, 10).unwrap();
        assert_eq!(found.iter().map(|found| (found.solve, found.solve_time.as_secs(), found.met.clone())).collect::<Vec<_>>(), [(ids[1], 11, slower), (ids[0], 10, sune)]);
        assert_eq!((found[0].session_id, found[0].session.as_str(), found[0].finished), (session.id, "Main", later.finished));
        assert_eq!(store.occurrences(Set::Oll, Some(Case::Oll(27)), None, 1).unwrap().len(), 1);
        assert_eq!(store.occurrences(Set::Pll, None, None, 10).unwrap()[0].met, skip);
        assert_eq!(store.occurrences(Set::Oll, Some(Case::Oll(1)), None, 10).unwrap(), []);

        // Kept again, it replaces what was kept. Altered, it is to be read again. Deleted, it is gone.
        store.keep_readings(3, &[(ids[0], Vec::new())]).unwrap();
        assert_eq!(store.case_totals().unwrap().len(), 3);
        store.update_solve(ids[0], &plain(10.5)).unwrap();
        assert_eq!(store.unread(3).unwrap().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [ids[0]]);
        store.delete_solve(ids[1]).unwrap();
        assert_eq!(store.case_totals().unwrap(), []);
    }

    #[test]
    fn what_was_done_about_a_case_is_added_up_by_algorithm() {
        let store = Store::in_memory().unwrap();
        let session = store.create_session("Main", at(1)).unwrap();
        let ids: Vec<i64> = (0..4).map(|_| store.add_solve(session.id, &plain(10.0)).unwrap()).collect();
        const SUNE: &str = "R U R' U R U2 R'";
        let made = |written: &str, turns: &str, ms: u64| Met { algorithm: Some(Algorithm { turns: turns.to_owned(), written: written.to_owned() }), ..met(Case::Oll(27), How::OneLook, ms, 7, written) };
        let other = "L' U2 L U L' U L";
        store
            .keep_readings(
                1,
                &[
                    (ids[0], vec![made("R U R' U l F2 R'", SUNE, 1_000)]),
                    (ids[1], vec![made(SUNE, SUNE, 800)]),
                    (ids[2], vec![made("R U R' U l F2 R'", SUNE, 1_200), made("y' R' U2 R U R' U R", other, 2_000)]),
                    (ids[3], vec![met(Case::Oll(27), How::TwoLooks, 4_000, 14, "F R U R' U' F' R U R' U R U2 R'")]),
                ],
            )
            .unwrap();

        let totals = store.algorithm_totals(Case::Oll(27)).unwrap();
        let figures: Vec<(&str, &str, usize, u64, u64, usize)> =
            totals.iter().map(|totals| (totals.turns.as_str(), totals.text(), totals.count, totals.time.as_millis() as u64, totals.best.as_millis() as u64, totals.made)).collect();
        // The most used first, each as it was made most plainly; what was no one algorithm last.
        assert_eq!(figures, [(SUNE, SUNE, 3, 3_000, 800, 21), (other, "y' R' U2 R U R' U R", 1, 2_000, 2_000, 7), ("", "", 1, 4_000, 4_000, 14)]);
        assert_eq!((totals[0].mean(), totals[0].tps()), (Duration::from_secs(1), Some(7.0)));
        assert_eq!(store.algorithm_totals(Case::Oll(26)).unwrap(), []);

        // The times one algorithm was used can be asked for by themselves.
        let times = |algorithm: Option<&str>| store.occurrences(Set::Oll, Some(Case::Oll(27)), algorithm, 10).unwrap().iter().map(|found| found.solve).collect::<Vec<_>>();
        assert_eq!((times(None), times(Some(SUNE)), times(Some(other)), times(Some(""))), (vec![ids[3], ids[2], ids[2], ids[1], ids[0]], vec![ids[2], ids[1], ids[0]], vec![ids[2]], vec![ids[3]]));

        // What the user writes down goes with the algorithm it comes to, used or not.
        store.write_algorithm(Case::Oll(27), other, "(L' U2 L) (U L' U L)").unwrap();
        store.write_algorithm(Case::Oll(27), "R' U' R U' R' U2 R", "never used").unwrap();
        store.write_algorithm(Case::Oll(26), "R U2 R' U' R U' R'", "R U2 R' U' R U' R'").unwrap();
        let totals = store.algorithm_totals(Case::Oll(27)).unwrap();
        let shown: Vec<(&str, Option<&str>, usize)> = totals.iter().map(|totals| (totals.text(), totals.yours.as_deref(), totals.count)).collect();
        assert_eq!(shown, [(SUNE, None, 3), ("(L' U2 L) (U L' U L)", Some("(L' U2 L) (U L' U L)"), 1), ("never used", Some("never used"), 0), ("", None, 1)]);
        assert_eq!(store.all_written_algorithms().unwrap().len(), 3);

        // Written again it replaces what was written; forgotten, it is gone and the solves stay.
        store.write_algorithm(Case::Oll(27), other, "L' U2 L U L' U L").unwrap();
        store.forget_algorithm(Case::Oll(27), "R' U' R U' R' U2 R").unwrap();
        store.forget_algorithm(Case::Oll(27), SUNE).unwrap();
        let totals = store.algorithm_totals(Case::Oll(27)).unwrap();
        assert_eq!(totals.iter().map(|totals| (totals.text(), totals.count)).collect::<Vec<_>>(), [(SUNE, 3), ("L' U2 L U L' U L", 1), ("", 1)]);
        store.forget_algorithm(Case::Oll(27), other).unwrap();
        assert_eq!(store.algorithm_totals(Case::Oll(27)).unwrap()[1].yours, None);
        assert_eq!(store.all_written_algorithms().unwrap(), [(Case::Oll(26), "R U2 R' U' R U' R'".to_owned(), "R U2 R' U' R U' R'".to_owned())]);
    }

    /// A file as each earlier layout had it, with a solve in it.
    fn earlier(layout: i64) -> Connection {
        let db = Connection::open_in_memory().unwrap();
        [TABLES, STAGES, ALGORITHMS][..layout as usize].iter().for_each(|step| db.execute_batch(step).unwrap());
        db.pragma_update(None, "user_version", layout).unwrap();
        db.execute_batch(
            "INSERT INTO sessions (id, name, created_ms) VALUES (1, 'Old', 5);
             INSERT INTO solves (session_id, finished_ms, time_us, plus_seconds, dnf, scramble, picked_up, problems, events, after_stop, lost_moves)
             VALUES (1, 1000, 9870000, 0, 0, NULL, 'x2 y', '[]', '[[100, \"R\"]]', '[]', 0);",
        )
        .unwrap();
        db
    }

    #[test]
    fn a_file_of_an_earlier_layout_is_brought_up_to_date() {
        for layout in 1..VERSION {
            let db = earlier(layout);
            if layout >= 2 {
                // What was kept of the solve as it was read then.
                db.execute_batch(
                    "INSERT INTO stages (solve_id, position, stage, name, how, start_us, time_us, turns, moves) VALUES (1, 0, 'OLL', '27', 'one_look', 0, 900000, 7, 'x');
                     UPDATE solves SET reading = 1;",
                )
                .unwrap();
            }
            let store = Store::prepare(db).unwrap();
            let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
            assert_eq!(version, VERSION, "from layout {layout}");
            // What was there is still there, and waiting to be read.
            let solves = store.solves(1).unwrap();
            assert_eq!((solves.len(), solves[0].1.time, solves[0].1.events.len(), solves[0].1.picked_up.len()), (1, Duration::from_millis(9_870), 1, 2));
            assert_eq!(store.unread(2).unwrap(), solves);
            if layout >= 2 {
                // What was kept of it says nothing yet of what was done.
                assert_eq!(store.occurrences(Set::Oll, Some(Case::Oll(27)), None, 10).unwrap()[0].met.algorithm, None);
            }
            store.keep_readings(2, &[(solves[0].0, vec![met(Case::F2l(1), How::OneLook, 500, 4, "U R U' R'")])]).unwrap();
            assert_eq!((store.unread(2).unwrap().len(), store.case_totals().unwrap().len()), (0, 1));
            assert_eq!(store.algorithm_totals(Case::F2l(1)).unwrap()[0].text(), "U R U' R'");
            store.write_algorithm(Case::F2l(1), "U R U' R'", "(U R U' R')").unwrap();
        }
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
