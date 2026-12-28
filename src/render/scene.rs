//! The cube as geometry. Coordinates are right-handed with x to the right,
//! y up and z towards the viewer; in the home pose the cube's R, U and F
//! faces point along +x, +y and +z. Each of the 27 cubies is a unit cube.

use bytemuck::{Pod, Zeroable};
use glam::camera::rh as camera;
use glam::{Mat4, Quat, Vec3};

use crate::moves::{Face, Move};
use crate::solution::{Layers, Step};
use crate::state::CubeState;

/// What to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    /// The colour of each sticker, in facelet-string order, named after the
    /// face it starts on.
    pub stickers: [Face; 54],
    /// A turn in progress, starting from `stickers`.
    pub turning: Option<Turning>,
    /// How the cube is held, as given by `OrientationTracker::pose`.
    pub pose: [f32; 4],
}

/// Part of the cube caught partway through a turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turning {
    pub layers: Layers,
    /// The face the turn is named after: clockwise is as seen looking at it.
    pub face: Face,
    /// How far it goes in all, in clockwise quarter turns: -1 for one the other way.
    pub quarters: i8,
    /// How far along it is, 0 to 1.
    pub progress: f32,
}

impl Turning {
    /// A quarter turn of one face, as a cube reports it.
    pub fn of_move(mv: Move, progress: f32) -> Self {
        Self { layers: Layers::Face, face: mv.face, quarters: if mv.prime { -1 } else { 1 }, progress }
    }

    /// A step of a written solution: any layers, and half turns too.
    pub fn of_step(step: Step, progress: f32) -> Self {
        let quarters = if step.quarters % 4 == 3 { -1 } else { (step.quarters % 4) as i8 };
        Self { layers: step.layers, face: step.face, quarters, progress }
    }
}

impl Scene {
    pub fn at_home(state: CubeState) -> Self {
        Self { stickers: state.stickers(), turning: None, pose: [0.0, 0.0, 0.0, 1.0] }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// Position within the cubie face, -1 to 1 each way, for drawing the sticker's outline.
    pub uv: [f32; 2],
    /// Sticker colour (linear RGB); alpha 0 marks a face with no sticker.
    pub color: [f32; 4],
}

pub const VERTEX_COUNT: usize = 27 * 6 * 4;
pub const INDEX_COUNT: usize = 27 * 6 * 6;

/// Outward direction of each face.
pub fn normal(face: Face) -> Vec3 {
    match face {
        Face::U => Vec3::Y,
        Face::R => Vec3::X,
        Face::F => Vec3::Z,
        Face::D => Vec3::NEG_Y,
        Face::L => Vec3::NEG_X,
        Face::B => Vec3::NEG_Z,
    }
}

/// Two directions spanning a face, chosen so that `a x b` points outward.
fn tangents(face: Face) -> (Vec3, Vec3) {
    match face {
        Face::U => (Vec3::Z, Vec3::X),
        Face::R => (Vec3::Y, Vec3::Z),
        Face::F => (Vec3::X, Vec3::Y),
        Face::D => (Vec3::X, Vec3::Z),
        Face::L => (Vec3::Z, Vec3::Y),
        Face::B => (Vec3::Y, Vec3::X),
    }
}

/// Where sticker `index` (0..54, in facelet-string order) sits: the centre of
/// its cubie, each coordinate -1, 0 or 1, and the face it is on.
pub fn sticker_slot(index: usize) -> (Vec3, Face) {
    let face = Face::ALL[index / 9];
    let (row, col) = ((index % 9 / 3) as f32, (index % 3) as f32);
    // Each face is read row by row, the way the facelet string lays it out.
    let cubie = match face {
        Face::U => Vec3::new(col - 1.0, 1.0, row - 1.0),
        Face::R => Vec3::new(1.0, 1.0 - row, 1.0 - col),
        Face::F => Vec3::new(col - 1.0, 1.0 - row, 1.0),
        Face::D => Vec3::new(col - 1.0, -1.0, 1.0 - row),
        Face::L => Vec3::new(-1.0, 1.0 - row, col - 1.0),
        Face::B => Vec3::new(1.0 - col, 1.0 - row, -1.0),
    };
    (cubie, face)
}

/// Sticker colours in linear RGB: white on top and green in front, the
/// standard scheme and the one GAN's own face names assume.
fn color(face: Face) -> [f32; 4] {
    let srgb: [u8; 3] = match face {
        Face::U => [0xF2, 0xF2, 0xF2],
        Face::R => [0xC8, 0x1E, 0x2B],
        Face::F => [0x00, 0x9B, 0x48],
        Face::D => [0xFF, 0xD5, 0x00],
        Face::L => [0xFF, 0x6C, 0x00],
        Face::B => [0x00, 0x51, 0xBA],
    };
    let linear = srgb.map(|c| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    [linear[0], linear[1], linear[2], 1.0]
}

/// The triangles for `scene`, before the whole-cube pose is applied (that is
/// [`model_matrix`]'s job). Always [`VERTEX_COUNT`] vertices.
pub fn vertices(scene: &Scene) -> Vec<Vertex> {
    let stickers = &scene.stickers;
    let sticker_on = |cubie: Vec3, face: Face| {
        (0..54).find(|&i| sticker_slot(i) == (cubie, face)).map(|i| color(stickers[i]))
    };
    let turn = scene.turning.map(|turning| {
        let axis = normal(turning.face);
        // Clockwise, seen from outside the face, is a negative angle about its normal.
        let whole = -f32::from(turning.quarters) * std::f32::consts::FRAC_PI_2;
        (axis, turning.layers, Quat::from_axis_angle(axis, whole * turning.progress.clamp(0.0, 1.0)))
    });

    let mut out = Vec::with_capacity(VERTEX_COUNT);
    for index in 0..27 {
        let cubie = Vec3::new((index % 3) as f32 - 1.0, (index / 3 % 3) as f32 - 1.0, (index / 9) as f32 - 1.0);
        let rotation = match turn {
            // How far towards the turning face the cubie is: 1 in its layer.
            Some((axis, layers, rotation)) => {
                let depth = cubie.dot(axis);
                let turns = match layers {
                    Layers::Face => depth > 0.5,
                    Layers::Wide => depth > -0.5,
                    Layers::Slice => depth.abs() < 0.5,
                    Layers::Whole => true,
                };
                if turns { rotation } else { Quat::IDENTITY }
            }
            None => Quat::IDENTITY,
        };
        for face in Face::ALL {
            let (outward, (a, b)) = (normal(face), tangents(face));
            let color = sticker_on(cubie, face).unwrap_or([0.0; 4]);
            for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = cubie + (outward + a * u + b * v) * 0.5;
                out.push(Vertex {
                    position: (rotation * corner).to_array(),
                    normal: (rotation * outward).to_array(),
                    uv: [u, v],
                    color,
                });
            }
        }
    }
    out
}

/// Triangle indices for [`vertices`]; they never change.
pub fn indices() -> Vec<u16> {
    (0..27 * 6).flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|corner| quad * 4 + corner)).collect()
}

/// The rotation that puts the cube in `pose`.
///
/// The pose is expressed in the tracker's axes (x right, y back, z up), which
/// is the same handedness as ours with y and z exchanged.
pub fn model_matrix(pose: [f32; 4]) -> Mat4 {
    Mat4::from_quat(pose_to_quat(pose))
}

pub fn pose_to_quat([x, y, z, w]: [f32; 4]) -> Quat {
    Quat::from_xyzw(x, z, -y, w).normalize()
}

/// A fixed camera in front of the cube, above and to the right, so that the
/// home pose shows the U, F and R faces.
pub fn view_projection(aspect: f32) -> Mat4 {
    let (yaw, pitch) = (28f32.to_radians(), 26f32.to_radians());
    // A narrow field of view from further away keeps the perspective gentle.
    let field_of_view = 24f32.to_radians();
    // Far enough that the cube fits whichever way it is turned, even in a narrow window.
    let distance = 13.8 / aspect.min(1.0);
    let eye = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos()) * distance;
    // wgpu's clip space is the DirectX one: y up, depth from 0 to 1.
    camera::proj::directx::perspective(field_of_view, aspect, 1.0, 100.0)
        * camera::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: Move = Move::new(Face::U, false);

    /// The colour showing on each face's nine stickers, as (face, colours).
    fn visible(scene: &Scene) -> Vec<(Face, Vec<[f32; 4]>)> {
        let vertices = vertices(scene);
        Face::ALL
            .into_iter()
            .map(|face| {
                // Quads that lie in this face's outer plane, facing outward.
                let quads = vertices.chunks(4).filter(|quad| {
                    let centre = quad.iter().map(|v| Vec3::from(v.position)).sum::<Vec3>() / 4.0;
                    Vec3::from(quad[0].normal).dot(normal(face)) > 0.99 && centre.dot(normal(face)) > 1.49
                });
                (face, quads.map(|quad| quad[0].color).collect())
            })
            .collect()
    }

    #[test]
    fn every_sticker_has_its_own_slot_on_the_surface() {
        let slots: Vec<_> = (0..54).map(sticker_slot).collect();
        for (i, (cubie, face)) in slots.iter().enumerate() {
            assert_eq!(cubie.dot(normal(*face)), 1.0, "sticker {i} is not on its face");
            assert!(!slots[..i].contains(&(*cubie, *face)), "sticker {i} shares a slot");
        }
    }

    #[test]
    fn sticker_slots_agree_with_how_corners_are_numbered() {
        // The three stickers of a corner piece must sit on the same cubie.
        // These triples come from the cube state's own corner table.
        for corner in [[8, 9, 20], [6, 18, 38], [0, 36, 47], [2, 45, 11], [29, 26, 15], [27, 44, 24], [33, 53, 42], [35, 17, 51]] {
            let cubies = corner.map(|i| sticker_slot(i).0);
            assert!(cubies.iter().all(|c| *c == cubies[0] && c.abs() == Vec3::ONE), "{corner:?}");
        }
        // Likewise the two stickers of an edge piece.
        for edge in [[5, 10], [7, 19], [3, 37], [1, 46], [32, 16], [28, 25], [30, 43], [34, 52], [23, 12], [21, 41], [50, 39], [48, 14]] {
            assert_eq!(sticker_slot(edge[0]).0, sticker_slot(edge[1]).0, "{edge:?}");
        }
    }

    #[test]
    fn a_solved_cube_shows_one_colour_per_face() {
        let scene = Scene::at_home(CubeState::SOLVED);
        assert_eq!(vertices(&scene).len(), VERTEX_COUNT);
        assert_eq!(indices().len(), INDEX_COUNT);
        for (face, colours) in visible(&scene) {
            assert_eq!(colours, vec![color(face); 9], "{face:?}");
        }
    }

    #[test]
    fn a_finished_turn_animation_lands_exactly_on_the_next_state() {
        let mut state = CubeState::SOLVED;
        for mv in [Move::new(Face::R, false), U, Move::new(Face::F, true), Move::new(Face::L, false), Move::new(Face::D, true), Move::new(Face::B, false)] {
            // The old state with the layer turned all the way...
            let turned = visible(&Scene { turning: Some(Turning::of_move(mv, 1.0)), ..Scene::at_home(state) });
            // ...must look the same as the new state standing still.
            state.apply(mv);
            let after = visible(&Scene::at_home(state));
            for ((face, mut turned), (_, mut after)) in turned.into_iter().zip(after) {
                // Compare as sets: which quad carries which sticker differs, the picture does not.
                let key = |c: &[f32; 4]| c.map(f32::to_bits);
                turned.sort_by_key(key);
                after.sort_by_key(key);
                assert_eq!(turned, after, "{mv} on face {face:?}");
            }
        }
    }

    #[test]
    fn a_finished_step_of_any_kind_lands_exactly_on_the_next_arrangement() {
        use crate::stickers::Stickers;
        use std::time::Duration;

        // A cube that is not solved, so that no two faces look alike.
        let mut cube = Stickers::solved();
        for (face, quarters) in [(Face::R, 1), (Face::U, 2), (Face::F, 3), (Face::L, 1), (Face::D, 3), (Face::B, 2), (Face::U, 1)] {
            cube.apply(Step::new(Layers::Face, face, quarters, Duration::ZERO));
        }
        let at_home = |cube: &Stickers| Scene { stickers: cube.colours(), turning: None, pose: [0.0, 0.0, 0.0, 1.0] };
        for layers in [Layers::Face, Layers::Wide, Layers::Slice, Layers::Whole] {
            for face in Face::ALL {
                for quarters in 1..=3 {
                    let step = Step::new(layers, face, quarters, Duration::ZERO);
                    let turned = visible(&Scene { turning: Some(Turning::of_step(step, 1.0)), ..at_home(&cube) });
                    let mut next = cube.clone();
                    next.apply(step);
                    let after = visible(&at_home(&next));
                    for ((side, mut turned), (_, mut after)) in turned.into_iter().zip(after) {
                        let key = |c: &[f32; 4]| c.map(f32::to_bits);
                        turned.sort_by_key(key);
                        after.sort_by_key(key);
                        assert_eq!(turned, after, "{step} on side {side:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_clockwise_u_turn_carries_the_front_row_to_the_left() {
        // Halfway through U, the top layer's front-right corner has swung towards the viewer's left.
        let scene = Scene { turning: Some(Turning::of_move(U, 1.0)), ..Scene::at_home(CubeState::SOLVED) };
        let green = color(Face::F);
        let moved: Vec<Vec3> = vertices(&scene)
            .chunks(4)
            .filter(|quad| quad[0].color == green && quad[0].position[1] > 0.4)
            .map(|quad| Vec3::from(quad[0].normal))
            .collect();
        assert_eq!(moved.len(), 3);
        assert!(moved.iter().all(|n| n.dot(Vec3::NEG_X) > 0.99), "U sends F stickers to L, got {moved:?}");
    }

    #[test]
    fn the_home_pose_leaves_the_cube_alone_and_x_brings_the_front_up() {
        assert!(model_matrix([0.0, 0.0, 0.0, 1.0]).abs_diff_eq(Mat4::IDENTITY, 1e-6));
        // The tracker's x rotation: a quarter turn clockwise about its +x axis.
        let half = std::f32::consts::FRAC_PI_4;
        let x = model_matrix([-half.sin(), 0.0, 0.0, half.cos()]);
        assert!(x.transform_vector3(normal(Face::F)).abs_diff_eq(Vec3::Y, 1e-5), "F ends up on top");
        assert!(x.transform_vector3(normal(Face::U)).abs_diff_eq(Vec3::NEG_Z, 1e-5), "U ends up at the back");
    }
}
