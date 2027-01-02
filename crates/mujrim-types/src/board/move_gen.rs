//! Legal moves, and counting them.

use super::Board;
use crate::chess_move::MoveList;

impl Board {
    /// The legal moves of the side to move.
    pub fn generate_legal_moves(&mut self) -> MoveList {
        if let Some(game) = self.game() {
            return Self::ruled_moves(game);
        }
        let mut legal = MoveList::new();
        for &mv in self.generate_pseudo_legal_moves(self.side_to_move).iter() {
            if self.is_legal_move(mv) {
                legal.push(mv);
            }
        }
        legal
    }

    /// How many positions can be reached in this many moves.
    pub fn perft(&mut self, depth: u32) -> u64 {
        if depth == 0 {
            return 1;
        }
        let moves = self.generate_legal_moves();
        if depth == 1 {
            return moves.len() as u64;
        }
        let mut nodes = 0;
        for &mv in moves.iter() {
            self.make_move(mv);
            nodes += self.perft(depth - 1);
            self.unmake_move(mv);
        }
        nodes
    }
}

#[cfg(test)]
mod tests {
    use super::super::Board;
    use crate::chess_move::{MoveFlag, MoveList};
    use crate::piece::{Color, Piece};
    use crate::square::Square;

    fn setup() {
        crate::init();
    }

    // ── Starting position ───────────────────────────────────────────────────

    #[test]
    fn test_starting_position_legal_moves() {
        setup();
        let mut board = Board::new();
        let moves = board.generate_legal_moves();
        assert_eq!(
            moves.len(),
            20,
            "Starting position should have 20 legal moves"
        );
    }

    #[test]
    fn test_is_legal_move_accepts_generated_legal() {
        setup();
        let mut board = Board::new();
        let legal = board.generate_legal_moves();
        for m in legal.as_slice() {
            assert!(board.is_legal_move(*m), "{m}");
        }
    }

    // ── Perft suite (gold standard for correctness) ─────────────────────────

    #[test]
    fn non_mutating_legality_matches_make_unmake_reference() {
        setup();
        let positions = [
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "rnb1kbnr/pppp1ppp/4p3/8/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3",
            "8/8/8/r4pPK/8/8/8/4k3 w - f6 0 1",
        ];

        for fen in positions {
            let mut board = Board::from_fen(fen).unwrap();
            let pseudo = board.generate_pseudo_legal_moves(board.side_to_move);
            let mut reference = MoveList::new();
            for &mv in pseudo.as_slice() {
                let us = board.side_to_move;
                let mut after = board.clone();
                after.make_move(mv);
                if !after.is_in_check(us) {
                    reference.push(mv);
                }
            }
            let fast = board.generate_legal_moves();
            assert_eq!(fast.as_slice(), reference.as_slice(), "FEN: {fen}");
        }
    }

    #[test]
    fn test_perft_1() {
        setup();
        let mut board = Board::new();
        assert_eq!(board.perft(1), 20);
    }

    #[test]
    fn test_perft_2() {
        setup();
        let mut board = Board::new();
        assert_eq!(board.perft(2), 400);
    }

    #[test]
    fn test_perft_3() {
        setup();
        let mut board = Board::new();
        assert_eq!(board.perft(3), 8902);
    }

    #[test]
    fn test_perft_4() {
        setup();
        let mut board = Board::new();
        assert_eq!(board.perft(4), 197_281);
    }

    // KiwiPete — tests en passant, castling, promotions, complex positions
    #[test]
    fn test_kiwipete_perft_1() {
        setup();
        let fen = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.perft(1), 48);
    }

    #[test]
    fn test_kiwipete_perft_2() {
        setup();
        let fen = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.perft(2), 2039);
    }

    #[test]
    fn test_kiwipete_perft_3() {
        setup();
        let fen = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.perft(3), 97862);
    }

    // Position 3 from CPW — tests en passant edge cases
    #[test]
    fn test_cpw_position_3_perft() {
        setup();
        let fen = "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.perft(1), 14);
        assert_eq!(board.perft(2), 191);
        assert_eq!(board.perft(3), 2812);
        assert_eq!(board.perft(4), 43238);
    }

    // Position 4 from CPW — tests promotion and mixed captures
    #[test]
    fn test_cpw_position_4_perft() {
        setup();
        let fen = "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.perft(1), 6);
        assert_eq!(board.perft(2), 264);
        assert_eq!(board.perft(3), 9467);
    }

    // Position 5 from CPW (mirrored)
    #[test]
    fn test_cpw_position_5_perft() {
        setup();
        let fen = "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.perft(1), 44);
        assert_eq!(board.perft(2), 1486);
        assert_eq!(board.perft(3), 62379);
    }

    // ── Check detection ─────────────────────────────────────────────────────

    #[test]
    fn test_in_check_detection() {
        setup();
        let fen = "r1bqkb1r/pppp1Qpp/2n2n2/4p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 4";
        let mut board = Board::from_fen(fen).unwrap();
        assert!(board.is_in_check(Color::Black));
        assert!(board.is_checkmate());
    }

    #[test]
    fn test_not_checkmate_can_block() {
        setup();
        // White rook checks on e8, but black can block
        let fen = "4k3/8/8/8/8/8/8/R3K3 w - - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert!(!board.is_checkmate()); // White is not in checkmate
    }

    #[test]
    fn test_moves_while_in_check() {
        setup();
        // Black king is in check by white queen
        let fen = "rnb1kbnr/pppp1ppp/4p3/8/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3";
        let mut board = Board::from_fen(fen).unwrap();
        assert!(board.in_check());
        let moves = board.generate_legal_moves();
        // All legal moves must get out of check
        for mv in &moves {
            let mut b2 = board.clone();
            b2.make_move(*mv);
            assert!(
                !b2.is_in_check(Color::White),
                "Move {} leaves king in check!",
                mv
            );
        }
    }

    // ── Castling ────────────────────────────────────────────────────────────

    #[test]
    fn test_castling_generation() {
        setup();
        let fen = "r3k2r/pppppppp/8/8/8/8/PPPPPPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        let moves = board.generate_legal_moves();
        assert_eq!(
            moves.iter().filter(|m| m.is_castling()).count(),
            2,
            "Should have 2 castling moves"
        );
    }

    #[test]
    fn test_no_castling_through_check() {
        setup();
        // Black queen on f4 attacks f1 through open f-file (no f2 pawn)
        let fen = "r3k2r/pppppppp/8/8/5q2/8/PPPPP1PP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        let moves = board.generate_legal_moves();
        // Should NOT be able to castle kingside (queen attacks f1)
        assert!(
            !moves.iter().any(|m| m.flag == MoveFlag::KingCastle),
            "Should not castle through check on f1"
        );
    }

    #[test]
    fn test_no_castling_while_in_check() {
        setup();
        // Black rook checks white king on e1
        let fen = "4k3/8/8/8/4r3/8/8/R3K2R w KQ - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert!(board.in_check());
        let moves = board.generate_legal_moves();
        assert!(
            !moves.iter().any(|m| m.is_castling()),
            "Should not castle while in check"
        );
    }

    #[test]
    fn test_castling_move_executes_correctly() {
        setup();
        let fen = "r3k2r/pppppppp/8/8/8/8/PPPPPPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();

        // Kingside castle
        let moves = board.generate_legal_moves();
        let kcastle = moves
            .iter()
            .find(|m| m.flag == MoveFlag::KingCastle)
            .expect("Kingside castle should exist");
        board.make_move(*kcastle);

        assert_eq!(board.king_square(Color::White), Square::G1);
        assert_eq!(
            board.piece_on(Square::F1),
            Some((Piece::Rook, Color::White))
        );
        assert_eq!(board.piece_on(Square::H1), None);
        assert_eq!(board.piece_on(Square::E1), None);
    }

    // ── En passant ──────────────────────────────────────────────────────────

    #[test]
    fn test_en_passant_generation() {
        setup();
        let fen = "rnbqkbnr/ppp1p1pp/8/3pPp2/8/8/PPPP1PPP/RNBQKBNR w KQkq f6 0 3";
        let mut board = Board::from_fen(fen).unwrap();
        let moves = board.generate_legal_moves();
        assert!(
            moves.iter().any(|m| m.flag == MoveFlag::EnPassant),
            "Should have at least 1 en passant move"
        );
    }

    #[test]
    fn test_en_passant_capture_removes_pawn() {
        setup();
        let fen = "rnbqkbnr/ppp1p1pp/8/3pPp2/8/8/PPPP1PPP/RNBQKBNR w KQkq f6 0 3";
        let mut board = Board::from_fen(fen).unwrap();
        let moves = board.generate_legal_moves();
        let ep = moves
            .iter()
            .find(|m| m.flag == MoveFlag::EnPassant)
            .expect("Should have EP move");

        let captured_sq = Square::from_file_rank(ep.to.file(), ep.from.rank());
        board.make_move(*ep);

        // The captured pawn should be gone
        assert_eq!(
            board.piece_on(captured_sq),
            None,
            "En passant captured pawn should be removed"
        );
        // The capturing pawn should be on the ep square
        assert_eq!(board.piece_on(ep.to), Some((Piece::Pawn, Color::White)));
    }

    // ── Promotions ──────────────────────────────────────────────────────────

    #[test]
    fn test_promotion_generates_four_options() {
        setup();
        // White pawn on a7, can promote
        let fen = "8/P7/8/8/8/8/8/4K2k w - - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        let moves = board.generate_legal_moves();
        assert_eq!(
            moves.iter().filter(|m| m.is_promotion()).count(),
            4,
            "Should have 4 promotion options (Q/R/B/N)"
        );
    }

    #[test]
    fn test_promotion_capture_generates_four_options() {
        setup();
        // White pawn on a7, can capture and promote on b8
        let fen = "1n6/P7/8/8/8/8/8/4K2k w - - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        let moves = board.generate_legal_moves();
        assert_eq!(
            moves
                .iter()
                .filter(|m| m.flag == MoveFlag::PromotionCapture)
                .count(),
            4,
            "Should have 4 promotion-capture options"
        );
    }

    // ── All moves are legal ─────────────────────────────────────────────────

    #[test]
    fn test_all_generated_moves_are_legal() {
        setup();
        let positions = [
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
            "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        ];

        for fen in positions {
            let mut board = Board::from_fen(fen).unwrap();
            let us = board.side_to_move;
            let moves = board.generate_legal_moves();

            for mv in &moves {
                let mut b2 = board.clone();
                b2.make_move(*mv);
                assert!(
                    !b2.is_in_check(us),
                    "Move {} leaves own king in check in position: {}",
                    mv,
                    fen
                );
            }
        }
    }
}
