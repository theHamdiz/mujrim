use crate::{Piece, Square};
use std::fmt;

/// Flags that encode special move types.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MoveFlag {
    Quiet = 0,
    DoublePawn = 1,
    KingCastle = 2,
    QueenCastle = 3,
    Capture = 4,
    EnPassant = 5,
    Promotion = 6,
    PromotionCapture = 7,
    /// A piece from the hand, in `promotion`, with the same square twice.
    Drop = 8,
}

/// A chess move, encoding source, destination, promotion piece, and flags.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Move {
    pub from: Square,
    pub to: Square,
    pub promotion: Option<Piece>,
    pub flag: MoveFlag,
}

impl Move {
    /// Creates a quiet (non-capture, non-special) move.
    #[inline(always)]
    pub const fn quiet(from: Square, to: Square) -> Self {
        Self {
            from,
            to,
            promotion: None,
            flag: MoveFlag::Quiet,
        }
    }

    /// Creates a capture move.
    #[inline(always)]
    pub const fn capture(from: Square, to: Square) -> Self {
        Self {
            from,
            to,
            promotion: None,
            flag: MoveFlag::Capture,
        }
    }

    /// Creates a double pawn push.
    #[inline(always)]
    pub const fn double_pawn(from: Square, to: Square) -> Self {
        Self {
            from,
            to,
            promotion: None,
            flag: MoveFlag::DoublePawn,
        }
    }

    /// Creates an en passant capture.
    #[inline(always)]
    pub const fn en_passant(from: Square, to: Square) -> Self {
        Self {
            from,
            to,
            promotion: None,
            flag: MoveFlag::EnPassant,
        }
    }

    /// Creates a kingside castling move (from king square to castled king square).
    #[inline(always)]
    pub const fn king_castle(from: Square, to: Square) -> Self {
        Self {
            from,
            to,
            promotion: None,
            flag: MoveFlag::KingCastle,
        }
    }

    /// Creates a queenside castling move.
    #[inline(always)]
    pub const fn queen_castle(from: Square, to: Square) -> Self {
        Self {
            from,
            to,
            promotion: None,
            flag: MoveFlag::QueenCastle,
        }
    }

    /// Puts a piece from the hand on the board.
    pub const fn drop(piece: Piece, to: Square) -> Self {
        Self {
            from: to,
            to,
            promotion: Some(piece),
            flag: MoveFlag::Drop,
        }
    }

    /// The piece that comes from the hand.
    pub const fn dropped(self) -> Option<Piece> {
        match self.flag {
            MoveFlag::Drop => self.promotion,
            _ => None,
        }
    }

    /// Creates a pawn promotion (non-capture).
    #[inline(always)]
    pub const fn promotion(from: Square, to: Square, piece: Piece) -> Self {
        Self {
            from,
            to,
            promotion: Some(piece),
            flag: MoveFlag::Promotion,
        }
    }

    /// Creates a pawn promotion with capture.
    #[inline(always)]
    pub const fn promotion_capture(from: Square, to: Square, piece: Piece) -> Self {
        Self {
            from,
            to,
            promotion: Some(piece),
            flag: MoveFlag::PromotionCapture,
        }
    }

    /// Is this move a capture of any kind?
    #[inline(always)]
    pub const fn is_capture(self) -> bool {
        matches!(
            self.flag,
            MoveFlag::Capture | MoveFlag::EnPassant | MoveFlag::PromotionCapture
        )
    }

    /// Is this a promotion of any kind?
    #[inline(always)]
    pub const fn is_promotion(self) -> bool {
        self.promotion.is_some() && !matches!(self.flag, MoveFlag::Drop)
    }

    /// Is this a non-capture, non-promotion move?
    #[inline(always)]
    pub const fn is_quiet(self) -> bool {
        !self.is_capture() && !self.is_promotion()
    }

    /// Is this a castling move?
    #[inline(always)]
    pub const fn is_castling(self) -> bool {
        matches!(self.flag, MoveFlag::KingCastle | MoveFlag::QueenCastle)
    }

    /// Format as UCI long algebraic notation (e.g., "e2e4", "e7e8q").
    pub fn to_uci(self) -> String {
        if let Some(piece) = self.dropped() {
            return format!("{}@{}", piece.to_char(), self.to);
        }
        let mut s = format!("{}{}", self.from, self.to);
        if let Some(promo) = self.promotion {
            s.push(promo.to_char().to_ascii_lowercase());
        }
        s
    }

    /// Parse a UCI move string (e.g., "e2e4", "e7e8q").
    /// Returns None for invalid strings.
    pub fn from_uci(s: &str) -> Option<Self> {
        if s.len() < 4 || s.len() > 5 || !s.is_ascii() {
            return None;
        }
        if let Some((piece, to)) = s.split_once('@') {
            let piece = Piece::from_char(piece.chars().next()?)?;
            return Some(Self::drop(piece, to.parse().ok()?));
        }
        let from = s[0..2].parse::<Square>().ok()?;
        let to = s[2..4].parse::<Square>().ok()?;

        if s.len() == 5 {
            let promo = Piece::from_char(s.chars().nth(4)?)?;
            // We don't know if it's a capture from just the UCI string,
            // so mark as Promotion; the board will disambiguate.
            Some(Move::promotion(from, to, promo))
        } else {
            // Basic move; the board will set the correct flag.
            Some(Move::quiet(from, to))
        }
    }
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_uci())
    }
}

/// A null/sentinel move for use in move ordering arrays etc.
pub const NULL_MOVE: Move = Move {
    from: Square::A1,
    to: Square::A1,
    promotion: None,
    flag: MoveFlag::Quiet,
};

// ═══════════════════════════════════════════════════════════════════════════
// Stack-allocated move list — avoids heap allocation on every move gen call.
// ═══════════════════════════════════════════════════════════════════════════

/// The moves of a position. With a hand full of pieces there are more than in chess.
pub type MoveList = position::List<Move, 512>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_of_several_bytes_are_no_move() {
        for text in ["♘f3", "1…", "e€4", "a…b", "é2é4", "@…"] {
            assert_eq!(Move::from_uci(text), None, "{text}");
        }
    }

    #[test]
    fn test_quiet_move() {
        let m = Move::quiet(Square::E2, Square::E4);
        assert_eq!(m.to_uci(), "e2e4");
        assert!(!m.is_capture());
        assert!(!m.is_promotion());
    }

    #[test]
    fn test_promotion() {
        let m = Move::promotion(Square::E7, Square::E8, Piece::Queen);
        assert_eq!(m.to_uci(), "e7e8q");
        assert!(m.is_promotion());
        assert!(!m.is_quiet());
    }

    #[test]
    fn test_from_uci() {
        let m = Move::from_uci("e2e4").unwrap();
        assert_eq!(m.from, Square::E2);
        assert_eq!(m.to, Square::E4);

        let m = Move::from_uci("e7e8q").unwrap();
        assert_eq!(m.from, Square::E7);
        assert_eq!(m.to, Square::E8);
        assert_eq!(m.promotion, Some(Piece::Queen));

        assert!(Move::from_uci("xyz").is_none());
    }

    #[test]
    fn test_move_list_push_and_iter() {
        let mut ml = MoveList::new();
        assert!(ml.is_empty());
        ml.push(Move::quiet(Square::E2, Square::E4));
        ml.push(Move::quiet(Square::D2, Square::D4));
        assert_eq!(ml.len(), 2);
        assert_eq!(ml[0].to_uci(), "e2e4");
        assert_eq!(ml[1].to_uci(), "d2d4");
        ml.truncate(1);
        assert_eq!(ml.as_slice(), &[Move::quiet(Square::E2, Square::E4)]);
    }

    #[test]
    fn move_list_clone_swap_and_sort_preserve_initialized_prefix() {
        let mut moves = MoveList::new();
        moves.push(Move::quiet(Square::G1, Square::F3));
        moves.push(Move::quiet(Square::E2, Square::E4));
        moves.push(Move::quiet(Square::D2, Square::D4));

        moves.swap(0, 2);
        moves.sort_by_key(|mv| mv.to_uci());

        let cloned = moves.clone();
        let uci: Vec<_> = cloned.iter().map(|mv| mv.to_uci()).collect();
        assert_eq!(uci, ["d2d4", "e2e4", "g1f3"]);
    }
}
