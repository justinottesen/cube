//! Drawing the cube in 3D: [`scene`] turns a cube state into triangles and
//! [`gpu`] draws them into an image.

pub mod gpu;
pub mod scene;

pub use gpu::CubeRenderer;
pub use scene::Scene;
