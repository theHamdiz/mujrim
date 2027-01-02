//! What each piece attacks, by the number of its square.

use crate::bitboard::Bitboard;
use position::{Color, Square};

/// What a bishop attacks with these squares occupied.
#[inline]
pub fn bishop_attacks(sq: usize, occupancy: Bitboard) -> Bitboard {
    position::bishop(Square::new(sq), occupancy)
}

/// What a rook attacks with these squares occupied.
#[inline]
pub fn rook_attacks(sq: usize, occupancy: Bitboard) -> Bitboard {
    position::rook(Square::new(sq), occupancy)
}

/// What a queen attacks with these squares occupied.
#[inline]
pub fn queen_attacks(sq: usize, occupancy: Bitboard) -> Bitboard {
    bishop_attacks(sq, occupancy) | rook_attacks(sq, occupancy)
}

/// What a knight attacks.
#[inline]
pub fn knight_attacks(sq: usize) -> Bitboard {
    position::knight(Square::new(sq))
}

/// What a king attacks.
#[inline]
pub fn king_attacks(sq: usize) -> Bitboard {
    position::king(Square::new(sq))
}

/// What a pawn attacks. White is 0 and Black is 1.
#[inline]
pub fn pawn_attacks(color: usize, sq: usize) -> Bitboard {
    let color = [Color::White, Color::Black][color];
    position::pawn(color, Square::new(sq))
}

/// The pieces of both sides that attack a square, from the pieces of each by kind.
pub fn all_attackers(
    sq: usize,
    occupancy: Bitboard,
    white: &[Bitboard; 6],
    black: &[Bitboard; 6],
) -> Bitboard {
    let [_, knights, bishops, rooks, queens, kings]: [Bitboard; 6] =
        std::array::from_fn(|kind| white[kind] | black[kind]);
    // A white pawn attacks the square from where a black one on it would attack.
    (pawn_attacks(1, sq) & white[0])
        | (pawn_attacks(0, sq) & black[0])
        | (knight_attacks(sq) & knights)
        | (king_attacks(sq) & kings)
        | (bishop_attacks(sq, occupancy) & (bishops | queens))
        | (rook_attacks(sq, occupancy) & (rooks | queens))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Board, Square};

    fn bits(squares: &[Square]) -> Bitboard {
        squares
            .iter()
            .fold(0, |all, square| all | square.bitboard())
    }

    #[test]
    fn leapers_stay_on_the_board() {
        let at = |square: Square| square.index();
        assert_eq!(
            knight_attacks(at(Square::A1)),
            bits(&[Square::B3, Square::C2])
        );
        assert_eq!(knight_attacks(at(Square::E4)).count_ones(), 8);
        let corner = [Square::A2, Square::B1, Square::B2];
        assert_eq!(king_attacks(at(Square::A1)), bits(&corner));
        assert_eq!(
            pawn_attacks(0, at(Square::E4)),
            bits(&[Square::D5, Square::F5])
        );
        assert_eq!(pawn_attacks(1, at(Square::A4)), bits(&[Square::B3]));
    }

    #[test]
    fn sliders_stop_at_the_first_piece() {
        let attacks = rook_attacks(Square::A1.index(), Square::A4.bitboard());
        let file = bits(&[Square::A2, Square::A3, Square::A4]);
        assert_eq!(attacks & crate::bitboard::FILE_A, file);
        assert_eq!(bishop_attacks(Square::D4.index(), 0).count_ones(), 13);
        assert_eq!(queen_attacks(Square::D4.index(), 0).count_ones(), 27);
    }

    #[test]
    fn attackers_of_both_sides_are_found() {
        let board = Board::from_fen("4k3/8/3p1n2/4P3/3Kr3/8/6B1/4R3 w - - 0 1").unwrap();
        let [white, black] = &board.pieces;
        let all = board.all_occupancy();
        let on_e4 = all_attackers(Square::E4.index(), all, white, black);
        assert_eq!(
            on_e4,
            bits(&[Square::D4, Square::F6, Square::G2, Square::E1])
        );
        let on_e5 = all_attackers(Square::E5.index(), all, white, black);
        assert_eq!(on_e5, bits(&[Square::D4, Square::D6, Square::E4]));
    }
}
