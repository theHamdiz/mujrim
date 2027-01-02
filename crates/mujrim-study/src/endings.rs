//! Endings to play out against an engine: what there is to know about each one, and when it is
//! won or held. The results were checked against the endgame tables of Lichess, but for the
//! breakthrough, which has one piece too many for them.

use types::{Board, Color, Piece};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Mates,
    Pawns,
    Rooks,
    Queens,
    Minor,
}

impl Group {
    pub const ALL: [Self; 5] = [
        Self::Mates,
        Self::Pawns,
        Self::Rooks,
        Self::Queens,
        Self::Minor,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mates => "Simple mates",
            Self::Pawns => "King and pawns",
            Self::Rooks => "Rooks",
            Self::Queens => "Queens",
            Self::Minor => "Bishops and knights",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Mate,
    /// A pawn becomes a queen and is not taken at once.
    Queen,
    /// No loss for [`HOLD`] moves, or a draw on the board.
    Hold,
}

/// How many moves a draw has to be held.
pub const HOLD: usize = 20;

impl Goal {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Mate => "Win: give mate.",
            Self::Queen => "Win: make a queen and keep her.",
            Self::Hold => "Draw: hold out for 20 moves.",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ending {
    pub id: &'static str,
    pub group: Group,
    pub name: &'static str,
    pub goal: Goal,
    /// The side to move is the one that learns.
    pub fen: &'static str,
    pub rule: &'static str,
}

const fn ending(
    id: &'static str,
    group: Group,
    name: &'static str,
    goal: Goal,
    fen: &'static str,
    rule: &'static str,
) -> Ending {
    Ending {
        id,
        group,
        name,
        goal,
        fen,
        rule,
    }
}

#[rustfmt::skip]
static ENDINGS: [Ending; 26] = [
    ending("two-rooks", Group::Mates, "Mate with two rooks", Goal::Mate, "8/8/8/4k3/8/8/8/R3K2R w - - 0 1",
        "One rook holds a rank, the other gives check on the next one. Step by step the king is pushed to the edge. If he attacks a rook, move it far to the other side."),
    ending("queen", Group::Mates, "Mate with the queen", Goal::Mate, "8/8/8/4k3/8/8/8/3QK3 w - - 0 1",
        "Keep the queen a knight's move away from the king and follow him to the edge. Then leave him two squares and bring your own king. Watch out for stalemate."),
    ending("rook", Group::Mates, "Mate with one rook", Goal::Mate, "8/8/8/4k3/8/8/8/4K2R w - - 0 1",
        "The rook cuts the king off, and your king comes to stand opposite him. Then a check pushes him back one rank. If you have no good move, wait with the rook."),
    ending("two-bishops", Group::Mates, "Mate with two bishops", Goal::Mate, "8/8/8/4k3/8/8/8/2B1KB2 w - - 0 1",
        "Side by side the bishops are a wall. Move it forward, help with the king, and mate in a corner. Any corner will do."),
    ending("bishop-knight", Group::Mates, "Mate with bishop and knight", Goal::Mate, "8/8/8/4k3/8/8/8/2B1K1N1 w - - 0 1",
        "Mate works only in a corner of the colour of your bishop. Push the king to the edge first, then along it. You have 50 moves."),

    ending("opposition", Group::Pawns, "The king goes first", Goal::Queen, "8/4k3/8/8/4K3/8/4P3/8 w - - 0 1",
        "Leave the pawn at home and walk ahead of it. When the kings face each other with one square between them, whoever has to move gives way."),
    ending("king-before-pawn", Group::Pawns, "Key squares", Goal::Queen, "4k3/8/8/4K3/8/8/4P3/8 w - - 0 1",
        "If your king gets to the sixth rank in front of the pawn, it queens whoever has the move."),
    ending("hold-opposition", Group::Pawns, "Holding the opposition", Goal::Hold, "4k3/8/8/4K3/4P3/8/8/8 b - - 0 1",
        "Stand straight in front of the king or the pawn. When you have to go back, go straight back, never to the side."),
    ending("rook-pawn", Group::Pawns, "The pawn at the edge", Goal::Hold, "5k2/8/8/6K1/7P/8/8/8 b - - 0 1",
        "Against a pawn on the a- or h-file you only need the corner. Your king goes there and cannot be driven out."),
    ending("breakthrough", Group::Pawns, "The breakthrough", Goal::Queen, "7k/ppp5/8/PPP5/8/8/8/7K w - - 0 1",
        "Three against three, and the kings are far away. Push the pawn in the middle and give up two to get one through."),
    ending("outside-pawn", Group::Pawns, "The outside pawn", Goal::Queen, "8/5k2/6p1/8/P7/6P1/6K1/8 w - - 0 1",
        "The passed pawn on the far side lures their king away. Yours takes what is left on the other side."),
    ending("triangle", Group::Pawns, "Losing a move", Goal::Queen, "8/2k5/p1P5/P1K5/8/8/8/8 w - - 0 1",
        "You would win if it were their move. Your king has three squares to walk around in, theirs only two: come back to the same place one move later."),
    ending("reti", Group::Pawns, "Two aims at once", Goal::Hold, "7K/8/k1P5/7p/8/8/8/8 w - - 0 1",
        "The pawn looks too far away. Walk down the diagonal: you get closer to it and to your own pawn with the same moves."),

    ending("lucena", Group::Rooks, "Building the bridge", Goal::Queen, "1K1k4/1P6/8/8/8/8/r7/2R5 w - - 0 1",
        "Drive their king one file further away. Put your rook on the fourth rank, step out with the king, and block the checks with the rook."),
    ending("philidor", Group::Rooks, "The third rank", Goal::Hold, "4k3/7R/r7/3KP3/8/8/8/8 b - - 0 1",
        "Keep your rook on the sixth rank so that their king cannot come forward. As soon as the pawn goes there, drop to the far end and give checks from behind."),
    ending("back-rank", Group::Rooks, "Waiting on the back rank", Goal::Hold, "1r4k1/R7/5KP1/8/8/8/8/8 b - - 0 1",
        "Against a knight pawn your rook may wait on the last rank. Stay there. Against a pawn nearer the centre this would lose."),
    ending("vancura", Group::Rooks, "From the side", Goal::Hold, "R7/6k1/P4r2/8/1K6/8/8/8 b - - 0 1",
        "Attack the pawn from the side and keep your king on g7 or h7. When their king protects the pawn, give checks from the side and go back."),

    ending("queen-centre-pawn", Group::Queens, "Queen against a pawn", Goal::Mate, "8/8/8/8/7Q/8/2kp4/7K w - - 0 1",
        "Give checks until their king has to stand in front of his pawn. Each time he does, your king comes one step closer."),
    ending("queen-bishop-pawn", Group::Queens, "Saved by stalemate", Goal::Hold, "8/8/8/8/6Q1/8/1kp5/7K b - - 0 1",
        "With a bishop or rook pawn you can step into the corner. If the queen takes the pawn, it is stalemate."),
    ending("queen-rook-pawn", Group::Queens, "The rook pawn holds", Goal::Hold, "8/8/8/8/6Q1/8/pk6/7K b - - 0 1",
        "Keep the king in front of the pawn or beside it. In the corner he has no move, so the queen can never let her own king come."),
    ending("queen-rook", Group::Queens, "Queen against rook", Goal::Mate, "8/8/2r5/2k5/8/8/3Q4/4K3 w - - 0 1",
        "Push king and rook to the edge together. When they have to part, a double attack wins the rook. This one is hard."),

    ending("right-bishop", Group::Minor, "The right bishop", Goal::Mate, "6k1/8/5K2/7P/5B2/8/8/8 w - - 0 1",
        "Your bishop controls the corner where the pawn becomes a queen. So push the pawn, and do not stalemate the king."),
    ending("wrong-bishop", Group::Minor, "The wrong bishop", Goal::Hold, "6k1/8/5K2/7P/8/3B4/8/8 b - - 0 1",
        "Their bishop never reaches the corner square. Go there with the king and stay. Nothing can drive him out."),
    ending("opposite-bishops", Group::Minor, "Bishops of opposite colours", Goal::Hold, "8/8/3kb3/8/3PP3/3KB3/8/8 b - - 0 1",
        "Two pawns are not enough here. Stop them on squares of the colour of your bishop, and give him up for both if you have to."),
    ending("rook-bishop", Group::Minor, "Bishop against rook", Goal::Hold, "k7/8/1K6/4b3/8/8/8/7R b - - 0 1",
        "Go to a corner that is not of the colour of your bishop. There he can always step in between, and it is stalemate if they take him."),
    ending("rook-knight", Group::Minor, "Knight against rook", Goal::Hold, "8/8/8/4k3/4n3/8/8/R3K3 b - - 0 1",
        "Keep the knight beside the king, and the king away from the corner. Alone the knight gets caught."),
];

pub fn all() -> &'static [Ending] {
    &ENDINGS
}

pub fn find(id: &str) -> Option<&'static Ending> {
    ENDINGS.iter().find(|ending| ending.id == id)
}

impl Ending {
    /// The side that learns.
    pub fn side(&self) -> Color {
        if self.fen.contains(" w ") {
            Color::White
        } else {
            Color::Black
        }
    }

    /// Whether the goal is reached or missed in `board`, after `moves` of the side that learns.
    /// None while it is open.
    pub fn judge(&self, board: &Board, moves: usize) -> Option<bool> {
        let own = self.side();
        let count = |piece, color| board.piece_count(piece, color);
        if let Some(verdict) = board.verdict() {
            return Some(match verdict.winner.map(types::color_of) {
                Some(winner) => winner == own,
                None => self.goal == Goal::Hold,
            });
        }
        let theirs = own.opponent();
        // Right after the other side has moved, nothing hangs that it could still take.
        let answered = board.side_to_move == own;
        match self.goal {
            Goal::Mate => {
                let force = [Piece::Queen, Piece::Rook, Piece::Pawn]
                    .iter()
                    .any(|&piece| count(piece, own) > 0)
                    || count(Piece::Bishop, own) + count(Piece::Knight, own) > 1;
                (!force).then_some(false)
            }
            Goal::Queen if answered && count(Piece::Queen, own) > 0 => Some(true),
            Goal::Queen => {
                let hope = count(Piece::Queen, own) + count(Piece::Pawn, own) > 0;
                (!hope).then_some(false)
            }
            Goal::Hold if answered => (moves >= HOLD).then_some(true),
            Goal::Hold => {
                let start = Board::from_fen(self.fen).ok()?;
                let heavy = |board: &Board| {
                    board.piece_count(Piece::Queen, theirs) + board.piece_count(Piece::Rook, theirs)
                };
                let bare = |board: &Board| {
                    let others = [
                        Piece::Pawn,
                        Piece::Knight,
                        Piece::Bishop,
                        Piece::Rook,
                        Piece::Queen,
                    ];
                    others
                        .iter()
                        .all(|&piece| board.piece_count(piece, own) == 0)
                };
                let promoted = heavy(board) > heavy(&start);
                let stripped = bare(board) && !bare(&start) && heavy(board) > 0;
                (promoted || stripped).then_some(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(fen: &str) -> Board {
        types::init();
        Board::from_fen(fen).expect(fen)
    }

    #[test]
    fn every_ending_is_legal_and_open() {
        let mut ids = std::collections::HashSet::new();
        for ending in all() {
            let start = board(ending.fen);
            assert_eq!(start.side_to_move, ending.side(), "{}", ending.id);
            assert!(
                !start.is_in_check(start.side_to_move.opponent()),
                "{}",
                ending.id
            );
            assert_eq!(ending.judge(&start, 0), None, "{}", ending.id);
            assert!(ids.insert(ending.id), "{} is there twice", ending.id);
            assert_eq!(find(ending.id), Some(ending));
        }
        for group in Group::ALL {
            assert!(all().iter().any(|ending| ending.group == group));
        }
    }

    #[test]
    fn a_win_needs_mate_and_a_draw_is_not_enough() {
        let rook = find("rook").expect("an ending");
        let mate = board("4k2R/8/4K3/8/8/8/8/8 b - - 0 1");
        assert_eq!(rook.judge(&mate, 15), Some(true));
        let taken = board("8/8/8/8/8/8/3k4/K7 w - - 0 1");
        assert_eq!(rook.judge(&taken, 15), Some(false));
    }

    #[test]
    fn a_queen_counts_once_she_has_survived() {
        let bridge = find("lucena").expect("an ending");
        let fresh = board("1Q6/2K1k3/8/8/8/8/8/1r6 b - - 0 1");
        assert_eq!(bridge.judge(&fresh, 9), None);
        let kept = board("1Q6/2K2k2/8/8/8/8/8/1r6 w - - 0 1");
        assert_eq!(bridge.judge(&kept, 9), Some(true));
        let gone = board("1r6/2K1k3/8/8/8/8/8/8 w - - 0 1");
        assert_eq!(bridge.judge(&gone, 9), Some(false));
    }

    #[test]
    fn a_draw_is_held_for_twenty_moves() {
        let side = find("rook-pawn").expect("an ending");
        let corner = board("7k/8/6K1/8/7P/8/8/8 b - - 0 1");
        assert_eq!(side.judge(&corner, HOLD - 1), None);
        assert_eq!(side.judge(&corner, HOLD), Some(true));
        let stalemate = board("7k/7P/7K/8/8/8/8/8 b - - 0 1");
        assert_eq!(side.judge(&stalemate, 6), Some(true));
        let third = find("philidor").expect("an ending");
        let lost = board("4k3/7R/8/3KP3/8/8/8/8 w - - 0 1");
        assert_eq!(third.judge(&lost, 5), Some(false));
    }
}
