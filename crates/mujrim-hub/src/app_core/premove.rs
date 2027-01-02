//! Moves made in advance. They wait in a queue and are played one by one, each as soon as the
//! opponent has answered.
//!
//! The opponent's next moves are unknown, so a premove may go anywhere its piece could possibly
//! go. Whether it is legal shows when its turn has come.

use types::{Board, Color, Piece, Square};

/// As many premoves can wait.
pub const MAX_PREMOVES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Premove {
    pub from: Square,
    pub to: Square,
    pub promotion: Option<Piece>,
}

/// The board as it will stand when all premoves have been played and the opponent has not moved.
#[derive(Clone, Debug)]
pub struct Preview {
    squares: [Option<(Piece, Color)>; 64],
}

impl Preview {
    pub fn new(board: &Board, queue: &[Premove]) -> Self {
        let mut squares = [None; 64];
        for square in Square::ALL {
            squares[square.index()] = board.piece_on(square);
        }
        let mut preview = Self { squares };
        for premove in queue {
            preview.play(*premove);
        }
        preview
    }

    pub fn piece_on(&self, square: Square) -> Option<(Piece, Color)> {
        self.squares[square.index()]
    }

    fn play(&mut self, premove: Premove) {
        let Some((piece, color)) = self.squares[premove.from.index()].take() else {
            return;
        };
        let piece = premove.promotion.unwrap_or(piece);
        self.squares[premove.to.index()] = Some((piece, color));
        if piece == Piece::King && premove.from.file().abs_diff(premove.to.file()) == 2 {
            let rank = premove.from.rank();
            let (rook, beside) = if premove.to.file() == 6 {
                (7, 5)
            } else {
                (0, 3)
            };
            let rook = self.squares[Square::from_file_rank(rook, rank).index()].take();
            self.squares[Square::from_file_rank(beside, rank).index()] = rook;
        }
    }
}

const STRAIGHT: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const DIAGONAL: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const KNIGHT: [(i8, i8); 8] = [
    (1, 2),
    (2, 1),
    (2, -1),
    (1, -2),
    (-1, -2),
    (-2, -1),
    (-2, 1),
    (-1, 2),
];

fn step(square: Square, (files, ranks): (i8, i8)) -> Option<Square> {
    let file = square.file().checked_add_signed(files)?;
    let rank = square.rank().checked_add_signed(ranks)?;
    (file < 8 && rank < 8).then(|| Square::from_file_rank(file, rank))
}

/// Where the piece on `from` may be sent after the premoves of `queue`. An enemy piece on the way
/// may leave, and one of our own on the target may be taken and then retaken.
pub fn destinations(board: &Board, queue: &[Premove], human: Color, from: Square) -> Vec<Square> {
    let preview = Preview::new(board, queue);
    let Some((piece, color)) = preview.piece_on(from) else {
        return Vec::new();
    };
    if color != human {
        return Vec::new();
    }
    let ours = |square: Square| {
        preview
            .piece_on(square)
            .is_some_and(|(_, color)| color == human)
    };
    let slide = |ways: &[(i8, i8)]| {
        let mut found = Vec::new();
        for way in ways {
            let mut at = from;
            while let Some(next) = step(at, *way) {
                found.push(next);
                if ours(next) {
                    break;
                }
                at = next;
            }
        }
        found
    };
    let jump = |ways: &[(i8, i8)]| ways.iter().filter_map(|way| step(from, *way)).collect();
    match piece {
        Piece::Pawn => {
            let (ahead, home) = match human {
                Color::White => (1, 1),
                Color::Black => (-1, 6),
            };
            let mut found: Vec<Square> = jump(&[(-1, ahead), (1, ahead)]);
            if let Some(next) = step(from, (0, ahead)).filter(|square| !ours(*square)) {
                found.push(next);
                if from.rank() == home {
                    found.extend(step(next, (0, ahead)).filter(|square| !ours(*square)));
                }
            }
            found
        }
        Piece::Knight => jump(&KNIGHT),
        Piece::Bishop => slide(&DIAGONAL),
        Piece::Rook => slide(&STRAIGHT),
        Piece::Queen => slide(&[STRAIGHT, DIAGONAL].concat()),
        Piece::King => {
            let mut found: Vec<Square> = jump(&[STRAIGHT, DIAGONAL].concat());
            found.extend(castling(board, &preview, queue, human, from));
            found
        }
    }
}

/// The squares a king that has not moved may castle to.
fn castling(
    board: &Board,
    preview: &Preview,
    queue: &[Premove],
    human: Color,
    from: Square,
) -> Vec<Square> {
    use types::board::{
        BLACK_KING_CASTLE, BLACK_QUEEN_CASTLE, WHITE_KING_CASTLE, WHITE_QUEEN_CASTLE,
    };
    let (rank, short, long) = match human {
        Color::White => (0, WHITE_KING_CASTLE, WHITE_QUEEN_CASTLE),
        Color::Black => (7, BLACK_KING_CASTLE, BLACK_QUEEN_CASTLE),
    };
    let at = |file: u8| Square::from_file_rank(file, rank);
    let stays = |square: Square| queue.iter().all(|premove| premove.from != square);
    if from != at(4) || !stays(from) {
        return Vec::new();
    }
    let ours = |file: u8| {
        preview
            .piece_on(at(file))
            .is_some_and(|(_, color)| color == human)
    };
    let mut found = Vec::new();
    if board.castling_rights & short != 0 && stays(at(7)) && !ours(5) && !ours(6) {
        found.push(at(6));
    }
    if board.castling_rights & long != 0 && stays(at(0)) && !ours(1) && !ours(2) && !ours(3) {
        found.push(at(2));
    }
    found
}

/// A premove for the end of the queue. A pawn becomes a queen, as nobody can be asked by then.
pub fn make_premove(
    board: &Board,
    queue: &[Premove],
    human: Color,
    from: Square,
    to: Square,
) -> Option<Premove> {
    if !destinations(board, queue, human, from).contains(&to) {
        return None;
    }
    let pawn = matches!(
        Preview::new(board, queue).piece_on(from),
        Some((Piece::Pawn, _))
    );
    let last = matches!(to.rank(), 0 | 7);
    Some(Premove {
        from,
        to,
        promotion: (pawn && last).then_some(Piece::Queen),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(fen: &str) -> Board {
        types::init();
        Board::from_fen(fen).expect("a position")
    }

    fn start() -> Board {
        types::init();
        Board::new()
    }

    fn queue(board: &Board, moves: &[(Square, Square)]) -> Vec<Premove> {
        let mut queue = Vec::new();
        for &(from, to) in moves {
            let premove = make_premove(board, &queue, Color::White, from, to);
            queue.push(premove.unwrap_or_else(|| panic!("{from:?} to {to:?}")));
        }
        queue
    }

    #[test]
    fn one_piece_can_go_several_times() {
        let board = start();
        let queue = queue(
            &board,
            &[
                (Square::G1, Square::F3),
                (Square::F3, Square::E5),
                (Square::E5, Square::F7),
            ],
        );
        let preview = Preview::new(&board, &queue);
        assert_eq!(preview.piece_on(Square::G1), None);
        assert_eq!(preview.piece_on(Square::E5), None);
        assert_eq!(
            preview.piece_on(Square::F7),
            Some((Piece::Knight, Color::White))
        );
    }

    #[test]
    fn a_piece_may_retake_on_a_square_of_its_own() {
        let board = start();
        let to = destinations(&board, &[], Color::White, Square::D1);
        assert!(to.contains(&Square::D2) && !to.contains(&Square::D3));
        // A pawn may take where nobody stands yet.
        let to = destinations(&board, &[], Color::White, Square::E2);
        for square in [Square::E3, Square::E4, Square::D3, Square::F3] {
            assert!(to.contains(&square), "{square:?}");
        }
    }

    #[test]
    fn an_enemy_piece_does_not_stand_in_the_way() {
        let board = board("4k3/8/8/8/4p3/8/4R3/4K3 b - - 0 1");
        let to = destinations(&board, &[], Color::White, Square::E2);
        assert!(to.contains(&Square::E8));
        assert!(!destinations(&board, &[], Color::White, Square::E4).contains(&Square::E3));
    }

    #[test]
    fn castling_takes_the_rook_along_and_needs_the_right() {
        let board = board("4k3/8/8/8/8/8/8/R3K2R b KQ - 0 1");
        let queue = queue(&board, &[(Square::E1, Square::G1)]);
        let preview = Preview::new(&board, &queue);
        assert_eq!(
            preview.piece_on(Square::F1),
            Some((Piece::Rook, Color::White))
        );
        assert_eq!(preview.piece_on(Square::H1), None);
        let moved = [Premove {
            from: Square::H1,
            to: Square::H2,
            promotion: None,
        }];
        let to = destinations(&board, &moved, Color::White, Square::E1);
        assert!(!to.contains(&Square::G1) && to.contains(&Square::C1));
    }

    #[test]
    fn a_pawn_becomes_a_queen() {
        let board = board("4k3/P7/8/8/8/8/8/4K3 b - - 0 1");
        let queue = queue(
            &board,
            &[(Square::A7, Square::A8), (Square::A8, Square::H1)],
        );
        assert_eq!(queue[0].promotion, Some(Piece::Queen));
        assert_eq!(queue[1].promotion, None);
    }

    #[test]
    fn only_a_piece_of_ones_own_can_be_sent() {
        let board = start();
        for (from, to) in [(Square::E4, Square::E5), (Square::E7, Square::E5)] {
            assert_eq!(make_premove(&board, &[], Color::White, from, to), None);
        }
    }
}
