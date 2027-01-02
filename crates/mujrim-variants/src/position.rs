use position::{Color, Kind, Piece, Square, Squares, bishop, king, knight, pawn, rook};

use crate::moves::Move;
use crate::rules::{Ending, Rules, Verdict};

/// A position of any variant. It is small and copied, so that no move has to be taken back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    kinds: [u64; 6],
    colors: [u64; 2],
    board: [Option<Piece>; 64],
    /// Pieces that were pawns, and are pawns again once they are taken.
    promoted: u64,
    key: u64,
    /// What each side can drop, from pawn to queen.
    hands: [[u8; 5]; 2],
    /// The checks each side has given.
    checks: [u8; 2],
    /// Rooks that can castle.
    rooks: u64,
    en_passant: Option<Square>,
    side: Color,
    halfmoves: u16,
    number: u16,
}

const fn random(seed: u64) -> u64 {
    // SplitMix64, Steele et al. 2014.
    let value = seed.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

/// Random numbers for everything a position consists of.
static KEYS: [u64; 1_200] = {
    let mut keys = [0; 1_200];
    let mut index = 0;
    while index < keys.len() {
        keys[index] = random(index as u64);
        index += 1;
    }
    keys
};
const PROMOTED: usize = 768;
const ROOKS: usize = 832;
const EN_PASSANT: usize = 896;
const HANDS: usize = 960;
const CHECKS: usize = 1_140;
const BLACK: usize = 1_199;

fn hand_key(color: Color, kind: Kind, count: u8) -> u64 {
    // Sixteen pawns and the promoted ones are the most.
    KEYS[HANDS + (color.index() * 5 + kind.index() % 5) * 18 + usize::from(count.min(17))]
}

fn checks_key(color: Color, checks: u8) -> u64 {
    KEYS[CHECKS + color.index() * 4 + usize::from(checks.min(3))]
}

impl Position {
    pub(crate) fn empty() -> Self {
        let mut position = Self {
            kinds: [0; 6],
            colors: [0; 2],
            board: [None; 64],
            promoted: 0,
            key: 0,
            hands: [[0; 5]; 2],
            checks: [0; 2],
            rooks: 0,
            en_passant: None,
            side: Color::White,
            halfmoves: 0,
            number: 1,
        };
        for color in Color::ALL {
            position.key ^= checks_key(color, 0);
            for kind in &Kind::ALL[..5] {
                position.key ^= hand_key(color, *kind, 0);
            }
        }
        position
    }

    pub const fn side(&self) -> Color {
        self.side
    }

    /// The same number for the same position with the same rights, hands and checks.
    pub const fn key(&self) -> u64 {
        self.key
    }

    pub const fn occupied(&self) -> u64 {
        self.colors[0] | self.colors[1]
    }

    pub const fn color(&self, color: Color) -> u64 {
        self.colors[color.index()]
    }

    pub const fn pieces(&self, color: Color, kind: Kind) -> u64 {
        self.colors[color.index()] & self.kinds[kind.index()]
    }

    pub const fn piece_on(&self, square: Square) -> Option<Piece> {
        self.board[square.index()]
    }

    /// The first king of a side, where it has one.
    pub fn king(&self, color: Color) -> Option<Square> {
        Squares(self.pieces(color, Kind::King)).next()
    }

    pub const fn is_promoted(&self, square: Square) -> bool {
        self.promoted & square.bit() != 0
    }

    pub const fn promoted(&self) -> u64 {
        self.promoted
    }

    /// How many pieces of a kind a side can drop.
    pub fn hand(&self, color: Color, kind: Kind) -> u8 {
        self.hands[color.index()]
            .get(kind.index())
            .copied()
            .unwrap_or(0)
    }

    pub const fn checks(&self, color: Color) -> u8 {
        self.checks[color.index()]
    }

    pub const fn en_passant(&self) -> Option<Square> {
        self.en_passant
    }

    pub const fn halfmoves(&self) -> u16 {
        self.halfmoves
    }

    pub const fn number(&self) -> u16 {
        self.number
    }

    /// The rooks a side can still castle with.
    pub fn castling_rooks(&self, color: Color) -> Squares {
        Squares(self.rooks & self.color(color))
    }

    pub(crate) fn put(&mut self, piece: Piece, square: Square, promoted: bool) {
        self.kinds[piece.kind().index()] |= square.bit();
        self.colors[piece.color().index()] |= square.bit();
        self.board[square.index()] = Some(piece);
        self.key ^= KEYS[piece.index() * 64 + square.index()];
        if promoted {
            self.promoted |= square.bit();
            self.key ^= KEYS[PROMOTED + square.index()];
        }
    }

    /// Lifts a piece, and says whether it had been a pawn.
    fn take(&mut self, square: Square) -> Option<(Piece, bool)> {
        let piece = self.board[square.index()].take()?;
        self.kinds[piece.kind().index()] &= !square.bit();
        self.colors[piece.color().index()] &= !square.bit();
        self.key ^= KEYS[piece.index() * 64 + square.index()];
        self.drop_right(square);
        let promoted = self.is_promoted(square);
        if promoted {
            self.promoted &= !square.bit();
            self.key ^= KEYS[PROMOTED + square.index()];
        }
        Some((piece, promoted))
    }

    fn drop_right(&mut self, rook: Square) {
        if self.rooks & rook.bit() != 0 {
            self.rooks &= !rook.bit();
            self.key ^= KEYS[ROOKS + rook.index()];
        }
    }

    pub(crate) fn grant_right(&mut self, rook: Square) {
        if self.rooks & rook.bit() == 0 {
            self.rooks |= rook.bit();
            self.key ^= KEYS[ROOKS + rook.index()];
        }
    }

    pub(crate) fn set_hand(&mut self, color: Color, kind: Kind, count: u8) {
        if let Some(held) = self.hands[color.index()].get_mut(kind.index()) {
            self.key ^= hand_key(color, kind, *held) ^ hand_key(color, kind, count);
            *held = count;
        }
    }

    pub(crate) fn set_checks(&mut self, color: Color, count: u8) {
        self.key ^= checks_key(color, self.checks(color)) ^ checks_key(color, count);
        self.checks[color.index()] = count;
    }

    pub(crate) fn set_side(&mut self, side: Color) {
        if self.side != side {
            self.side = side;
            self.key ^= KEYS[BLACK];
        }
    }

    pub(crate) const fn set_clocks(&mut self, halfmoves: u16, number: u16) {
        self.halfmoves = halfmoves;
        self.number = number;
    }

    /// Sets the square behind a double step if a pawn stands beside it that could take. Without
    /// one the position is the same as any other.
    pub(crate) fn set_en_passant(&mut self, square: Option<Square>) {
        if let Some(before) = self.en_passant.take() {
            self.key ^= KEYS[EN_PASSANT + before.index()];
        }
        let can_take = |square: &Square| {
            let taker = if square.rank() == 2 {
                Color::Black
            } else {
                Color::White
            };
            pawn(!taker, *square) & self.pieces(taker, Kind::Pawn) != 0
        };
        self.en_passant = square.filter(can_take);
        if let Some(now) = self.en_passant {
            self.key ^= KEYS[EN_PASSANT + now.index()];
        }
    }

    /// The pieces of a side that attack a square.
    fn attackers(&self, square: Square, by: Color, occupied: u64) -> u64 {
        let [pawns, knights, bishops, rooks, queens, kings] = self.kinds;
        let straight = rook(square, occupied) & (rooks | queens);
        let slanted = bishop(square, occupied) & (bishops | queens);
        let near = pawn(!by, square) & pawns | knight(square) & knights | king(square) & kings;
        (straight | slanted | near) & self.color(by)
    }

    /// Whether a king of `color` on `square` could be taken.
    pub(crate) fn in_danger_at<R: Rules>(
        &self,
        color: Color,
        square: Square,
        occupied: u64,
    ) -> bool {
        // Nobody blows up their own king.
        let kings_touch = || king(square) & self.pieces(!color, Kind::King) != 0;
        if R::EXPLOSIONS && kings_touch() {
            return false;
        }
        self.attackers(square, !color, occupied) != 0
    }

    pub(crate) fn king_in_danger<R: Rules>(&self, color: Color) -> bool {
        self.king(color)
            .is_some_and(|square| self.in_danger_at::<R>(color, square, self.occupied()))
    }

    /// Whether the side to move is in check.
    pub fn in_check<R: Rules>(&self) -> bool {
        R::ROYAL && self.king_in_danger::<R>(self.side)
    }

    /// The position after a move. Whether it was legal is for the caller to know.
    pub fn play<R: Rules>(&self, mv: Move) -> Self {
        let mut next = *self;
        let (us, to) = (self.side, mv.to());
        next.set_en_passant(None);
        next.halfmoves += 1;
        next.number += us.index() as u16;
        next.set_side(!us);
        if let Some(kind) = mv.drop() {
            next.set_hand(us, kind, self.hand(us, kind).saturating_sub(1));
            next.put(Piece::new(us, kind), to, false);
        } else if let Some(from) = mv.from() {
            if mv.is_castling() {
                next.castle(us, from, to, mv.castled_king());
            } else {
                next.step::<R>(us, from, to, mv);
            }
        }
        if R::COUNTS_CHECKS && next.in_check::<R>() {
            next.set_checks(us, self.checks(us) + 1);
        }
        next
    }

    fn castle(&mut self, us: Color, from: Square, rook: Square, king_to: Square) {
        self.take(from);
        self.take(rook);
        let side = if king_to.file() == 6 { 5 } else { 3 };
        self.put(Piece::new(us, Kind::King), king_to, false);
        self.put(
            Piece::new(us, Kind::Rook),
            Square::at(side, rook.rank()),
            false,
        );
        self.clear_rights(us);
    }

    fn clear_rights(&mut self, color: Color) {
        let home = color.index() * 56;
        Squares(self.rooks & 0xFF << home).for_each(|rook| self.drop_right(rook));
    }

    fn step<R: Rules>(&mut self, us: Color, from: Square, to: Square, mv: Move) {
        let Some((piece, was_promoted)) = self.take(from) else {
            return;
        };
        if mv.is_capture() {
            let victim = if mv.is_en_passant() {
                Square::new(to.index() ^ 8)
            } else {
                to
            };
            let taken = self.take(victim);
            self.halfmoves = 0;
            if R::DROPS
                && let Some((victim, promoted)) = taken
            {
                let kind = if promoted { Kind::Pawn } else { victim.kind() };
                self.set_hand(us, kind, self.hand(us, kind) + 1);
            }
        }
        if R::EXPLOSIONS && mv.is_capture() {
            let near = king(to) & self.occupied() & !self.kinds[Kind::Pawn.index()];
            for square in Squares(near) {
                self.take(square);
            }
            return;
        }
        let promotion = mv.promotion();
        let kind = promotion.unwrap_or(piece.kind());
        let promoted = R::DROPS && (was_promoted || promotion.is_some());
        self.put(Piece::new(us, kind), to, promoted);
        match piece.kind() {
            Kind::King => self.clear_rights(us),
            Kind::Pawn => {
                self.halfmoves = 0;
                // A pawn of the horde that left the first rank cannot be taken this way.
                if mv.is_double_push() && matches!(from.rank(), 1 | 6) {
                    let between = Square::new((from.index() + to.index()) / 2);
                    self.set_en_passant(Some(between));
                }
            }
            _ => {}
        }
    }

    /// Passes the turn, for searches.
    pub fn pass(&self) -> Self {
        let mut next = *self;
        next.set_en_passant(None);
        next.set_side(!self.side);
        next
    }

    /// How the game ended here, if it did. Repetitions are for the caller to see.
    pub fn verdict<R: Rules>(&self) -> Option<Verdict> {
        if let Some(verdict) = R::decided(self) {
            return Some(verdict);
        }
        let us = self.side;
        let stuck = self
            .pseudo_moves::<R>(false)
            .iter()
            .all(|&mv| self.after::<R>(mv).is_none());
        if stuck {
            return Some(if R::MUST_CAPTURE {
                Verdict::won(us, Ending::NoMove)
            } else if self.in_check::<R>() {
                Verdict::won(!us, Ending::Checkmate)
            } else {
                Verdict::drawn(Ending::Stalemate)
            });
        }
        if R::KINGS_DRAW && self.occupied() == self.kinds[Kind::King.index()] {
            return Some(Verdict::drawn(Ending::BareKings));
        }
        (R::FIFTY_MOVES && self.halfmoves >= 100).then_some(Verdict::drawn(Ending::FiftyMoves))
    }

    /// The number of legal games of `depth` moves from here.
    pub fn perft<R: Rules>(&self, depth: u32) -> u64 {
        let moves = self.legal_moves::<R>();
        match depth {
            0 => 1,
            1 => moves.len() as u64,
            _ => moves
                .iter()
                .map(|&mv| self.play::<R>(mv).perft::<R>(depth - 1))
                .sum(),
        }
    }
}
