//! Lets the tuner play the engine against itself.

use position::Position;
use tuner::{Allowance, Choice, Parameter, Player};

use crate::tuning;
use crate::{Thinker, Until};

const HASH_MB: usize = 4;

/// One side of a tuning game.
pub struct Opponent {
    thinker: Thinker,
    values: Vec<i32>,
}

impl Player for Opponent {
    fn parameters() -> &'static [Parameter] {
        tuning::ALL
    }

    fn new() -> Result<Self, String> {
        Ok(Self {
            thinker: Thinker::new(HASH_MB)?,
            values: Vec::new(),
        })
    }

    fn start(&mut self, values: &[i32]) {
        self.values = values.to_vec();
        tuning::set(values);
        self.thinker.new_game();
    }

    fn choose(&mut self, position: &Position, keys: &[u64], allowance: Allowance) -> Choice {
        // The other side plays on the same thread.
        tuning::set(&self.values);
        let until = match allowance {
            Allowance::Move(nodes) => Until::Nodes(nodes),
            Allowance::Clock { left, increment } => Until::Clock { left, increment },
        };
        let (mv, score) = self.thinker.choose(position, keys, until);
        Choice {
            mv,
            score,
            nodes: self.thinker.nodes(),
        }
    }
}
