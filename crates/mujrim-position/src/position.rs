use crate::attacks::{between, bishop, king, knight, line, pawn, pawns, rook};
use crate::keys;
use crate::moves::Move;
use crate::types::{Color, Kind, Piece, Square, Squares};

/// Sees each piece placed or lifted while a move is played.
///
/// `board` is the position at that moment: without the piece while it is being
/// placed, and with it while it is being lifted.
pub trait Observer {
    fn place(&mut self, board: &Position, piece: Piece, square: Square);
    fn lift(&mut self, board: &Position, piece: Piece, square: Square);
}

impl Observer for () {
    #[inline(always)]
    fn place(&mut self, _: &Position, _: Piece, _: Square) {}
    #[inline(always)]
    fn lift(&mut self, _: &Position, _: Piece, _: Square) {}
}

/// Castling rights as bits: white king side, white queen side, then black's.
pub(crate) const fn right(color: Color, king_side: bool) -> usize {
    color.index() * 2 + if king_side { 0 } else { 1 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(64))]
pub struct Position {
    board: [Option<Piece>; 64],
    kinds: [u64; 6],
    colors: [u64; 2],
    key: u64,
    pawn_key: u64,
    non_pawn_keys: [u64; 2],
    /// Squares the opponent attacks with its pawns, then also with its minor
    /// pieces, then also rooks, then everything. Our king does not block.
    threats: [u64; 4],
    checkers: u64,
    pinned: u64,
    pub(crate) rooks: [Square; 4],
    en_passant: Option<Square>,
    rights: u8,
    halfmoves: u8,
    side: Color,
}

impl Position {
    pub(crate) fn empty() -> Self {
        Self {
            board: [None; 64],
            kinds: [0; 6],
            colors: [0; 2],
            key: 0,
            pawn_key: 0,
            non_pawn_keys: [0; 2],
            threats: [0; 4],
            checkers: 0,
            pinned: 0,
            rooks: [7, 0, 63, 56].map(Square::new),
            en_passant: None,
            rights: 0,
            halfmoves: 0,
            side: Color::White,
        }
    }

    pub fn side(&self) -> Color {
        self.side
    }

    pub fn piece_on(&self, square: Square) -> Option<Piece> {
        self.board[square.index()]
    }

    /// The pieces from square to square.
    #[cfg(rays)]
    pub(crate) fn board(&self) -> &[Option<Piece>; 64] {
        &self.board
    }

    pub fn kind(&self, kind: Kind) -> u64 {
        self.kinds[kind.index()]
    }

    pub fn color(&self, color: Color) -> u64 {
        self.colors[color.index()]
    }

    pub fn pieces(&self, color: Color, kind: Kind) -> u64 {
        self.color(color) & self.kind(kind)
    }

    pub fn occupied(&self) -> u64 {
        self.colors[0] | self.colors[1]
    }

    pub fn king(&self, color: Color) -> Square {
        Square::new(self.pieces(color, Kind::King).trailing_zeros() as usize)
    }

    /// Identifies pieces, side to move, castling rights and en passant.
    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn pawn_key(&self) -> u64 {
        self.pawn_key
    }

    pub fn non_pawn_key(&self, color: Color) -> u64 {
        self.non_pawn_keys[color.index()]
    }

    /// Pieces giving check to the side to move.
    pub fn checkers(&self) -> u64 {
        self.checkers
    }

    pub fn in_check(&self) -> bool {
        self.checkers != 0
    }

    /// Pieces of the side to move that may only move along a line with its king.
    pub fn pinned(&self) -> u64 {
        self.pinned
    }

    /// Every square the opponent attacks.
    pub fn threats(&self) -> u64 {
        self.threats[3]
    }

    /// Squares the opponent attacks with something worth less than `kind`.
    pub fn threats_below(&self, kind: Kind) -> u64 {
        match kind {
            Kind::Pawn => 0,
            Kind::Knight | Kind::Bishop => self.threats[0],
            Kind::Rook => self.threats[1],
            Kind::Queen => self.threats[2],
            Kind::King => self.threats[3],
        }
    }

    pub fn halfmoves(&self) -> usize {
        usize::from(self.halfmoves)
    }

    /// Where a pawn that just moved two squares can be taken, if one can reach it.
    pub fn en_passant(&self) -> Option<Square> {
        self.en_passant
    }

    /// Whether either side may still castle.
    pub fn can_castle(&self) -> bool {
        self.rights != 0
    }

    pub(crate) fn has_right(&self, right: usize) -> bool {
        self.rights >> right & 1 != 0
    }

    pub(crate) fn grant_right(&mut self, right: usize, rook: Square) {
        self.rights |= 1 << right;
        self.rooks[right & 3] = rook;
    }

    pub fn has_pieces_besides_pawns(&self, color: Color) -> bool {
        self.color(color) & !(self.kind(Kind::Pawn) | self.kind(Kind::King)) != 0
    }

    /// Neither side can ever give mate, whatever the moves.
    pub fn is_dead_draw(&self) -> bool {
        if self.kind(Kind::Pawn) | self.kind(Kind::Rook) | self.kind(Kind::Queen) != 0 {
            return false;
        }
        const LIGHT: u64 = 0x55AA_55AA_55AA_55AA;
        let (knights, bishops) = (self.kind(Kind::Knight), self.kind(Kind::Bishop));
        (knights | bishops).count_ones() <= 1
            || knights == 0 && (bishops & LIGHT == 0 || bishops & !LIGHT == 0)
    }

    /// Squares whose contents differ between two positions.
    #[inline]
    pub fn changed(&self, other: &Self) -> u64 {
        let kinds = self.kinds.iter().zip(&other.kinds);
        let colors = self.colors.iter().zip(&other.colors);
        kinds.chain(colors).fold(0, |all, (a, b)| all | (a ^ b))
    }

    /// Squares attacked by the piece on `square`, wherever its own pieces are.
    #[inline]
    pub fn attacks_from(&self, square: Square) -> u64 {
        let occupied = self.occupied();
        let Some(piece) = self.piece_on(square) else {
            return 0;
        };
        match piece.kind() {
            Kind::Pawn => pawn(piece.color(), square),
            Kind::Knight => knight(square),
            Kind::Bishop => bishop(square, occupied),
            Kind::Rook => rook(square, occupied),
            Kind::Queen => bishop(square, occupied) | rook(square, occupied),
            Kind::King => king(square),
        }
    }

    /// Pieces of both colours attacking a square, given the occupied squares.
    pub fn attackers(&self, square: Square, occupied: u64) -> u64 {
        let queens = self.kind(Kind::Queen);
        pawn(Color::Black, square) & self.pieces(Color::White, Kind::Pawn)
            | pawn(Color::White, square) & self.pieces(Color::Black, Kind::Pawn)
            | knight(square) & self.kind(Kind::Knight)
            | king(square) & self.kind(Kind::King)
            | bishop(square, occupied) & (self.kind(Kind::Bishop) | queens)
            | rook(square, occupied) & (self.kind(Kind::Rook) | queens)
    }

    /// The captured piece, if any.
    pub fn captured(&self, mv: Move) -> Option<Kind> {
        if mv.is_en_passant() {
            return Some(Kind::Pawn);
        }
        if !mv.is_capture() {
            return None;
        }
        self.piece_on(mv.to()).map(Piece::kind)
    }

    /// Whether the exchange that starts with `mv` on its destination square gains
    /// at least `threshold`, when both sides always recapture with their cheapest
    /// piece and may stop at any time.
    pub fn exchange_gains(&self, mv: Move, threshold: i32, values: &[i32; 6]) -> bool {
        if mv.is_castling() {
            return threshold <= 0;
        }
        let Some(mover) = self.piece_on(mv.from()) else {
            return false;
        };
        let pawn = values[Kind::Pawn.index()];
        let mut standing = mover.kind();
        // What we keep if the opponent does not recapture.
        let mut margin = self.captured(mv).map_or(0, |kind| values[kind.index()]) - threshold;
        if let Some(promoted) = mv.promotion() {
            margin += values[promoted.index()] - pawn;
            standing = promoted;
        }
        if margin < 0 {
            return false;
        }

        let to = mv.to();
        let mut occupied = self.occupied() & !mv.from().bit() | to.bit();
        if mv.is_en_passant() {
            occupied ^= Square::new(to.index() ^ 8).bit();
        }
        let queens = self.kind(Kind::Queen);
        let diagonal = self.kind(Kind::Bishop) | queens;
        let straight = self.kind(Kind::Rook) | queens;
        let mut attackers = self.attackers(to, occupied);
        let mut side = !mover.color();
        // `margin` is the lead of the side that moved last. The other side
        // recaptures only while that takes the lead away.
        loop {
            let lead_after_loss = margin - values[standing.index()];
            if lead_after_loss >= 0 {
                return side != mover.color();
            }
            attackers &= occupied;
            let ours = attackers & self.color(side);
            let Some(kind) = Kind::ALL
                .into_iter()
                .find(|kind| ours & self.kind(*kind) != 0)
            else {
                return side != mover.color();
            };
            if kind == Kind::King && attackers & self.color(!side) != 0 {
                return side != mover.color();
            }
            occupied ^= (ours & self.kind(kind)).isolate_lowest_one();
            if matches!(kind, Kind::Pawn | Kind::Bishop | Kind::Queen) {
                attackers |= bishop(to, occupied) & diagonal;
            }
            if matches!(kind, Kind::Rook | Kind::Queen) {
                attackers |= rook(to, occupied) & straight;
            }
            margin = -lead_after_loss - 1;
            standing = kind;
            side = !side;
        }
    }

    #[inline]
    fn toggle(&mut self, piece: Piece, square: Square) {
        let bit = square.bit();
        self.kinds[piece.kind().index()] ^= bit;
        self.colors[piece.color().index()] ^= bit;
        let key = keys::piece(piece, square);
        self.key ^= key;
        if piece.kind() == Kind::Pawn {
            self.pawn_key ^= key;
        } else {
            self.non_pawn_keys[piece.color().index()] ^= key;
        }
    }

    #[inline]
    pub(crate) fn place<O: Observer>(&mut self, piece: Piece, square: Square, observer: &mut O) {
        observer.place(self, piece, square);
        self.board[square.index()] = Some(piece);
        self.toggle(piece, square);
    }

    #[inline]
    fn lift<O: Observer>(&mut self, piece: Piece, square: Square, observer: &mut O) {
        observer.lift(self, piece, square);
        self.board[square.index()] = None;
        self.toggle(piece, square);
    }

    /// Completes the key and the derived squares of a position built by hand.
    pub(crate) fn finish(&mut self, side: Color, en_passant: Option<Square>, halfmoves: u8) {
        self.side = side;
        self.halfmoves = halfmoves;
        self.en_passant = en_passant.filter(|&square| self.can_take_en_passant(square, side));
        self.key ^=
            keys::castling(self.rights) ^ keys::en_passant(self.en_passant) ^ keys::side(side);
        self.refresh();
    }

    /// Whether a pawn of `side` stands ready to capture on `square`.
    fn can_take_en_passant(&self, square: Square, side: Color) -> bool {
        pawn(!side, square) & self.pieces(side, Kind::Pawn) != 0
    }

    /// Plays a legal move and returns the position after it.
    #[inline]
    pub fn play<O: Observer>(&self, mv: Move, observer: &mut O) -> Self {
        let mut next = *self;
        let us = self.side;
        let (from, to) = (mv.from(), mv.to());
        let Some(piece) = self.piece_on(from) else {
            debug_assert!(false, "{mv:?} moves nothing");
            return next;
        };
        next.key ^= keys::en_passant(self.en_passant) ^ keys::side(Color::Black);
        next.en_passant = None;
        next.halfmoves = self.halfmoves.saturating_add(1);

        if mv.is_castling() {
            let own_rook = Piece::new(us, Kind::Rook);
            let king_to = mv.king_destination();
            let rook_file = if king_to.file() == 6 { 5 } else { 3 };
            next.lift(piece, from, observer);
            next.lift(own_rook, to, observer);
            next.place(piece, king_to, observer);
            next.place(own_rook, Square::at(rook_file, from.rank()), observer);
        } else {
            if mv.is_capture() {
                let square = if mv.is_en_passant() {
                    Square::new(to.index() ^ 8)
                } else {
                    to
                };
                if let Some(captured) = self.piece_on(square) {
                    next.lift(captured, square, observer);
                }
                next.halfmoves = 0;
            }
            next.lift(piece, from, observer);
            let landed = mv.promotion().map_or(piece, |kind| Piece::new(us, kind));
            next.place(landed, to, observer);
            if piece.kind() == Kind::Pawn {
                next.halfmoves = 0;
                let passed = Square::new(to.index() ^ 8);
                if mv.flag() == Move::DOUBLE_PUSH && self.can_take_en_passant(passed, !us) {
                    next.en_passant = Some(passed);
                    next.key ^= keys::en_passant(next.en_passant);
                }
            }
        }

        if self.rights != 0 {
            next.rights = self.rights_after(piece, from, to);
            next.key ^= keys::castling(self.rights) ^ keys::castling(next.rights);
        }
        next.side = !us;
        next.refresh();
        next
    }

    fn rights_after(&self, piece: Piece, from: Square, to: Square) -> u8 {
        let mut rights = self.rights;
        if piece.kind() == Kind::King {
            rights &= !(0b11 << (piece.color().index() * 2));
        }
        for (right, &rook) in self.rooks.iter().enumerate() {
            if rook == from || rook == to {
                rights &= !(1 << right);
            }
        }
        rights
    }

    /// Passes the turn. Not allowed in check.
    pub fn pass(&self) -> Self {
        let mut next = *self;
        next.key ^= keys::en_passant(self.en_passant) ^ keys::side(Color::Black);
        next.en_passant = None;
        next.halfmoves = self.halfmoves.saturating_add(1);
        next.side = !self.side;
        next.refresh();
        next
    }

    /// Recomputes checks, pins and threats for the side to move.
    #[inline]
    fn refresh(&mut self) {
        let (us, them) = (self.side, !self.side);
        let king_square = self.king(us);
        let theirs = self.color(them);
        let queens = theirs & self.kind(Kind::Queen);
        let bishops = theirs & self.kind(Kind::Bishop);
        let rooks = theirs & self.kind(Kind::Rook);
        // A king cannot hide behind itself.
        let occupied = self.occupied() ^ king_square.bit();

        let mut threats = pawns(them, theirs & self.kind(Kind::Pawn));
        self.threats[0] = threats;
        for square in Squares(theirs & self.kind(Kind::Knight)) {
            threats |= knight(square);
        }
        for square in Squares(bishops) {
            threats |= bishop(square, occupied);
        }
        self.threats[1] = threats;
        for square in Squares(rooks) {
            threats |= rook(square, occupied);
        }
        self.threats[2] = threats;
        for square in Squares(queens) {
            threats |= bishop(square, occupied) | rook(square, occupied);
        }
        threats |= king(self.king(them));
        self.threats[3] = threats;

        self.pinned = 0;
        self.checkers = if threats & king_square.bit() == 0 {
            0
        } else {
            pawn(us, king_square) & theirs & self.kind(Kind::Pawn)
                | knight(king_square) & theirs & self.kind(Kind::Knight)
        };
        // Sliders that would reach the king if our own pieces were gone.
        let snipers = bishop(king_square, theirs) & (bishops | queens)
            | rook(king_square, theirs) & (rooks | queens);
        for sniper in Squares(snipers) {
            let blockers = between(king_square, sniper) & self.color(us);
            if blockers == 0 {
                self.checkers |= sniper.bit();
            } else if blockers & (blockers - 1) == 0 {
                self.pinned |= blockers;
            }
        }
    }

    /// Whether a piece on `from` may go to `to` without uncovering its king.
    #[inline]
    pub(crate) fn respects_pin(&self, from: Square, to: Square) -> bool {
        self.pinned & from.bit() == 0 || line(self.king(self.side), from) & to.bit() != 0
    }
}
