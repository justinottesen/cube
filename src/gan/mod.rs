//! GAN "Gen4" smart cube protocol (GAN 16 UI, 14 UI FreePlay, 12 UI Maglev).
//!
//! Layout and constants follow the MIT-licensed gan-web-bluetooth /
//! smartcube-web-bluetooth libraries.

pub mod crypto;
pub mod packet;
pub mod tracker;

pub use crypto::Crypter;
pub use tracker::{CubeEvent, MoveEvent, Output, RotationEvent, Tracker};
