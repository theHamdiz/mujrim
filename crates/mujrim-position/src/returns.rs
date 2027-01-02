//! Recognizes two positions that are one quiet piece move apart by their keys.

use crate::keys;
use crate::types::{Color, Piece, Square};

const SLOTS: usize = 8192;

/// Differences of the keys of two positions, for every piece but pawns and every
/// pair of squares it can move between on an empty board.
struct Table {
    differences: [u64; SLOTS],
    squares: [[u8; 2]; SLOTS],
}

const fn is_move(kind: usize, from: usize, to: usize) -> bool {
    let files = (from % 8).abs_diff(to % 8);
    let ranks = (from / 8).abs_diff(to / 8);
    let straight = files == 0 || ranks == 0;
    let diagonal = files == ranks;
    match kind {
        1 => files * ranks == 2,
        2 => diagonal,
        3 => straight,
        4 => straight || diagonal,
        5 => files <= 1 && ranks <= 1,
        _ => false,
    }
}

static TABLE: Table = {
    let mut table = Table {
        differences: [0; SLOTS],
        squares: [[0; 2]; SLOTS],
    };
    let mut piece = 2;
    while piece < 12 {
        let mut from = 0;
        while from < 64 {
            let mut to = from + 1;
            while to < 64 {
                if is_move(Piece::ALL[piece].kind().index(), from, to) {
                    let difference = keys::move_difference(piece, from, to);
                    let mut slot = first_slot(difference);
                    while table.differences[slot] != 0 {
                        slot = (slot + 1) % SLOTS;
                    }
                    table.differences[slot] = difference;
                    table.squares[slot] = [from as u8, to as u8];
                }
                to += 1;
            }
            from += 1;
        }
        piece += 1;
    }
    table
};

const fn first_slot(difference: u64) -> usize {
    difference as usize % SLOTS
}

/// The squares between which a piece has to move to turn one position into
/// another, given the difference of their keys. What stands between is unknown.
#[inline]
pub fn connecting_move(one: u64, other: u64) -> Option<[Square; 2]> {
    let difference = one ^ other;
    let mut slot = first_slot(difference);
    loop {
        match TABLE.differences[slot] {
            0 => return None,
            found if found == difference => {
                return Some(TABLE.squares[slot].map(|square| Square::new(usize::from(square))));
            }
            _ => slot = (slot + 1) % SLOTS,
        }
    }
}

// The difference includes the change of the side to move.
const _: () = assert!(keys::side(Color::White) == 0);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::Position;
    use crate::types::Kind;

    fn rights(position: &Position) -> String {
        position.to_fen().split(' ').nth(2).unwrap().to_owned()
    }

    #[test]
    fn quiet_moves_are_recognized_and_others_are_not() {
        let mut position = Position::from_fen(crate::STARTPOS).unwrap();
        let mut state = 5u64;
        for _ in 0..400 {
            let moves = position.legal_moves();
            if moves.is_empty() {
                position = Position::from_fen(crate::STARTPOS).unwrap();
                continue;
            }
            for &mv in moves.iter() {
                let next = position.play(mv, &mut ());
                let returning = next.halfmoves() > 0
                    && !mv.is_castling()
                    && position.piece_on(mv.from()).unwrap().kind() != Kind::Pawn
                    && rights(&next) == rights(&position)
                    && position.en_passant().is_none();
                let found = connecting_move(position.key(), next.key());
                assert_eq!(found.is_some(), returning, "{} {mv:?}", position.to_fen());
                if let Some(squares) = found {
                    assert!(squares.contains(&mv.from()) && squares.contains(&mv.to()));
                }
            }
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            position = position.play(moves[(state >> 8) as usize % moves.len()], &mut ());
        }
        assert_eq!(connecting_move(1, 2), None);
    }

    #[test]
    fn all_moves_have_a_place() {
        let used = TABLE.differences.iter().filter(|&&d| d != 0).count();
        assert_eq!(used, 3668);
    }
}
