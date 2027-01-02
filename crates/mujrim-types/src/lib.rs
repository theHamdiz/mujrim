#![doc = env!("CARGO_PKG_DESCRIPTION")]

pub mod bitboard;
pub mod board;
pub mod book;
pub mod chess_move;
pub mod piece;
pub mod square;

// Re-export core types for ergonomic use.
pub use bitboard::Bitboard;
pub use board::zobrist;
pub use board::{Board, color_of, name_fen, split_fen};
pub use chess_move::{Move, MoveList};
pub use piece::{Color, Piece};
pub use square::Square;
pub use variants::{Ending, Variant, Verdict, chess960_start};

/// Every table is made when the program is built, so nothing is left to prepare.
pub const fn init() {}
