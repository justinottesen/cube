//! The store against a real file: what is written is there after reopening.

use std::time::{Duration, SystemTime};

use cube::session::SolveRecord;
use cube::store::Store;

#[test]
fn solves_are_still_there_when_the_file_is_opened_again() {
    // In a directory that does not exist yet, as on a first run.
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("store-{}", std::process::id()));
    std::fs::remove_dir_all(&directory).ok();
    let path = directory.join("nested").join("solves.db");

    let solve = SolveRecord {
        finished: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
        time: Duration::from_millis(12_340),
        scramble: cube::scramble::Scramble::parse("R U2 F'"),
        events: Vec::new(),
        lost_moves: false,
        problems: Vec::new(),
        after_stop: Vec::new(),
        picked_up: Vec::new(),
    };
    let (session, id) = {
        let store = Store::open(&path).unwrap();
        let session = store.create_session("Evening", SystemTime::now()).unwrap();
        store.set_current_session(session.id).unwrap();
        let id = store.add_solve(session.id, &solve).unwrap();
        (session, id)
    };

    let store = Store::open(&path).unwrap();
    assert_eq!(store.sessions().unwrap(), std::slice::from_ref(&session));
    assert_eq!(store.current_session().unwrap(), Some(session.id));
    assert_eq!(store.solves(session.id).unwrap(), [(id, solve)]);
    drop(store);
    std::fs::remove_dir_all(&directory).unwrap();
}
