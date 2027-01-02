//! Lets the tuner play the engine against itself.

use std::sync::atomic::{AtomicBool, AtomicU64};

use position::Position;
use tuner::{Allowance, Choice, Parameter, Player};

use crate::search::{Limits, MAX_PLY, Shared, Worker};
use crate::table::Table;
use crate::time::Budget;
use crate::tuning;

const HASH_MB: usize = 4;

/// One side of a tuning game.
pub struct Opponent {
    worker: Worker,
    table: Table,
    values: Vec<i32>,
}

impl Player for Opponent {
    fn parameters() -> &'static [Parameter] {
        tuning::ALL
    }

    fn new() -> Result<Self, String> {
        Ok(Self {
            worker: Worker::new()?,
            table: Table::new(HASH_MB),
            values: Vec::new(),
        })
    }

    fn start(&mut self, values: &[i32]) {
        self.values = values.to_vec();
        tuning::set(values);
        self.table.clear();
        self.worker.forget();
    }

    fn choose(&mut self, position: &Position, keys: &[u64], allowance: Allowance) -> Choice {
        // The other side plays on the same thread.
        tuning::set(&self.values);
        self.table.start_search();
        let stop = AtomicBool::new(false);
        let shared = Shared {
            table: &self.table,
            endings: None,
            stop: &stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        };
        let (nodes, budget) = match allowance {
            Allowance::Move(nodes) => (nodes, Budget::UNLIMITED),
            Allowance::Clock { left, increment } => (left, Budget::in_nodes(left, increment)),
        };
        let limits = Limits {
            depth: MAX_PLY as i32 - 1,
            nodes,
            budget,
            lines: 1,
        };
        let outcome = self
            .worker
            .run(&shared, position, keys, &limits, true, |_| {});
        Choice {
            mv: outcome.mv,
            score: outcome.score,
            nodes: self.worker.nodes(),
        }
    }
}
