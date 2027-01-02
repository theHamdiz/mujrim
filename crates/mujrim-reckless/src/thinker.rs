//! Chooses moves without a protocol, for programs that play whole games.

use std::sync::atomic::{AtomicBool, AtomicU64};

use position::{Move, Position};

use crate::search::{Limits, MATE_IN_MAX, MAX_PLY, Shared, Worker};
use crate::table::Table;
use crate::time::Budget;

/// Scores from here on announce a forced mate.
pub const MATE_SCORE: i32 = MATE_IN_MAX;

/// When a search ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Depth(u32),
    Nodes(u64),
    /// Nodes left for the whole game, and more with every move.
    #[cfg(feature = "tune")]
    Clock {
        left: u64,
        increment: u64,
    },
}

/// One player with its own memory. Searching needs a stack of 16 MiB.
pub struct Thinker {
    worker: Worker,
    table: Table,
}

impl Thinker {
    pub fn new(hash_mb: usize) -> Result<Self, String> {
        Ok(Self {
            worker: Worker::new()?,
            table: Table::new(hash_mb),
        })
    }

    /// Forgets everything learned in the last game.
    pub fn new_game(&mut self) {
        self.table.clear();
        self.worker.forget();
    }

    /// The best move with its score for the side to move in centipawns. `keys`
    /// belong to the earlier positions of the game.
    pub fn choose(&mut self, position: &Position, keys: &[u64], until: Until) -> (Move, i32) {
        self.table.start_search();
        let stop = AtomicBool::new(false);
        let shared = Shared {
            table: &self.table,
            endings: None,
            stop: &stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        };
        let deepest = MAX_PLY as u32 - 1;
        let unlimited = Budget::UNLIMITED;
        let (depth, nodes, budget) = match until {
            Until::Depth(depth) => (depth.clamp(1, deepest), u64::MAX, unlimited),
            Until::Nodes(nodes) => (deepest, nodes, unlimited),
            #[cfg(feature = "tune")]
            Until::Clock { left, increment } => (deepest, left, Budget::in_nodes(left, increment)),
        };
        let limits = Limits {
            depth: depth as i32,
            nodes,
            budget,
            lines: 1,
        };
        let outcome = self
            .worker
            .run(&shared, position, keys, &limits, true, |_| {});
        (outcome.mv, outcome.score)
    }

    /// Nodes of the last search.
    #[cfg(feature = "tune")]
    pub fn nodes(&self) -> u64 {
        self.worker.nodes()
    }
}
