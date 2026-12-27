//! Turns the cube's packets into an ordered, gap-free stream of moves.
//!
//! Bluetooth notifications can be lost, so each move carries a serial number.
//! The tracker holds back moves that arrive after a gap, asks the cube for the
//! ones it missed, and checks its own model of the cube against the full state
//! the cube reports about once a second.
//!
//! Gyro samples go through an [`OrientationTracker`], so whole-cube rotations
//! come out in the same stream, in order with the moves around them.
//!
//! It does no I/O: feed it decrypted packets, send the commands it asks for.

use std::time::Duration;

use super::packet::{self, Command, HardwareField, Packet};
use crate::moves::Move;
use crate::orientation::{Change, Orientation, OrientationTracker, Rotation};
use crate::state::CubeState;

/// How long moves may stay missing before the tracker gives up on recovering
/// them and resets to the state the cube reports.
const RESYNC_AFTER: Duration = Duration::from_secs(3);
/// A state report can overtake the move it already includes, so a report that
/// is ahead of us only counts as evidence of a lost move once moves have
/// stopped arriving for this long.
const SETTLE_TIME: Duration = Duration::from_millis(500);
/// Minimum spacing between identical history requests.
const REQUEST_SPACING: Duration = Duration::from_millis(200);
/// Moves held back behind a gap. Three seconds of the fastest turning fits easily.
const MAX_PENDING: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum CubeEvent {
    /// Tracking started (or restarted) from this state.
    Synced { state: CubeState },
    /// A face was turned. Moves are delivered in order with none missing.
    Move(MoveEvent),
    /// Moves were lost for good, or the cube disagreed with the tracked state.
    /// Tracking continues from `state`; the moves in between are unknown.
    Resynced { state: CubeState },
    /// The whole cube was rotated (x, y, z), as judged from the gyro.
    Rotation(RotationEvent),
    /// Orientation tracking started, or was told to start over: the pose the
    /// cube is in now counts as home (U up, F towards the solver).
    OrientationHome,
    /// A raw gyro sample. `Rotation` events are derived from these.
    Gyro {
        host: Duration,
        /// Orientation as (x, y, z, w).
        quaternion: [f32; 4],
        velocity: [i8; 3],
        /// The cube's pose relative to home; see [`OrientationTracker::pose`].
        pose: Option<[f32; 4]>,
    },
    Battery(u8),
    Hardware(HardwareField),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationEvent {
    pub rotation: Rotation,
    /// When the gyro sample that settled it arrived: a little past the middle
    /// of the rotation, to the nearest sample.
    pub host: Duration,
    /// How the cube sits after this rotation.
    pub orientation: Orientation,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveEvent {
    pub mv: Move,
    /// How many moves the cube has made since tracking began, starting at 1.
    /// Never wraps. It skips ahead after a [`CubeEvent::Resynced`] by the
    /// number of moves lost, so a jump marks exactly where moves are missing.
    pub index: u64,
    /// The cube's own move counter as sent, which wraps from 255 to 0. Kept
    /// for diagnostics; use `index` for ordering.
    pub serial: u8,
    /// When the packet reached this computer, on the caller's clock.
    pub host: Duration,
    /// The cube's own millisecond clock: the accurate source for intervals
    /// between moves. Unknown for recovered moves.
    pub cube_ms: Option<u32>,
    /// The move was lost in transit and fetched from the cube's history, so
    /// `host` is when it was recovered, not when it happened.
    pub recovered: bool,
    /// Cube state after this move.
    pub state: CubeState,
    /// How the cube was held when the move arrived. `mv` names the face by
    /// its centre; this says where that face was for the solver.
    pub orientation: Orientation,
}

impl MoveEvent {
    /// The move as the solver would write it: the cube's F centre turned
    /// while it is on top is a `U`.
    pub fn seen(&self) -> Move {
        self.orientation.seen_move(self.mv)
    }
}

/// What handling a packet produced. Reuse one across calls and `clear` it.
#[derive(Default)]
pub struct Output {
    pub events: Vec<CubeEvent>,
    /// Commands to encrypt and send to the cube.
    pub commands: Vec<Command>,
    /// The cube announced it is disconnecting.
    pub disconnecting: bool,
}

impl Output {
    pub fn clear(&mut self) {
        self.events.clear();
        self.commands.clear();
        self.disconnecting = false;
    }
}

struct Pending {
    mv: Move,
    serial: u8,
    host: Duration,
    cube_ms: Option<u32>,
    recovered: bool,
    orientation: Orientation,
}

pub struct Tracker {
    /// False until the first state report gives us a starting point.
    synced: bool,
    state: CubeState,
    /// Serial of the last move delivered.
    last: u8,
    /// `MoveEvent::index` of the last move delivered: `last`, without the wrap.
    index: u64,
    /// Newest serial the cube has mentioned. Differs from `last` while moves are missing.
    latest: u8,
    /// Moves that cannot be delivered yet because earlier ones are missing.
    pending: Vec<Pending>,
    last_move_at: Option<Duration>,
    missing_since: Option<Duration>,
    last_request: Option<(Command, Duration)>,
    orientation: OrientationTracker,
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

impl Tracker {
    pub fn new() -> Self {
        Self {
            synced: false,
            state: CubeState::SOLVED,
            last: 0,
            index: 0,
            latest: 0,
            pending: Vec::new(),
            last_move_at: None,
            missing_since: None,
            last_request: None,
            orientation: OrientationTracker::new(),
        }
    }

    /// How the cube is being held, as far as the gyro can tell.
    pub fn orientation(&self) -> Orientation {
        self.orientation.orientation()
    }

    /// Declares that the cube is in its home pose right now: U up, F towards
    /// the solver. See [`OrientationTracker::set_home`].
    pub fn set_home(&mut self) {
        self.orientation.set_home();
    }

    /// The tracked cube state, once the cube has reported one.
    pub fn state(&self) -> Option<&CubeState> {
        self.synced.then_some(&self.state)
    }

    /// Handles one decrypted packet received at `now` (any monotonic clock).
    pub fn handle(&mut self, msg: &[u8], now: Duration, out: &mut Output) {
        let mut recovered_any = false;
        packet::decode(msg, |packet| match packet {
            Packet::Move { mv, serial, cube_ms } => {
                self.last_move_at = Some(now);
                let orientation = self.orientation.orientation();
                let pending = Pending { mv, serial, host: now, cube_ms: Some(cube_ms), recovered: false, orientation };
                if !self.synced {
                    // Kept until the first state report says which of them it already includes.
                    if self.pending.len() < MAX_PENDING {
                        self.pending.push(pending);
                    }
                } else if self.offer(pending) {
                    self.deliver(now, out);
                    self.request_missing(now, out);
                }
            }
            Packet::HistoryMove { mv, serial } => {
                // Only serials we know to be missing: replies are padded with junk.
                if self.synced && self.ahead(serial) <= self.ahead(self.latest) {
                    // How the cube was held when the lost move happened is not known either.
                    let orientation = self.orientation.orientation();
                    recovered_any |=
                        self.offer(Pending { mv, serial, host: now, cube_ms: None, recovered: true, orientation });
                }
            }
            Packet::Facelets { serial, state } => self.on_state(serial, state, now, out),
            Packet::Gyro { quaternion, velocity } => {
                let change = self.orientation.update(quaternion, now);
                let pose = self.orientation.pose();
                out.events.push(CubeEvent::Gyro { host: now, quaternion, velocity, pose });
                match change {
                    Some(Change::Home) => out.events.push(CubeEvent::OrientationHome),
                    Some(Change::Rotated(steps)) => {
                        for (rotation, orientation) in steps.into_iter().flatten() {
                            out.events.push(CubeEvent::Rotation(RotationEvent { rotation, host: now, orientation }));
                        }
                    }
                    None => {}
                }
            }
            Packet::Battery(level) => out.events.push(CubeEvent::Battery(level)),
            Packet::Hardware(field) => out.events.push(CubeEvent::Hardware(field)),
            Packet::Disconnect => out.disconnecting = true,
            Packet::Other(_) => {}
        });
        if recovered_any {
            self.deliver(now, out);
            // A reply can cover only part of a gap; ask for the rest right away.
            self.request_missing(now, out);
        }
    }

    fn on_state(&mut self, serial: u8, state: CubeState, now: Duration, out: &mut Output) {
        if !self.synced {
            self.synced = true;
            self.state = state;
            self.last = serial;
            self.latest = serial;
            out.events.push(CubeEvent::Synced { state });
            for pending in std::mem::take(&mut self.pending) {
                self.offer(pending);
            }
            self.deliver(now, out);
            self.request_missing(now, out);
            return;
        }

        let ahead = self.ahead(serial);
        if ahead == 0 {
            if self.latest == self.last && state != self.state {
                self.resync(serial, state, out);
            }
            return;
        }
        if ahead >= 128 {
            // The cube's counter is behind ours: it restarted, or we tracked junk.
            self.resync(serial, state, out);
            return;
        }

        self.note_latest(serial);
        self.missing_since.get_or_insert(now);
        let stuck = self.missing_since.is_some_and(|since| now.saturating_sub(since) >= RESYNC_AFTER);
        let settled = self.last_move_at.is_none_or(|at| now.saturating_sub(at) > SETTLE_TIME);
        if stuck {
            self.resync(serial, state, out);
        } else if settled && serial != 0 {
            // (Firmware quirk: history requests made from a serial-0 state report misbehave.)
            self.request_missing(now, out);
        }
    }

    /// How far `serial` is past the last delivered move: 0 is that move,
    /// 1..=127 is ahead of it, anything larger is behind it.
    fn ahead(&self, serial: u8) -> u8 {
        serial.wrapping_sub(self.last)
    }

    fn note_latest(&mut self, serial: u8) {
        if self.ahead(serial) < 128 && self.ahead(serial) > self.ahead(self.latest) {
            self.latest = serial;
        }
    }

    /// Queues a move for delivery unless it is old, a duplicate, or there is no room.
    fn offer(&mut self, pending: Pending) -> bool {
        let ahead = self.ahead(pending.serial);
        if ahead == 0
            || ahead >= 128
            || self.pending.len() >= MAX_PENDING
            || self.pending.iter().any(|p| p.serial == pending.serial)
        {
            return false;
        }
        self.note_latest(pending.serial);
        self.pending.push(pending);
        true
    }

    /// Delivers queued moves for as long as the next serial is available.
    fn deliver(&mut self, now: Duration, out: &mut Output) {
        let mut next = self.last.wrapping_add(1);
        while let Some(index) = self.pending.iter().position(|p| p.serial == next) {
            let p = self.pending.swap_remove(index);
            self.state.apply(p.mv);
            self.last = p.serial;
            self.index += 1;
            out.events.push(CubeEvent::Move(MoveEvent {
                mv: p.mv,
                index: self.index,
                serial: p.serial,
                host: p.host,
                cube_ms: p.cube_ms,
                recovered: p.recovered,
                state: self.state,
                orientation: p.orientation,
            }));
            next = next.wrapping_add(1);
        }
        if self.latest == self.last {
            self.missing_since = None;
        } else {
            self.missing_since.get_or_insert(now);
        }
    }

    /// Asks the cube for the moves between the last delivered one and the
    /// earliest one waiting (or the newest serial known, if none are waiting).
    fn request_missing(&mut self, now: Duration, out: &mut Output) {
        if self.latest == self.last {
            return;
        }
        let top = match self.pending.iter().map(|p| self.ahead(p.serial)).min() {
            Some(earliest_waiting) => self.last.wrapping_add(earliest_waiting - 1),
            None => self.latest,
        };
        let missing = self.ahead(top) as u16;
        if missing == 0 {
            return;
        }
        // The firmware wants an odd start and an even count, and returns junk
        // for serials past 0, so a gap across the 255 -> 0 wrap takes two requests.
        let start = top | 1;
        let mut count = missing + (start != top) as u16;
        count += count % 2;
        count = count.min(start as u16 + 1);

        let request = packet::request_history(start, count as u8);
        if let Some((previous, at)) = self.last_request
            && previous == request
            && now.saturating_sub(at) < REQUEST_SPACING
        {
            return;
        }
        self.last_request = Some((request, now));
        out.commands.push(request);
    }

    fn resync(&mut self, serial: u8, state: CubeState, out: &mut Output) {
        // Count the moves we are skipping, unless the cube's counter went backwards.
        if self.ahead(serial) < 128 {
            self.index += self.ahead(serial) as u64;
        }
        self.state = state;
        self.last = serial;
        self.latest = serial;
        self.pending.clear();
        self.missing_since = None;
        out.events.push(CubeEvent::Resynced { state });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gan::packet::encode;
    use crate::moves::Face;

    const U: Move = Move::new(Face::U, false);
    const R: Move = Move::new(Face::R, false);
    const F: Move = Move::new(Face::F, false);
    const L: Move = Move::new(Face::L, true);
    const B: Move = Move::new(Face::B, true);

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn after(moves: &[Move]) -> CubeState {
        let mut state = CubeState::SOLVED;
        moves.iter().for_each(|&mv| state.apply(mv));
        state
    }

    /// A tracker driven by test packets, remembering everything it produced.
    struct Rig {
        tracker: Tracker,
        out: Output,
    }

    impl Rig {
        /// Starts from a solved cube whose move counter reads `serial`.
        fn synced_at(serial: u8) -> Self {
            let mut rig = Rig { tracker: Tracker::new(), out: Output::default() };
            rig.state(serial, &CubeState::SOLVED, 0);
            rig.out.clear();
            rig
        }

        fn mv(&mut self, mv: Move, serial: u8, at: u64) {
            self.tracker.handle(&encode::moves(&[(mv, serial, at as u32)]), ms(at), &mut self.out);
        }

        fn state(&mut self, serial: u8, state: &CubeState, at: u64) {
            self.tracker.handle(&encode::facelets(serial, state), ms(at), &mut self.out);
        }

        fn history(&mut self, start: u8, moves: &[Move], at: u64) {
            self.tracker.handle(&encode::history(start, moves), ms(at), &mut self.out);
        }

        fn moves(&self) -> Vec<(Move, u8, bool)> {
            let moves = self.out.events.iter().filter_map(|e| match e {
                CubeEvent::Move(m) => Some((m.mv, m.serial, m.recovered)),
                _ => None,
            });
            moves.collect()
        }

        fn indices(&self) -> Vec<u64> {
            let indices = self.out.events.iter().filter_map(|e| match e {
                CubeEvent::Move(m) => Some(m.index),
                _ => None,
            });
            indices.collect()
        }

        fn resyncs(&self) -> usize {
            self.out.events.iter().filter(|e| matches!(e, CubeEvent::Resynced { .. })).count()
        }
    }

    #[test]
    fn moves_in_order_are_delivered_as_they_arrive() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 11, 100);
        rig.mv(R, 12, 200);
        assert_eq!(rig.moves(), [(U, 11, false), (R, 12, false)]);
        assert!(rig.out.commands.is_empty());
        assert_eq!(rig.tracker.state(), Some(&after(&[U, R])));

        // The cube's periodic report agrees, so nothing more happens.
        rig.state(12, &after(&[U, R]), 1200);
        assert_eq!(rig.resyncs(), 0);
        assert!(rig.out.commands.is_empty());
    }

    #[test]
    fn duplicate_and_stale_moves_are_ignored() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 11, 100);
        rig.mv(U, 11, 110);
        rig.mv(R, 9, 120);
        assert_eq!(rig.moves(), [(U, 11, false)]);
    }

    #[test]
    fn a_lost_move_is_recovered_from_history_and_delivered_in_order() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 11, 100);
        rig.mv(F, 13, 300); // serial 12 never arrived
        assert_eq!(rig.moves(), [(U, 11, false)], "13 must wait for 12");
        assert_eq!(rig.out.commands, [packet::request_history(13, 2)]);

        rig.history(13, &[F, R], 330);
        assert_eq!(rig.moves(), [(U, 11, false), (R, 12, true), (F, 13, false)]);
        assert_eq!(rig.tracker.state(), Some(&after(&[U, R, F])));

        let delivered: Vec<_> = rig.out.events.iter().filter_map(|e| match e {
            CubeEvent::Move(m) => Some((m.host, m.cube_ms)),
            _ => None,
        }).collect();
        // The held-back move keeps its own timestamps; the recovered one has no cube clock.
        assert_eq!(delivered[1], (ms(330), None));
        assert_eq!(delivered[2], (ms(300), Some(300)));
    }

    #[test]
    fn a_lost_final_move_is_noticed_from_the_next_state_report() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 11, 100);
        // Serial 12 is lost and nothing follows it. The report right after is
        // too fresh to trust; the next one triggers the request.
        rig.state(12, &after(&[U, R]), 400);
        assert!(rig.out.commands.is_empty());
        rig.state(12, &after(&[U, R]), 1400);
        assert_eq!(rig.out.commands, [packet::request_history(13, 2)]);

        // The reply starts at 13, which does not exist yet and must be ignored.
        rig.history(13, &[B, R], 1430);
        assert_eq!(rig.moves(), [(U, 11, false), (R, 12, true)]);
        rig.state(12, &after(&[U, R]), 2400);
        assert_eq!(rig.resyncs(), 0);
    }

    #[test]
    fn serials_wrap_from_255_to_0() {
        let mut rig = Rig::synced_at(254);
        rig.mv(U, 255, 100);
        rig.mv(R, 0, 200);
        rig.mv(F, 1, 300);
        assert_eq!(rig.moves(), [(U, 255, false), (R, 0, false), (F, 1, false)]);
        assert_eq!(rig.indices(), [1, 2, 3], "the index keeps counting where the serial wraps");
        assert!(rig.out.commands.is_empty());
    }

    #[test]
    fn a_gap_across_the_wrap_is_recovered_in_two_requests() {
        let mut rig = Rig::synced_at(253);
        rig.mv(U, 2, 100); // 254, 255, 0 and 1 are missing
        assert_eq!(rig.out.commands, [packet::request_history(1, 2)]);

        rig.history(1, &[R, F], 130);
        assert_eq!(rig.out.commands.last(), Some(&packet::request_history(255, 2)));
        assert!(rig.moves().is_empty());

        rig.history(255, &[L, B], 160);
        assert_eq!(
            rig.moves(),
            [(B, 254, true), (L, 255, true), (F, 0, true), (R, 1, true), (U, 2, false)]
        );
        assert_eq!(rig.indices(), [1, 2, 3, 4, 5]);
        assert_eq!(rig.tracker.state(), Some(&after(&[B, L, F, R, U])));
    }

    #[test]
    fn identical_requests_are_spaced_out_but_retried() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 12, 100);
        rig.mv(R, 13, 150);
        assert_eq!(rig.out.commands.len(), 1, "same request again within the spacing");
        rig.mv(F, 14, 400);
        assert_eq!(rig.out.commands, [packet::request_history(11, 2); 2]);
    }

    #[test]
    fn unrecoverable_gaps_end_in_a_resync_instead_of_stalling() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 12, 100); // 11 is missing and the cube never supplies it
        let actual = after(&[R, U, F]);
        rig.state(13, &actual, 1000);
        assert_eq!(rig.resyncs(), 0);
        rig.state(13, &actual, 3200);
        assert_eq!(rig.resyncs(), 1);
        assert!(rig.moves().is_empty());
        assert_eq!(rig.tracker.state(), Some(&actual));

        // Tracking carries on from the cube's state.
        rig.mv(L, 14, 3300);
        assert_eq!(rig.moves(), [(L, 14, false)]);
        assert_eq!(rig.indices(), [4], "the three lost moves (11, 12, 13) are counted");
    }

    #[test]
    fn a_state_report_that_disagrees_forces_a_resync() {
        let mut rig = Rig::synced_at(10);
        rig.mv(U, 11, 100);
        rig.state(11, &after(&[R]), 1100);
        assert_eq!(rig.resyncs(), 1);
        assert_eq!(rig.tracker.state(), Some(&after(&[R])));
    }

    #[test]
    fn moves_seen_before_the_first_state_report_are_reconciled_with_it() {
        let mut rig = Rig { tracker: Tracker::new(), out: Output::default() };
        rig.mv(U, 11, 10);
        rig.mv(R, 12, 20);
        assert!(rig.moves().is_empty());
        // The report already includes move 11 but not 12.
        rig.state(11, &after(&[U]), 30);
        assert_eq!(rig.moves(), [(R, 12, false)]);
        assert_eq!(rig.tracker.state(), Some(&after(&[U, R])));
    }
}
