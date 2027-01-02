//! The rules of chess variants.
//!
//! [`Rules`] describes a variant at compile time, so that a search for one of them carries
//! nothing of the others. [`Game`] is for callers that learn the variant while they run.

mod fen;
mod game;
mod moves;
mod position;
mod rules;

pub use fen::start_of;
pub use game::{Game, chess960_start};
pub use moves::{Move, MoveList};
pub use position::Position;
pub use rules::{
    Antichess, Atomic, Crazyhouse, Ending, Horde, KingOfTheHill, RacingKings, Rules, Standard,
    ThreeCheck, Variant, Verdict,
};
