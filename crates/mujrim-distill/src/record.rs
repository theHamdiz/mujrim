//! A scored position in 32 bytes, as it waits in the shuffled buffer.

use position::{Color, List, Piece, Position, Square, Squares};

use crate::binpack::Sample;

/// Bytes of a record in a file.
pub const SIZE: usize = 32;

/// Everything the network and its target depend on. Castling rights and the
/// en passant square are left out, as the network does not see them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Record {
    occupied: u64,
    /// Four bits for every occupied square, lowest square first.
    pieces: [u8; 16],
    /// For the side to move, like the result.
    pub score: i16,
    pub result: i8,
    side: Color,
}

impl Record {
    pub fn new(sample: &Sample) -> Self {
        let position = &sample.position;
        let mut pieces = [0; 16];
        for (index, square) in Squares(position.occupied()).take(32).enumerate() {
            let piece = position
                .piece_on(square)
                .map_or(0, |piece| piece.index() as u8);
            pieces[index / 2] |= piece << (4 * (index % 2));
        }
        Self {
            occupied: position.occupied(),
            pieces,
            score: sample.score,
            result: sample.result,
            side: position.side(),
        }
    }

    /// As it is kept in a file.
    pub fn to_bytes(&self) -> [u8; SIZE] {
        let mut bytes = [0; SIZE];
        bytes[..8].copy_from_slice(&self.occupied.to_le_bytes());
        bytes[8..24].copy_from_slice(&self.pieces);
        bytes[24..26].copy_from_slice(&self.score.to_le_bytes());
        bytes[26] = self.result.to_le_bytes()[0];
        bytes[27] = self.side.index() as u8;
        bytes
    }

    /// Reads what [`Self::to_bytes`] wrote. Nothing comes of bytes that are no position.
    pub fn from_bytes(bytes: &[u8; SIZE]) -> Option<Self> {
        let record = Self {
            occupied: u64::from_le_bytes(bytes[..8].try_into().ok()?),
            pieces: bytes[8..24].try_into().ok()?,
            score: i16::from_le_bytes([bytes[24], bytes[25]]),
            result: i8::from_le_bytes([bytes[26]]),
            side: *Color::ALL.get(usize::from(bytes[27]))?,
        };
        let known = |index: u32| {
            let code = record.pieces[index as usize / 2] >> (4 * (index % 2)) & 15;
            usize::from(code) < Piece::ALL.len()
        };
        let whole = record.piece_count() <= 32 && (0..record.piece_count()).all(known);
        (whole && (-1..=1).contains(&record.result) && record.read().is_ok()).then_some(record)
    }

    /// The same board and side, whatever was said about it.
    pub fn board(&self) -> (u64, [u8; 16], usize) {
        (self.occupied, self.pieces, self.side.index())
    }

    pub fn piece_count(&self) -> u32 {
        self.occupied.count_ones()
    }

    pub fn position(&self) -> Position {
        self.read().expect("a record is made from a valid position")
    }

    fn read(&self) -> Result<Position, String> {
        let mut pieces = List::<(Square, Piece), 32>::new();
        for (index, square) in Squares(self.occupied).enumerate() {
            let code = self.pieces[index / 2] >> (4 * (index % 2)) & 15;
            pieces.push((square, Piece::ALL[usize::from(code)]));
        }
        Position::from_pieces(pieces.iter().copied(), self.side, 0, None, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use position::Move;

    #[test]
    fn a_record_keeps_the_board() {
        for fen in [
            position::STARTPOS,
            "1r3rk1/p2qnpb1/6pp/P1p1p3/3nN3/2QP2P1/R3PPBP/2B2RK1 b - - 0 1",
        ] {
            let position = Position::from_fen(fen).unwrap();
            let sample = Sample {
                position,
                mv: Move::NONE,
                score: -7,
                result: 1,
                ply: 30,
                alone: false,
            };
            let record = Record::new(&sample);
            let board =
                |position: Position| position.to_fen().split(' ').next().unwrap().to_owned();
            assert_eq!(board(record.position()), board(position));
            assert_eq!(record.position().side(), position.side());
            assert_eq!((record.score, record.result), (-7, 1));
            assert_eq!(Record::from_bytes(&record.to_bytes()), Some(record));
        }
        assert_eq!(size_of::<Record>(), SIZE);
    }

    #[test]
    fn bytes_that_are_no_position_give_no_record() {
        for filler in [0, 1, 7, 15, 0x11, 0xff] {
            assert_eq!(Record::from_bytes(&[filler; SIZE]), None, "{filler}");
        }
    }
}
