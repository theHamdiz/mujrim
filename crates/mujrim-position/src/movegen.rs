use crate::attacks::{between, bishop, king, knight, line, pawn, rook};
use crate::moves::{Move, MoveList};
use crate::position::{Position, right};
use crate::types::{Color, Kind, Square, Squares};

/// Captures and queen promotions.
pub const NOISY: u8 = 1;
/// Everything else.
pub const QUIET: u8 = 2;
pub const ALL: u8 = NOISY | QUIET;

const RANK_3: u64 = 0xFF << 16;
const RANK_6: u64 = 0xFF << 40;
const LAST_RANKS: u64 = 0xFF | 0xFF << 56;
const FILE_A: u64 = 0x0101_0101_0101_0101;
const FILE_H: u64 = FILE_A << 7;

/// Moves a set of squares towards the opponent.
const fn forward(color: Color, squares: u64) -> u64 {
    match color {
        Color::White => squares << 8,
        Color::Black => squares >> 8,
    }
}

impl Position {
    /// Adds the legal moves of the chosen kinds to `list`.
    #[inline]
    pub fn generate<const KINDS: u8>(&self, list: &mut MoveList) {
        let us = self.side();
        let own = self.color(us);
        let enemy = self.color(!us);
        let empty = !self.occupied();
        let king_square = self.king(us);

        self.add::<KINDS>(list, king_square, king(king_square) & !self.threats());
        let checkers = self.checkers();
        if checkers & checkers.wrapping_sub(1) != 0 {
            return;
        }
        // In check, a piece must capture the checker or block it.
        let mut targets = !0;
        if checkers != 0 {
            let checker = Square::new(checkers.trailing_zeros() as usize);
            targets = checkers | between(king_square, checker);
        } else if KINDS & QUIET != 0 {
            for king_side in [true, false] {
                if let Some(mv) = self.castling_move(king_side) {
                    list.push(mv);
                }
            }
        }

        let pinned = self.pinned();
        self.add_pawns::<KINDS>(
            list,
            own & self.kind(Kind::Pawn),
            targets & enemy,
            targets & empty,
        );
        for from in Squares(own & self.kind(Kind::Knight) & !pinned) {
            self.add::<KINDS>(list, from, knight(from) & targets);
        }
        let occupied = !empty;
        let queens = self.kind(Kind::Queen);
        for from in Squares(own & (self.kind(Kind::Bishop) | queens)) {
            let reach = bishop(from, occupied) & targets & self.pin_line(from);
            self.add::<KINDS>(list, from, reach);
        }
        for from in Squares(own & (self.kind(Kind::Rook) | queens)) {
            let reach = rook(from, occupied) & targets & self.pin_line(from);
            self.add::<KINDS>(list, from, reach);
        }
    }

    pub fn legal_moves(&self) -> MoveList {
        let mut list = MoveList::new();
        self.generate::<ALL>(&mut list);
        list
    }

    /// Squares a pin leaves open to the piece on `from`.
    #[inline]
    fn pin_line(&self, from: Square) -> u64 {
        if self.pinned() & from.bit() == 0 {
            !0
        } else {
            line(self.king(self.side()), from)
        }
    }

    #[inline]
    fn add<const KINDS: u8>(&self, list: &mut MoveList, from: Square, reach: u64) {
        if KINDS & NOISY != 0 {
            for to in Squares(reach & self.color(!self.side())) {
                list.push(Move::new(from, to, Move::CAPTURE));
            }
        }
        if KINDS & QUIET != 0 {
            for to in Squares(reach & !self.occupied()) {
                list.push(Move::new(from, to, Move::QUIET));
            }
        }
    }

    /// `captures` and `pushes` are the destinations allowed for each.
    #[inline]
    fn add_pawns<const KINDS: u8>(
        &self,
        list: &mut MoveList,
        pawns: u64,
        captures: u64,
        pushes: u64,
    ) {
        let us = self.side();
        // How far a destination lies ahead of its origin.
        let (step, third) = match us {
            Color::White => (8i32, RANK_3),
            Color::Black => (-8, RANK_6),
        };
        let origin =
            |to: Square, distance: i32| Square::new((to.index() as i32 - distance) as usize);

        let single = forward(us, pawns) & !self.occupied();
        for to in Squares(single & pushes & LAST_RANKS) {
            let from = origin(to, step);
            if !self.respects_pin(from, to) {
                continue;
            }
            if KINDS & NOISY != 0 {
                list.push(Move::new(from, to, Move::PROMOTION + 3));
            }
            if KINDS & QUIET != 0 {
                for kind in 0..3 {
                    list.push(Move::new(from, to, Move::PROMOTION + kind));
                }
            }
        }
        if KINDS & QUIET != 0 {
            for to in Squares(single & pushes & !LAST_RANKS) {
                let from = origin(to, step);
                if self.respects_pin(from, to) {
                    list.push(Move::new(from, to, Move::QUIET));
                }
            }
            for to in Squares(forward(us, single & third) & pushes) {
                let from = origin(to, 2 * step);
                if self.respects_pin(from, to) {
                    list.push(Move::new(from, to, Move::DOUBLE_PUSH));
                }
            }
        }
        if KINDS & NOISY != 0 {
            let ahead = forward(us, pawns);
            let sides = [
                ((ahead & !FILE_A) >> 1, step - 1),
                ((ahead & !FILE_H) << 1, step + 1),
            ];
            for (reach, distance) in sides {
                for to in Squares(reach & captures) {
                    let from = origin(to, distance);
                    if !self.respects_pin(from, to) {
                        continue;
                    }
                    if to.bit() & LAST_RANKS == 0 {
                        list.push(Move::new(from, to, Move::CAPTURE));
                    } else {
                        for kind in (0..4).rev() {
                            let flag = Move::PROMOTION + Move::CAPTURE + kind;
                            list.push(Move::new(from, to, flag));
                        }
                    }
                }
            }
            if let Some(to) = self.en_passant() {
                for from in Squares(pawn(!us, to) & pawns) {
                    if self.en_passant_is_safe(from, to) {
                        list.push(Move::new(from, to, Move::EN_PASSANT));
                    }
                }
            }
        }
    }

    /// Two pawns leave the board's lines at once, so look at the king directly.
    pub(crate) fn en_passant_is_safe(&self, from: Square, to: Square) -> bool {
        let us = self.side();
        let captured = Square::new(to.index() ^ 8).bit();
        let occupied = self.occupied() ^ from.bit() ^ captured | to.bit();
        self.attackers(self.king(us), occupied) & self.color(!us) & !captured == 0
    }

    /// The castling move to one side when it is legal.
    fn castling_move(&self, king_side: bool) -> Option<Move> {
        let us = self.side();
        let right = right(us, king_side);
        if !self.has_right(right) || self.in_check() {
            return None;
        }
        let (king_from, rook_from) = (self.king(us), self.rooks[right]);
        let rank = king_from.rank();
        let files = if king_side { (6, 5) } else { (2, 3) };
        let (king_to, rook_to) = (Square::at(files.0, rank), Square::at(files.1, rank));
        let king_path = between(king_from, king_to) | king_to.bit();
        let rook_path = between(rook_from, rook_to) | rook_to.bit();
        let others = self.occupied() & !king_from.bit() & !rook_from.bit();
        let open = (king_path | rook_path) & others == 0;
        // In Chess960 the rook may be what shields the king.
        let safe = king_path & self.threats() == 0 && self.pinned() & rook_from.bit() == 0;
        (open && safe).then(|| Move::new(king_from, rook_from, Move::CASTLE))
    }

    /// Whether `mv` is legal here. Accepts any 16 bits, such as a hash entry.
    pub fn is_legal(&self, mv: Move) -> bool {
        let us = self.side();
        let (from, to) = (mv.from(), mv.to());
        let Some(piece) = self.piece_on(from).filter(|piece| piece.color() == us) else {
            return false;
        };
        if mv.is_castling() {
            return [true, false]
                .into_iter()
                .any(|king_side| self.castling_move(king_side) == Some(mv));
        }
        if mv.is_en_passant() {
            return piece.kind() == Kind::Pawn
                && self.en_passant() == Some(to)
                && pawn(us, from) & to.bit() != 0
                && self.en_passant_is_safe(from, to);
        }

        let captures = self.piece_on(to).is_some_and(|target| target.color() != us);
        if mv.is_capture() != captures || self.color(us) & to.bit() != 0 {
            return false;
        }
        let occupied = self.occupied();
        let flag = mv.flag();
        let promotes = mv.promotion().is_some();
        let reaches = match piece.kind() {
            Kind::Pawn => {
                if promotes != (to.bit() & LAST_RANKS != 0) {
                    return false;
                }
                let step = forward(us, from.bit()) & !occupied;
                if captures {
                    (flag == Move::CAPTURE || promotes) && pawn(us, from) & to.bit() != 0
                } else if flag == Move::DOUBLE_PUSH {
                    let start = if us == Color::White { 1 } else { 6 };
                    from.rank() == start && forward(us, step) & !occupied == to.bit()
                } else {
                    (flag == Move::QUIET || promotes) && step == to.bit()
                }
            }
            _ if flag != Move::QUIET && flag != Move::CAPTURE => false,
            Kind::King => return king(from) & !self.threats() & to.bit() != 0,
            Kind::Knight => knight(from) & to.bit() != 0,
            Kind::Bishop => bishop(from, occupied) & to.bit() != 0,
            Kind::Rook => rook(from, occupied) & to.bit() != 0,
            Kind::Queen => (bishop(from, occupied) | rook(from, occupied)) & to.bit() != 0,
        };
        if !reaches || !self.respects_pin(from, to) {
            return false;
        }
        let checkers = self.checkers();
        if checkers == 0 {
            return true;
        }
        let checker = Square::new(checkers.trailing_zeros() as usize);
        checkers.count_ones() == 1 && (checkers | between(self.king(us), checker)) & to.bit() != 0
    }

    pub fn perft(&self, depth: u32) -> u64 {
        if depth == 0 {
            return 1;
        }
        let moves = self.legal_moves();
        if depth == 1 {
            return moves.len() as u64;
        }
        moves
            .iter()
            .map(|&mv| self.play(mv, &mut ()).perft(depth - 1))
            .sum()
    }

    pub fn parse_move(&self, name: &str) -> Option<Move> {
        // Accept both castling spellings, whichever variant is being played.
        self.legal_moves()
            .iter()
            .copied()
            .find(|mv| mv.to_uci(false) == name)
            .or_else(|| {
                self.legal_moves()
                    .iter()
                    .copied()
                    .find(|mv| mv.to_uci(true) == name)
            })
    }
}
