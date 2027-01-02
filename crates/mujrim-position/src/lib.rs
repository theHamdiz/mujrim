//! A chess position built for engine search.
//!
//! [`Position`] is a small copyable value: [`Position::play`] returns the next
//! position and leaves this one untouched, so a search never has to undo a move.
//! Checks, pins and threatened squares are kept up to date, and move generation
//! returns legal moves only.

mod attacks;
mod contacts;
mod fen;
mod keys;
mod list;
mod movegen;
mod moves;
mod position;
mod record;
mod returns;
mod types;

pub use attacks::{between, bishop, king, knight, line, pawn, pawns, rook};
pub use contacts::{Attack, Attacks, attack_changes};
pub use fen::STARTPOS;
pub use list::List;
pub use movegen::{ALL, NOISY, QUIET};
pub use moves::{Move, MoveList};
pub use position::{Observer, Position};
pub use returns::connecting_move;
pub use types::{Color, Kind, Piece, Square, Squares};
