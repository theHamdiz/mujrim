//! The value of a position by rules.
//!
//! Every rule is written once and counts something in the position. The engine
//! adds up the points for it, and the program that fits the points to scored
//! positions (`mujrim-distill rules`) writes down the counts.

use position::{
    Color, Kind, Observer, Piece, Position, Square, Squares, between, bishop, king, knight, line,
    pawns, rook,
};

use crate::points::Points;
use crate::terms::{self as t, COUNT, SHARE_KINDS, SHARES};
use crate::weights::{SHARE, WEIGHTS};

const FILE: u64 = 0x0101_0101_0101_0101;
const LIGHT: u64 = 0x55AA_55AA_55AA_55AA;
/// Centre squares that a bishop on a long diagonal looks through.
const CENTRE: u64 = 0x0000_0018_1800_0000;
/// The four files in the middle, on the second to fourth rank of White.
const SPACE: u64 = 0x0000_0000_3C3C_3C00;

static POINTS: [Points; COUNT] = {
    let mut points = [Points::ZERO; COUNT];
    let mut index = 0;
    while index < COUNT {
        points[index] = Points::new(WEIGHTS[index][0], WEIGHTS[index][1]);
        index += 1;
    }
    points
};

/// Where the rules put what they found.
pub trait Tally {
    /// A term applies to one side this many times.
    fn count(&mut self, side: Color, term: usize, times: i32);

    #[inline]
    fn note(&mut self, side: Color, term: usize) {
        self.count(side, term, 1);
    }
}

/// White's points less those of Black.
impl Tally for Points {
    #[inline]
    fn count(&mut self, side: Color, term: usize, times: i32) {
        let points = POINTS[term].times(times);
        *self = match side {
            Color::White => self.plus(points),
            Color::Black => self.minus(points),
        };
    }

    #[inline]
    fn note(&mut self, side: Color, term: usize) {
        *self = match side {
            Color::White => self.plus(POINTS[term]),
            Color::Black => self.minus(POINTS[term]),
        };
    }
}

/// All points of a position.
#[derive(Clone, Copy, Default)]
struct Sum {
    points: Points,
    /// What each side threatens to do to the other king.
    danger: [Points; 2],
    hope: Points,
}

impl Tally for Sum {
    #[inline]
    fn count(&mut self, side: Color, term: usize, times: i32) {
        // The term is known where this is called, so only one of these is left.
        if t::HOPE.contains(&term) {
            self.hope = self.hope.plus(POINTS[term].times(times));
        } else if t::DANGER.contains(&term) {
            let danger = &mut self.danger[side.index()];
            *danger = danger.plus(POINTS[term].times(times));
        } else {
            self.points.count(side, term, times);
        }
    }
}

/// What danger is worth in the middlegame and in the endgame.
#[inline]
fn harm(danger: Points) -> Points {
    let (middle, end) = (danger.middle().max(0), danger.end().max(0));
    Points::new((middle * middle / 4096) as i16, (end / 16) as i16)
}

/// How often every term applies, with White's counted up and Black's down.
impl Tally for Vec<(u16, i16)> {
    fn count(&mut self, side: Color, term: usize, times: i32) {
        let sign = if side == Color::White { 1 } else { -1 };
        self.push((term as u16, (times * sign) as i16));
    }
}

/// Towards the other side.
#[inline]
fn ahead(side: Color, squares: u64, ranks: u32) -> u64 {
    match side {
        Color::White => squares << (8 * ranks),
        Color::Black => squares >> (8 * ranks),
    }
}

/// These squares and all before them.
#[inline]
fn onwards(side: Color, mut squares: u64) -> u64 {
    for ranks in [1, 2, 4] {
        squares |= ahead(side, squares, ranks);
    }
    squares
}

#[inline]
fn beside(squares: u64) -> u64 {
    (squares & !FILE) >> 1 | (squares & !(FILE << 7)) << 1
}

/// The rank as the side sees it.
#[inline]
fn rank(side: Color, square: Square) -> usize {
    match side {
        Color::White => square.rank(),
        Color::Black => 7 - square.rank(),
    }
}

#[inline]
fn from_edge(file: usize) -> usize {
    file.min(7 - file)
}

/// Steps of a king from one square to another.
#[inline]
fn steps(a: Square, b: Square) -> usize {
    a.file().abs_diff(b.file()).max(a.rank().abs_diff(b.rank()))
}

/// The king and what is around it, always nine squares.
#[inline]
fn surroundings(square: Square) -> u64 {
    let middle = Square::at(square.file().clamp(1, 6), square.rank().clamp(1, 6));
    king(middle) | middle.bit()
}

/// Where the kings stand and how each side turns the board for [`t::PLACE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kings {
    /// The first place of the zone in the tables.
    zone: [u16; 2],
    /// What turns squares for the own pieces of a side, by its king and the other.
    turn: [[u8; 2]; 2],
}

impl Kings {
    fn of(position: &Position) -> Self {
        let squares = Color::ALL.map(|side| position.king(side));
        let zone = Color::ALL.map(|side| {
            let square = squares[side.index()];
            let zone = from_edge(square.file()) * 3 + rank(side, square).min(2);
            (zone * 6 * 64) as u16
        });
        let turn = Color::ALL.map(|side| {
            let flip = if side == Color::White { 0 } else { 56 };
            [side, !side].map(|king| {
                let left = squares[king.index()].file() < 4;
                flip ^ if left { 7 } else { 0 }
            })
        });
        Self { zone, turn }
    }

    #[inline]
    fn terms(self, piece: Piece, square: Square) -> [usize; 2] {
        let (us, them) = (piece.color().index(), (!piece.color()).index());
        let kind = piece.kind().index() * 64;
        let [own, other] = self.turn[us].map(|turn| square.index() ^ usize::from(turn));
        [
            t::PLACE + usize::from(self.zone[us]) + kind + own,
            t::PLACE_THEIRS + usize::from(self.zone[them]) + kind + other,
        ]
    }
}

fn places<T: Tally>(position: &Position, kings: Kings, tally: &mut T) {
    for piece in Piece::ALL {
        for square in Squares(position.pieces(piece.color(), piece.kind())) {
            for term in kings.terms(piece, square) {
                tally.note(piece.color(), term);
            }
        }
    }
}

/// How the pieces of a side stand to one pawn: the first of the terms, which go on
/// by kind and square of the piece. Squares are turned for that side.
#[inline]
const fn to_pawn(theirs: bool, pawn: usize) -> usize {
    t::TO_PAWN + (theirs as usize * 48 + pawn - 8) * PIECES
}

/// The pawns of both sides as one side sees them, with the place of each.
fn pawns_seen(position: &Position, side: Color, turn: u8) -> impl Iterator<Item = (bool, usize)> {
    [side, !side].into_iter().flat_map(move |owner| {
        Squares(position.pieces(owner, Kind::Pawn))
            .map(move |square| (owner != side, square.index() ^ usize::from(turn)))
    })
}

/// How every pawn stands to the others.
fn pawn_relations<T: Tally>(position: &Position, kings: Kings, tally: &mut T) {
    for side in Color::ALL {
        let turn = kings.turn[side.index()][0];
        for own in Squares(position.pieces(side, Kind::Pawn)) {
            let own = own.index() ^ usize::from(turn);
            for (theirs, pawn) in pawns_seen(position, side, turn) {
                // A pair of own pawns counts once.
                if theirs || own < pawn {
                    let place = (usize::from(theirs) * 48 + pawn - 8) * 48;
                    tally.note(side, t::PAWN_TO_PAWN + place + own - 8);
                }
            }
        }
    }
}

/// How every other piece stands to the pawns.
fn relations<T: Tally>(position: &Position, kings: Kings, tally: &mut T) {
    for side in Color::ALL {
        let turn = kings.turn[side.index()][0];
        for (theirs, pawn) in pawns_seen(position, side, turn) {
            for piece in others(position, side, turn) {
                tally.note(side, to_pawn(theirs, pawn) + piece);
            }
        }
    }
}

/// Everything but pawns: where it stands among the terms of a pawn.
#[inline]
fn others(position: &Position, side: Color, turn: u8) -> impl Iterator<Item = usize> {
    OTHERS
        .into_iter()
        .enumerate()
        .flat_map(move |(index, kind)| {
            Squares(position.pieces(side, kind))
                .map(move |square| index * 64 + (square.index() ^ usize::from(turn)))
        })
}

/// What the pawns make of every square for every other piece. Pawns seldom move,
/// so this is worked out once for each set of them.
#[derive(Clone)]
#[repr(align(64))]
struct Ground {
    pieces: [[Points; PIECES]; 2],
    /// How the pawns stand to each other.
    pawns: Points,
    key: u64,
}

impl Ground {
    /// No position has the key of an empty one.
    const EMPTY: Self = Self {
        pieces: [[Points::ZERO; PIECES]; 2],
        pawns: Points::ZERO,
        key: 0,
    };

    fn key(position: &Position, kings: Kings) -> u64 {
        let [white, black] = [0, 1].map(|side| u64::from(kings.turn[side][0] & 1));
        position.pawn_key() ^ (1 + white + 2 * black).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }

    fn fill(&mut self, position: &Position, kings: Kings) {
        self.key = Self::key(position, kings);
        self.pawns = Points::ZERO;
        pawn_relations(position, kings, &mut self.pawns);
        for side in Color::ALL {
            let pieces = &mut self.pieces[side.index()];
            *pieces = [Points::ZERO; PIECES];
            for (theirs, pawn) in pawns_seen(position, side, kings.turn[side.index()][0]) {
                let first = to_pawn(theirs, pawn);
                for (sum, points) in pieces.iter_mut().zip(&POINTS[first..first + PIECES]) {
                    *sum = sum.plus(*points);
                }
            }
        }
    }

    /// The same as [`relations`] and [`pawn_relations`] add up.
    #[inline]
    fn points(&self, position: &Position, kings: Kings) -> Points {
        let [white, black] = Color::ALL.map(|side| {
            let pieces = &self.pieces[side.index()];
            others(position, side, kings.turn[side.index()][0])
                .fold(Points::ZERO, |sum, piece| sum.plus(pieces[piece]))
        });
        self.pawns.plus(white).minus(black)
    }
}

/// What depends on pawns and kings only. Returns the passed pawns.
fn structure<T: Tally>(position: &Position, tally: &mut T) -> u64 {
    let all = position.kind(Kind::Pawn);
    let mut passed = 0;
    for side in Color::ALL {
        let (ours, theirs) = (position.color(side) & all, position.color(!side) & all);
        let (our_attacks, their_attacks) = (pawns(side, ours), pawns(!side, theirs));
        let (our_king, their_king) = (position.king(side), position.king(!side));
        for square in Squares(ours) {
            let (bit, rank) = (square.bit(), rank(side, square));
            let file = FILE << square.file();
            let neighbours = beside(file);
            let edge = from_edge(square.file());
            let way = onwards(side, ahead(side, bit, 1));
            let guards = pawns(!side, bit) & ours;
            let levers = pawns(side, bit) & theirs;
            let company = beside(bit) & ours != 0;
            if guards != 0 {
                let two = usize::from(guards.count_ones() > 1);
                tally.note(side, t::GUARDED + two * 8 + rank);
            }
            if company {
                tally.note(side, t::BESIDE + rank);
            }
            if levers != 0 {
                tally.note(side, t::LEVER + rank);
            }
            if way & ours != 0 {
                tally.note(side, t::DOUBLED + edge);
            }
            let free_file = way & theirs == 0;
            if ours & neighbours == 0 {
                tally.note(side, t::ALONE + edge);
            } else if guards == 0
                && !company
                && onwards(!side, beside(bit)) & ours == 0
                && ahead(side, bit, 1) & (their_attacks | theirs) != 0
            {
                tally.note(side, t::BEHIND + usize::from(free_file));
            }
            if !free_file || way & ours != 0 {
                continue;
            }
            let sentries = onwards(side, beside(ahead(side, bit, 1))) & theirs;
            if sentries != 0 {
                // Those that will take, against those that will take back.
                let helpers = onwards(!side, beside(bit)) & ours;
                if (sentries & !levers).count_ones() <= helpers.count_ones() && levers == 0 {
                    tally.note(side, t::HOPEFUL + rank);
                }
                continue;
            }
            passed |= bit;
            tally.note(side, t::PASSED + rank);
            if our_attacks & bit != 0 || company {
                tally.note(side, t::PASSED_GUARDED + rank);
            }
            if rank >= 3 {
                let next = Square::new(ahead(side, bit, 1).trailing_zeros() as usize);
                let row = (rank - 3).min(3) * 8;
                tally.note(side, t::PASSED_OUR_KING + row + steps(our_king, next));
                tally.note(side, t::PASSED_THEIR_KING + row + steps(their_king, next));
            }
        }

        let middle = our_king.file().clamp(1, 6);
        let before = onwards(side, 0xFF << (8 * our_king.rank()));
        for file in middle - 1..=middle + 1 {
            let (squares, edge) = (FILE << file, from_edge(file));
            let nearest = |pawns: u64| {
                let square = match side {
                    Color::White => pawns.trailing_zeros(),
                    Color::Black => 63 - pawns.leading_zeros(),
                };
                Square::new(square as usize)
            };
            let own = ours & squares & before;
            let own = (own != 0).then(|| nearest(own));
            tally.note(
                side,
                t::SHELTER + edge * 8 + own.map_or(0, |square| rank(side, square)),
            );
            let other = theirs & squares & before;
            if other != 0 {
                let square = nearest(other);
                let held = own.is_some_and(|own| ahead(side, own.bit(), 1) == square.bit());
                let row = (usize::from(held) * 4 + edge) * 8;
                tally.note(side, t::STORM + row + rank(side, square));
            }
            if ours & squares == 0 {
                tally.note(side, t::KING_FILE + usize::from(theirs & squares == 0));
            }
        }
    }
    passed
}

/// What one side attacks.
#[derive(Clone, Copy, Default)]
struct Reach {
    by: [u64; 6],
    all: u64,
    twice: u64,
}

impl Reach {
    #[inline]
    fn add(&mut self, kind: Kind, attacks: u64) {
        self.by[kind.index()] |= attacks;
        self.twice |= self.all & attacks;
        self.all |= attacks;
    }
}

/// Places of all pieces but pawns, by kind and square.
const PIECES: usize = 5 * 64;
const OTHERS: [Kind; 5] = [
    Kind::Knight,
    Kind::Bishop,
    Kind::Rook,
    Kind::Queen,
    Kind::King,
];
const OFFICERS: [Kind; 4] = [Kind::Knight, Kind::Bishop, Kind::Rook, Kind::Queen];
const REACH: [usize; 4] = [
    t::KNIGHT_REACH,
    t::BISHOP_REACH,
    t::ROOK_REACH,
    t::QUEEN_REACH,
];

/// Pieces that alone stand between a king and a slider of the other side.
fn screens(position: &Position, side: Color) -> u64 {
    let (king, occupied) = (position.king(side), position.occupied());
    let of = |kind| position.pieces(!side, kind);
    let queens = of(Kind::Queen);
    let snipers =
        rook(king, 0) & (of(Kind::Rook) | queens) | bishop(king, 0) & (of(Kind::Bishop) | queens);
    Squares(snipers)
        .map(|sniper| between(king, sniper) & occupied)
        .filter(|&screen| screen != 0 && screen & (screen - 1) == 0)
        .fold(0, |all, screen| all | screen)
}

/// Everything in which the other pieces take part.
fn activity<T: Tally>(position: &Position, passed: u64, tally: &mut T) {
    let occupied = position.occupied();
    let all_pawns = position.kind(Kind::Pawn);
    let pawns_of = |side| position.pieces(side, Kind::Pawn);
    let mut reach = Color::ALL.map(|side| {
        let mut reach = Reach::default();
        reach.add(Kind::Pawn, pawns(side, pawns_of(side)));
        reach.twice = both(side, pawns_of(side));
        reach.add(Kind::King, king(position.king(side)));
        reach
    });
    let screens = Color::ALL.map(|side| screens(position, side));
    for side in Color::ALL {
        let (us, them) = (side.index(), (!side).index());
        let ours = position.color(side);
        let our_pawns = pawns_of(side);
        let (our_king, their_king) = (position.king(side), position.king(!side));
        let their_ring = surroundings(their_king);
        let worthwhile = !(our_pawns | our_king.bit() | reach[them].by[Kind::Pawn.index()]);
        // Where no pawn of theirs can ever attack.
        let their_range = onwards(!side, reach[them].by[Kind::Pawn.index()]);
        let queens = position.pieces(side, Kind::Queen);
        let rooks = position.pieces(side, Kind::Rook);
        let pinned = screens[us] & ours;
        let pawn_count = our_pawns.count_ones().min(8) as usize;
        for square in Squares(pinned) {
            if let Some(piece) = position.piece_on(square) {
                tally.note(side, t::PINNED + piece.kind().index());
            }
        }
        for (index, kind) in OFFICERS.into_iter().enumerate() {
            for square in Squares(ours & position.kind(kind)) {
                let attacks = match kind {
                    Kind::Knight => knight(square),
                    Kind::Bishop => bishop(square, occupied ^ queens),
                    Kind::Rook => rook(square, occupied ^ queens ^ rooks),
                    _ => bishop(square, occupied) | rook(square, occupied),
                };
                let attacks = if pinned & square.bit() != 0 {
                    attacks & line(our_king, square)
                } else {
                    attacks
                };
                reach[us].add(kind, attacks);
                let count = (attacks & worthwhile).count_ones() as usize;
                tally.note(side, REACH[index] + count);
                let near = |term: usize, king| term + index * 8 + steps(square, king);
                tally.note(side, near(t::NEAR_THEIR_KING, their_king));
                tally.note(side, near(t::NEAR_OUR_KING, our_king));
                if attacks & their_ring != 0 {
                    tally.note(side, t::AIMED + index);
                    let seen = (attacks & their_ring).count_ones() as i32;
                    tally.count(side, t::AIMED_SQUARES + index, seen);
                }
                match kind {
                    Kind::Knight | Kind::Bishop => {
                        let guarded = reach[us].by[Kind::Pawn.index()] & square.bit() != 0;
                        if (3..6).contains(&rank(side, square)) && their_range & square.bit() == 0 {
                            tally.note(side, t::OUTPOST + index * 2 + usize::from(guarded));
                        }
                        if ahead(side, square.bit(), 1) & all_pawns != 0 {
                            tally.note(side, t::COVERED + index);
                        }
                    }
                    Kind::Rook => {
                        let file = FILE << square.file();
                        if file & our_pawns == 0 {
                            let open = usize::from(file & all_pawns == 0);
                            tally.note(side, t::ROOK_FILE + open);
                        }
                        if file & position.pieces(!side, Kind::Queen) != 0 {
                            tally.note(side, t::ROOK_QUEEN);
                        }
                        tally.note(side, t::ROOK_PAWNS + pawn_count);
                    }
                    _ => {}
                }
                if kind == Kind::Knight {
                    tally.note(side, t::KNIGHT_PAWNS + pawn_count);
                }
                if kind == Kind::Bishop {
                    let targets = bishop(square, 0) & all_pawns & !our_pawns;
                    tally.count(side, t::BISHOP_TARGETS, targets.count_ones() as i32);
                    let colour = [LIGHT, !LIGHT][usize::from(LIGHT & square.bit() == 0)];
                    let blocked = (our_pawns & colour).count_ones() as usize;
                    tally.note(side, t::BISHOP_PAWNS + blocked.min(8));
                    let centre = (bishop(square, all_pawns) | square.bit()) & CENTRE;
                    if centre.count_ones() > 1 {
                        tally.note(side, t::BISHOP_CENTRE);
                    }
                }
            }
        }
        let bishops = position.pieces(side, Kind::Bishop);
        if bishops & LIGHT != 0 && bishops & !LIGHT != 0 {
            tally.note(side, t::PAIR + pawn_count);
        }
    }
    for side in Color::ALL {
        let (us, them) = (&reach[side.index()], &reach[(!side).index()]);
        attacks(position, side, us, them, tally);
        danger(position, side, us, them, screens[(!side).index()], tally);
        free_pawns(position, side, passed, us, them, tally);
    }
}

/// Squares that pawns attack from both sides.
#[inline]
fn both(side: Color, bits: u64) -> u64 {
    let (left, right) = ((bits & !FILE) >> 1, (bits & !(FILE << 7)) << 1);
    ahead(side, left & right, 1)
}

/// Threats and danger to the king.
fn attacks<T: Tally>(position: &Position, side: Color, us: &Reach, them: &Reach, tally: &mut T) {
    let occupied = position.occupied();
    let theirs = position.color(!side) & !position.kind(Kind::King);
    let row = t::THREAT + usize::from(position.side() == side) * 60;
    for attacker in Kind::ALL {
        for square in Squares(us.by[attacker.index()] & theirs) {
            let Some(victim) = position.piece_on(square) else {
                continue;
            };
            let open = usize::from(them.all & square.bit() == 0);
            let cell = (attacker.index() * 5 + victim.kind().index()) * 2 + open;
            tally.note(side, row + cell);
        }
    }

    // Steps of our pawns that are not simply taken.
    let our_pawns = position.pieces(side, Kind::Pawn);
    let one = ahead(side, our_pawns, 1) & !occupied;
    let third: u64 = [0xFF << 16, 0xFF << 40][side.index()];
    let steps = one | ahead(side, one & third, 1) & !occupied;
    let safe = steps & !them.by[Kind::Pawn.index()] & (us.all | !them.all);
    let officers = theirs & !position.kind(Kind::Pawn);
    let hit = pawns(side, safe) & officers & !us.by[Kind::Pawn.index()];
    if hit != 0 {
        tally.count(side, t::STEP_THREAT, hit.count_ones() as i32);
    }

    // Squares that are not taken by a pawn and where we are at least as many.
    let held = them.by[Kind::Pawn.index()] | them.twice & !us.twice;
    let contested = us.all & them.all & !held;
    tally.count(side, t::CONTESTED, contested.count_ones() as i32);

    let mut queens = Squares(position.pieces(!side, Kind::Queen));
    if let (Some(queen), None) = (queens.next(), queens.next()) {
        let safe = !position.color(side) & !held & (us.twice | !them.all);
        let from = [
            knight(queen),
            bishop(queen, occupied),
            rook(queen, occupied),
        ];
        for (index, from) in from.into_iter().enumerate() {
            let squares = us.by[index + 1] & from & safe;
            tally.count(side, t::QUEEN_THREAT + index, squares.count_ones() as i32);
        }
    }

    let own_half = [SPACE, SPACE.swap_bytes()][side.index()];
    let space = own_half & !our_pawns & !them.all;
    tally.count(side, t::SPACE, space.count_ones() as i32);
}

/// Everything that makes the other king less safe.
fn danger<T: Tally>(
    position: &Position,
    side: Color,
    us: &Reach,
    them: &Reach,
    screens: u64,
    tally: &mut T,
) {
    let occupied = position.occupied();
    let their_king = position.king(!side);
    let their_queen = them.by[Kind::Queen.index()];
    let own = position.color(side);
    let weakly = !them.twice & (them.by[Kind::King.index()] | their_queen);
    let weak = us.all & (weakly | !them.all);
    let ring = surroundings(their_king);
    tally.count(side, t::WEAK, (ring & weak).count_ones() as i32);

    // Checks that cost nothing, because only the king guards the square.
    let only_king = !them.twice & them.by[Kind::King.index()] & us.twice;
    let safe = !them.all | only_king;
    let (straight, slanted) = (rook(their_king, occupied), bishop(their_king, occupied));
    let from = [knight(their_king), slanted, straight, straight | slanted];
    for (index, kind) in OFFICERS.into_iter().enumerate() {
        let checks = us.by[kind.index()] & from[index] & !own;
        let free = checks & safe;
        if free != 0 {
            let several = usize::from(free & (free - 1) != 0);
            tally.note(side, t::CHECK + index * 2 + several);
            tally.note(side, t::SAFE_CHECK + index * 2 + several);
        } else if checks != 0 {
            tally.note(side, t::OTHER_CHECK + index);
        }
    }

    let count = |squares: u64| squares.count_ones() as i32;
    tally.count(side, t::SCREEN, count(screens & own));
    tally.count(side, t::SCREEN + 1, count(screens & !own));
    let middle = FILE << their_king.file().clamp(1, 6);
    let files = middle | beside(middle);
    let camp = files & [0xFFFF_FFFF_FF00_0000, 0x0000_00FF_FFFF_FFFF][side.index()];
    tally.count(side, t::FLANK, count(camp & us.all));
    tally.count(side, t::FLANK_TWICE, count(camp & us.twice));
    tally.count(side, t::FLANK_GUARD, count(camp & them.all));
    for (index, kind) in [Kind::Knight, Kind::Bishop].into_iter().enumerate() {
        let guards = position.pieces(!side, kind) & ring;
        tally.count(side, t::BODYGUARD + index, count(guards));
    }
    let wall = position.pieces(!side, Kind::Pawn);
    let bare = [middle, middle << 1, middle >> 1];
    let bare = bare.into_iter().filter(|file| file & wall == 0).count();
    tally.count(side, t::BARE_FILE, bare as i32);
    if position.pieces(side, Kind::Queen) == 0 {
        tally.note(side, t::QUEENLESS);
    }
    tally.note(side, t::DANGER_BASE);
}

/// What is left to play for in an endgame, for whoever is better.
fn hopes<T: Tally>(position: &Position, passed: u64, tally: &mut T) {
    let all = position.kind(Kind::Pawn);
    let [white, black] = Color::ALL.map(|side| position.king(side));
    let side = Color::White;
    tally.note(side, t::HOPE_BASE);
    tally.count(side, t::HOPE_PAWNS, all.count_ones() as i32);
    tally.count(side, t::HOPE_PASSED, passed.count_ones() as i32);
    const LEFT: u64 = 0x0F0F_0F0F_0F0F_0F0F;
    if all & LEFT != 0 && all & !LEFT != 0 {
        tally.note(side, t::HOPE_BOTH_WINGS);
    }
    if position.occupied() == all | white.bit() | black.bit() {
        tally.note(side, t::HOPE_PAWN_ENDING);
    }
    let apart = white.file().abs_diff(black.file()) as i32;
    let facing = white.rank().abs_diff(black.rank()) as i32;
    tally.count(side, t::HOPE_KINGS_APART, apart - facing);
    if white.rank() > 3 || black.rank() < 4 {
        tally.note(side, t::HOPE_ENTERED);
    }
}

/// Passed pawns and what stands in their way.
fn free_pawns<T: Tally>(
    position: &Position,
    side: Color,
    passed: u64,
    us: &Reach,
    them: &Reach,
    tally: &mut T,
) {
    for square in Squares(passed & position.color(side)) {
        let rank = rank(side, square);
        let next = ahead(side, square.bit(), 1);
        let way = onwards(side, next);
        if next & position.occupied() != 0 {
            let other = usize::from(next & position.color(!side) != 0);
            tally.note(side, t::PASSED_BLOCKED + other * 8 + rank);
        }
        if next & them.all != 0 {
            tally.note(side, t::PASSED_ATTACKED + rank);
        }
        if next & us.all != 0 {
            tally.note(side, t::PASSED_HELPED + rank);
        }
        if way & (them.all | position.color(!side)) == 0 {
            tally.note(side, t::PASSED_FREE + rank);
        }
        let behind = onwards(!side, ahead(!side, square.bit(), 1));
        let rooks = behind & position.kind(Kind::Rook) & rook(square, position.occupied());
        if rooks != 0 {
            let other = usize::from(rooks & position.color(!side) != 0);
            tally.note(side, t::PASSED_ROOK + other);
        }
    }
}

/// How far the game still is from the endgame, from 64 down to 0.
#[inline]
pub fn phase(position: &Position) -> i32 {
    let count = |kind| position.kind(kind).count_ones() as i32;
    let minor = count(Kind::Knight) + count(Kind::Bishop);
    (3 * minor + 5 * count(Kind::Rook) + 10 * count(Kind::Queen)).min(64)
}

/// Which share of an endgame advantage `strong` keeps.
#[inline]
pub fn share(position: &Position, strong: Color) -> usize {
    let pawns = position.pieces(strong, Kind::Pawn).count_ones() as usize;
    let officers = |side: Color| {
        let count = |kind| position.pieces(side, kind).count_ones() as i32;
        let minor = count(Kind::Knight) + count(Kind::Bishop);
        3 * minor + 5 * count(Kind::Rook) + 9 * count(Kind::Queen)
    };
    let bishops = Color::ALL.map(|side| position.pieces(side, Kind::Bishop));
    let single = bishops.iter().all(|bits| bits.count_ones() == 1);
    let opposite = single && (bishops[0] & LIGHT == 0) != (bishops[1] & LIGHT == 0);
    let (own, other) = (officers(strong), officers(!strong));
    let kind = match () {
        () if opposite && own == 3 && other == 3 => 1,
        () if opposite => 2,
        // Without pawns, a small lead in pieces wins nothing.
        () if own - other <= 3 => 3,
        () => 0,
    };
    debug_assert!(kind < SHARE_KINDS);
    kind * 9 + pawns.min(8)
}

/// Turns the sums into a score for White.
#[inline]
fn settle(position: &Position, sum: &Sum) -> i32 {
    let [white, black] = sum.danger.map(harm);
    let points = sum.points.plus(white).minus(black);
    let (middle, end) = (points.middle(), points.end());
    let end = end.signum() * (end.abs() + sum.hope.end()).max(0);
    let strong = if end >= 0 { Color::White } else { Color::Black };
    let phase = phase(position);
    let end = end * i32::from(SHARE[share(position, strong) % SHARES]) / 64;
    (middle * phase + end * (64 - phase)) / 64
}

/// Writes down everything that the rules find, as weights see it.
pub fn trace(position: &Position) -> Vec<(u16, i16)> {
    let mut counts = Vec::with_capacity(256);
    let kings = Kings::of(position);
    places(position, kings, &mut counts);
    pawn_relations(position, kings, &mut counts);
    relations(position, kings, &mut counts);
    let passed = structure(position, &mut counts);
    activity(position, passed, &mut counts);
    hopes(position, passed, &mut counts);
    counts.note(position.side(), t::MOVE);
    counts
}

/// What was last found for a set of pawns and kings.
#[derive(Clone, Copy)]
struct Known {
    key: u64,
    points: Points,
    passed: u64,
}

const KNOWN: usize = 1 << 13;
const GROUNDS: usize = 1 << 8;

#[derive(Clone, Copy)]
struct Ply {
    points: Points,
    kings: Kings,
}

/// Evaluates positions along one line of play. Places are followed move by move,
/// and what depends on pawns is remembered.
pub struct Evaluator {
    plies: Box<[Ply]>,
    ply: usize,
    known: Box<[Known]>,
    grounds: Box<[Ground]>,
}

/// Follows the points of [`t::PLACE`] through a move.
struct Follow(Ply);

impl Observer for Follow {
    #[inline]
    fn place(&mut self, _: &Position, piece: Piece, square: Square) {
        for term in self.0.kings.terms(piece, square) {
            self.0.points.note(piece.color(), term);
        }
    }

    #[inline]
    fn lift(&mut self, _: &Position, piece: Piece, square: Square) {
        for term in self.0.kings.terms(piece, square) {
            self.0.points.note(!piece.color(), term);
        }
    }
}

impl Evaluator {
    pub fn new(max_ply: usize) -> Self {
        let ply = Ply {
            points: Points::ZERO,
            kings: Kings {
                zone: [0; 2],
                turn: [[0; 2]; 2],
            },
        };
        // No position has this key and a pawn or king at once.
        let known = Known {
            key: 0,
            points: Points::ZERO,
            passed: 0,
        };
        Self {
            plies: vec![ply; max_ply + 1].into_boxed_slice(),
            ply: 0,
            known: vec![known; KNOWN].into_boxed_slice(),
            grounds: vec![Ground::EMPTY; GROUNDS].into_boxed_slice(),
        }
    }

    /// The value of a single position.
    pub fn of(position: &Position) -> i32 {
        let mut evaluator = Self {
            plies: Self::new(0).plies,
            ply: 0,
            known: Box::new([]),
            grounds: Box::new([Ground::EMPTY]),
        };
        evaluator.reset(position);
        evaluator.evaluate(position)
    }

    pub fn reset(&mut self, position: &Position) {
        self.ply = 0;
        self.plies[0] = Self::counted(position);
    }

    fn counted(position: &Position) -> Ply {
        let kings = Kings::of(position);
        let mut points = Points::ZERO;
        places(position, kings, &mut points);
        Ply { points, kings }
    }

    /// Plays `mv` on `position` and follows it.
    #[inline]
    pub fn play(&mut self, position: &Position, mv: position::Move) -> Position {
        let mut follow = Follow(self.plies[self.ply]);
        let next = position.play(mv, &mut follow);
        self.ply += 1;
        let king = position.kind(Kind::King) & mv.from().bit() != 0;
        self.plies[self.ply] = if king && Kings::of(&next) != follow.0.kings {
            Self::counted(&next)
        } else {
            follow.0
        };
        next
    }

    /// Follows a passed turn, which changes no piece.
    pub fn pass(&mut self) {
        self.plies[self.ply + 1] = self.plies[self.ply];
        self.ply += 1;
    }

    #[inline]
    pub fn back(&mut self) {
        self.ply -= 1;
    }

    /// Value for the side to move, in centipawns.
    pub fn evaluate(&mut self, position: &Position) -> i32 {
        let (structure, passed) = self.structure(position);
        let Ply { points, kings } = self.plies[self.ply];
        let ground = self.ground(position, kings).points(position, kings);
        let mut sum = Sum {
            points: points.plus(structure).plus(ground),
            ..Sum::default()
        };
        activity(position, passed, &mut sum);
        hopes(position, passed, &mut sum);
        sum.note(position.side(), t::MOVE);
        let value = settle(position, &sum);
        if position.side() == Color::White {
            value
        } else {
            -value
        }
    }

    #[inline]
    fn ground(&mut self, position: &Position, kings: Kings) -> &Ground {
        let key = Ground::key(position, kings);
        let slot = key as usize % self.grounds.len();
        let ground = &mut self.grounds[slot];
        if ground.key != key {
            ground.fill(position, kings);
        }
        ground
    }

    fn structure(&mut self, position: &Position) -> (Points, u64) {
        let count = || {
            let mut points = Points::ZERO;
            let passed = structure(position, &mut points);
            (points, passed)
        };
        let kings = position.king(Color::White).index() * 64 + position.king(Color::Black).index();
        let key = position.pawn_key() ^ (kings as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let slot = key as usize % KNOWN;
        let Some(known) = self.known.get_mut(slot) else {
            return count();
        };
        if known.key != key {
            let (points, passed) = count();
            *known = Known {
                key,
                points,
                passed,
            };
        }
        (known.points, known.passed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSITIONS: [&str; 7] = [
        position::STARTPOS,
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
        "8/2P2k2/8/8/4p3/8/3P1K2/8 w - - 0 1",
        "8/5pk1/4p1p1/3pP2p/3P1P1P/2r3P1/1R4K1/8 w - - 3 40",
        "4k3/8/2b5/p6p/P2P3P/3B4/8/4K3 w - - 0 1",
        "3q1rk1/p4pp1/2pb3p/3p4/6Pr/1PNQ4/P1PB1PP1/4RRK1 b - - 0 21",
    ];

    /// Calls `each` with the positions of a random game from every start.
    fn walk(plies: usize, mut each: impl FnMut(&Position, Option<position::Move>)) {
        let mut state = 7_u64;
        for fen in POSITIONS {
            for _ in 0..30 {
                let mut position = Position::from_fen(fen).unwrap();
                each(&position, None);
                for _ in 0..plies {
                    let moves = position.legal_moves();
                    if moves.is_empty() {
                        break;
                    }
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let mv = moves[(state >> 8) as usize % moves.len()];
                    position = position.play(mv, &mut ());
                    each(&position, Some(mv));
                }
            }
        }
    }

    /// The position with colours and ranks exchanged.
    fn mirrored(position: &Position) -> Position {
        let fen = position.to_fen();
        let fields: Vec<&str> = fen.split(' ').collect();
        let swap = |text: &str| -> String {
            text.chars()
                .map(|letter| match letter {
                    _ if letter.is_lowercase() => letter.to_ascii_uppercase(),
                    _ => letter.to_ascii_lowercase(),
                })
                .collect()
        };
        let ranks: Vec<String> = fields[0].split('/').rev().map(swap).collect();
        let side = if fields[1] == "w" { "b" } else { "w" };
        Position::from_fen(&format!("{} {side} - - 0 1", ranks.join("/"))).unwrap()
    }

    #[test]
    fn following_random_games_gives_what_counting_gives() {
        let mut evaluator = Evaluator::new(64);
        let mut before = None;
        walk(60, |position, mv| {
            if let (Some(mv), Some(before)) = (mv, before) {
                assert_eq!(evaluator.play(&before, mv), *position);
            } else {
                evaluator.reset(position);
            }
            assert_eq!(evaluator.evaluate(position), Evaluator::of(position));
            before = Some(*position);
        });
    }

    #[test]
    fn both_colours_are_judged_alike() {
        walk(40, |position, _| {
            let other = mirrored(position);
            let fen = position.to_fen();
            assert_eq!(Evaluator::of(position), Evaluator::of(&other), "{fen}");
        });
    }

    #[test]
    fn what_is_written_down_is_what_is_added_up() {
        walk(40, |position, _| {
            let mut sum = Sum::default();
            for (term, count) in trace(position) {
                let (term, count) = (usize::from(term), i32::from(count));
                // What is left to play for belongs to no side and can be negative.
                let black = count < 0 && !t::HOPE.contains(&term);
                let times = if black { -count } else { count };
                sum.count(Color::ALL[usize::from(black)], term, times);
            }
            let sign = if position.side() == Color::White {
                1
            } else {
                -1
            };
            assert_eq!(settle(position, &sum) * sign, Evaluator::of(position));
        });
    }

    #[test]
    fn rules_find_what_they_are_named_after() {
        let count = |fen: &str, first: usize, size: usize| -> i32 {
            let found = trace(&Position::from_fen(fen).unwrap());
            let found = found
                .iter()
                .filter(|(term, _)| (first..first + size).contains(&usize::from(*term)));
            found.map(|(_, count)| i32::from(*count)).sum()
        };
        // A passed pawn with a rook behind it, and a blocked one that is not.
        let fen = "4k3/p7/8/3P4/8/8/P7/3RK3 w - - 0 1";
        assert_eq!(count(fen, t::PASSED, 8), 1);
        assert_eq!(count(fen, t::PASSED_ROOK, 2), 1);
        assert_eq!(count(fen, t::ALONE, 4), 1);
        let fen = "4k3/8/8/3pp3/8/3P4/3P4/4K3 w - - 0 1";
        assert_eq!(count(fen, t::DOUBLED, 4), 1);
        assert_eq!(count(fen, t::BESIDE, 8), -2);
        // A knight that no pawn can drive away.
        let fen = "4k3/pp4pp/8/3N4/4P3/8/8/4K3 w - - 0 1";
        assert_eq!(count(fen, t::OUTPOST, 4), 1);
        let fen = "4k3/8/8/8/8/8/8/2B1KB2 w - - 0 1";
        assert_eq!(count(fen, t::PAIR, 9), 1);
        // The rook attacks the knight, which nobody guards.
        let fen = "4k3/8/8/3n4/8/8/8/3RK3 w - - 0 1";
        assert_eq!(count(fen, t::THREAT + 60 + (3 * 5 + 1) * 2 + 1, 1), 1);
    }

    #[test]
    fn a_small_lead_without_pawns_is_nearly_a_draw() {
        let value = |fen| Evaluator::of(&Position::from_fen(fen).unwrap());
        let bishop = value("4k3/8/8/3p4/8/8/8/3BK3 w - - 0 1");
        assert!(bishop.abs() < 120, "{bishop}");
        assert!(value("4k3/pppppppp/8/8/8/8/PPPPPPPP/3QK3 w - - 0 1") > 400);
        assert!(value("4k3/pppppppp/8/8/8/8/PPPPPPPP/3QK3 b - - 0 1") < -400);
    }
}
