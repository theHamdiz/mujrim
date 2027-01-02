use std::fmt;

use position::{Color, Kind, List, Square, Squares, bishop, king, knight, pawn, rook};

use crate::position::Position;
use crate::rules::Rules;

/// A move in 16 bits: from, to, and what kind of move it is. Castling is the king moving onto
/// its own rook. A drop has the kind of its piece where others have their first square.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(transparent)]
pub struct Move(u16);

/// With hands full of pieces there are more moves than in chess.
pub type MoveList = List<Move, 512>;

const QUIET: u16 = 0;
const DOUBLE_PUSH: u16 = 1;
const CASTLE: u16 = 2;
/// Promotions to a king, without and with a capture.
const CROWN: u16 = 3;
const CAPTURE: u16 = 4;
const EN_PASSANT: u16 = 5;
const CROWN_CAPTURE: u16 = 6;
const DROP: u16 = 7;
/// Plus the kind from knight to queen, plus 4 for a capture.
const PROMOTION: u16 = 8;

impl Move {
    /// No move; never legal.
    pub const NONE: Self = Self(0);

    const fn new(from: Square, to: Square, flag: u16) -> Self {
        Self(from.index() as u16 | (to.index() as u16) << 6 | flag << 12)
    }

    const fn dropping(kind: Kind, to: Square) -> Self {
        Self(kind.index() as u16 | (to.index() as u16) << 6 | DROP << 12)
    }

    const fn flag(self) -> u16 {
        self.0 >> 12
    }

    pub const fn is_some(self) -> bool {
        self.0 != 0
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Where the piece comes from. None for a drop.
    pub const fn from(self) -> Option<Square> {
        if self.flag() == DROP {
            return None;
        }
        Some(Square::new(self.0 as usize))
    }

    pub const fn to(self) -> Square {
        Square::new(self.0 as usize >> 6)
    }

    /// The piece that is dropped.
    pub const fn drop(self) -> Option<Kind> {
        if self.flag() != DROP {
            return None;
        }
        Some(Kind::ALL[(self.0 as usize & 63) % 6])
    }

    pub const fn is_castling(self) -> bool {
        self.flag() == CASTLE
    }

    pub const fn is_double_push(self) -> bool {
        self.flag() == DOUBLE_PUSH
    }

    pub const fn is_en_passant(self) -> bool {
        self.flag() == EN_PASSANT
    }

    pub const fn is_capture(self) -> bool {
        match self.flag() {
            CAPTURE | EN_PASSANT | CROWN_CAPTURE => true,
            flag => flag >= PROMOTION + 4,
        }
    }

    pub const fn promotion(self) -> Option<Kind> {
        match self.flag() {
            CROWN | CROWN_CAPTURE => Some(Kind::King),
            flag if flag >= PROMOTION => Some(Kind::ALL[1 + (flag & 3) as usize]),
            _ => None,
        }
    }

    /// Where the king lands.
    pub const fn castled_king(self) -> Square {
        let kingside = self.to().index() > self.0 as usize & 63;
        Square::at(if kingside { 6 } else { 2 }, self.to().rank())
    }

    /// UCI notation. Castling is written as king takes rook only in Chess960.
    pub fn to_uci(self, chess960: bool) -> String {
        const LETTERS: [char; 6] = ['p', 'n', 'b', 'r', 'q', 'k'];
        if let Some(kind) = self.drop() {
            let letter = LETTERS[kind.index()].to_ascii_uppercase();
            return format!("{letter}@{}", self.to());
        }
        let Some(from) = self.from().filter(|_| self.is_some()) else {
            return "0000".to_owned();
        };
        let to = if self.is_castling() && !chess960 {
            self.castled_king()
        } else {
            self.to()
        };
        let mut text = format!("{from}{to}");
        text.extend(self.promotion().map(|kind| LETTERS[kind.index()]));
        text
    }
}

impl fmt::Debug for Move {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_uci(true))
    }
}

/// Where pawns may begin with two steps.
const fn home_ranks<R: Rules>(color: Color) -> u64 {
    let horde = matches!(R::VARIANT, crate::Variant::Horde);
    match color {
        // The pawns of the horde stand on the first rank as well.
        Color::White if horde => 0xFFFF,
        Color::White => 0xFF << 8,
        Color::Black => 0xFF << 48,
    }
}

impl Position {
    /// All moves except that some may leave the king in danger. With `noisy`, only captures and
    /// promotions.
    pub fn pseudo_moves<R: Rules>(&self, noisy: bool) -> MoveList {
        let mut moves = MoveList::new();
        self.pawn_moves::<R>(&mut moves, noisy);
        self.piece_moves(&mut moves, noisy);
        if R::MUST_CAPTURE && moves.iter().any(|mv| mv.is_capture()) {
            let mut captures = MoveList::new();
            moves
                .iter()
                .for_each(|&mv| captures.push_if(mv.is_capture(), mv));
            return captures;
        }
        if noisy {
            return moves;
        }
        if R::CASTLING {
            self.castling_moves::<R>(&mut moves);
        }
        if R::DROPS {
            self.drops(&mut moves);
        }
        moves
    }

    /// The legal moves. There are none once the game is decided.
    pub fn legal_moves<R: Rules>(&self) -> MoveList {
        let mut legal = MoveList::new();
        if R::decided(self).is_none() {
            for &mv in self.pseudo_moves::<R>(false).iter() {
                legal.push_if(self.after::<R>(mv).is_some(), mv);
            }
        }
        legal
    }

    /// The position after a move of [`Self::pseudo_moves`], if it is legal.
    #[inline]
    pub fn after<R: Rules>(&self, mv: Move) -> Option<Self> {
        let next = self.play::<R>(mv);
        let us = self.side();
        if R::EXPLOSIONS {
            if next.pieces(us, Kind::King) == 0 {
                return None;
            }
            if next.pieces(!us, Kind::King) == 0 {
                return Some(next);
            }
        }
        if R::ROYAL && next.king_in_danger::<R>(us) {
            return None;
        }
        if !R::MAY_CHECK && next.king_in_danger::<R>(!us) {
            return None;
        }
        Some(next)
    }

    /// Whether Black, to move, can bring the king to the last rank.
    pub(crate) fn can_arrive<R: Rules>(&self) -> bool {
        self.side() == Color::Black
            && self.pseudo_moves::<R>(false).iter().any(|&mv| {
                let king = mv.from().and_then(|from| self.piece_on(from));
                mv.to().rank() == 7
                    && king.is_some_and(|piece| piece.kind() == Kind::King)
                    && self.after::<R>(mv).is_some()
            })
    }

    fn pawn_moves<R: Rules>(&self, moves: &mut MoveList, noisy: bool) {
        let us = self.side();
        let (empty, theirs) = (!self.occupied(), self.color(!us));
        let last = match us {
            Color::White => 7,
            Color::Black => 0,
        };
        let ahead = |square: Square| match us {
            Color::White => Square::new(square.index() + 8),
            Color::Black => Square::new(square.index().wrapping_sub(8)),
        };
        for from in Squares(self.pieces(us, Kind::Pawn)) {
            let mut go = |to: Square, capture: bool| {
                let extra = if capture { 4 } else { 0 };
                if to.rank() == last {
                    for kind in [3, 2, 1, 0] {
                        moves.push(Move::new(from, to, PROMOTION + kind + extra));
                    }
                    if !R::ROYAL {
                        let flag = if capture { CROWN_CAPTURE } else { CROWN };
                        moves.push(Move::new(from, to, flag));
                    }
                } else if capture || !noisy {
                    moves.push(Move::new(from, to, if capture { CAPTURE } else { QUIET }));
                }
            };
            for to in Squares(pawn(us, from) & theirs) {
                go(to, true);
            }
            let one = ahead(from);
            if empty & one.bit() != 0 {
                go(one, false);
                let two = ahead(one);
                let may = from.bit() & home_ranks::<R>(us) != 0 && empty & two.bit() != 0;
                if may && !noisy {
                    moves.push(Move::new(from, two, DOUBLE_PUSH));
                }
            }
            if let Some(to) = self.en_passant()
                && pawn(us, from) & to.bit() != 0
            {
                moves.push(Move::new(from, to, EN_PASSANT));
            }
        }
    }

    fn piece_moves(&self, moves: &mut MoveList, noisy: bool) {
        let us = self.side();
        let (occupied, theirs) = (self.occupied(), self.color(!us));
        let targets = if noisy { theirs } else { !self.color(us) };
        for kind in [
            Kind::Knight,
            Kind::Bishop,
            Kind::Rook,
            Kind::Queen,
            Kind::King,
        ] {
            for from in Squares(self.pieces(us, kind)) {
                let reach = match kind {
                    Kind::Knight => knight(from),
                    Kind::Bishop => bishop(from, occupied),
                    Kind::Rook => rook(from, occupied),
                    Kind::King => king(from),
                    _ => bishop(from, occupied) | rook(from, occupied),
                };
                for to in Squares(reach & targets) {
                    let capture = theirs & to.bit() != 0;
                    moves.push(Move::new(from, to, if capture { CAPTURE } else { QUIET }));
                }
            }
        }
    }

    fn castling_moves<R: Rules>(&self, moves: &mut MoveList) {
        let us = self.side();
        for home in self.castling_rooks(us) {
            let Some(from) = self.king(us) else { return };
            let mv = Move::new(from, home, CASTLE);
            let king_to = mv.castled_king();
            let rook_to = match king_to.file() {
                6 => Square::at(5, home.rank()),
                _ => Square::at(3, home.rank()),
            };
            let others = self.occupied() & !from.bit() & !home.bit();
            let span = |one: Square, other: Square| {
                let (low, high) = (
                    one.index().min(other.index()),
                    one.index().max(other.index()),
                );
                (u64::MAX >> (63 - high)) & (u64::MAX << low)
            };
            let way = span(from, king_to);
            if (way | span(home, rook_to)) & others != 0 {
                continue;
            }
            let safe = |square| !self.in_danger_at::<R>(us, square, self.occupied() & !from.bit());
            if Squares(way).all(safe) {
                moves.push(mv);
            }
        }
    }

    fn drops(&self, moves: &mut MoveList) {
        let empty = !self.occupied();
        for kind in Kind::ALL.into_iter().take(5) {
            if self.hand(self.side(), kind) == 0 {
                continue;
            }
            let inner = !(0xFF | 0xFF << 56);
            let places = if kind == Kind::Pawn {
                empty & inner
            } else {
                empty
            };
            Squares(places).for_each(|to| moves.push(Move::dropping(kind, to)));
        }
    }
}
