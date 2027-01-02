//! Positions and moves in a few bytes, for the collections that come with the app.

use types::{Board, Color, Move, Piece, Square};

/// A pawn that just moved two steps and may be taken in passing.
const PASSED_BY: u8 = 12;
/// A rook that its king may still castle with.
const CASTLING_ROOK: u8 = 13;
const PROMOTIONS: [Option<Piece>; 5] = [
    None,
    Some(Piece::Knight),
    Some(Piece::Bishop),
    Some(Piece::Rook),
    Some(Piece::Queen),
];

/// Where a move starts and ends and what a pawn becomes: 6, 6 and 3 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PackedMove(u16);

impl PackedMove {
    pub fn new(mv: Move) -> Self {
        let promotion = PROMOTIONS
            .iter()
            .position(|piece| *piece == mv.promotion)
            .unwrap_or(0);
        Self((mv.from.index() | mv.to.index() << 6 | promotion << 12) as u16)
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The legal move of this position that it stands for.
    pub fn find(self, board: &Board) -> Option<Move> {
        let mut board = board.clone();
        let moves = board.generate_legal_moves();
        moves
            .into_iter()
            .find(|mv| Self::new(**mv) == self)
            .copied()
    }
}

impl std::fmt::Display for PackedMove {
    /// In UCI notation.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let square = |bits: u16| Square::from_index(usize::from(bits & 63));
        write!(f, "{}{}", square(self.0), square(self.0 >> 6))?;
        match PROMOTIONS.get(usize::from(self.0 >> 12)) {
            Some(Some(piece)) => write!(f, "{}", piece.to_char().to_ascii_lowercase()),
            _ => Ok(()),
        }
    }
}

pub const POSITION_BYTES: usize = 24;

/// The squares that are taken, and four bits for each of them. The side to move and the counters
/// are left out.
pub fn pack_position(board: &Board) -> [u8; POSITION_BYTES] {
    let taken = board.all_occupancy();
    let mut bytes = [0; POSITION_BYTES];
    bytes[..8].copy_from_slice(&taken.to_le_bytes());
    for (at, square) in squares(taken).take(32).enumerate() {
        let Some((piece, color)) = board.piece_on(square) else {
            continue;
        };
        let code = if piece == Piece::Pawn && was_passed(board, square) {
            PASSED_BY
        } else if piece == Piece::Rook && may_castle(board, square, color) {
            CASTLING_ROOK
        } else {
            piece.index() as u8 + 6 * color.index() as u8
        };
        bytes[8 + at / 2] |= code << (4 * (at % 2));
    }
    bytes
}

/// Undoes [`pack_position`]. The counters start anew.
pub fn unpack_position(bytes: &[u8; POSITION_BYTES], side: Color) -> Board {
    let taken = u64::from_le_bytes(bytes[..8].try_into().expect("eight bytes"));
    let mut board = Board::empty();
    let mut rights = 0;
    for (at, square) in squares(taken).take(32).enumerate() {
        let code = bytes[8 + at / 2] >> (4 * (at % 2)) & 15;
        let upper_half = square.rank() > 3;
        let color = match code {
            0..=5 => Color::White,
            6..=11 => Color::Black,
            _ if upper_half => Color::Black,
            _ => Color::White,
        };
        let piece = match code {
            PASSED_BY => {
                let behind = if upper_half { 5 } else { 2 };
                board.en_passant = Some(Square::from_file_rank(square.file(), behind));
                Piece::Pawn
            }
            CASTLING_ROOK => {
                rights |= castling_right(square);
                Piece::Rook
            }
            code => Piece::ALL[usize::from(code % 6)],
        };
        board.put_piece(piece, color, square);
    }
    board.side_to_move = side;
    board.castling_rights = rights;
    // Reading it once more sets up all that depends on the pieces.
    Board::from_fen(&board.to_fen()).unwrap_or(board)
}

fn was_passed(board: &Board, square: Square) -> bool {
    board.en_passant.is_some_and(|behind| {
        behind.file() == square.file() && matches!((behind.rank(), square.rank()), (2, 3) | (5, 4))
    })
}

const fn castling_right(square: Square) -> u8 {
    match square {
        Square::H1 => types::board::WHITE_KING_CASTLE,
        Square::A1 => types::board::WHITE_QUEEN_CASTLE,
        Square::H8 => types::board::BLACK_KING_CASTLE,
        Square::A8 => types::board::BLACK_QUEEN_CASTLE,
        _ => 0,
    }
}

fn may_castle(board: &Board, square: Square, color: Color) -> bool {
    let home = if color == Color::White { 0 } else { 7 };
    square.rank() == home && board.castling_rights & castling_right(square) != 0
}

fn squares(mut taken: u64) -> impl Iterator<Item = Square> {
    std::iter::from_fn(move || {
        (taken != 0).then(|| {
            let square = Square::from_index(taken.trailing_zeros() as usize);
            taken &= taken - 1;
            square
        })
    })
}

/// A number for a position that is the same however it came up. The counters and the square of a
/// pawn that just moved two steps do not count. The collections on disk depend on it.
pub fn place_key(board: &Board) -> u64 {
    let mut key = u64::from(board.castling_rights) << 1 | board.side_to_move.index() as u64;
    for color in [Color::White, Color::Black] {
        for piece in Piece::ALL {
            key = (key ^ board.piece_bb(piece, color)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            key ^= key >> 32;
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;

    fn board(fen: &str) -> Board {
        types::init();
        Board::from_fen(fen).expect("a position")
    }

    #[test]
    fn positions_come_back_as_they_were() {
        for fen in [
            START_FEN,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R b Kq - 0 1",
            "rnbqkbnr/ppp1p1pp/8/3pPp2/8/8/PPPP1PPP/RNBQKBNR w KQkq f6 0 1",
            "rnbqkbnr/pppp1ppp/8/8/3Pp3/8/PPP1PPPP/RNBQKBNR b KQkq d3 0 1",
            "8/8/8/8/8/5k2/6p1/6K1 w - - 0 1",
        ] {
            let board = board(fen);
            let back = unpack_position(&pack_position(&board), board.side_to_move);
            assert_eq!(back.to_fen(), fen);
            assert_eq!(back.hash, board.hash);
        }
    }

    #[test]
    fn every_legal_move_is_found_again() {
        for fen in [
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
        ] {
            let mut board = board(fen);
            for mv in &board.generate_legal_moves() {
                let packed = PackedMove::new(*mv);
                assert_eq!(packed.to_string(), mv.to_uci());
                assert_eq!(packed.find(&board), Some(*mv));
                assert_eq!(PackedMove::from_bits(packed.bits()), packed);
            }
        }
    }

    #[test]
    fn a_position_has_one_key_however_it_came_up() {
        let after = |moves: &[&str]| {
            let mut board = board(START_FEN);
            for uci in moves {
                let mv = crate::pgn::resolve_uci(&board, uci).expect("a legal move");
                board.make_move(mv);
            }
            place_key(&board)
        };
        let key = after(&["e2e4", "e7e5", "g1f3"]);
        assert_eq!(key, after(&["g1f3", "e7e5", "e2e4"]));
        assert_ne!(key, after(&["g1f3", "e7e5", "e2e3"]));
        assert_ne!(
            key,
            after(&["g1f3", "e7e5", "e2e4", "e8e7", "e1e2", "e7e8", "e2e1"])
        );
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn a_move_keeps_its_squares_and_its_promotion() {
        let (from, to, promotion): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(from < 64 && to < 64 && promotion < PROMOTIONS.len());
        let mut mv = Move::quiet(Square::from_index(from), Square::from_index(to));
        mv.promotion = PROMOTIONS[promotion];
        let bits = usize::from(PackedMove::new(mv).bits());
        assert_eq!(bits & 63, from);
        assert_eq!(bits >> 6 & 63, to);
        assert_eq!(bits >> 12, promotion);
    }
}
