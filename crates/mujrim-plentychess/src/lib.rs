//! Mujrim's own engine for the PlentyChess network: its search, move ordering,
//! time management and network code are written for this network alone.

mod engine;
mod history;
mod inputs;
mod network;
mod picker;
mod search;
mod simd;
mod table;
mod time;
mod tuning;

#[cfg(feature = "tune")]
pub mod tune;

pub use engine::PlentyChess;
