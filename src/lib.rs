//! Core of the speedcubing app: reading a Bluetooth smart cube as an ordered,
//! gap-free stream of face turns and whole-cube rotations.

pub mod algorithm;
pub mod analysis;
pub mod ble;
pub mod cases;
pub mod gan;
pub mod guide;
pub mod logbook;
pub mod moves;
pub mod orientation;
pub mod penalty;
pub mod render;
pub mod replay;
pub mod scramble;
pub mod session;
pub mod solution;
pub mod state;
pub mod stats;
pub mod stickers;
pub mod store;
pub mod timer;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
