//! Which pieces stop and start attacking each other when a move is played.

use crate::list::List;
use crate::position::Position;
use crate::types::{Piece, Square, Squares};

/// One piece attacking another, whatever their colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Attack {
    pub attacker: Piece,
    pub from: Square,
    pub target: Piece,
    pub to: Square,
}

/// More attacks than a single move can change.
pub type Attacks = List<Attack, 128>;

/// Replaces the lists by the attacks that only exist in `before` and those that
/// only exist in `after`. The positions must be one move apart.
#[inline]
pub fn attack_changes(before: &Position, after: &Position, gone: &mut Attacks, new: &mut Attacks) {
    gone.clear();
    new.clear();
    let changed = before.changed(after);
    #[cfg(rays)]
    if rays::attack_changes(before, after, changed, gone, new) {
        return;
    }
    by_lookup(before, after, changed, gone, new);
}

/// Only pieces on changed squares, or attacking one, can attack something else
/// than before.
fn by_lookup(
    before: &Position,
    after: &Position,
    changed: u64,
    gone: &mut Attacks,
    new: &mut Attacks,
) {
    let (occupied_before, occupied_after) = (before.occupied(), after.occupied());
    let mut affected = 0;
    for square in Squares(changed) {
        affected |= before.attackers(square, occupied_before);
        affected |= after.attackers(square, occupied_after);
    }
    for from in Squares(affected & !changed) {
        let old = before.attacks_from(from) & occupied_before;
        let now = after.attacks_from(from) & occupied_after;
        list(before, from, old & (!now | changed), gone);
        list(after, from, now & (!old | changed), new);
    }
    for from in Squares(changed) {
        list(
            before,
            from,
            before.attacks_from(from) & occupied_before,
            gone,
        );
        list(after, from, after.attacks_from(from) & occupied_after, new);
    }
}

fn list(position: &Position, from: Square, targets: u64, attacks: &mut Attacks) {
    let Some(attacker) = position.piece_on(from) else {
        return;
    };
    for to in Squares(targets) {
        if let Some(target) = position.piece_on(to) {
            attacks.push(Attack {
                attacker,
                from,
                target,
                to,
            });
        }
    }
}

/// The same with the board laid out around a changed square: eight rays of seven
/// squares, from near to far, each behind one of the knight's jumps.
#[cfg(rays)]
mod rays {
    use std::arch::x86_64::*;

    use super::{Attack, Attacks};
    use crate::position::Position;
    use crate::types::{Color, Kind, Piece, Square, Squares};

    /// First place of every ray, which holds a knight's jump.
    const JUMPS: u64 = 0x0101_0101_0101_0101;
    /// Marks places beyond the edge of the board.
    const OUTSIDE: u8 = 0x80;
    /// Neighbouring rays differ by 45 degrees, so that the one four further on
    /// points the other way.
    const RAYS: [(i32, i32); 8] = [
        (0, 1),
        (1, 1),
        (1, 0),
        (1, -1),
        (0, -1),
        (-1, -1),
        (-1, 0),
        (-1, 1),
    ];
    const KNIGHT: [(i32, i32); 8] = [
        (1, 2),
        (2, 1),
        (2, -1),
        (1, -2),
        (-1, -2),
        (-2, -1),
        (-2, 1),
        (-1, 2),
    ];

    #[repr(align(64))]
    struct Lines<T>(T);

    /// The square at every place around each square.
    static AROUND: Lines<[[u8; 64]; 64]> = {
        let mut table = [[OUTSIDE; 64]; 64];
        let mut center = 0;
        while center < 64 {
            let mut place = 0;
            while place < 64 {
                let distance = place as i32 % 8;
                let (files, ranks) = if distance == 0 {
                    KNIGHT[place / 8]
                } else {
                    let (files, ranks) = RAYS[place / 8];
                    (distance * files, distance * ranks)
                };
                let (file, rank) = (center as i32 % 8 + files, center as i32 / 8 + ranks);
                if file >= 0 && file < 8 && rank >= 0 && rank < 8 {
                    table[center][place] = (rank * 8 + file) as u8;
                }
                place += 1;
            }
            center += 1;
        }
        Lines(table)
    };

    /// Whether a piece in the center attacks a place when nothing is between.
    const fn attacks(piece: Piece, place: usize) -> bool {
        let (ray, distance) = (place / 8, place % 8);
        let diagonal = ray % 2 == 1;
        match piece.kind() {
            Kind::Knight => distance == 0,
            Kind::King => distance == 1,
            Kind::Bishop => distance > 0 && diagonal,
            Kind::Rook => distance > 0 && !diagonal,
            Kind::Queen => distance > 0,
            Kind::Pawn => {
                let up = ray == 1 || ray == 7;
                let ahead = if matches!(piece.color(), Color::White) {
                    up
                } else {
                    diagonal && !up
                };
                distance == 1 && ahead
            }
        }
    }

    /// Places attacked by each piece in the center.
    const FROM_CENTER: [u64; 12] = {
        let mut table = [0; 12];
        let mut piece = 0;
        while piece < 12 {
            let mut place = 0;
            while place < 64 {
                table[piece] |= (attacks(Piece::ALL[piece], place) as u64) << place;
                place += 1;
            }
            piece += 1;
        }
        table
    };

    /// A bit for each way of attacking: both pawns, then the other kinds.
    const fn way(piece: Piece) -> u8 {
        match piece.kind() {
            Kind::Pawn => 1 << piece.color().index(),
            kind => 2 << kind.index(),
        }
    }

    const SLIDERS: u8 = way(Piece::WhiteBishop) | way(Piece::WhiteRook) | way(Piece::WhiteQueen);

    /// The way of every piece, by its number.
    const WAYS: [u8; 16] = {
        let mut table = [0; 16];
        let mut piece = 0;
        while piece < 12 {
            table[piece] = way(Piece::ALL[piece]);
            piece += 1;
        }
        table
    };

    /// The ways that reach the center from every place. A piece reaches the
    /// center where the piece of the other colour reaches from there.
    static TO_CENTER: Lines<[u8; 64]> = {
        let mut table = [0; 64];
        let mut place = 0;
        while place < 64 {
            let mut piece = 0;
            while piece < 12 {
                if attacks(Piece::ALL[piece ^ 1], place) {
                    table[place] |= way(Piece::ALL[piece]);
                }
                piece += 1;
            }
            place += 1;
        }
        Lines(table)
    };

    // The empty square is no piece's number and has no way of attacking.
    const _: () = {
        assert!(size_of::<Option<Piece>>() == 1 && size_of::<Attack>() == 4);
        let none = 12;
        assert!(WAYS[none] == 0);
    };

    /// The pieces that a center can see.
    struct Around {
        center: Square,
        squares: __m512i,
        pieces: __m512i,
        /// Places of the first piece on every ray and of those a jump away.
        seen: u64,
        /// Those of them that attack the center, and those that do it from afar.
        attackers: u64,
        sliders: u64,
    }

    impl Around {
        #[inline(always)]
        fn new(position: &Position, center: Square) -> Self {
            let around = &AROUND.0[center.index()];
            // SAFETY: `rays` is only set for builds with AVX-512 BW and VBMI. All
            // vectors are read from arrays of 64 bytes.
            unsafe {
                let squares = _mm512_loadu_si512(around.as_ptr().cast());
                let board = _mm512_loadu_si512(position.board().as_ptr().cast());
                let inside = _mm512_movepi8_mask(squares);
                let pieces = _mm512_permutexvar_epi8(squares, board);
                let ways = _mm512_broadcast_i32x4(_mm_loadu_si128(WAYS.as_ptr().cast()));
                let ways = _mm512_maskz_shuffle_epi8(!inside, ways, pieces);
                let occupied = _mm512_test_epi8_mask(ways, ways);

                // The lowest bit of every byte, without its first one.
                let rays = (occupied & !JUMPS) >> 1;
                let nearest = rays & !((rays | JUMPS << 7) - JUMPS);
                let seen = nearest << 1 | occupied & JUMPS;

                let reaching =
                    _mm512_and_si512(ways, _mm512_loadu_si512(TO_CENTER.0.as_ptr().cast()));
                Self {
                    center,
                    squares,
                    pieces,
                    seen,
                    attackers: seen & _mm512_test_epi8_mask(reaching, reaching),
                    sliders: seen
                        & _mm512_test_epi8_mask(reaching, _mm512_set1_epi8(SLIDERS as i8)),
                }
            }
        }

        /// Places that hold neither of two squares.
        #[inline(always)]
        fn without(&self, [one, other]: [Square; 2]) -> u64 {
            // SAFETY: as above.
            unsafe {
                let square = |square: Square| _mm512_set1_epi8(square.index() as i8);
                _mm512_cmpneq_epi8_mask(self.squares, square(one))
                    & _mm512_cmpneq_epi8_mask(self.squares, square(other))
            }
        }

        /// Lists the attacks between the center and the pieces at some of the
        /// places it sees.
        #[inline(always)]
        fn list<const OUTWARDS: bool>(&self, piece: Piece, places: u64, attacks: &mut Attacks) {
            // SAFETY: as above, and VBMI2 is required too. At most sixteen places
            // are seen. They hold pieces, so all listed bytes are valid.
            unsafe {
                let packed = |all| _mm512_castsi512_si128(_mm512_maskz_compress_epi8(places, all));
                let there = _mm_unpacklo_epi8(packed(self.pieces), packed(self.squares));
                let there_too = _mm_unpackhi_epi8(packed(self.pieces), packed(self.squares));
                let here = u16::from_le_bytes([piece.index() as u8, self.center.index() as u8]);
                let here = _mm_set1_epi16(here as i16);
                let four = |low: bool, there| {
                    let (first, second) = if OUTWARDS {
                        (here, there)
                    } else {
                        (there, here)
                    };
                    if low {
                        _mm_unpacklo_epi16(first, second)
                    } else {
                        _mm_unpackhi_epi16(first, second)
                    }
                };
                let all = [
                    four(true, there),
                    four(false, there),
                    four(true, there_too),
                    four(false, there_too),
                ];
                attacks.extend_from_raw(all.as_ptr().cast::<[Attack; 16]>(), places.count_ones());
            }
        }

        /// Lists attacks through the center, which must be empty.
        #[inline(always)]
        fn list_through(&self, position: &Position, places: u64, attacks: &mut Attacks) {
            let around = &AROUND.0[self.center.index()];
            let mut sliders = self.sliders & places;
            while sliders != 0 {
                let place = sliders.trailing_zeros() as usize;
                sliders &= sliders - 1;
                let opposite = (place & 56) ^ 32;
                let behind = self.seen & places & 0xFE << opposite;
                if behind == 0 {
                    continue;
                }
                let square = |place: usize| Square::new(usize::from(around[place & 63]));
                let (from, to) = (square(place), square(behind.trailing_zeros() as usize));
                if let (Some(attacker), Some(target)) =
                    (position.piece_on(from), position.piece_on(to))
                {
                    attacks.push(Attack {
                        attacker,
                        from,
                        target,
                        to,
                    });
                }
            }
        }
    }

    /// Handles moves that change two squares: all but castling and en passant.
    #[inline(always)]
    pub fn attack_changes(
        before: &Position,
        after: &Position,
        changed: u64,
        gone: &mut Attacks,
        new: &mut Attacks,
    ) -> bool {
        let left = changed & !after.occupied();
        let entered = changed & after.occupied();
        let (Some(from), Some(to)) = (Squares(left).next(), Squares(entered).next()) else {
            return changed == 0;
        };
        if changed != from.bit() | to.bit() {
            return false;
        }
        let (Some(mover), Some(moved)) = (before.piece_on(from), after.piece_on(to)) else {
            return false;
        };

        let old = Around::new(before, from);
        let others = old.without([from, to]);
        old.list::<true>(mover, old.seen & FROM_CENTER[mover.index()], gone);
        old.list::<false>(mover, old.attackers & others, gone);
        Around::new(after, from).list_through(after, others, new);

        let (old, now) = (Around::new(before, to), Around::new(after, to));
        let others = now.without([from, to]);
        now.list::<true>(moved, now.seen & FROM_CENTER[moved.index()], new);
        now.list::<false>(moved, now.attackers & others, new);
        if let Some(captured) = before.piece_on(to) {
            old.list::<true>(captured, old.seen & FROM_CENTER[captured.index()], gone);
            old.list::<false>(captured, old.attackers & others, gone);
        } else {
            old.list_through(before, others, gone);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn all(position: &Position) -> HashSet<Attack> {
        let mut found = HashSet::new();
        for from in Squares(position.occupied()) {
            let mut attacks = Attacks::new();
            let targets = position.attacks_from(from) & position.occupied();
            list(position, from, targets, &mut attacks);
            found.extend(attacks.iter().copied());
        }
        found
    }

    #[test]
    fn changes_are_the_difference_of_two_full_counts() {
        for (game, fen) in [
            crate::STARTPOS,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
            "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
            "8/8/3p4/1Pp4r/1R3p1k/8/4P1P1/4K3 w - c6 0 1",
            "7k/6pp/1Q1q1Q2/8/1q1Q1q2/1P6/PP1q1Q2/K7 w - - 0 1",
        ]
        .into_iter()
        .enumerate()
        {
            let start = Position::from_fen(fen).unwrap();
            let mut position = start;
            let mut state = game as u64 + 11;
            for _ in 0..300 {
                let moves = position.legal_moves();
                if moves.is_empty() {
                    position = start;
                    continue;
                }
                let known = all(&position);
                for &mv in moves.iter() {
                    let after = position.play(mv, &mut ());
                    let now = all(&after);
                    let changed = position.changed(&after);
                    let mut found = (Attacks::new(), Attacks::new());
                    attack_changes(&position, &after, &mut found.0, &mut found.1);
                    let mut simple = (Attacks::new(), Attacks::new());
                    by_lookup(&position, &after, changed, &mut simple.0, &mut simple.1);
                    for (gone, new) in [&found, &simple] {
                        let set = |list: &Attacks| list.iter().copied().collect::<HashSet<_>>();
                        assert_eq!((set(gone).len(), set(new).len()), (gone.len(), new.len()));
                        // A capture may exchange an attack for an equal one.
                        let kept = &set(gone) & &set(new);
                        assert_eq!(&set(gone) - &kept, &known - &now, "{}", position.to_fen());
                        assert_eq!(&set(new) - &kept, &now - &known, "{}", position.to_fen());
                    }
                }
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                position = position.play(moves[(state >> 8) as usize % moves.len()], &mut ());
            }
        }
    }

    #[test]
    fn a_passed_turn_changes_nothing() {
        let position = Position::from_fen(crate::STARTPOS).unwrap();
        let (mut gone, mut new) = (Attacks::new(), Attacks::new());
        attack_changes(&position, &position.pass(), &mut gone, &mut new);
        assert!(gone.is_empty() && new.is_empty());
    }
}
