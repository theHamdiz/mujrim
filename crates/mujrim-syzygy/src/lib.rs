//! Endgame tables in the format of Syzygy.
//!
//! Fathom, which has the MIT licence and is in `fathom`, reads the files. What is
//! here makes it safe to use and answers in our own terms.

mod fathom;

use fathom::Files;
use position::{Color, Kind, Move, Position};

/// Moves that [`Tables::line`] shows at most.
const LINE: usize = 20;
/// The format ends at seven pieces.
pub const MOST_PIECES: u32 = 7;

/// How a position ends when both sides play their best, for the side to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ending {
    Loss,
    /// Lost, but the fifty-move rule comes first.
    SavedLoss,
    Draw,
    /// Won, but the fifty-move rule comes first.
    SpoiledWin,
    Win,
}

impl Ending {
    fn from_number(number: u32) -> Option<Self> {
        Some(match number {
            0 => Self::Loss,
            1 => Self::SavedLoss,
            2 => Self::Draw,
            3 => Self::SpoiledWin,
            4 => Self::Win,
            _ => return None,
        })
    }

    /// The same for the other side.
    fn turned(self) -> Self {
        match self {
            Self::Loss => Self::Win,
            Self::SavedLoss => Self::SpoiledWin,
            Self::Draw => Self::Draw,
            Self::SpoiledWin => Self::SavedLoss,
            Self::Win => Self::Loss,
        }
    }
}

/// The best move of a position in the tables. Squares count from a1 to h8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub from: u8,
    pub to: u8,
    pub promotion: Option<char>,
    pub outcome: Ending,
}

/// A position without castling rights, as sets of squares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Board {
    pub white: u64,
    pub black: u64,
    pub kings: u64,
    pub queens: u64,
    pub rooks: u64,
    pub bishops: u64,
    pub knights: u64,
    pub pawns: u64,
    /// Since the last capture or pawn move.
    pub halfmoves: u32,
    pub en_passant: Option<u8>,
    pub white_to_move: bool,
}

impl Board {
    fn pieces(&self) -> u32 {
        (self.white | self.black).count_ones()
    }

    /// Whether the tables can be asked about it: one king for each side, every
    /// piece of one kind and colour, and no pawn on the first or last rank.
    fn is_sound(&self) -> bool {
        let kinds = [
            self.kings,
            self.queens,
            self.rooks,
            self.bishops,
            self.knights,
            self.pawns,
        ];
        let all = kinds.iter().fold(0, |all, kind| all | kind);
        self.white & self.black == 0
            && all == self.white | self.black
            && kinds.iter().map(|kind| kind.count_ones()).sum::<u32>() == all.count_ones()
            && (self.kings & self.white).count_ones() == 1
            && (self.kings & self.black).count_ones() == 1
            && self.pawns & 0xFF00_0000_0000_00FF == 0
            && self.en_passant.is_none_or(|square| square < 64)
    }
}

impl From<&Position> for Board {
    fn from(position: &Position) -> Self {
        Self {
            white: position.color(Color::White),
            black: position.color(Color::Black),
            kings: position.kind(Kind::King),
            queens: position.kind(Kind::Queen),
            rooks: position.kind(Kind::Rook),
            bishops: position.kind(Kind::Bishop),
            knights: position.kind(Kind::Knight),
            pawns: position.kind(Kind::Pawn),
            halfmoves: position.halfmoves() as u32,
            en_passant: position.en_passant().map(|square| square.index() as u8),
            white_to_move: position.side() == Color::White,
        }
    }
}

#[derive(Debug)]
enum Source {
    Files(Files),
    /// Answers for the tests of what uses tables.
    Rule(fn(&Board) -> Option<Ending>),
}

/// The open tables. A program can have one set of files open at a time.
#[derive(Debug)]
pub struct Tables {
    source: Source,
    pieces: u32,
}

impl Tables {
    /// Opens all tables in the folders of `path`, which are separated as in the
    /// variable `PATH`. Those with more than `most` pieces are left alone.
    pub fn open(path: &str, most: u32) -> Result<Self, String> {
        let files = Files::open(path)?;
        let pieces = files.largest().min(most);
        Ok(Self {
            source: Source::Files(files),
            pieces,
        })
    }

    /// Tables that say what `rule` says, for tests without files.
    pub fn by_rule(pieces: u32, rule: fn(&Board) -> Option<Ending>) -> Self {
        Self {
            source: Source::Rule(rule),
            pieces,
        }
    }

    /// How many pieces, kings included, a position may have.
    pub fn pieces(&self) -> u32 {
        self.pieces
    }

    /// How a position ends, if it is in the tables. They count on the fifty-move
    /// rule starting anew, so ask after a capture or a pawn move only.
    #[inline]
    pub fn outcome(&self, position: &Position) -> Option<Ending> {
        if position.occupied().count_ones() > self.pieces
            || position.halfmoves() != 0
            || position.can_castle()
        {
            return None;
        }
        self.ask(&Board::from(position))
    }

    fn ask(&self, board: &Board) -> Option<Ending> {
        if board.pieces() > self.pieces || !board.is_sound() {
            return None;
        }
        match &self.source {
            Source::Files(files) => files.outcome(board),
            Source::Rule(rule) => rule(board),
        }
    }

    /// The best move and how the game ends after it. A win is made by the move
    /// that is soonest followed by a capture, a pawn move or mate.
    pub fn best(&self, position: &Position) -> Option<(Move, Ending)> {
        let board = Board::from(position);
        if board.pieces() > self.pieces || position.can_castle() || !board.is_sound() {
            return None;
        }
        let files = match &self.source {
            Source::Files(files) => files,
            Source::Rule(rule) => {
                let after = |mv: &Move| rule(&Board::from(&position.play(*mv, &mut ())));
                let moves = position.legal_moves();
                let known = moves
                    .iter()
                    .filter_map(|mv| Some((*mv, after(mv)?.turned())));
                return known.max_by_key(|(_, outcome)| *outcome);
            }
        };
        let choice = files.best(&board)?;
        let found = position.legal_moves().iter().copied().find(|mv| {
            mv.from().index() == usize::from(choice.from)
                && mv.to().index() == usize::from(choice.to)
                && mv.promotion().map(letter) == choice.promotion
        })?;
        Some((found, choice.outcome))
    }

    /// The best moves of both sides one after the other, and how the game ends.
    /// Where nobody wins, there is only the first one.
    pub fn line(&self, position: &Position) -> Option<(Vec<Move>, Ending)> {
        let (first, outcome) = self.best(position)?;
        let mut moves = vec![first];
        let mut position = position.play(first, &mut ());
        while matches!(outcome, Ending::Win | Ending::Loss)
            && moves.len() < LINE
            && let Some((next, _)) = self.best(&position)
        {
            moves.push(next);
            position = position.play(next, &mut ());
        }
        Some((moves, outcome))
    }
}

fn letter(kind: Kind) -> char {
    match kind {
        Kind::Queen => 'q',
        Kind::Rook => 'r',
        Kind::Bishop => 'b',
        _ => 'n',
    }
}

#[cfg(test)]
mod tests;
