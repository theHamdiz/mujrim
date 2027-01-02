//! Mujrim's own engine for the Reckless network: its search, move ordering, time
//! management and network code are written for this network alone.

mod engine;
mod history;
mod network;
mod picker;
mod search;
mod simd;
mod table;
mod thinker;
mod threats;
mod time;
mod tuning;

#[cfg(feature = "tune")]
pub mod tune;

pub use engine::Reckless;
pub use thinker::{MATE_SCORE, Thinker, Until};
