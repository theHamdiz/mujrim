use std::fmt::Write;

use crate::position::{Position, right};
use crate::types::{Color, Kind, Piece, Square, Squares};

pub const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

impl Position {
    /// Reads a FEN, with standard, X-FEN or Shredder castling letters. Refuses
    /// positions that no search could handle.
    pub fn from_fen(fen: &str) -> Result<Self, String> {
        let mut fields = fen.split_whitespace();
        let board = fields.next().ok_or("the FEN is empty")?;
        let side = match fields.next().unwrap_or("w") {
            "w" => Color::White,
            "b" => Color::Black,
            other => return Err(format!("side to move is {other:?}, not w or b")),
        };
        let mut position = Self::empty();
        position.read_board(board)?;
        position.read_castling(fields.next().unwrap_or("-"))?;
        let en_passant = match fields.next().unwrap_or("-") {
            "-" => None,
            name => {
                let square = Square::parse(name).ok_or_else(|| format!("{name:?} is no square"))?;
                position
                    .is_behind_double_push(square, side)
                    .then_some(square)
            }
        };
        let halfmoves = fields.next().unwrap_or("0");
        let halfmoves = halfmoves
            .parse::<u32>()
            .map_err(|_| format!("halfmove clock is {halfmoves:?}"))?;
        position.finish(side, en_passant, halfmoves.min(255) as u8);

        position.check_waiting_king()?;
        Ok(position)
    }

    pub(crate) fn check_waiting_king(&self) -> Result<(), String> {
        let (us, king) = (self.side(), self.king(!self.side()));
        if self.attackers(king, self.occupied()) & self.color(us) != 0 {
            return Err("the side to move could capture the king".to_owned());
        }
        Ok(())
    }

    fn read_board(&mut self, board: &str) -> Result<(), String> {
        let ranks: Vec<&str> = board.split('/').collect();
        if ranks.len() != 8 {
            return Err(format!("the board has {} ranks, not 8", ranks.len()));
        }
        for (row, pieces) in ranks.into_iter().enumerate() {
            let mut file = 0;
            for letter in pieces.chars() {
                if let Some(empty @ 1..=8) = letter.to_digit(10) {
                    file += empty as usize;
                    continue;
                }
                let piece = Piece::from_letter(letter)
                    .ok_or_else(|| format!("{letter:?} is not a piece"))?;
                if file < 8 {
                    self.place(piece, Square::at(file, 7 - row), &mut ());
                }
                file += 1;
            }
            if file != 8 {
                return Err(format!("rank {pieces:?} does not hold 8 squares"));
            }
        }
        self.check_pieces()
    }

    /// Refuses piece placements no game can reach and no search can handle.
    pub(crate) fn check_pieces(&self) -> Result<(), String> {
        for color in Color::ALL {
            if self.pieces(color, Kind::King).count_ones() != 1 {
                return Err("each side needs exactly one king".to_owned());
            }
            if self.color(color).count_ones() > 16 {
                return Err("a side has more than 16 pieces".to_owned());
            }
        }
        if self.kind(Kind::Pawn) & (0xFF | 0xFF << 56) != 0 {
            return Err("a pawn stands on the first or last rank".to_owned());
        }
        Ok(())
    }

    fn read_castling(&mut self, letters: &str) -> Result<(), String> {
        if letters == "-" {
            return Ok(());
        }
        for letter in letters.chars() {
            let color = if letter.is_ascii_uppercase() {
                Color::White
            } else {
                Color::Black
            };
            let king = self.king(color);
            let home = color.index() * 7;
            let rooks = self.pieces(color, Kind::Rook) & (0xFF << (home * 8));
            let wanted = match letter.to_ascii_lowercase() {
                // The outermost rook on that side.
                'k' => Squares(rooks).filter(|rook| rook > &king).last(),
                'q' => Squares(rooks).find(|rook| rook < &king),
                file @ 'a'..='h' => {
                    let square = Square::at(usize::from(file as u8 - b'a'), home);
                    (rooks & square.bit() != 0).then_some(square)
                }
                _ => return Err(format!("{letter:?} is not a castling right")),
            };
            // Drop rights that the placed pieces contradict.
            if let Some(rook) = wanted.filter(|_| king.rank() == home) {
                self.grant_right(right(color, rook > king), rook);
            }
        }
        Ok(())
    }

    pub(crate) fn is_behind_double_push(&self, square: Square, side: Color) -> bool {
        let (rank, pawn_rank, start_rank) = match side {
            Color::White => (5, 4, 6),
            Color::Black => (2, 3, 1),
        };
        square.rank() == rank
            && self.piece_on(square).is_none()
            && self
                .piece_on(Square::at(square.file(), start_rank))
                .is_none()
            && self.piece_on(Square::at(square.file(), pawn_rank))
                == Some(Piece::new(!side, Kind::Pawn))
    }

    /// Writes a FEN. The move number is not tracked and is always 1.
    pub fn to_fen(&self) -> String {
        let mut fen = String::new();
        for rank in (0..8).rev() {
            let mut empty = 0;
            for file in 0..8 {
                let Some(piece) = self.piece_on(Square::at(file, rank)) else {
                    empty += 1;
                    continue;
                };
                if empty > 0 {
                    let _ = write!(fen, "{empty}");
                    empty = 0;
                }
                fen.push(piece.letter());
            }
            if empty > 0 {
                let _ = write!(fen, "{empty}");
            }
            if rank > 0 {
                fen.push('/');
            }
        }
        fen += if self.side() == Color::White {
            " w "
        } else {
            " b "
        };
        let before = fen.len();
        for (index, standard) in ['K', 'Q', 'k', 'q'].into_iter().enumerate() {
            if !self.has_right(index) {
                continue;
            }
            let rook = self.rooks[index];
            let usual = [7, 0, 63, 56][index] == rook.index()
                && self.king(Color::ALL[index / 2]).file() == 4;
            let shredder = (b'A' + rook.file() as u8) as char;
            fen.push(match (usual, index < 2) {
                (true, _) => standard,
                (false, true) => shredder,
                (false, false) => shredder.to_ascii_lowercase(),
            });
        }
        if fen.len() == before {
            fen.push('-');
        }
        match self.en_passant() {
            Some(square) => _ = write!(fen, " {square}"),
            None => fen += " -",
        }
        let _ = write!(fen, " {} 1", self.halfmoves());
        fen
    }
}
