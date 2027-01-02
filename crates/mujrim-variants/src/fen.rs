use std::fmt::Write;

use position::{Color, Kind, Piece, STARTPOS, Square, Squares};

use crate::position::Position;
use crate::rules::{Rules, Variant};

const HOLDINGS: [Kind; 5] = [
    Kind::Queen,
    Kind::Rook,
    Kind::Bishop,
    Kind::Knight,
    Kind::Pawn,
];

/// Where games of a variant begin.
pub const fn start_of(variant: Variant) -> &'static str {
    match variant {
        Variant::Standard | Variant::KingOfTheHill | Variant::Atomic => STARTPOS,
        Variant::Crazyhouse => "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR[] w KQkq - 0 1",
        Variant::ThreeCheck => "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 3+3 0 1",
        Variant::Antichess => "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1",
        Variant::Horde => {
            "rnbqkbnr/pppppppp/8/1PP2PP1/PPPPPPPP/PPPPPPPP/PPPPPPPP/PPPPPPPP w kq - 0 1"
        }
        Variant::RacingKings => "8/8/8/8/8/8/krbnNBRK/qrbnNBRQ w - - 0 1",
    }
}

/// How many checks each side has given: "3+3" counts those that are left, "+0+0" those given.
fn read_checks(field: &str) -> Option<[u8; 2]> {
    let given = field.strip_prefix('+');
    let (white, black) = given.unwrap_or(field).split_once('+')?;
    let read = |text: &str| text.parse::<u8>().ok().filter(|count| *count <= 3);
    let (white, black) = (read(white)?, read(black)?);
    Some(if given.is_some() {
        [white, black]
    } else {
        [3 - white, 3 - black]
    })
}

impl Position {
    /// Reads a FEN of a variant: with pieces in hand as `[Qp]` or after a ninth slash, promoted
    /// pieces as `Q~`, and checks as "3+3" or "+0+0".
    pub fn from_fen<R: Rules>(fen: &str) -> Result<Self, String> {
        let mut fields = fen.split_whitespace().collect::<Vec<_>>();
        let mut position = Self::empty();
        if let Some(at) = fields.iter().skip(4).position(|field| field.contains('+')) {
            let text = fields.remove(at + 4);
            let checks = read_checks(text).ok_or_else(|| format!("{text:?} counts no checks"))?;
            if R::COUNTS_CHECKS {
                for color in Color::ALL {
                    position.set_checks(color, checks[color.index()]);
                }
            }
        }
        let mut fields = fields.into_iter();
        position.read_board::<R>(fields.next().ok_or("the FEN is empty")?)?;
        position.set_side(match fields.next().unwrap_or("w") {
            "w" => Color::White,
            "b" => Color::Black,
            other => return Err(format!("side to move is {other:?}, not w or b")),
        });
        let rights = fields.next().unwrap_or("-");
        if R::CASTLING {
            position.read_castling(rights)?;
        }
        let en_passant = match fields.next().unwrap_or("-") {
            "-" => None,
            name => Some(Square::parse(name).ok_or_else(|| format!("{name:?} is no square"))?),
        };
        position.set_en_passant(en_passant.filter(|square| position.is_behind_a_step(*square)));
        let mut number = |usual: u16| match fields.next() {
            None => Ok(usual),
            Some(text) => text
                .parse::<u16>()
                .map_err(|_| format!("{text:?} is no number of moves")),
        };
        let (halfmoves, moves) = (number(0)?, number(1)?);
        position.set_clocks(halfmoves, moves.max(1));
        position.check::<R>()?;
        Ok(position)
    }

    fn read_board<R: Rules>(&mut self, text: &str) -> Result<(), String> {
        let (board, hands) = match text.split_once('[') {
            Some((board, hands)) => (board, hands.trim_end_matches(']')),
            None if text.matches('/').count() == 8 => text.rsplit_once('/').unwrap_or((text, "")),
            None => (text, ""),
        };
        let ranks: Vec<&str> = board.split('/').collect();
        if ranks.len() != 8 {
            return Err(format!("the board has {} ranks, not 8", ranks.len()));
        }
        for (row, pieces) in ranks.into_iter().enumerate() {
            let mut file = 0;
            let mut letters = pieces.chars().peekable();
            while let Some(letter) = letters.next() {
                if let Some(empty @ 1..=8) = letter.to_digit(10) {
                    file += empty as usize;
                    continue;
                }
                let piece = Piece::from_letter(letter)
                    .ok_or_else(|| format!("{letter:?} is not a piece"))?;
                let promoted = letters.next_if_eq(&'~').is_some();
                if file < 8 {
                    self.put(piece, Square::at(file, 7 - row), promoted && R::DROPS);
                }
                file += 1;
            }
            if file != 8 {
                return Err(format!("rank {pieces:?} does not hold 8 squares"));
            }
        }
        if R::DROPS {
            for letter in hands.chars().filter(|letter| *letter != '-') {
                let piece = Piece::from_letter(letter)
                    .filter(|piece| piece.kind() != Kind::King)
                    .ok_or_else(|| format!("{letter:?} cannot be in a hand"))?;
                let count = self.hand(piece.color(), piece.kind()) + 1;
                if count > 16 {
                    return Err("a hand holds more than 16 pieces of a kind".to_owned());
                }
                self.set_hand(piece.color(), piece.kind(), count);
            }
        }
        Ok(())
    }

    fn read_castling(&mut self, letters: &str) -> Result<(), String> {
        for letter in letters.chars().filter(|letter| *letter != '-') {
            let color = if letter.is_ascii_uppercase() {
                Color::White
            } else {
                Color::Black
            };
            let home = color.index() * 7;
            let Some(king) = self.king(color).filter(|king| king.rank() == home) else {
                continue;
            };
            let rooks = self.pieces(color, Kind::Rook) & (0xFF << (home * 8));
            let rook = match letter.to_ascii_lowercase() {
                // The outermost rook on that side.
                'k' => Squares(rooks).filter(|rook| *rook > king).last(),
                'q' => Squares(rooks).find(|rook| *rook < king),
                file @ 'a'..='h' => {
                    let square = Square::at(usize::from(file as u8 - b'a'), home);
                    (rooks & square.bit() != 0).then_some(square)
                }
                _ => return Err(format!("{letter:?} is not a castling right")),
            };
            if let Some(rook) = rook {
                self.grant_right(rook);
            }
        }
        Ok(())
    }

    /// Whether a pawn of the side that has just moved can have passed over this square.
    fn is_behind_a_step(&self, square: Square) -> bool {
        let (rank, pawn, home) = match self.side() {
            Color::White => (5, 4, 6),
            Color::Black => (2, 3, 1),
        };
        let at = |rank| self.piece_on(Square::at(square.file(), rank));
        square.rank() == rank
            && at(rank).is_none()
            && at(home).is_none()
            && at(pawn) == Some(Piece::new(!self.side(), Kind::Pawn))
    }

    /// Refuses positions that no game can reach and no search can handle.
    fn check<R: Rules>(&self) -> Result<(), String> {
        let kings = |color| self.pieces(color, Kind::King).count_ones();
        let wanted = match R::VARIANT {
            Variant::Antichess => None,
            Variant::Horde => Some([0, 1]),
            // One of them may have been blown up.
            Variant::Atomic => {
                let (white, black) = (kings(Color::White), kings(Color::Black));
                (white > 1 || black > 1 || white + black == 0).then_some([1, 1])
            }
            _ => Some([1, 1]),
        };
        if let Some(wanted) = wanted
            && Color::ALL.map(kings) != wanted
        {
            return Err(match wanted {
                [0, 1] => "White has no king in this variant, and Black has one".to_owned(),
                _ => "each side needs exactly one king".to_owned(),
            });
        }
        let first = if R::VARIANT == Variant::Horde {
            0
        } else {
            0xFF
        };
        let pawns = self.pieces(Color::White, Kind::Pawn) & (first | 0xFF << 56)
            | self.pieces(Color::Black, Kind::Pawn) & (0xFF | 0xFF << 56);
        if pawns != 0 {
            return Err("a pawn stands on the first or last rank".to_owned());
        }
        let exploded = R::EXPLOSIONS && self.king(self.side()).is_none();
        if R::ROYAL && !exploded && self.king_in_danger::<R>(!self.side()) {
            return Err("the side to move could capture the king".to_owned());
        }
        Ok(())
    }

    pub fn to_fen<R: Rules>(&self) -> String {
        let mut fen = String::new();
        for rank in (0..8).rev() {
            let mut empty = 0;
            for square in (0..8).map(|file| Square::at(file, rank)) {
                let Some(piece) = self.piece_on(square) else {
                    empty += 1;
                    continue;
                };
                if empty > 0 {
                    let _ = write!(fen, "{empty}");
                    empty = 0;
                }
                fen.push(piece.letter());
                if self.is_promoted(square) {
                    fen.push('~');
                }
            }
            if empty > 0 {
                let _ = write!(fen, "{empty}");
            }
            if rank > 0 {
                fen.push('/');
            }
        }
        if R::DROPS {
            fen.push('[');
            for color in Color::ALL {
                for kind in HOLDINGS {
                    let letter = Piece::new(color, kind).letter();
                    fen.extend((0..self.hand(color, kind)).map(|_| letter));
                }
            }
            fen.push(']');
        }
        fen += [" w ", " b "][self.side().index()];
        self.write_castling(&mut fen);
        match self.en_passant() {
            Some(square) => _ = write!(fen, " {square}"),
            None => fen += " -",
        }
        if R::COUNTS_CHECKS {
            let left = Color::ALL.map(|color| 3 - self.checks(color).min(3));
            let _ = write!(fen, " {}+{}", left[0], left[1]);
        }
        let _ = write!(fen, " {} {}", self.halfmoves(), self.number());
        fen
    }

    fn write_castling(&self, fen: &mut String) {
        let before = fen.len();
        for color in Color::ALL {
            let Some(king) = self.king(color) else {
                continue;
            };
            let mut rooks = self.castling_rooks(color).collect::<Vec<_>>();
            rooks.reverse();
            for rook in rooks {
                let usual = king.file() == 4 && matches!(rook.file(), 0 | 7);
                let letter = match (usual, rook > king) {
                    (true, true) => 'K',
                    (true, false) => 'Q',
                    (false, _) => (b'A' + rook.file() as u8) as char,
                };
                fen.push(if color == Color::White {
                    letter
                } else {
                    letter.to_ascii_lowercase()
                });
            }
        }
        if fen.len() == before {
            fen.push('-');
        }
    }
}
