//! The inputs of the Viridithas network: pieces on squares, attacks of one piece
//! on another, and pairs of pawns on the same or neighbouring files.
//!
//! Each side looks at the board as White, with its king on the queen's half.
//! Attacks and pawn pairs are called relations. They share one weight table,
//! which does not depend on the king.

use position::{
    Attack, Attacks, Color, Kind, List, Piece, Position, Square, Squares, attack_changes,
};

pub const KING_AREAS: usize = 16;
/// Pieces on squares, for one king area. Both kings share their 64 inputs.
const AREA_INPUTS: usize = 704;
pub const SQUARE_INPUTS: usize = KING_AREAS * AREA_INPUTS;
/// Pawns stand on 48 squares in two colours.
const PAWN_INPUTS: usize = 96 * 95 / 2;
const ATTACK_INPUTS: usize = 59_808;
/// Pawn pairs come first.
pub const RELATION_INPUTS: usize = PAWN_INPUTS + ATTACK_INPUTS;

/// Kinds that each kind has inputs for attacking.
const TARGETS: [&[Kind]; 6] = {
    use Kind::*;
    [
        &[Knight, Rook],
        &[Pawn, Knight, Bishop, Rook, Queen],
        &[Pawn, Knight, Bishop, Rook],
        &[Pawn, Knight, Bishop, Rook],
        &[Pawn, Knight, Bishop, Rook, Queen],
        &[],
    ]
};

const ABSENT: u32 = u32::MAX;

/// Tables by piece as its own side sees it, padded so that a mask is enough to
/// stay inside.
struct Layout {
    /// Squares each piece attacks on an empty board.
    reach: [[u64; 64]; 16],
    /// First input of an attacker and its target, or `ABSENT`.
    first: [[u32; 16]; 16],
    /// Attacks of the same piece from lower squares.
    before: [[u32; 64]; 16],
}

const fn empty_board_reach(piece: Piece, from: usize) -> u64 {
    let (file, rank) = (from as i32 % 8, from as i32 / 8);
    let mut reach = 0;
    let mut to = 0;
    while to < 64 {
        let (files, ranks) = (to % 8 - file, to / 8 - rank);
        let (across, along) = (files.abs(), ranks.abs());
        let straight = across == 0 || along == 0;
        let attacks = match piece.kind() {
            Kind::Pawn => {
                let ahead = if matches!(piece.color(), Color::White) {
                    1
                } else {
                    -1
                };
                rank != 0 && rank != 7 && across == 1 && ranks == ahead
            }
            Kind::Knight => across * along == 2,
            Kind::Bishop => across == along,
            Kind::Rook => straight,
            Kind::Queen => straight || across == along,
            Kind::King => across <= 1 && along <= 1,
        };
        if attacks && to != from as i32 {
            reach |= 1 << to;
        }
        to += 1;
    }
    reach
}

static LAYOUT: Layout = {
    let mut layout = Layout {
        reach: [[0; 64]; 16],
        first: [[ABSENT; 16]; 16],
        before: [[0; 64]; 16],
    };
    let mut next = PAWN_INPUTS as u32;
    let mut number = 0;
    while number < 12 {
        // All kinds of the own side first, then those of the other.
        let kind = Piece::ALL[2 * (number % 6)].kind();
        let attacker = Piece::new(Color::ALL[number / 6], kind);
        let index = attacker.index();
        let mut attacks = 0;
        let mut from = 0;
        while from < 64 {
            let reach = empty_board_reach(attacker, from);
            layout.reach[index][from] = reach;
            layout.before[index][from] = attacks;
            attacks += reach.count_ones();
            from += 1;
        }
        let kinds = TARGETS[kind.index()];
        let mut target = 0;
        while target < 2 * kinds.len() {
            let color = Color::ALL[target / kinds.len()];
            let other = Piece::new(color, kinds[target % kinds.len()]);
            layout.first[index][other.index()] = next;
            next += attacks;
            target += 1;
        }
        number += 1;
    }
    assert!(next as usize == RELATION_INPUTS);
    layout
};

/// How one side looks at the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    side: Color,
    /// 7 when files are mirrored, otherwise 0.
    mirror: u8,
    area: u8,
}

impl View {
    pub fn of(king: Square, side: Color) -> Self {
        let rank = if side == Color::White {
            king.rank()
        } else {
            7 - king.rank()
        };
        let file = king.file().min(7 - king.file());
        let area = match rank {
            0 => file,
            1 => 4 + file,
            2 | 3 => 8 + file,
            4 | 5 => 12 + file / 2,
            _ => 14 + file / 2,
        };
        Self {
            side,
            mirror: if king.file() > 3 { 7 } else { 0 },
            area: area as u8,
        }
    }

    pub fn side(self) -> Color {
        self.side
    }

    /// Whether relations have the same numbers in both views.
    pub fn shares_relations(self, other: Self) -> bool {
        self.side == other.side && self.mirror == other.mirror
    }

    /// A number below `2 * KING_AREAS` for the views of one side.
    pub fn index(self) -> usize {
        (usize::from(self.area) * 2 + usize::from(self.mirror != 0)) % (2 * KING_AREAS)
    }

    #[inline(always)]
    fn square(self, square: Square) -> usize {
        let flip = if self.side == Color::White { 0 } else { 56 };
        (square.index() ^ flip ^ usize::from(self.mirror)) & 63
    }

    /// The input of a piece on a square, below `SQUARE_INPUTS`.
    #[inline(always)]
    pub fn piece(self, piece: Piece, square: Square) -> usize {
        let color = usize::from(piece.color() != self.side && piece.kind() != Kind::King);
        let area = usize::from(self.area) % KING_AREAS;
        area * AREA_INPUTS + color * 384 + piece.kind().index() * 64 + self.square(square)
    }

    /// The input of an attack, from `PAWN_INPUTS` to `RELATION_INPUTS`, if it has one.
    #[inline(always)]
    pub fn attack(self, attack: Attack) -> Option<usize> {
        // Neighbouring indices belong to the two colours of a kind.
        let seen = |piece: Piece| (piece.index() ^ self.side.index()) & 15;
        let (attacker, target) = (seen(attack.attacker), seen(attack.target));
        let (from, to) = (self.square(attack.from), self.square(attack.to));
        let first = LAYOUT.first[attacker][target];
        // Two of a kind attack each other; only one direction has an input.
        if first == ABSENT || attacker >> 1 == target >> 1 && to > from {
            return None;
        }
        let nearer = LAYOUT.reach[attacker][from] & ((1 << to) - 1);
        Some((first + LAYOUT.before[attacker][from] + nearer.count_ones()) as usize)
    }

    /// The input of two pawns, below `PAWN_INPUTS`.
    #[inline(always)]
    pub fn pawns(self, one: (Color, Square), other: (Color, Square)) -> usize {
        let number = |(color, square): (Color, Square)| {
            let color = usize::from(color != self.side);
            color * 48 + self.square(square).saturating_sub(8)
        };
        let (one, other) = (number(one), number(other));
        let (low, high) = (one.min(other), one.max(other));
        high * high.saturating_sub(1) / 2 + low
    }
}

/// The squares of pawns that form a pair with a pawn on `square`.
#[inline(always)]
pub const fn pair_files(square: Square) -> u64 {
    const FILE: u64 = 0x0101_0101_0101_0101;
    let own = FILE << square.file();
    let left = if square.file() > 0 { own >> 1 } else { 0 };
    let right = if square.file() < 7 { own << 1 } else { 0 };
    own | left | right
}

/// Calls `each` with every attack of one piece on another.
pub fn attacks(position: &Position, mut each: impl FnMut(Attack)) {
    let occupied = position.occupied();
    for from in Squares(occupied) {
        let Some(attacker) = position.piece_on(from) else {
            continue;
        };
        for to in Squares(position.attacks_from(from) & occupied) {
            if let Some(target) = position.piece_on(to) {
                each(Attack {
                    attacker,
                    from,
                    target,
                    to,
                });
            }
        }
    }
}

/// Calls `each` once with every pair of pawns.
pub fn pawn_pairs(position: &Position, mut each: impl FnMut(PawnPair)) {
    let mut pawns = position.kind(Kind::Pawn);
    while let Some(square) = Squares(pawns).next() {
        pawns &= pawns - 1;
        for other in Squares(pawns & pair_files(square)) {
            each([square, other].map(|square| colored(position, square)));
        }
    }
}

/// Calls `each` with every relation input of a view.
pub fn relations(position: &Position, view: View, mut each: impl FnMut(usize)) {
    attacks(position, |attack| {
        if let Some(input) = view.attack(attack) {
            each(input);
        }
    });
    pawn_pairs(position, |[one, other]| each(view.pawns(one, other)));
}

/// Two pawns with their colours.
pub type PawnPair = [(Color, Square); 2];

/// More relations than a single move can change.
pub type Inputs = List<u32, 192>;

/// Relations that disappear and appear between two positions.
#[derive(Clone)]
pub struct Changes {
    gone: Relations,
    new: Relations,
}

#[derive(Clone)]
struct Relations {
    attacks: Attacks,
    pairs: List<PawnPair, 64>,
}

impl Relations {
    const NONE: Self = Self {
        attacks: List::new(),
        pairs: List::new(),
    };

    /// Lists every pair with at least one pawn on `changed`.
    #[inline]
    fn find_pairs(&mut self, position: &Position, changed: u64) {
        self.pairs.clear();
        let mut pawns = position.kind(Kind::Pawn);
        for square in Squares(pawns & changed) {
            pawns &= !square.bit();
            for other in Squares(pawns & pair_files(square)) {
                self.pairs
                    .push([square, other].map(|square| colored(position, square)));
            }
        }
    }

    #[inline(always)]
    fn inputs(&self, view: View, inputs: &mut Inputs, mut each: impl FnMut(usize)) {
        for &attack in self.attacks.iter() {
            let input = view.attack(attack);
            let number = input.unwrap_or(0);
            each(number);
            inputs.push_if(input.is_some(), number as u32);
        }
        for &[one, other] in self.pairs.iter() {
            let number = view.pawns(one, other);
            each(number);
            inputs.push(number as u32);
        }
    }
}

#[inline(always)]
fn colored(position: &Position, square: Square) -> (Color, Square) {
    let black = position.color(Color::Black) & square.bit() != 0;
    (Color::ALL[usize::from(black)], square)
}

impl Changes {
    pub const NONE: Self = Self {
        gone: Relations::NONE,
        new: Relations::NONE,
    };

    /// `after` must be one move away.
    pub fn find(&mut self, before: &Position, after: &Position) {
        attack_changes(before, after, &mut self.gone.attacks, &mut self.new.attacks);
        let changed = before.changed(after);
        self.gone.find_pairs(before, changed);
        self.new.find_pairs(after, changed);
    }

    /// Lists the inputs that enter and leave a view. Each is shown to `each` at
    /// once.
    #[inline(always)]
    pub fn inputs(
        &self,
        view: View,
        entering: &mut Inputs,
        leaving: &mut Inputs,
        mut each: impl FnMut(usize),
    ) {
        self.new.inputs(view, entering, &mut each);
        self.gone.inputs(view, leaving, &mut each);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FENS: [&str; 5] = [
        position::STARTPOS,
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "rnbqkb1r/pp2pppp/3p1n2/8/3NP3/8/PPP2PPP/RNBQKB1R b KQkq - 1 5",
        "8/5pk1/4p1p1/3pP2p/3P1P1P/2r3P1/1R4K1/8 b - - 3 40",
        "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
    ];

    fn relations(position: &Position, view: View) -> Vec<usize> {
        let mut inputs = Vec::new();
        super::relations(position, view, |input| inputs.push(input));
        inputs.sort_unstable();
        inputs
    }

    fn squares(position: &Position, view: View) -> Vec<usize> {
        let mut inputs: Vec<_> = Squares(position.occupied())
            .map(|square| view.piece(position.piece_on(square).unwrap(), square))
            .collect();
        inputs.sort_unstable();
        inputs
    }

    #[test]
    fn no_input_belongs_to_two_attacks() {
        let mut owners = vec![0; RELATION_INPUTS];
        let view = View::of(Square::new(0), Color::White);
        for attacker in Piece::ALL {
            for target in Piece::ALL {
                for from in 0..64 {
                    for to in Squares(empty_board_reach(attacker, from)) {
                        let from = Square::new(from);
                        let attack = Attack {
                            attacker,
                            from,
                            target,
                            to,
                        };
                        if let Some(input) = view.attack(attack) {
                            owners[input] += 1;
                        }
                    }
                }
            }
        }
        assert!(owners[..PAWN_INPUTS].iter().all(|&count| count == 0));
        // Attacks between two of a kind keep unused inputs for one direction.
        assert!(owners.iter().all(|&count| count <= 1));
    }

    #[test]
    fn pairs_have_their_own_inputs() {
        let view = View::of(Square::new(0), Color::White);
        let mut seen = vec![false; PAWN_INPUTS];
        let pawns: Vec<_> = Color::ALL
            .into_iter()
            .flat_map(|color| (8..56).map(move |square| (color, Square::new(square))))
            .collect();
        for (index, &one) in pawns.iter().enumerate() {
            for &other in &pawns[..index] {
                let input = view.pawns(one, other);
                assert_eq!(input, view.pawns(other, one));
                let slot = &mut seen[input];
                assert!(!std::mem::replace(slot, true));
            }
        }
        assert!(seen.into_iter().all(|seen| seen));
    }

    /// The same position with colours, or files, exchanged.
    fn reflected(position: &Position, flip: usize, swap: bool) -> Position {
        let pieces = Squares(position.occupied()).map(|square| {
            let piece = position.piece_on(square).unwrap();
            let color = if swap { !piece.color() } else { piece.color() };
            let square = Square::new(square.index() ^ flip);
            (square, Piece::new(color, piece.kind()))
        });
        let side = if swap {
            !position.side()
        } else {
            position.side()
        };
        Position::from_pieces(pieces, side, 0, None, 0).unwrap()
    }

    #[test]
    fn a_reflected_board_looks_the_same() {
        for fen in FENS {
            let position = Position::from_fen(fen).unwrap();
            for (flip, swap) in [(56, true), (7, false), (63, true)] {
                let other = reflected(&position, flip, swap);
                for side in Color::ALL {
                    let seen = if swap { !side } else { side };
                    let view = View::of(position.king(side), side);
                    let same = View::of(other.king(seen), seen);
                    assert_eq!(squares(&position, view), squares(&other, same), "{fen}");
                    assert_eq!(relations(&position, view), relations(&other, same), "{fen}");
                }
            }
        }
    }

    #[test]
    fn inputs_stay_in_their_tables() {
        for king in 0..64 {
            for side in Color::ALL {
                let view = View::of(Square::new(king), side);
                assert!(view.index() < 2 * KING_AREAS);
                assert!(view.square(Square::new(king)) % 8 < 4);
                for piece in Piece::ALL {
                    for square in 0..64 {
                        assert!(view.piece(piece, Square::new(square)) < SQUARE_INPUTS);
                    }
                }
            }
        }
    }
}
