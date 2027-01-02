//! Ateed as a player inside another program, with any network and searches counted in nodes.

use std::sync::atomic::AtomicBool;

use position::{Move, Position};

use crate::network::{Evaluator, Weights};
use crate::search::{Limits, MAX_PLY, Shared, Worker};
use crate::table::Table;

const HASH_MB: usize = 8;

pub struct Sparring {
    worker: Worker,
    table: Table,
}

impl Sparring {
    pub fn new(weights: &'static Weights) -> Result<Self, String> {
        let start = Position::from_fen(position::STARTPOS)?;
        Ok(Self {
            worker: Worker::with(Evaluator::with(weights, &start, MAX_PLY)),
            table: Table::new(HASH_MB),
        })
    }

    /// Forgets everything, so that a game does not depend on the one before.
    pub fn new_game(&mut self) {
        self.table.clear();
        self.worker.forget();
    }

    /// The move for a position that has legal ones, with its score for the side to move. `keys`
    /// belong to the earlier positions of the game.
    pub fn choose(&mut self, position: &Position, keys: &[u64], nodes: u64) -> (Move, i32) {
        self.table.start_search();
        let stop = AtomicBool::new(false);
        let shared = Shared::new(&self.table, None, &stop);
        let limits = Limits {
            nodes,
            ..Limits::NONE
        };
        let found = self
            .worker
            .run(&shared, position, keys, &limits, true, |_| {});
        (found.mv, found.score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_finds_a_mate_and_repeats_itself() {
        let weights: &'static Weights = Box::leak(Box::new(Weights::zeroed()));
        let mut player = Sparring::new(weights).unwrap();
        let position = Position::from_fen("6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1").unwrap();
        let first = player.choose(&position, &[], 2_000);
        assert_eq!(first.0.to_uci(false), "d1d8");
        let start = Position::from_fen(position::STARTPOS).unwrap();
        player.new_game();
        let once = player.choose(&start, &[], 5_000);
        player.new_game();
        assert_eq!(player.choose(&start, &[], 5_000), once);
    }
}
