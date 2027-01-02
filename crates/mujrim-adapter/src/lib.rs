//! What a dedicated engine provides, and the UCI loop that drives it.
//!
//! An engine keeps its own board, search, evaluation and network. [`run`] is
//! compiled once per engine, so nothing here is dispatched at runtime.

pub mod cpu_variant;
mod limits;
pub mod memory;
pub mod network;
mod uci;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use position::Position;

pub use limits::{Clock, Limits};
pub use syzygy::{Ending, Tables};
pub use uci::{STARTPOS, centipawns, print_line, run};

pub trait Adapter: Sized + Send {
    const NAME: &'static str;
    const AUTHOR: &'static str;
    /// Official file name of the network this engine evaluates with.
    const NETWORK: &'static str;
    const DEFAULT_HASH_MB: usize;
    const MAX_HASH_MB: usize;
    const MAX_THREADS: usize = 512;
    /// Options beyond the common ones, as printed after `option `.
    const OPTIONS: &'static [&'static str] = &[];

    /// Fails with a message for the user, such as a missing network.
    fn new() -> Result<Self, String>;
    fn resize_hash(&mut self, megabytes: usize);
    fn set_threads(&mut self, threads: usize);
    /// Applies `UCI_Chess960`, for engines that need to be told.
    fn set_chess960(&mut self, _enabled: bool) {}
    /// Applies one of [`Self::OPTIONS`]; `name` is lowercase.
    fn set_option(&mut self, _name: &str, _value: &str) {}
    /// Gives the search endgame tables to look into, or takes them away.
    fn set_tables(&mut self, tables: Option<Arc<Tables>>);
    /// The position to play from, if its best move may come from endgame tables.
    fn table_position(&self) -> Option<&Position>;
    fn new_game(&mut self);
    /// Leaves the previous position in place when the new one is invalid.
    fn set_position(&mut self, fen: &str, moves: &[&str]) -> Result<(), String>;
    /// Prints `info` lines and returns the best move in UCI notation, if possible
    /// followed by `ponder` and the expected answer.
    fn search(&mut self, limits: &Limits, stop: &AtomicBool) -> String;
    /// Static evaluation for the side to move, in the engine's own units.
    fn evaluate(&self) -> i32;
    fn perft(&self, depth: u32) -> u64;
    /// The upstream engine's own benchmark, for comparing node counts with it.
    fn bench(&mut self) -> Bench;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bench {
    pub nodes: u64,
    pub elapsed: Duration,
}

impl Bench {
    pub fn nodes_per_second(self) -> u64 {
        (self.nodes as f64 / self.elapsed.as_secs_f64().max(1e-6)) as u64
    }
}
