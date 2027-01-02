//! Mujrim Benchmarker — benchmark suite for chess engines.
//!
//! Every engine runs as a program of its own over UCI or XBoard, ours as well as others.
//!
//! - Bratko-Kopec test suite (24 positions) and files of positions
//! - Matches, tournaments and comparisons of two builds
//! - What the processor and the graphics card of this computer can do
//! - Optional view in the terminal (ratatui)

pub mod adapter_gauntlet;
pub mod compare;
pub mod external;
pub mod hardware;
pub mod iterate;
pub mod replay;
pub mod strength;
pub mod suite;

#[cfg(feature = "tui")]
pub mod tui;
