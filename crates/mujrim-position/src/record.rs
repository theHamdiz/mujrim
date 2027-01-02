//! What a reader of stored games needs: positions from piece lists, and moves
//! from their squares.

use crate::attacks::pawn;
use crate::moves::Move;
use crate::position::{Position, right};
use crate::types::{Color, Kind, Piece, Square, Squares};

impl Position {
    /// Sets up a position from its pieces. `castling` holds the rooks that may
    /// still castle, `en_passant` the square a pawn has just passed.
    pub fn from_pieces(
        pieces: impl IntoIterator<Item = (Square, Piece)>,
        side: Color,
        castling: u64,
        en_passant: Option<Square>,
        halfmoves: u8,
    ) -> Result<Self, String> {
        let mut position = Self::empty();
        for (square, piece) in pieces {
            if position.piece_on(square).is_some() {
                return Err(format!("two pieces stand on {square}"));
            }
            position.place(piece, square, &mut ());
        }
        position.check_pieces()?;
        for color in Color::ALL {
            let king = position.king(color);
            let home = 0xFF << (color.index() * 56);
            let rooks = position.pieces(color, Kind::Rook) & home & castling;
            for rook in Squares(rooks).filter(|_| king.bit() & home != 0) {
                position.grant_right(right(color, rook > king), rook);
            }
        }
        let en_passant = en_passant.filter(|&square| position.is_behind_double_push(square, side));
        position.finish(side, en_passant, halfmoves);
        position.check_waiting_king()?;
        Ok(position)
    }

    /// The rooks `color` may still castle with.
    pub fn castling_rooks(&self, color: Color) -> u64 {
        [true, false]
            .into_iter()
            .map(|king_side| right(color, king_side))
            .filter(|&right| self.has_right(right))
            .fold(0, |rooks, right| rooks | self.rooks[right].bit())
    }

    /// The en passant square when at least one pawn may really capture there.
    pub fn legal_en_passant(&self) -> Option<Square> {
        let square = self.en_passant()?;
        let pawns = pawn(!self.side(), square) & self.pieces(self.side(), Kind::Pawn);
        Squares(pawns)
            .any(|from| self.en_passant_is_safe(from, square))
            .then_some(square)
    }

    /// The move from one square to another, with castling as king takes rook.
    /// Only the result of [`Position::is_legal`] says whether it may be played.
    #[inline]
    pub fn move_between(&self, from: Square, to: Square, promotion: Option<Kind>) -> Move {
        let target = self.piece_on(to);
        let capture = if target.is_some() { Move::CAPTURE } else { 0 };
        let flag = match (self.piece_on(from).map(Piece::kind), promotion) {
            (_, Some(kind)) => {
                let promoted = match kind {
                    Kind::Knight => 0,
                    Kind::Bishop => 1,
                    Kind::Rook => 2,
                    _ => 3,
                };
                Move::PROMOTION + promoted + capture
            }
            (Some(Kind::Pawn), _) if self.en_passant() == Some(to) && from.file() != to.file() => {
                Move::EN_PASSANT
            }
            (Some(Kind::Pawn), _) if from.rank().abs_diff(to.rank()) == 2 => Move::DOUBLE_PUSH,
            (Some(Kind::King), _) if target == Some(Piece::new(self.side(), Kind::Rook)) => {
                Move::CASTLE
            }
            _ => Move::QUIET + capture,
        };
        Move::new(from, to, flag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FENS: [&str; 4] = [
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 7 1",
        "rnbqkbnr/ppp1p1pp/8/3pPp2/8/8/PPPP1PPP/RNBQKBNR w KQkq f6 0 1",
        "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
        "r3k3/8/8/8/8/8/8/4K2R b Kq - 12 1",
    ];

    fn pieces(position: &Position) -> Vec<(Square, Piece)> {
        Squares(position.occupied())
            .map(|square| (square, position.piece_on(square).unwrap()))
            .collect()
    }

    #[test]
    fn a_piece_list_gives_the_same_position_as_the_fen() {
        for fen in FENS {
            let position = Position::from_fen(fen).unwrap();
            let castling = Color::ALL.map(|color| position.castling_rooks(color));
            let same = Position::from_pieces(
                pieces(&position),
                position.side(),
                castling[0] | castling[1],
                position.en_passant(),
                position.halfmoves() as u8,
            );
            assert_eq!(same.unwrap(), position);
        }
    }

    #[test]
    fn impossible_piece_lists_are_refused() {
        let position = Position::from_fen(FENS[0]).unwrap();
        let setup = |pieces: Vec<_>| Position::from_pieces(pieces, Color::White, 0, None, 0);
        let kingless = pieces(&position)
            .into_iter()
            .filter(|(_, piece)| piece.kind() != Kind::King);
        assert!(setup(kingless.collect()).is_err());
        let mut doubled = pieces(&position);
        doubled.push(doubled[0]);
        assert!(setup(doubled).is_err());
    }

    #[test]
    fn squares_identify_every_legal_move() {
        for fen in FENS {
            let position = Position::from_fen(fen).unwrap();
            for &mv in position.legal_moves().iter() {
                let found = position.move_between(mv.from(), mv.to(), mv.promotion());
                assert_eq!(found, mv, "{fen}");
            }
        }
    }

    #[test]
    fn en_passant_needs_a_legal_capture() {
        let free = Position::from_fen(FENS[1]).unwrap();
        assert_eq!(free.legal_en_passant(), Square::parse("f6"));
        // Capturing would open the rank to the rook.
        let pinned = Position::from_fen("8/8/8/K2pP2r/8/8/8/7k w - d6 0 1").unwrap();
        assert!(pinned.en_passant().is_some());
        assert_eq!(pinned.legal_en_passant(), None);
    }
}
