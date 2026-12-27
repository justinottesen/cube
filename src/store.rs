//! Solves kept between sittings, in one SQLite file.
//!
//! What is stored of a solve is what was observed: the time, the scramble,
//! every turn and rotation the cube reported with its timestamp, and the
//! problems as judged on the spot. Anything that can be worked out from
//! those, such as the written solution, is worked out again on loading, so
//! it improves as the working-out does.
//!
//! The file is ordinary SQLite and meant to be readable with other tools.
//! Times are integers: microseconds for durations, milliseconds since 1970
//! for dates. Lists are JSON text.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::Error;
use crate::orientation::Rotation;
use crate::penalty::{self, Outcome, Problem};
use crate::scramble::Scramble;
use crate::session::SolveRecord;
use crate::solution::{Action, Recorded};

/// The layout of the file. Raised whenever the tables change shape, with a
/// step added to [`Store::prepare`] that brings an older file up to date.
const VERSION: i64 = 1;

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

/// A named list of solves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSession {
    pub id: i64,
    pub name: String,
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
        match version {
            0 => {
                let setup = db.unchecked_transaction()?;
                setup.execute_batch(TABLES)?;
                setup.pragma_update(None, "user_version", VERSION)?;
                setup.commit()?;
            }
            VERSION => {}
            newer => return Err(format!("the file was written by a newer version of this program (layout {newer}, this one knows {VERSION})").into()),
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
        let mut query = self.db.prepare(
            "SELECT id, finished_ms, time_us, scramble, picked_up, problems, events, after_stop, lost_moves
             FROM solves WHERE session_id = ?1 ORDER BY id",
        )?;
        let mut rows = query.query(params![session])?;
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

    /// Stores a solve again, in place of what is there under `id`.
    pub fn update_solve(&self, id: i64, solve: &SolveRecord) -> Result<(), Error> {
        let (plus_seconds, dnf) = penalties(solve);
        let changed = self.db.execute(
            "UPDATE solves SET finished_ms = ?2, time_us = ?3, plus_seconds = ?4, dnf = ?5, scramble = ?6, picked_up = ?7,
                               problems = ?8, events = ?9, after_stop = ?10, lost_moves = ?11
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

    pub fn delete_solve(&self, id: i64) -> Result<(), Error> {
        self.db.execute("DELETE FROM solves WHERE id = ?1", params![id])?;
        Ok(())
    }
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
