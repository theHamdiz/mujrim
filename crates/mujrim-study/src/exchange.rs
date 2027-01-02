//! What can be won by taking, with everything that both sides take back.

use types::{Board, Move, Piece, Square};

/// Less than this is no gain worth a word.
pub const PAWN: i32 = 100;

pub const fn value(piece: Piece) -> i32 {
    match piece {
        Piece::Pawn => PAWN,
        Piece::Knight => 320,
        Piece::Bishop => 330,
        Piece::Rook => 500,
        Piece::Queen => 900,
        Piece::King => 20_000,
    }
}

pub fn value_on(board: &Board, square: Square) -> i32 {
    board.piece_on(square).map_or(0, |(piece, _)| value(piece))
}

/// What the side to move wins by taking on `square`, with everything both sides take back there.
/// The cheapest piece takes first, and nobody has to go on.
pub fn won_on(board: &Board, square: Square) -> i32 {
    let taken = value_on(board, square);
    board
        .clone()
        .generate_legal_moves()
        .iter()
        .filter(|reply| reply.to == square && reply.is_capture())
        .min_by_key(|reply| value_on(board, reply.from))
        .map_or(0, |reply| {
            let mut then = board.clone();
            then.make_move(*reply);
            (taken - won_on(&then, square)).max(0)
        })
}

/// A capture of the side to move, and what it wins in the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gain {
    pub by: Move,
    pub worth: i32,
}

/// The best capture on every square where the side to move wins something, the dearest first.
pub fn gains(board: &Board) -> Vec<Gain> {
    let mut gains: Vec<Gain> = Vec::new();
    for by in board.clone().generate_legal_moves().iter().copied() {
        // Nobody stands on the square where a pawn is taken in passing.
        let taken = value_on(board, by.to);
        if !by.is_capture() || taken == 0 {
            continue;
        }
        let mut then = board.clone();
        then.make_move(by);
        let worth = taken - won_on(&then, by.to);
        if worth < PAWN {
            continue;
        }
        match gains.iter_mut().find(|known| known.by.to == by.to) {
            Some(known) => {
                let cheaper = |gain: &Gain| (gain.worth, -value_on(board, gain.by.from));
                let found = Gain { by, worth };
                if cheaper(&found) > cheaper(known) {
                    *known = found;
                }
            }
            None => gains.push(Gain { by, worth }),
        }
    }
    gains.sort_by_key(|gain| -gain.worth);
    gains
}

/// The same position with the other side to move. `None` while a king is in check, because then
/// nobody can wait.
pub fn passed(board: &Board) -> Option<Board> {
    if board.in_check() {
        return None;
    }
    let mut next = board.clone();
    next.make_null_move();
    Some(next)
}

/// What the side to move loses if it does nothing.
pub fn in_danger(board: &Board) -> Vec<Gain> {
    passed(board).map(|next| gains(&next)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(fen: &str) -> Board {
        types::init();
        Board::from_fen(fen).expect("a position")
    }

    fn named(gains: &[Gain]) -> Vec<(String, i32)> {
        gains
            .iter()
            .map(|gain| (gain.by.to_uci(), gain.worth))
            .collect()
    }

    #[test]
    fn only_what_is_left_after_taking_back_counts() {
        // The knight on d5 is protected by a pawn, the pawn on a5 by nobody.
        let board = board("4k3/8/2p5/p2n4/8/8/8/R2QK3 w - - 0 1");
        assert_eq!(named(&gains(&board)), [("a1a5".to_owned(), 100)]);
        assert_eq!(won_on(&board, Square::D5), 0);
    }

    #[test]
    fn a_pinned_piece_protects_nothing() {
        // The knight on e7 cannot leave the king, so the bishop on d5 hangs.
        let board = board("4k3/4n3/8/3b4/8/8/8/K2RR3 w - - 0 1");
        assert_eq!(gains(&board)[0].by.to_uci(), "d1d5");
    }

    #[test]
    fn danger_is_what_the_other_side_could_take() {
        let board = board("4k3/8/8/3q4/8/8/8/K2R4 b - - 0 1");
        assert_eq!(named(&in_danger(&board)), [("d1d5".to_owned(), 900)]);
        let checked = self::board("4k3/8/8/8/8/8/8/K3R3 b - - 0 1");
        assert!(in_danger(&checked).is_empty());
    }
}
