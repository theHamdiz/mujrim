use position::{Color, Kind, Square};

use crate::fen::start_of;
use crate::moves::{Move, MoveList};
use crate::position::Position;
use crate::rules::{Variant, Verdict};
use crate::with_rules;

/// A position together with the variant it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Game {
    variant: Variant,
    position: Position,
}

impl Game {
    /// The start of a variant.
    pub fn new(variant: Variant) -> Self {
        Self::from_fen(variant, start_of(variant)).expect("the starts are valid")
    }

    pub fn from_fen(variant: Variant, fen: &str) -> Result<Self, String> {
        let position = with_rules!(variant, R => Position::from_fen::<R>(fen))?;
        Ok(Self { variant, position })
    }

    pub fn to_fen(&self) -> String {
        with_rules!(self.variant, R => self.position.to_fen::<R>())
    }

    pub const fn variant(&self) -> Variant {
        self.variant
    }

    pub const fn position(&self) -> &Position {
        &self.position
    }

    pub const fn side(&self) -> Color {
        self.position.side()
    }

    pub fn in_check(&self) -> bool {
        with_rules!(self.variant, R => self.position.in_check::<R>())
    }

    pub fn legal_moves(&self) -> MoveList {
        with_rules!(self.variant, R => self.position.legal_moves::<R>())
    }

    /// How the game ended here, if it did. Repetitions are for the caller to see.
    pub fn verdict(&self) -> Option<Verdict> {
        with_rules!(self.variant, R => self.position.verdict::<R>())
    }

    /// Plays one of [`Self::legal_moves`].
    #[must_use]
    pub fn play(&self, mv: Move) -> Self {
        let position = with_rules!(self.variant, R => self.position.play::<R>(mv));
        Self { position, ..*self }
    }

    /// Passes the turn, which no rule allows but an analysis wants to.
    #[must_use]
    pub fn pass(&self) -> Self {
        Self {
            position: self.position.pass(),
            ..*self
        }
    }

    pub fn perft(&self, depth: u32) -> u64 {
        with_rules!(self.variant, R => self.position.perft::<R>(depth))
    }

    /// Reads a move in UCI notation, castling either as the two squares the king moves between
    /// or as king takes rook.
    pub fn find_uci(&self, text: &str) -> Option<Move> {
        let moves = self.legal_moves();
        let written = |chess960| {
            moves
                .iter()
                .find(|mv| mv.to_uci(chess960).eq_ignore_ascii_case(text))
        };
        written(true).or_else(|| written(false)).copied()
    }

    /// Writes a legal move as players do, such as `Nbd7`, `N@f3` or `exd8=Q+`.
    pub fn san(&self, mv: Move) -> String {
        let letter = |kind: Kind| ["", "N", "B", "R", "Q", "K"][kind.index()];
        let mut text = self.san_start(mv, letter);
        let next = self.play(mv);
        if next
            .verdict()
            .is_some_and(|verdict| verdict.winner.is_some())
        {
            text.push('#');
        } else if next.in_check() {
            text.push('+');
        }
        text
    }

    fn san_start(&self, mv: Move, letter: impl Fn(Kind) -> &'static str) -> String {
        if let Some(kind) = mv.drop() {
            return format!("{}@{}", letter(kind), mv.to());
        }
        if mv.is_castling() {
            let long = mv.castled_king().file() == 2;
            return if long { "O-O-O" } else { "O-O" }.to_owned();
        }
        let Some((from, piece)) = mv
            .from()
            .and_then(|from| Some((from, self.position.piece_on(from)?)))
        else {
            return "--".to_owned();
        };
        let file = char::from(b'a' + from.file() as u8);
        let mut text = letter(piece.kind()).to_owned();
        if piece.kind() == Kind::Pawn {
            if mv.is_capture() {
                text.push(file);
            }
        } else {
            let others: Vec<Square> = self
                .legal_moves()
                .iter()
                .filter(|other| other.to() == mv.to() && !other.is_castling())
                .filter_map(|other| other.from())
                .filter(|&other| other != from && self.position.piece_on(other) == Some(piece))
                .collect();
            if !others.is_empty() {
                let same_file = others.iter().any(|other| other.file() == from.file());
                let same_rank = others.iter().any(|other| other.rank() == from.rank());
                if !same_file || same_rank {
                    text.push(file);
                }
                if same_file {
                    text += &(from.rank() + 1).to_string();
                }
            }
        }
        if mv.is_capture() {
            text.push('x');
        }
        text += &mv.to().to_string();
        if let Some(kind) = mv.promotion() {
            text.push('=');
            text += letter(kind);
        }
        text
    }

    /// Reads a move as players write it, without regard to marks such as `+` and `!?`.
    pub fn find_san(&self, text: &str) -> Option<Move> {
        let plain = |text: &str| -> String {
            text.trim_end_matches(['+', '#', '!', '?'])
                .trim_start_matches("P@")
                .trim_start_matches('@')
                .replace('0', "O")
                .replace(['x', '='], "")
        };
        let wanted = plain(text);
        let is_pawn_drop = text.starts_with("P@") || text.starts_with('@');
        let letter = |kind: Kind| ["", "N", "B", "R", "Q", "K"][kind.index()];
        self.legal_moves()
            .iter()
            .find(|mv| {
                (mv.drop() == Some(Kind::Pawn)) == is_pawn_drop
                    && plain(&self.san_start(**mv, letter)) == wanted
            })
            .copied()
    }
}

/// The start of Chess960 with this number, from 0 to 959. Number 518 is that of chess.
pub fn chess960_start(number: u16) -> String {
    let mut number = usize::from(number % 960);
    let mut row = [' '; 8];
    let mut digit = |base: usize| {
        let digit = number % base;
        number /= base;
        digit
    };
    row[digit(4) * 2 + 1] = 'b';
    row[digit(4) * 2] = 'b';
    let queen = digit(6);
    let knights = [
        [0, 1],
        [0, 2],
        [0, 3],
        [0, 4],
        [1, 2],
        [1, 3],
        [1, 4],
        [2, 3],
        [2, 4],
        [3, 4],
    ][digit(10)];
    let mut fill = |nth: usize, piece: char| {
        let free = (0..8).filter(|&file| row[file] == ' ').nth(nth);
        if let Some(file) = free {
            row[file] = piece;
        }
    };
    fill(queen, 'q');
    // The second knight first, so that the first one does not shift the count.
    fill(knights[1], 'n');
    fill(knights[0], 'n');
    for piece in ['r', 'k', 'r'] {
        fill(0, piece);
    }
    let black: String = row.iter().collect();
    let white = black.to_ascii_uppercase();
    let fen = format!("{black}/pppppppp/8/8/8/8/PPPPPPPP/{white} w KQkq - 0 1");
    // Rooks that do not stand in the corners are named by their files.
    Game::from_fen(Variant::Standard, &fen).map_or(fen, |game| game.to_fen())
}
