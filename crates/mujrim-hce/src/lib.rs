//! Mujrim's engine without a network. Its evaluation is a set of rules
//! (`evaluation.rs`) whose points were fitted to the positions that our network
//! is trained on. The search is its own, like that of every dedicated engine.

mod engine;
pub mod evaluation;
mod history;
mod picker;
pub mod points;
mod search;
mod table;
pub mod terms;
mod time;
mod tuning;
pub mod weights;

#[cfg(feature = "tune")]
pub mod tune;

pub use engine::Rules;
