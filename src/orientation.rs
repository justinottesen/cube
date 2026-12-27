//! Whole-cube rotations (x, y, z) from the cube's gyro.
//!
//! The cube reports face turns relative to its own centres: "U" always means
//! the same physical centre, however the cube is held. The gyro reports how
//! the core is oriented in space. Snapping that to the nearest of the 24 ways
//! a cube can sit gives both rotation events and the mapping from the cube's
//! face names to the faces as the solver sees them.
//!
//! Axis conventions follow the gan-cube-sample visualiser: with the cube in
//! its home pose (U up, F towards the solver) the gyro's body axes are
//! +x = R, +y = B, +z = U, and the reported quaternion takes body coordinates
//! to world coordinates.

use std::fmt;
use std::sync::LazyLock;
use std::time::Duration;

use crate::moves::{Face, Move};

/// A new orientation must be closer than the current one by this much before
/// it takes over, so a cube held near 45 degrees does not flicker between two.
/// A quarter rotation therefore registers a little past halfway (55 degrees).
const SWITCH_MARGIN: f32 = 20.0 * RADIANS;
/// While the cube is within this of a clean orientation, the leftover tilt is
/// treated as holding style and gyro drift, and slowly absorbed.
const ABSORB_WITHIN: f32 = 25.0 * RADIANS;
/// Time constant of that absorption, in seconds. Long against any deliberate
/// rotation, short against drift (a gyro without a compass wanders in yaw).
const ABSORB_TIME: f32 = 5.0;
/// Longest gap between samples that still counts as continuous motion, in seconds.
const MAX_STEP: f32 = 0.5;
/// Samples are ignored for this long after the first one. A GAN 16 UI's
/// readings swing through some 90 degrees in the first second after
/// connecting, while its sensor fusion settles, even with the cube lying still.
const SETTLE_TIME: Duration = Duration::from_millis(1500);

const RADIANS: f32 = std::f32::consts::PI / 180.0;

/// (x, y, z, w)
type Quat = [f32; 4];
const IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Follows R.
    X,
    /// Follows U.
    Y,
    /// Follows F.
    Z,
}

/// A whole-cube rotation in standard notation: `x`, `y2`, `z'`...
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rotation {
    pub axis: Axis,
    /// Clockwise quarter turns: 1, 2, or 3 (which is one counter-clockwise).
    pub quarters: u8,
}

impl Rotation {
    pub const fn new(axis: Axis, quarters: u8) -> Self {
        Self { axis, quarters }
    }

    fn quat(self) -> Quat {
        // Home-frame axes are x = right, y = back, z = up. A clockwise turn,
        // seen from outside the face, is a negative angle about its normal.
        let normal = match self.axis {
            Axis::X => [1.0, 0.0, 0.0],
            Axis::Y => [0.0, 0.0, 1.0],
            Axis::Z => [0.0, -1.0, 0.0],
        };
        axis_angle(normal, -90.0 * RADIANS * self.quarters as f32)
    }
}

impl Rotation {
    /// Reads `x`, `y2`, `z'`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut letters = text.chars();
        let axis = match letters.next()? {
            'x' => Axis::X,
            'y' => Axis::Y,
            'z' => Axis::Z,
            _ => return None,
        };
        let quarters = match letters.as_str() {
            "" => 1,
            "2" => 2,
            "'" => 3,
            _ => return None,
        };
        Some(Self::new(axis, quarters))
    }
}

impl fmt::Display for Rotation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let axis = ["x", "y", "z"][self.axis as usize];
        let suffix = ["", "", "2", "'"][self.quarters as usize % 4];
        f.pad(&format!("{axis}{suffix}"))
    }
}

/// One of the 24 ways the cube can sit relative to the solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Orientation(u8);

impl Orientation {
    /// The cube's U face up and its F face towards the solver.
    pub const HOME: Orientation = Orientation(0);

    /// Where the solver sees one of the cube's own faces.
    pub fn seen(self, face: Face) -> Face {
        GROUP[self.0 as usize].seen[face as usize]
    }

    /// A move the cube reported, as the solver would write it down.
    pub fn seen_move(self, mv: Move) -> Move {
        Move::new(self.seen(mv.face), mv.prime)
    }

    /// The cube face currently on top.
    pub fn top(self) -> Face {
        self.cube_face_at(Face::U)
    }

    /// The cube face currently towards the solver.
    pub fn front(self) -> Face {
        self.cube_face_at(Face::F)
    }

    /// The rotations that bring a cube from home to sitting this way, in
    /// order: none, one or two of them.
    pub fn rotations(self) -> impl Iterator<Item = Rotation> {
        GROUP[self.0 as usize].name.into_iter().flatten()
    }

    fn cube_face_at(self, position: Face) -> Face {
        Face::ALL.into_iter().find(|&face| self.seen(face) == position).unwrap()
    }
}

struct Element {
    /// Takes the cube's body coordinates to the solver's coordinates.
    quat: Quat,
    /// For each of the cube's faces, where the solver sees it.
    seen: [Face; 6],
    /// The rotations that reach this orientation from home, in order.
    name: [Option<Rotation>; 2],
}

/// All 24 orientations, home first.
static GROUP: LazyLock<Vec<Element>> = LazyLock::new(|| {
    const NORMALS: [[f32; 3]; 6] = [
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, -1.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let element = |quat: Quat, name| {
        let seen = NORMALS.map(|normal| {
            let now = rotate(quat, normal);
            let position = NORMALS.iter().position(|n| dot3(*n, now) > 0.9).unwrap();
            Face::ALL[position]
        });
        Element { quat, seen, name }
    };

    // Breadth first from home, so every orientation gets its shortest name.
    let mut group = vec![element(IDENTITY, [None, None])];
    let mut next = 0;
    while next < group.len() {
        let (from, name) = (group[next].quat, group[next].name);
        next += 1;
        if name[1].is_some() {
            continue;
        }
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for quarters in 1..=3 {
                let rotation = Rotation::new(axis, quarters);
                let quat = mul(rotation.quat(), from);
                if !group.iter().any(|e| angle_between(e.quat, quat) < 0.1) {
                    let name = if name[0].is_some() { [name[0], Some(rotation)] } else { [Some(rotation), None] };
                    group.push(element(quat, name));
                }
            }
        }
    }
    group
});

fn index_of(quat: Quat) -> u8 {
    GROUP.iter().position(|e| angle_between(e.quat, quat) < 0.1).unwrap() as u8
}

/// What a gyro sample changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// The pose in this sample was taken as home.
    Home,
    /// The cube was rotated: one or two rotations, each with the orientation it led to.
    Rotated([Option<(Rotation, Orientation)>; 2]),
}

/// Follows the cube's orientation from a stream of gyro quaternions.
pub struct OrientationTracker {
    /// The gyro reading that corresponds to the home orientation. Nudged over
    /// time to follow drift and the way the solver holds the cube.
    basis: Option<Quat>,
    current: u8,
    pose: Option<Quat>,
    first_sample: Option<Duration>,
    last_sample: Option<Duration>,
}

impl Default for OrientationTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl OrientationTracker {
    /// The first sample after the gyro has settled is taken as the home
    /// pose; see [`Self::set_home`].
    pub fn new() -> Self {
        Self { basis: None, current: 0, pose: None, first_sample: None, last_sample: None }
    }

    /// The cube's exact pose relative to home, not snapped to one of the 24:
    /// the rotation (x, y, z, w) taking the cube's own axes (x = R, y = B,
    /// z = U) to the solver's (x = right, y = back, z = up). `None` until the
    /// gyro has settled.
    pub fn pose(&self) -> Option<[f32; 4]> {
        self.pose
    }

    pub fn orientation(&self) -> Orientation {
        Orientation(self.current)
    }

    /// Declares that the cube is being held in its home pose right now (U up,
    /// F towards the solver). Takes effect on the next sample.
    ///
    /// The gyro knows which way is up but not where the solver is sitting, so
    /// something has to say which side is the front at least once.
    pub fn set_home(&mut self) {
        self.basis = None;
    }

    /// Feeds one gyro quaternion (x, y, z, w) received at `now`.
    pub fn update(&mut self, sample: Quat, now: Duration) -> Option<Change> {
        let sample = normalize(sample)?;
        if now.saturating_sub(*self.first_sample.get_or_insert(now)) < SETTLE_TIME {
            return None;
        }
        let step = self.last_sample.replace(now).map_or(0.0, |before| now.saturating_sub(before).as_secs_f32());
        let Some(basis) = self.basis else {
            self.basis = Some(sample);
            self.current = 0;
            self.pose = Some(IDENTITY);
            return Some(Change::Home);
        };

        // The cube's pose relative to home, to compare against the 24 clean ones.
        let pose = mul(conjugate(basis), sample);
        self.pose = Some(pose);
        let distance = |index: u8| angle_between(pose, GROUP[index as usize].quat);
        let nearest = (0..GROUP.len() as u8).min_by(|&a, &b| distance(a).total_cmp(&distance(b))).unwrap();
        let previous = self.current;
        if distance(nearest) + SWITCH_MARGIN < distance(previous) {
            self.current = nearest;
        }

        // pose = leftover * clean. Fold a little of the leftover into the basis.
        let clean = GROUP[self.current as usize].quat;
        let leftover = mul(pose, conjugate(clean));
        if angle_between(leftover, IDENTITY) < ABSORB_WITHIN {
            let share = step.min(MAX_STEP) / ABSORB_TIME;
            self.basis = normalize(mul(basis, power(leftover, share)));
        }

        if self.current == previous {
            return None;
        }
        // Name the rotation by what it does in the solver's frame.
        let from = GROUP[previous as usize].quat;
        let name = GROUP[index_of(mul(clean, conjugate(from))) as usize].name;
        let mut reached = from;
        Some(Change::Rotated(name.map(|rotation| {
            let rotation = rotation?;
            reached = mul(rotation.quat(), reached);
            Some((rotation, Orientation(index_of(reached))))
        })))
    }
}

fn mul(a: Quat, b: Quat) -> Quat {
    let ([ax, ay, az, aw], [bx, by, bz, bw]) = (a, b);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn conjugate([x, y, z, w]: Quat) -> Quat {
    [-x, -y, -z, w]
}

fn normalize(q: Quat) -> Option<Quat> {
    let length = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    (length > 0.5 && length < 1.5).then(|| q.map(|c| c / length))
}

fn axis_angle(axis: [f32; 3], angle: f32) -> Quat {
    let (sin, cos) = (angle / 2.0).sin_cos();
    [axis[0] * sin, axis[1] * sin, axis[2] * sin, cos]
}

fn rotate(q: Quat, v: [f32; 3]) -> [f32; 3] {
    let [x, y, z, _] = mul(mul(q, [v[0], v[1], v[2], 0.0]), conjugate(q));
    [x, y, z]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The angle of the rotation that separates two orientations, in radians.
fn angle_between(a: Quat, b: Quat) -> f32 {
    // q and -q are the same rotation, hence the absolute value.
    let dot: f32 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    2.0 * dot.abs().min(1.0).acos()
}

/// The same rotation scaled to `share` of its angle.
fn power(q: Quat, share: f32) -> Quat {
    let q = if q[3] < 0.0 { q.map(|c| -c) } else { q };
    let half_sin = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
    if half_sin < 1e-6 {
        return IDENTITY;
    }
    let angle = 2.0 * half_sin.atan2(q[3]);
    axis_angle([q[0] / half_sin, q[1] / half_sin, q[2] / half_sin], angle * share)
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: Rotation = Rotation::new(Axis::X, 1);
    const Y: Rotation = Rotation::new(Axis::Y, 1);
    const Z: Rotation = Rotation::new(Axis::Z, 1);

    /// `rotation`, but only `degrees` of the way round its first quarter.
    fn partial(rotation: Rotation, degrees: f32) -> Quat {
        power(rotation.quat(), degrees / 90.0)
    }

    /// A simulated cube: applies rotations in the solver's frame and reports
    /// them the way the gyro would, through a world frame that matches nothing.
    struct Sim {
        tracker: OrientationTracker,
        /// Body -> solver.
        pose: Quat,
        /// Solver -> gyro world. Changing it models drift.
        world: Quat,
        now: Duration,
        log: Vec<Rotation>,
    }

    impl Sim {
        fn at_home() -> Self {
            let mut sim = Sim {
                tracker: OrientationTracker::new(),
                pose: IDENTITY,
                world: normalize([0.3, -0.5, 0.1, 0.7]).unwrap(),
                now: Duration::ZERO,
                log: Vec::new(),
            };
            // Nothing is reported while the gyro settles; then the pose becomes home.
            let changes: Vec<_> = (0..16).map(|_| sim.sample()).collect();
            assert!(changes[..15].iter().all(Option::is_none));
            assert_eq!(changes[15], Some(Change::Home));
            sim
        }

        fn sample(&mut self) -> Option<Change> {
            self.now += Duration::from_millis(100);
            let change = self.tracker.update(mul(self.world, self.pose), self.now);
            if let Some(Change::Rotated(steps)) = change {
                self.log.extend(steps.iter().flatten().map(|(rotation, _)| *rotation));
            }
            change
        }

        /// Rotates the cube by `turn` (in the solver's frame) in one jump.
        fn jump(&mut self, turn: Quat) {
            self.pose = mul(turn, self.pose);
            self.sample();
        }

        /// Rotates the cube smoothly, `samples` gyro readings along the way.
        fn sweep(&mut self, rotation: Rotation, samples: u32) {
            let degrees = if rotation.quarters == 3 { -90.0 } else { 90.0 * rotation.quarters as f32 };
            for _ in 0..samples {
                self.jump(partial(Rotation::new(rotation.axis, 1), degrees / samples as f32));
            }
        }

        fn orientation(&self) -> Orientation {
            self.tracker.orientation()
        }
    }

    #[test]
    fn readings_from_the_first_moments_after_connecting_are_ignored() {
        // Yaw readings from a real GAN 16 UI lying still on a desk, 100 ms apart.
        let mut tracker = OrientationTracker::new();
        let yaws = [-6.7, -59.9, -86.7, -86.7, -85.6, -86.6, -82.5, -90.4, -94.1, -95.3, -95.8, -94.4, -96.8];
        let mut changes = Vec::new();
        for (i, yaw) in yaws.into_iter().chain([-100.0; 40]).enumerate() {
            let sample = axis_angle([0.0, 0.0, 1.0], yaw * RADIANS);
            changes.extend(tracker.update(sample, Duration::from_millis(100 * i as u64)));
        }
        assert_eq!(changes, [Change::Home]);
        assert_eq!(tracker.orientation(), Orientation::HOME);
    }

    #[test]
    fn there_are_24_orientations_with_shortest_names() {
        assert_eq!(GROUP.len(), 24);
        let names = |count| GROUP.iter().filter(|e| e.name.iter().flatten().count() == count).count();
        assert_eq!((names(0), names(1), names(2)), (1, 9, 14));
        assert_eq!(Orientation::HOME.top(), Face::U);
        assert_eq!(Orientation::HOME.front(), Face::F);
    }

    #[test]
    fn rotations_display_in_standard_notation() {
        let shown = [X, Rotation::new(Axis::Y, 2), Rotation::new(Axis::Z, 3)].map(|r| r.to_string());
        assert_eq!(shown, ["x", "y2", "z'"]);
    }

    #[test]
    fn each_rotation_moves_the_faces_the_way_the_notation_says() {
        // (rotation, face that ends up on top, face that ends up in front)
        let cases = [
            (X, Face::F, Face::D),
            (Rotation::new(Axis::X, 3), Face::B, Face::U),
            (Y, Face::U, Face::R),
            (Rotation::new(Axis::Y, 3), Face::U, Face::L),
            (Z, Face::L, Face::F),
            (Rotation::new(Axis::Z, 3), Face::R, Face::F),
            (Rotation::new(Axis::X, 2), Face::D, Face::B),
            (Rotation::new(Axis::Y, 2), Face::U, Face::B),
            (Rotation::new(Axis::Z, 2), Face::D, Face::F),
        ];
        for (rotation, top, front) in cases {
            let mut sim = Sim::at_home();
            if rotation.quarters == 2 {
                // Swept slowly, a half turn is seen as two quarters; see the jump test.
                sim.jump(rotation.quat());
            } else {
                sim.sweep(rotation, 6);
            }
            assert_eq!(sim.log, [rotation], "{rotation}");
            assert_eq!((sim.orientation().top(), sim.orientation().front()), (top, front), "{rotation}");
        }
    }

    #[test]
    fn later_rotations_are_named_in_the_solvers_frame_not_the_cubes() {
        let mut sim = Sim::at_home();
        sim.sweep(X, 5);
        // Still a rotation about the vertical axis, though the cube's own U axis now points back.
        sim.sweep(Y, 5);
        sim.sweep(Rotation::new(Axis::Z, 3), 5);
        assert_eq!(sim.log, [X, Y, Rotation::new(Axis::Z, 3)]);
    }

    #[test]
    fn moves_are_translated_to_what_the_solver_sees() {
        let mut sim = Sim::at_home();
        sim.sweep(X, 5);
        // After x the cube's F centre is on top, so turning that layer is a U for the solver.
        assert_eq!(sim.orientation().seen_move(Move::new(Face::F, true)), Move::new(Face::U, true));
        assert_eq!(sim.orientation().seen(Face::R), Face::R);
        assert_eq!(sim.orientation().seen(Face::U), Face::B);
    }

    #[test]
    fn a_rotation_registers_past_halfway_and_does_not_flicker() {
        let mut sim = Sim::at_home();
        let mut at = 0.0;
        let mut move_to = |sim: &mut Sim, degrees: f32| {
            sim.jump(partial(X, degrees - at));
            at = degrees;
            sim.log.clone()
        };
        assert_eq!(move_to(&mut sim, 40.0), []);
        assert_eq!(move_to(&mut sim, 50.0), []);
        assert_eq!(move_to(&mut sim, 60.0), [X]);
        assert_eq!(move_to(&mut sim, 40.0), [X], "wobbling back over the middle changes nothing");
        assert_eq!(move_to(&mut sim, 50.0), [X]);
        assert_eq!(move_to(&mut sim, 30.0), [X, Rotation::new(Axis::X, 3)]);
    }

    #[test]
    fn a_half_turn_between_samples_is_one_event() {
        let mut sim = Sim::at_home();
        sim.jump(Rotation::new(Axis::Y, 2).quat());
        assert_eq!(sim.log, [Rotation::new(Axis::Y, 2)]);
    }

    #[test]
    fn a_diagonal_jump_becomes_two_rotations_that_compose_to_it() {
        let mut sim = Sim::at_home();
        sim.jump(mul(Y.quat(), X.quat())); // x then y, between two samples
        assert_eq!(sim.log.len(), 2);
        let composed = mul(sim.log[1].quat(), sim.log[0].quat());
        assert!(angle_between(composed, mul(Y.quat(), X.quat())) < 0.01);

        // The orientation reported with each step is the one that step leads to.
        let mut again = Sim::at_home();
        again.pose = mul(Y.quat(), X.quat());
        let Some(Change::Rotated([Some((first, middle)), Some((_, end))])) = again.sample() else {
            panic!("expected two rotations");
        };
        assert_eq!(middle, Orientation(index_of(first.quat())));
        assert_eq!(end, again.orientation());
    }

    #[test]
    fn tilting_the_cube_to_look_at_it_is_not_a_rotation() {
        let mut sim = Sim::at_home();
        for degrees in [35.0, -35.0, 20.0] {
            sim.jump(partial(X, degrees));
            sim.jump(partial(Y, degrees));
            sim.jump(partial(Y, -degrees));
            sim.jump(partial(X, -degrees));
        }
        assert!(sim.log.is_empty());
    }

    #[test]
    fn slow_gyro_drift_is_absorbed_and_real_rotations_still_register() {
        let mut sim = Sim::at_home();
        // Two minutes of yaw drift at one degree a second: 120 degrees in total.
        for _ in 0..1200 {
            sim.world = mul(sim.world, partial(Y, 0.1));
            sim.sample();
        }
        assert!(sim.log.is_empty(), "drift was mistaken for {:?}", sim.log);
        sim.sweep(Rotation::new(Axis::Y, 3), 4);
        sim.sweep(X, 4);
        assert_eq!(sim.log, [Rotation::new(Axis::Y, 3), X]);
    }

    #[test]
    fn a_habitual_tilt_is_absorbed_so_rotations_from_it_register_cleanly() {
        let mut sim = Sim::at_home();
        sim.jump(partial(X, 20.0)); // held tilted towards the solver from here on
        for _ in 0..300 {
            sim.sample();
        }
        sim.sweep(Z, 5);
        sim.sweep(Rotation::new(Axis::Z, 3), 5);
        assert_eq!(sim.log, [Z, Rotation::new(Axis::Z, 3)]);
    }

    #[test]
    fn setting_home_restarts_from_the_current_pose() {
        let mut sim = Sim::at_home();
        sim.sweep(X, 5);
        assert_ne!(sim.orientation(), Orientation::HOME);
        // Suppose that was wrong, and the solver is in fact holding the cube
        // in its home pose (tilted a little, as people do) and says so.
        sim.pose = partial(X, 20.0);
        sim.tracker.set_home();
        assert_eq!(sim.sample(), Some(Change::Home));
        assert_eq!(sim.orientation(), Orientation::HOME);
        sim.log.clear();
        sim.sweep(Y, 5);
        assert_eq!(sim.log, [Y]);
    }

    #[test]
    fn the_negated_quaternion_is_the_same_orientation() {
        let mut sim = Sim::at_home();
        sim.world = sim.world.map(|c| -c);
        assert_eq!(sim.sample(), None);
        assert_eq!(sim.tracker.update([0.0; 4], sim.now), None, "an all-zero sample is ignored");
    }
}
