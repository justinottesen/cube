//! Core of the speedcubing app: reading a Bluetooth smart cube as an ordered,
//! gap-free stream of face turns.

pub mod ble;
pub mod gan;
pub mod moves;
pub mod state;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
