use std::fmt;

use crate::list::List;
use crate::types::{Kind, Square};

/// A move in 16 bits: origin, destination and what kind of move it is.
///
/// Castling is stored as the king moving onto its own rook, which also covers
/// Chess960.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(transparent)]
pub struct Move(u16);

impl Move {
    /// No move; never legal.
    pub const NONE: Self = Self(0);

    pub(crate) const QUIET: u16 = 0;
    pub(crate) const DOUBLE_PUSH: u16 = 1;
    pub(crate) const CASTLE: u16 = 2;
    pub(crate) const CAPTURE: u16 = 4;
    pub(crate) const EN_PASSANT: u16 = 5;
    /// Plus the promoted kind (knight 0 to queen 3), plus `CAPTURE`.
    pub(crate) const PROMOTION: u16 = 8;

    pub(crate) const fn new(from: Square, to: Square, flag: u16) -> Self {
        Self(from.index() as u16 | (to.index() as u16) << 6 | flag << 12)
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn from(self) -> Square {
        Square::new(self.0 as usize)
    }

    pub const fn to(self) -> Square {
        Square::new(self.0 as usize >> 6)
    }

    pub(crate) const fn flag(self) -> u16 {
        self.0 >> 12
    }

    pub const fn is_some(self) -> bool {
        self.0 != 0
    }

    /// Origin and destination in one number below 4096.
    pub const fn from_to(self) -> usize {
        self.0 as usize & 0xFFF
    }

    pub const fn is_capture(self) -> bool {
        self.flag() & Self::CAPTURE != 0
    }

    pub const fn is_en_passant(self) -> bool {
        self.flag() == Self::EN_PASSANT
    }

    pub const fn is_castling(self) -> bool {
        self.flag() == Self::CASTLE
    }

    pub const fn promotion(self) -> Option<Kind> {
        if self.flag() & Self::PROMOTION == 0 {
            return None;
        }
        Some(match self.flag() & 3 {
            0 => Kind::Knight,
            1 => Kind::Bishop,
            2 => Kind::Rook,
            _ => Kind::Queen,
        })
    }

    /// Captures and queen promotions.
    pub const fn is_noisy(self) -> bool {
        self.is_capture() || self.flag() == Self::PROMOTION + 3
    }

    /// Where the king lands, for any move of the king.
    pub(crate) const fn king_destination(self) -> Square {
        if !self.is_castling() {
            return self.to();
        }
        let file = if self.to().index() > self.from().index() {
            6
        } else {
            2
        };
        Square::at(file, self.from().rank())
    }

    /// UCI notation. Castling is written king-to-rook only in Chess960.
    pub fn to_uci(self, chess960: bool) -> String {
        if !self.is_some() {
            return "0000".to_owned();
        }
        let to = if chess960 {
            self.to()
        } else {
            self.king_destination()
        };
        let promotion = match self.promotion() {
            Some(Kind::Knight) => "n",
            Some(Kind::Bishop) => "b",
            Some(Kind::Rook) => "r",
            Some(_) => "q",
            None => "",
        };
        format!("{}{to}{promotion}", self.from())
    }
}

impl fmt::Debug for Move {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_uci(true))
    }
}

/// No chess position has more than 218 legal moves.
pub type MoveList = List<Move, 256>;
