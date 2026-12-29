//! The sessions of solves and the file they are kept in, with the session
//! on show loaded into a [`Session`] to be added to.
//!
//! Nothing here stops the timer working. If the file cannot be opened or
//! written, solving goes on in memory and [`Logbook::error`] says what is
//! wrong, for as long as it is.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::Error;
use crate::algorithm;
use crate::analysis::{Met, READING};
use crate::cases::{Case, Set};
use crate::penalty::Outcome;
use crate::session::{Session, Solve, Unsaved};
use crate::stats::Stats;
use crate::store::{AlgorithmTotals, CaseTotals, Occurrence, Store, StoredSession};

pub struct Logbook {
    /// The timer, the scramble, and the solves of the session on show.
    /// After anything that can add or alter a solve, call [`Self::save_changes`].
    pub session: Session,
    /// `None` if the file could not be opened.
    store: Option<Store>,
    /// The stored sessions, oldest first, and which of them is on show.
    sessions: Vec<StoredSession>,
    current: usize,
    /// For each solve on show, the id it is stored under, if it was stored.
    solve_ids: Vec<Option<i64>>,
    stats: Stats,
    error: Option<String>,
}

impl Logbook {
    /// Opens the file of solves at `path`, or in the usual place, and puts
    /// the session on show that was on show last time. A new file gets a
    /// first session.
    pub fn open(path: Option<PathBuf>) -> Self {
        let mut book = Self {
            session: Session::new(),
            store: None,
            sessions: Vec::new(),
            current: 0,
            solve_ids: Vec::new(),
            stats: Stats::default(),
            error: None,
        };
        let Some(path) = path.or_else(Store::default_path) else {
            book.error = Some("there is no home directory to keep them in".to_owned());
            return book;
        };
        let opened = || -> Result<(Store, Vec<StoredSession>, usize), Error> {
            let store = Store::open(&path)?;
            let mut sessions = store.sessions()?;
            if sessions.is_empty() {
                sessions.push(store.create_session("Session 1", SystemTime::now())?);
            }
            let last_shown = store.current_session()?;
            let current = sessions.iter().position(|session| Some(session.id) == last_shown).unwrap_or(sessions.len() - 1);
            Ok((store, sessions, current))
        };
        match opened() {
            Ok((store, sessions, current)) => {
                (book.store, book.sessions) = (Some(store), sessions);
                book.show_session(current);
                book.catch_up();
                book.read_algorithms_again();
            }
            Err(error) => book.error = Some(format!("{}: {error}", path.display())),
        }
        book
    }

    /// The stored sessions, oldest first. Empty if there is no file.
    pub fn sessions(&self) -> &[StoredSession] {
        &self.sessions
    }

    /// Which of [`Self::sessions`] is on show.
    pub fn current(&self) -> usize {
        self.current
    }

    /// Figures for the solves on show.
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// What is wrong with storing, if the last attempt at it failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Does something with the store and the id of the session on show.
    /// A failure is kept to be shown, and comes back as `None`.
    fn stored<T>(&mut self, action: impl FnOnce(&Store, i64) -> Result<T, Error>) -> Option<T> {
        let (store, session) = (self.store.as_ref()?, self.sessions.get(self.current)?);
        match action(store, session.id) {
            Ok(value) => {
                self.error = None;
                Some(value)
            }
            Err(error) => {
                self.error = Some(error.to_string());
                None
            }
        }
    }

    /// Reads the stored solves that are not kept as read: all of them the
    /// first time, and again whenever solves have come to be read differently.
    fn catch_up(&mut self) {
        let Some(unread) = self.stored(|store, _| store.unread(READING)).filter(|unread| !unread.is_empty()) else {
            return;
        };
        let read: Vec<(i64, Vec<Met>)> = unread.into_iter().map(|(id, record)| (id, Solve::restored(record).analysis().met())).collect();
        self.stored(|store, _| store.keep_readings(READING, &read));
    }

    /// The figures for every case met in any session. Empty without a file.
    pub fn case_totals(&mut self) -> Vec<CaseTotals> {
        self.stored(|store, _| store.case_totals()).unwrap_or_default()
    }

    /// The times a case was met in any session, or with `None` the times
    /// its stage was skipped: the latest first, `most` at most. With
    /// `algorithm`, only the times it was dealt with by those turns.
    pub fn occurrences(&mut self, set: Set, case: Option<Case>, algorithm: Option<&str>, most: usize) -> Vec<Occurrence> {
        self.stored(|store, _| store.occurrences(set, case, algorithm, most)).unwrap_or_default()
    }

    /// The ways a case was dealt with in any session, the most used first,
    /// along with the algorithms written down for it.
    ///
    /// A pair's are written as they are made on its picture, the slot at
    /// front right: the same way of putting a pair in is one algorithm
    /// whichever slot it went in, and reads differently for each.
    pub fn algorithms(&mut self, case: Case) -> Vec<AlgorithmTotals> {
        let mut found = self.stored(|store, _| store.algorithm_totals(case)).unwrap_or_default();
        if case.set() == Set::F2l {
            for used in &mut found {
                if let Some(shown) = algorithm::on_picture(case, &used.written) {
                    used.written = shown;
                }
            }
        }
        found
    }

    /// Writes down an algorithm for a case as the user writes it. It has to
    /// solve the case. `instead_of` is the turns of an algorithm that this
    /// is to be the writing of: if what was written comes to other turns,
    /// it is another algorithm, and takes the place of what was written
    /// down for that one.
    ///
    /// Returns the turns it comes to, or what is wrong with it.
    pub fn write_algorithm(&mut self, case: Case, written: &str, instead_of: Option<&str>) -> Result<String, String> {
        let written = written.split_whitespace().collect::<Vec<_>>().join(" ");
        let turns = algorithm::of_text(case, &written).map_err(|mistake| mistake.to_string())?;
        let kept = self.stored(|store, _| {
            if let Some(before) = instead_of.filter(|&before| before != turns) {
                store.forget_algorithm(case, before)?;
            }
            store.write_algorithm(case, &turns, &written)
        });
        match kept {
            Some(()) => Ok(turns),
            None => Err(self.error.clone().unwrap_or_else(|| "There is no file to keep it in.".to_owned())),
        }
    }

    /// Forgets what was written down for one of a case's algorithms.
    pub fn forget_algorithm(&mut self, case: Case, turns: &str) {
        self.stored(|store, _| store.forget_algorithm(case, turns));
    }

    /// Works out again which turns each algorithm written down comes to,
    /// which is what it is matched to solves by: the working-out may have
    /// changed since it was written down.
    fn read_algorithms_again(&mut self) {
        for (case, turns, written) in self.stored(|store, _| store.all_written_algorithms()).unwrap_or_default() {
            if let Some(now) = algorithm::of_text(case, &written).ok().filter(|now| *now != turns) {
                self.stored(|store, _| {
                    store.forget_algorithm(case, &turns)?;
                    store.write_algorithm(case, &now, &written)
                });
            }
        }
    }

    /// Puts the session on show that a stored solve is in. Returns where
    /// the solve is among its solves, counted from the oldest at 0: `None`
    /// if it is not there any more, or during a solve.
    pub fn find_solve(&mut self, session: i64, solve: i64) -> Option<usize> {
        let index = self.sessions.iter().position(|stored| stored.id == session)?;
        if index != self.current && !self.show_session(index) {
            return None;
        }
        self.solve_ids.iter().position(|&id| id == Some(solve))
    }

    /// Puts one of the stored sessions on show. Returns whether it did: not
    /// during a solve, and not if its solves cannot be read.
    pub fn show_session(&mut self, index: usize) -> bool {
        let Some(id) = self.sessions.get(index).map(|session| session.id) else {
            return false;
        };
        self.save_changes();
        let Some(solves) = self.stored(|store, _| store.solves(id)) else {
            return false;
        };
        let (ids, solves): (Vec<_>, Vec<_>) = solves.into_iter().map(|(id, record)| (Some(id), Solve::restored(record))).unzip();
        if !self.session.replace_solves(solves) {
            return false;
        }
        (self.current, self.solve_ids) = (index, ids);
        self.refresh_stats();
        self.stored(|store, _| store.set_current_session(id));
        true
    }

    /// Starts a new, empty session and puts it on show.
    pub fn new_session(&mut self) -> bool {
        // The first "Session N" not taken.
        let taken = |name: &String| self.sessions.iter().any(|session| &session.name == name);
        let name = (self.sessions.len() + 1..).map(|number| format!("Session {number}")).find(|name| !taken(name)).unwrap();
        let Some(session) = self.stored(|store, _| store.create_session(&name, SystemTime::now())) else {
            return false;
        };
        self.sessions.push(session);
        self.show_session(self.sessions.len() - 1)
    }

    /// Renames the session on show. An empty name is ignored.
    pub fn rename_session(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty() && self.stored(|store, id| store.rename_session(id, name)).is_some() {
            self.sessions[self.current].name = name.to_owned();
        }
    }

    /// Writes down what has happened to the list of solves since last time.
    pub fn save_changes(&mut self) {
        let Some(change) = self.session.take_unsaved() else {
            return;
        };
        self.refresh_stats();
        let Some((record, met)) = self.session.solves().last().map(|solve| (solve.record(), solve.analysis().met())) else {
            return;
        };
        let id = match change {
            Unsaved::Added => {
                let id = self.stored(|store, session| store.add_solve(session, &record));
                self.solve_ids.push(id);
                id
            }
            Unsaved::Altered => self.solve_ids.last().copied().flatten().filter(|&id| self.stored(|store, _| store.update_solve(id, &record)).is_some()),
        };
        // With the solve, the cases it met, to be looked up by.
        if let Some(id) = id {
            self.stored(|store, _| store.keep_readings(READING, &[(id, met)]));
        }
    }

    /// Takes a solve out of the session on show, for good. Counts from the
    /// oldest at 0. Returns whether there was one.
    pub fn delete_solve(&mut self, index: usize) -> bool {
        self.save_changes();
        if self.session.remove_solve(index).is_none() {
            return false;
        }
        if let Some(id) = self.solve_ids.remove(index) {
            self.stored(|store, _| store.delete_solve(id));
        }
        self.refresh_stats();
        true
    }

    fn refresh_stats(&mut self) {
        let results: Vec<Outcome> = self.session.solves().iter().map(Solve::outcome).collect();
        self.stats = Stats::of(&results);
    }
}
