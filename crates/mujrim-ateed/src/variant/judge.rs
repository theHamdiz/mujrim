//! What a position of a variant is worth. The network knows chess only, so this counts by hand.

use position::{Color, Kind, Square, Squares, bishop, king, knight, pawns, rook};
use variants::{
    Antichess, Atomic, Crazyhouse, Horde, KingOfTheHill, Position, RacingKings, Rules, Standard,
    ThreeCheck,
};

/// A score for the middlegame and one for the endgame.
type Pair = [i32; 2];

/// The values that make a variant what it is.
pub trait Judge: Rules {
    /// From pawn to queen.
    const VALUES: [Pair; 5] = [[90, 120], [330, 300], [350, 320], [480, 540], [980, 980]];
    /// The same for pieces that wait to be dropped.
    const IN_HAND: [i32; 5] = [0; 5];
    const KING: i32 = 0;
    /// How much an attack on the squares around a king counts, in percent.
    const ATTACK: i32 = 100;
    const MOBILITY: [i32; 5] = [0, 5, 5, 3, 2];
    /// Whether a side that may pass and is still ahead is ahead for sure.
    const MAY_PASS: bool = true;
    /// Whether both sides look at the board from the same end.
    const SAME_WAY: bool = false;

    /// What no other variant knows, for White.
    fn special(_: &Position) -> Pair {
        [0; 2]
    }
}

/// Steps of a king from a square to the nearest of the four in the middle.
fn steps_to_hill(square: Square) -> i32 {
    let to = |at: usize| (3 - at as i32).max(at as i32 - 4).max(0);
    to(square.file()).max(to(square.rank()))
}

/// The difference of something that is counted for each side.
fn difference(count: impl Fn(Color) -> i32) -> i32 {
    count(Color::White) - count(Color::Black)
}

fn attacked_by(position: &Position, color: Color) -> u64 {
    let occupied = position.occupied();
    let mut all = pawns(color, position.pieces(color, Kind::Pawn));
    for kind in &Kind::ALL[1..] {
        for square in Squares(position.pieces(color, *kind)) {
            all |= reach(*kind, square, occupied);
        }
    }
    all
}

fn reach(kind: Kind, square: Square, occupied: u64) -> u64 {
    match kind {
        Kind::Pawn => 0,
        Kind::Knight => knight(square),
        Kind::Bishop => bishop(square, occupied),
        Kind::Rook => rook(square, occupied),
        Kind::Queen => bishop(square, occupied) | rook(square, occupied),
        Kind::King => king(square),
    }
}

impl Judge for Standard {}

impl Judge for KingOfTheHill {
    const ATTACK: i32 = 130;

    fn special(position: &Position) -> Pair {
        const HILL: u64 = 0x0000_0018_1800_0000;
        let walk = difference(|color| {
            let steps = position.king(color).map_or(4, steps_to_hill);
            [0, 170, 60, 15, 0][steps.min(4) as usize]
        });
        let held =
            difference(|color| (attacked_by(position, color) & HILL).count_ones() as i32 * 12);
        [walk + held, walk * 2 + held]
    }
}

impl Judge for ThreeCheck {
    const ATTACK: i32 = 220;

    fn special(position: &Position) -> Pair {
        let given =
            difference(|color| [0, 110, 420, 0][usize::from(position.checks(color).min(3))]);
        [given; 2]
    }
}

impl Judge for Crazyhouse {
    const VALUES: [Pair; 5] = [[90, 90], [230, 230], [240, 240], [290, 290], [520, 520]];
    const IN_HAND: [i32; 5] = [105, 265, 260, 330, 580];
    const ATTACK: i32 = 260;
}

impl Judge for Antichess {
    const VALUES: [Pair; 5] = [
        [-60, -60],
        [-90, -110],
        [-110, -70],
        [-180, -160],
        [-170, -150],
    ];
    const KING: i32 = -30;
    const ATTACK: i32 = 0;
    const MOBILITY: [i32; 5] = [0, 4, 3, 3, 1];
    const MAY_PASS: bool = false;

    fn special(position: &Position) -> Pair {
        // With few pieces left it is good to have the fewest.
        let last = difference(|color| match position.color(color).count_ones() {
            1 => 180,
            2 => 90,
            3 => 40,
            _ => 0,
        });
        [last; 2]
    }
}

impl Judge for Atomic {
    const VALUES: [Pair; 5] = [
        [120, 190],
        [330, 280],
        [350, 290],
        [560, 620],
        [1_100, 1_150],
    ];
    const ATTACK: i32 = 60;

    fn special(position: &Position) -> Pair {
        // A piece beside the king that can be taken is a mine.
        let mines = difference(|color| {
            let Some(at) = position.king(color) else {
                return 0;
            };
            let near = king(at) & position.color(color);
            -((near & attacked_by(position, !color)).count_ones() as i32)
        });
        [mines * 70, mines * 50]
    }
}

impl Judge for Horde {
    const VALUES: [Pair; 5] = [[80, 95], [310, 300], [300, 300], [520, 560], [900, 950]];
    const MAY_PASS: bool = false;

    fn special(position: &Position) -> Pair {
        // Pawns that protect each other hold, and those far ahead win.
        let white = position.pieces(Color::White, Kind::Pawn);
        let held = (pawns(Color::White, white) & white).count_ones() as i32;
        let ahead: i32 = Squares(white)
            .map(|square| [0, 0, 0, 4, 14, 40, 110, 0][square.rank()])
            .sum();
        [held * 9 + ahead, held * 7 + ahead * 2]
    }
}

impl Judge for RacingKings {
    const VALUES: [Pair; 5] = [[0, 0], [300, 300], [330, 330], [480, 480], [900, 900]];
    const ATTACK: i32 = 0;
    const MOBILITY: [i32; 5] = [0, 6, 7, 5, 4];
    const SAME_WAY: bool = true;

    fn special(position: &Position) -> Pair {
        let race = difference(|color| {
            let Some(at) = position.king(color) else {
                return 0;
            };
            let ahead = king(at) & (0xFF_u64.checked_shl(at.rank() as u32 * 8 + 8).unwrap_or(0));
            let free = ahead & !attacked_by(position, !color) & !position.color(color);
            let run = [0, 0, 70, 160, 270, 400, 560, 900][at.rank()];
            run + if free == 0 { -110 } else { 0 }
        });
        [race; 2]
    }
}

/// How good a square is for a piece, from the side of White: the middle is, and so are ranks
/// ahead for pawns.
fn place(kind: Kind, square: Square) -> Pair {
    let (file, rank) = (square.file() as i32, square.rank() as i32);
    let side = (2 * file - 7).abs() + (2 * rank - 7).abs();
    match kind {
        Kind::Pawn => {
            let middle = if matches!(file, 3 | 4) { 5 } else { 0 };
            let ahead = rank - 1;
            [ahead * (3 + middle), ahead * ahead * 4]
        }
        Kind::Knight => [26 - side * 5, 16 - side * 4],
        Kind::Bishop => [12 - side * 2, 8 - side],
        Kind::Rook => [
            if rank == 6 { 18 } else { 0 },
            if rank == 6 { 12 } else { 0 },
        ],
        Kind::Queen => [4 - side, 12 - side * 2],
        Kind::King => [rank * -14 + (2 * file - 7).abs() * 4 - 10, 24 - side * 4],
    }
}

/// How often a kind that attacks the squares around a king counts.
const WEIGHT: [i32; 6] = [1, 3, 3, 4, 6, 0];

/// The value of a position for the side to move, in hundredths of a pawn.
pub fn judge<R: Judge>(position: &Position) -> i32 {
    let occupied = position.occupied();
    let mut total = [0; 2];
    let mut add = |sign: i32, pair: Pair| {
        total[0] += sign * pair[0];
        total[1] += sign * pair[1];
    };
    let mut phase = 0;
    for color in Color::ALL {
        let sign = if color == Color::White { 1 } else { -1 };
        let own_pawns = position.pieces(color, Kind::Pawn);
        let their_pawns = position.pieces(!color, Kind::Pawn);
        let covered = pawns(!color, their_pawns);
        let near = position
            .king(!color)
            .map_or(0, |square| king(square) | square.bit());
        let mut attack = (pawns(color, own_pawns) & near).count_ones() as i32;
        let mut attackers = 0;
        for kind in Kind::ALL {
            for square in Squares(position.pieces(color, kind)) {
                let seen = if color == Color::White || R::SAME_WAY {
                    square
                } else {
                    square.flip_rank()
                };
                if kind != Kind::King || (R::ROYAL && !R::SAME_WAY) {
                    add(sign, place(kind, seen));
                }
                let Some(&[early, late]) = R::VALUES.get(kind.index()) else {
                    add(sign, [R::KING; 2]);
                    continue;
                };
                add(sign, [early, late]);
                if kind == Kind::Pawn {
                    if is_passed(color, square, own_pawns, their_pawns) {
                        let ahead = seen.rank() as i32;
                        add(sign, [ahead * ahead * 2, ahead * ahead * 5]);
                    }
                    continue;
                }
                phase += [0, 1, 1, 2, 4][kind.index()];
                let reach = reach(kind, square, occupied);
                let free = (reach & !position.color(color) & !covered).count_ones() as i32;
                add(sign, [free * R::MOBILITY[kind.index()]; 2]);
                let hits = (reach & near).count_ones() as i32;
                if hits > 0 {
                    attackers += 1;
                    attack += hits * WEIGHT[kind.index()];
                }
            }
        }
        for (kind, value) in Kind::ALL.into_iter().zip(R::IN_HAND) {
            let count = i32::from(position.hand(color, kind));
            add(sign, [count * value; 2]);
            if R::DROPS && count > 0 && kind != Kind::Pawn {
                attackers += 1;
                attack += WEIGHT[kind.index()] * 2;
                phase += 1;
            }
        }
        if position.pieces(color, Kind::Bishop).count_ones() > 1 && R::ROYAL {
            add(sign, [25, 45]);
        }
        // One piece alone does little against a king.
        let danger = attack * attackers.min(5) * R::ATTACK / 100;
        add(sign, [danger, danger / 3]);
    }
    let special = R::special(position);
    let phase = phase.min(24);
    let (early, late) = (total[0] + special[0], total[1] + special[1]);
    let score = (early * phase + late * (24 - phase)) / 24;
    let score = if position.side() == Color::White {
        score
    } else {
        -score
    };
    score + if R::MUST_CAPTURE { 0 } else { 12 }
}

fn is_passed(color: Color, square: Square, own: u64, theirs: u64) -> bool {
    const FILE: u64 = 0x0101_0101_0101_0101;
    let file = FILE << square.file();
    let wide = file | (file & !(FILE << 7)) << 1 | (file & !FILE) >> 1;
    let ahead = match color {
        Color::White => u64::MAX
            .checked_shl(square.rank() as u32 * 8 + 8)
            .unwrap_or(0),
        Color::Black => (1 << (square.rank() * 8)) - 1,
    };
    wide & ahead & theirs == 0 && file & ahead & own == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use variants::{Variant, start_of, with_rules};

    fn value(variant: Variant, fen: &str) -> i32 {
        with_rules!(variant, R => judge::<R>(&Position::from_fen::<R>(fen).unwrap()))
    }

    #[test]
    fn both_sides_are_judged_alike() {
        for (variant, fen, mirrored) in [
            (
                Variant::Crazyhouse,
                "r1bqk2r/pppp1ppp/2n1p3/4P3/1b1Pn3/2NB1N2/PPP2PPP/R1BQK2R[Qp] b KQkq - 0 1",
                "r1bqk2r/ppp2ppp/2nb1n2/1B1pN3/4p3/2N1P3/PPPP1PPP/R1BQK2R[Pq] w KQkq - 0 1",
            ),
            (
                Variant::ThreeCheck,
                "4k3/pp6/8/8/8/8/6PP/R3K3 w - - 1+3 0 1",
                "r3k3/6pp/8/8/8/8/PP6/4K3 b - - 3+1 0 1",
            ),
            (
                Variant::Atomic,
                "4k3/pp6/8/8/8/8/6PP/R3K3 w - - 0 1",
                "r3k3/6pp/8/8/8/8/PP6/4K3 b - - 0 1",
            ),
        ] {
            assert_eq!(value(variant, fen), value(variant, mirrored), "{variant}");
        }
        for variant in Variant::ALL {
            if variant != Variant::Horde {
                let value = value(variant, start_of(variant));
                assert!((0..40).contains(&value), "{variant} starts at {value}");
            }
        }
    }

    #[test]
    fn each_variant_values_what_wins_it() {
        let gains = |variant, better: &str, worse: &str| {
            let (better, worse) = (value(variant, better), value(variant, worse));
            assert!(better > worse + 50, "{variant}: {better} and {worse}");
        };
        gains(
            Variant::KingOfTheHill,
            "4k3/8/8/8/8/3K4/8/8 w - - 0 1",
            "4k3/8/8/8/8/8/8/3K4 w - - 0 1",
        );
        gains(
            Variant::ThreeCheck,
            "4k3/8/8/8/8/8/8/3K4 w - - 1+3 0 1",
            "4k3/8/8/8/8/8/8/3K4 w - - 3+3 0 1",
        );
        gains(
            Variant::Antichess,
            "4k3/pppp4/8/8/8/8/P7/8 w - - 0 1",
            "4k3/pppp4/8/8/8/8/PPPPPP2/8 w - - 0 1",
        );
        gains(
            Variant::RacingKings,
            "8/8/K7/8/8/8/7k/8 w - - 0 1",
            "8/8/8/8/K7/8/7k/8 w - - 0 1",
        );
        gains(
            Variant::Crazyhouse,
            "4k3/8/8/8/8/8/8/4K3[N] w - - 0 1",
            "4k3/8/8/8/8/8/8/4K3[] w - - 0 1",
        );
    }
}
