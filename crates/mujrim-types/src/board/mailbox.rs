//! Generates moves and says which are legal.

use super::attack_tables::*;
use super::{BLACK_KING_CASTLE, BLACK_QUEEN_CASTLE, Board, WHITE_KING_CASTLE, WHITE_QUEEN_CASTLE};
use crate::bitboard::{Bitboard, get_lsb, iter_bits};
use crate::chess_move::{Move, MoveFlag, MoveList};
use crate::piece::{Color, Piece};
use crate::square::Square;

impl Board {
    pub fn is_square_attacked(&self, square: Square, by: Color) -> bool {
        self.attacked_with(square, by, self.all_occupancy(), 0)
    }

    /// The same with other squares occupied and without the pieces on `gone`.
    fn attacked_with(&self, square: Square, by: Color, occupied: Bitboard, gone: Bitboard) -> bool {
        let from = square.index();
        let of = |piece| self.piece_bb(piece, by) & !gone;
        let queens = of(Piece::Queen);
        pawn_attacks(by.opponent().index(), from) & of(Piece::Pawn) != 0
            || knight_attacks(from) & of(Piece::Knight) != 0
            || king_attacks(from) & of(Piece::King) != 0
            || bishop_attacks(from, occupied) & (of(Piece::Bishop) | queens) != 0
            || rook_attacks(from, occupied) & (of(Piece::Rook) | queens) != 0
    }

    pub(super) fn generate_pseudo_legal_moves(&self, color: Color) -> MoveList {
        let mut moves = MoveList::new();

        self.gen_pawn_moves(color, &mut moves);
        self.gen_knight_moves(color, &mut moves);
        self.gen_bishop_moves(color, &mut moves);
        self.gen_rook_moves(color, &mut moves);
        self.gen_queen_moves(color, &mut moves);
        self.gen_king_moves(color, &mut moves);
        self.gen_castling_moves(color, &mut moves);

        moves
    }

    #[inline(always)]
    pub(super) fn is_legal_move(&self, mv: Move) -> bool {
        let us = self.side_to_move;
        let them = us.opponent();
        let moving_piece = match self.piece_of_color_on(mv.from, us) {
            Some(piece) => piece,
            None => return false,
        };

        if mv.is_castling() {
            return moving_piece == Piece::King && self.castling_is_legal_after_move(mv, us);
        }
        if self.piece_of_color_on(mv.to, us).is_some() {
            return false;
        }
        let dest_enemy = self.piece_of_color_on(mv.to, them).is_some();
        if mv.flag == MoveFlag::EnPassant {
            if dest_enemy || self.en_passant != Some(mv.to) {
                return false;
            }
        } else if mv.is_capture() {
            if !dest_enemy {
                return false;
            }
        } else if dest_enemy {
            return false;
        }

        let removed_attacker = if mv.flag == MoveFlag::EnPassant {
            Square::from_file_rank(mv.to.file(), mv.from.rank()).bitboard()
        } else if mv.is_capture() {
            mv.to.bitboard()
        } else {
            0
        };
        let occupancy =
            (self.all_occupancy() & !mv.from.bitboard() & !removed_attacker) | mv.to.bitboard();
        let king = if moving_piece == Piece::King {
            mv.to
        } else {
            self.king_square(us)
        };
        !self.attacked_with(king, them, occupancy, removed_attacker)
    }

    #[inline(always)]
    fn castling_is_legal_after_move(&self, mv: Move, us: Color) -> bool {
        let kingside = match mv.flag {
            MoveFlag::KingCastle => true,
            MoveFlag::QueenCastle => false,
            _ => return false,
        };
        self.can_castle(us, kingside)
            && self.king_square(us) == mv.from
            && mv.to == self.castle_uci_to(us, kingside)
    }

    fn gen_pawn_moves(&self, color: Color, moves: &mut MoveList) {
        let pawns = self.piece_bb(Piece::Pawn, color);
        let occ = self.all_occupancy();
        let enemies = self.color_occupancy(color.opponent());
        let promo_rank = color.promotion_rank();
        let dir = color.pawn_direction();
        let start_rank = color.pawn_start_rank();

        for from_idx in iter_bits(pawns) {
            let from = Square::from_index(from_idx);
            let from_rank = from.rank();

            let to_idx = (from_idx as i32 + dir) as usize;
            if to_idx < 64 {
                let to = Square::from_index(to_idx);
                let to_bb = to.bitboard();

                if occ & to_bb == 0 {
                    if to.rank() == promo_rank {
                        for promo_piece in [Piece::Queen, Piece::Rook, Piece::Bishop, Piece::Knight]
                        {
                            moves.push(Move::promotion(from, to, promo_piece));
                        }
                    } else {
                        moves.push(Move::quiet(from, to));

                        if from_rank == start_rank {
                            let double_idx = (from_idx as i32 + 2 * dir) as usize;
                            if double_idx < 64 {
                                let double_to = Square::from_index(double_idx);
                                if occ & double_to.bitboard() == 0 {
                                    moves.push(Move::double_pawn(from, double_to));
                                }
                            }
                        }
                    }
                }
            }

            let pawn_atk = pawn_attacks(color.index(), from_idx);
            for to_idx in iter_bits(pawn_atk & enemies) {
                let to = Square::from_index(to_idx);
                if to.rank() == promo_rank {
                    for promo_piece in [Piece::Queen, Piece::Rook, Piece::Bishop, Piece::Knight] {
                        moves.push(Move::promotion_capture(from, to, promo_piece));
                    }
                } else {
                    moves.push(Move::capture(from, to));
                }
            }

            if let Some(ep_sq) = self.en_passant
                && pawn_atk & ep_sq.bitboard() != 0
            {
                moves.push(Move::en_passant(from, ep_sq));
            }
        }
    }

    fn gen_knight_moves(&self, color: Color, moves: &mut MoveList) {
        let knights = self.piece_bb(Piece::Knight, color);
        let friendly = self.color_occupancy(color);
        let enemies = self.color_occupancy(color.opponent());

        for from_idx in iter_bits(knights) {
            let from = Square::from_index(from_idx);
            let attacks = knight_attacks(from_idx) & !friendly;

            for to_idx in iter_bits(attacks) {
                let to = Square::from_index(to_idx);
                if enemies & to.bitboard() != 0 {
                    moves.push(Move::capture(from, to));
                } else {
                    moves.push(Move::quiet(from, to));
                }
            }
        }
    }

    fn gen_bishop_moves(&self, color: Color, moves: &mut MoveList) {
        let bishops = self.piece_bb(Piece::Bishop, color);
        let friendly = self.color_occupancy(color);
        let enemies = self.color_occupancy(color.opponent());
        let occ = self.all_occupancy();

        for from_idx in iter_bits(bishops) {
            let from = Square::from_index(from_idx);
            let attacks = bishop_attacks(from_idx, occ) & !friendly;

            for to_idx in iter_bits(attacks) {
                let to = Square::from_index(to_idx);
                if enemies & to.bitboard() != 0 {
                    moves.push(Move::capture(from, to));
                } else {
                    moves.push(Move::quiet(from, to));
                }
            }
        }
    }

    fn gen_rook_moves(&self, color: Color, moves: &mut MoveList) {
        let rooks = self.piece_bb(Piece::Rook, color);
        let friendly = self.color_occupancy(color);
        let enemies = self.color_occupancy(color.opponent());
        let occ = self.all_occupancy();

        for from_idx in iter_bits(rooks) {
            let from = Square::from_index(from_idx);
            let attacks = rook_attacks(from_idx, occ) & !friendly;

            for to_idx in iter_bits(attacks) {
                let to = Square::from_index(to_idx);
                if enemies & to.bitboard() != 0 {
                    moves.push(Move::capture(from, to));
                } else {
                    moves.push(Move::quiet(from, to));
                }
            }
        }
    }

    fn gen_queen_moves(&self, color: Color, moves: &mut MoveList) {
        let queens = self.piece_bb(Piece::Queen, color);
        let friendly = self.color_occupancy(color);
        let enemies = self.color_occupancy(color.opponent());
        let occ = self.all_occupancy();

        for from_idx in iter_bits(queens) {
            let from = Square::from_index(from_idx);
            let attacks = queen_attacks(from_idx, occ) & !friendly;

            for to_idx in iter_bits(attacks) {
                let to = Square::from_index(to_idx);
                if enemies & to.bitboard() != 0 {
                    moves.push(Move::capture(from, to));
                } else {
                    moves.push(Move::quiet(from, to));
                }
            }
        }
    }

    fn gen_king_moves(&self, color: Color, moves: &mut MoveList) {
        let king_bb = self.piece_bb(Piece::King, color);
        if king_bb == 0 {
            return;
        }
        let from_idx = get_lsb(king_bb);
        let from = Square::from_index(from_idx);
        let friendly = self.color_occupancy(color);
        let enemies = self.color_occupancy(color.opponent());

        let attacks = king_attacks(from_idx) & !friendly;

        for to_idx in iter_bits(attacks) {
            let to = Square::from_index(to_idx);
            if enemies & to.bitboard() != 0 {
                moves.push(Move::capture(from, to));
            } else {
                moves.push(Move::quiet(from, to));
            }
        }
    }

    fn gen_castling_moves(&self, color: Color, moves: &mut MoveList) {
        if self.castling_rights == 0 {
            return;
        }
        if self.can_castle(color, true) {
            let from = self.king_square(color);
            moves.push(Move::king_castle(from, self.castle_uci_to(color, true)));
        }
        if self.can_castle(color, false) {
            let from = self.king_square(color);
            moves.push(Move::queen_castle(from, self.castle_uci_to(color, false)));
        }
    }

    fn can_castle(&self, color: Color, kingside: bool) -> bool {
        let right = match (color, kingside) {
            (Color::White, true) => WHITE_KING_CASTLE,
            (Color::White, false) => WHITE_QUEEN_CASTLE,
            (Color::Black, true) => BLACK_KING_CASTLE,
            (Color::Black, false) => BLACK_QUEEN_CASTLE,
        };
        if self.castling_rights & right == 0 {
            return false;
        }
        let king = self.king_square(color);
        let rook = self.castling_rook_from(color, kingside);
        if self.piece_on(rook) != Some((Piece::Rook, color)) {
            return false;
        }
        let king_to = Board::castling_king_landing(color, kingside);
        let rook_to = Board::castling_rook_landing(color, kingside);
        let occ = self.all_occupancy() & !king.bitboard() & !rook.bitboard();
        // Both may land on a square that the other one leaves, but not on a third piece.
        if (king_to.bitboard() | rook_to.bitboard()) & occ != 0 {
            return false;
        }
        if rank_between(king, rook) & occ != 0 {
            return false;
        }
        if rank_between(king, king_to) & occ != 0 {
            return false;
        }
        if rank_between(rook, rook_to) & occ != 0 {
            return false;
        }
        let enemy = color.opponent();
        for sq in inclusive_rank_walk(king, king_to) {
            if self.is_square_attacked(sq, enemy) {
                return false;
            }
        }
        true
    }
}

#[inline(always)]
fn rank_between(from: Square, to: Square) -> u64 {
    if from.rank() != to.rank() {
        return 0;
    }
    let (lo, hi) = if from.file() < to.file() {
        (from.file(), to.file())
    } else {
        (to.file(), from.file())
    };
    let mut bb = 0u64;
    let rank = from.rank();
    let mut file = lo + 1;
    while file < hi {
        bb |= Square::from_file_rank(file, rank).bitboard();
        file += 1;
    }
    bb
}

#[inline(always)]
fn inclusive_rank_walk(from: Square, to: Square) -> impl Iterator<Item = Square> {
    let rank = from.rank();
    let start = from.file();
    let end = to.file();
    let step: i8 = if end >= start { 1 } else { -1 };
    let count = start.abs_diff(end) as usize + 1;
    (0..count).map(move |i| {
        let file = (start as i8 + step * i as i8) as u8;
        Square::from_file_rank(file, rank)
    })
}
