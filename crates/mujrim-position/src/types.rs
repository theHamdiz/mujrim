use std::fmt;
use std::ops::Not;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Color {
    White,
    Black,
}

impl Color {
    pub const ALL: [Self; 2] = [Self::White, Self::Black];

    pub const fn index(self) -> usize {
        self as usize
    }
}

impl Not for Color {
    type Output = Self;

    fn not(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
    King,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Pawn,
        Self::Knight,
        Self::Bishop,
        Self::Rook,
        Self::Queen,
        Self::King,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// A coloured piece. `Option<Piece>` takes one byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Piece {
    WhitePawn,
    BlackPawn,
    WhiteKnight,
    BlackKnight,
    WhiteBishop,
    BlackBishop,
    WhiteRook,
    BlackRook,
    WhiteQueen,
    BlackQueen,
    WhiteKing,
    BlackKing,
}

impl Piece {
    pub const ALL: [Self; 12] = [
        Self::WhitePawn,
        Self::BlackPawn,
        Self::WhiteKnight,
        Self::BlackKnight,
        Self::WhiteBishop,
        Self::BlackBishop,
        Self::WhiteRook,
        Self::BlackRook,
        Self::WhiteQueen,
        Self::BlackQueen,
        Self::WhiteKing,
        Self::BlackKing,
    ];
    const LETTERS: &'static [u8; 12] = b"PpNnBbRrQqKk";

    pub const fn new(color: Color, kind: Kind) -> Self {
        Self::ALL[kind as usize * 2 + color as usize]
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn color(self) -> Color {
        Color::ALL[self as usize % 2]
    }

    pub const fn kind(self) -> Kind {
        Kind::ALL[self as usize / 2]
    }

    pub const fn letter(self) -> char {
        Self::LETTERS[self as usize] as char
    }

    pub fn from_letter(letter: char) -> Option<Self> {
        let index = Self::LETTERS
            .iter()
            .position(|&known| char::from(known) == letter)?;
        Some(Self::ALL[index])
    }
}

/// A square, counted from a1 = 0 along the ranks to h8 = 63.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Square(u8);

impl Square {
    /// Uses the low six bits.
    pub const fn new(index: usize) -> Self {
        Self(index as u8 & 63)
    }

    pub const fn at(file: usize, rank: usize) -> Self {
        Self::new((rank & 7) * 8 + (file & 7))
    }

    /// Always below 64, which lets the compiler drop bounds checks.
    pub const fn index(self) -> usize {
        self.0 as usize & 63
    }

    pub const fn file(self) -> usize {
        self.index() % 8
    }

    pub const fn rank(self) -> usize {
        self.index() / 8
    }

    pub const fn bit(self) -> u64 {
        1 << self.index()
    }

    pub const fn flip_rank(self) -> Self {
        Self(self.0 ^ 56)
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.as_bytes() {
            [file @ b'a'..=b'h', rank @ b'1'..=b'8'] => {
                Some(Self::at(usize::from(file - b'a'), usize::from(rank - b'1')))
            }
            _ => None,
        }
    }
}

impl fmt::Display for Square {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let file = (b'a' + self.file() as u8) as char;
        write!(formatter, "{file}{}", self.rank() + 1)
    }
}

impl fmt::Debug for Square {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// The squares of a bitboard, lowest first.
#[derive(Debug, Clone, Copy)]
pub struct Squares(pub u64);

impl Iterator for Squares {
    type Item = Square;

    #[inline]
    fn next(&mut self) -> Option<Square> {
        if self.0 == 0 {
            return None;
        }
        let square = Square::new(self.0.trailing_zeros() as usize);
        self.0 &= self.0 - 1;
        Some(square)
    }
}
