//! Ateed: our own network, and the engine written for it.

mod engine;
mod history;
pub mod inputs;
pub mod likeness;
mod looker;
pub mod network;
mod personality;
mod picker;
mod search;
mod simd;
pub mod sparring;
mod table;
mod time;
mod tuning;
mod variant;

#[cfg(feature = "tune")]
pub mod tune;

pub use engine::Ateed;
