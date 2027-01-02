//! Akimbo's network: 768 piece-square inputs per king area, one hidden layer of
//! 1024 for each side, squared clipped activation, one output.

use position::{Color, Kind, Observer, Piece, Position, Square, Squares};

use crate::simd;

const WIDTH: usize = 1024;
const KING_AREAS: usize = 4;
/// Quantisation of the hidden layer and of the output weights.
const HIDDEN_ONE: i32 = 255;
const OUTPUT_ONE: i32 = 64;
const CENTIPAWNS: i32 = 400;

#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Layer([i16; WIDTH]);

/// Field order and padding are those of the published file.
#[repr(C)]
struct Weights {
    inputs: [Layer; 768 * KING_AREAS],
    bias: Layer,
    /// For the side to move, then for the opponent.
    outputs: [Layer; 2],
    output_bias: i16,
}

// SAFETY: the sizes are equal, or this would not compile, and all fields are
// integers, for which every bit pattern is valid.
static WEIGHTS: Weights =
    unsafe { std::mem::transmute(*include_bytes!("../../../networks/ak_default.bin")) };

/// The network keeps one weight set per area of the king, seen from its own side
/// and mirrored so that the king is always on the queen's half.
fn king_area(king: Square) -> usize {
    match (king.rank(), king.file().min(7 - king.file())) {
        (0, 0 | 1) => 0,
        (0, _) => 1,
        (1, _) => 2,
        _ => 3,
    }
}

/// How one side looks at the board, which decides where every piece's input is.
#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    side: Color,
    mirror: u8,
    area: u8,
}

impl View {
    const COUNT: usize = 2 * KING_AREAS;

    fn of(position: &Position, side: Color) -> Self {
        let king = position.king(side);
        let king = if side == Color::White {
            king
        } else {
            king.flip_rank()
        };
        Self {
            side,
            mirror: if king.file() > 3 { 7 } else { 0 },
            area: king_area(king) as u8,
        }
    }

    fn index(self) -> usize {
        (usize::from(self.area) * 2 + usize::from(self.mirror != 0)) % Self::COUNT
    }

    #[inline]
    fn input(self, piece: Piece, square: Square) -> &'static Layer {
        let flip = if self.side == Color::White { 0 } else { 56 };
        let square = square.index() ^ flip ^ usize::from(self.mirror & 7);
        let color = usize::from(piece.color() != self.side);
        let area = usize::from(self.area) % KING_AREAS;
        &WEIGHTS.inputs[area * 768 + color * 384 + piece.kind().index() * 64 + square]
    }
}

/// `to = from + added - removed`, with everything kept in registers.
#[inline]
fn combine<const ADDED: usize, const REMOVED: usize>(
    from: &Layer,
    to: &mut Layer,
    added: [&Layer; ADDED],
    removed: [&Layer; REMOVED],
) {
    let added = added.map(|layer| layer.0.as_chunks().0);
    let removed = removed.map(|layer| layer.0.as_chunks().0);
    let target = to.0.as_chunks_mut().0;
    for (block, (source, target)) in from.0.as_chunks().0.iter().zip(target).enumerate() {
        let mut value = simd::load(source);
        for layer in added {
            value = simd::add(value, simd::load(&layer[block]));
        }
        for layer in removed {
            value = simd::sub(value, simd::load(&layer[block]));
        }
        simd::store(target, value);
    }
}

fn change(layer: &mut Layer, input: &Layer, operation: fn(simd::I16s, simd::I16s) -> simd::I16s) {
    let target = layer.0.as_chunks_mut().0;
    for (target, source) in target.iter_mut().zip(input.0.as_chunks().0) {
        simd::store(target, operation(simd::load(target), simd::load(source)));
    }
}

/// Pieces a move placed and lifted: at most two of each.
#[derive(Clone, Copy)]
struct Changes {
    placed: [(Piece, Square); 2],
    lifted: [(Piece, Square); 2],
    placed_count: u8,
    lifted_count: u8,
}

impl Changes {
    const NONE: Self = Self {
        placed: [(Piece::WhitePawn, Square::new(0)); 2],
        lifted: [(Piece::WhitePawn, Square::new(0)); 2],
        placed_count: 0,
        lifted_count: 0,
    };

    #[inline]
    fn apply(&self, view: View, from: &Layer, to: &mut Layer) {
        let input = |change: (Piece, Square)| view.input(change.0, change.1);
        let (placed, lifted) = (self.placed.map(input), self.lifted.map(input));
        match (self.placed_count, self.lifted_count) {
            (0, 0) => *to = *from,
            (1, 1) => combine(from, to, [placed[0]], [lifted[0]]),
            (1, _) => combine(from, to, [placed[0]], lifted),
            _ => combine(from, to, placed, lifted),
        }
    }
}

impl Observer for Changes {
    #[inline]
    fn place(&mut self, _: &Position, piece: Piece, square: Square) {
        self.placed[usize::from(self.placed_count & 1)] = (piece, square);
        self.placed_count += 1;
    }

    #[inline]
    fn lift(&mut self, _: &Position, piece: Piece, square: Square) {
        self.lifted[usize::from(self.lifted_count & 1)] = (piece, square);
        self.lifted_count += 1;
    }
}

/// The hidden layer at one ply of the search, computed only when asked for.
#[derive(Clone)]
struct Ply {
    layers: [Layer; 2],
    ready: [bool; 2],
    views: [View; 2],
    changes: Changes,
}

/// The last layer computed for a view, with the pieces it stands for.
#[derive(Clone)]
struct Remembered {
    layer: Layer,
    pieces: [u64; 12],
}

/// Evaluates positions along one line of play.
pub struct Evaluator {
    plies: Box<[Ply]>,
    ply: usize,
    remembered: Box<[[Remembered; View::COUNT]]>,
}

impl Evaluator {
    pub fn new(max_ply: usize) -> Self {
        let ply = Ply {
            layers: [WEIGHTS.bias; 2],
            ready: [false; 2],
            views: Color::ALL.map(|side| View {
                side,
                mirror: 0,
                area: 0,
            }),
            changes: Changes::NONE,
        };
        let remembered = Remembered {
            layer: WEIGHTS.bias,
            pieces: [0; 12],
        };
        Self {
            plies: vec![ply; max_ply + 1].into_boxed_slice(),
            ply: 0,
            remembered: vec![std::array::from_fn(|_| remembered.clone()); 2].into_boxed_slice(),
        }
    }

    /// The value of a single position.
    pub fn of(position: &Position) -> i32 {
        let mut evaluator = Self::new(0);
        evaluator.reset(position);
        evaluator.evaluate(position)
    }

    pub fn reset(&mut self, position: &Position) {
        self.ply = 0;
        let root = &mut self.plies[0];
        root.ready = [false; 2];
        root.views = Color::ALL.map(|side| View::of(position, side));
    }

    /// Plays `mv` on `position` and follows it.
    #[inline]
    pub fn play(&mut self, position: &Position, mv: position::Move) -> Position {
        let views = self.plies[self.ply].views;
        self.ply += 1;
        let ply = &mut self.plies[self.ply];
        ply.changes = Changes::NONE;
        let next = position.play(mv, &mut ply.changes);
        ply.ready = [false; 2];
        ply.views = views;
        let mover = position.side();
        if position.kind(Kind::King) & mv.from().bit() != 0 {
            ply.views[mover.index()] = View::of(&next, mover);
        }
        next
    }

    /// Follows a passed turn, which changes no input.
    pub fn pass(&mut self) {
        let views = self.plies[self.ply].views;
        self.ply += 1;
        let ply = &mut self.plies[self.ply];
        ply.changes = Changes::NONE;
        ply.ready = [false; 2];
        ply.views = views;
    }

    #[inline]
    pub fn back(&mut self) {
        self.ply -= 1;
    }

    /// Value for the side to move, in centipawns.
    pub fn evaluate(&mut self, position: &Position) -> i32 {
        for side in Color::ALL {
            self.prepare(position, side);
        }
        let layers = &self.plies[self.ply].layers;
        let us = position.side();
        output(&layers[us.index()], &layers[(!us).index()])
    }

    fn prepare(&mut self, position: &Position, side: Color) {
        let index = side.index();
        let view = self.plies[self.ply].views[index];
        let mut known = self.ply;
        while !self.plies[known].ready[index] {
            if known == 0 || self.plies[known - 1].views[index] != view {
                return self.recall(position, view);
            }
            known -= 1;
        }
        for ply in known..self.ply {
            let (before, after) = self.plies.split_at_mut(ply + 1);
            let (from, to) = (&before[ply], &mut after[0]);
            to.changes
                .apply(view, &from.layers[index], &mut to.layers[index]);
            to.ready[index] = true;
        }
    }

    /// Starts from the last layer seen from this view and corrects the difference.
    fn recall(&mut self, position: &Position, view: View) {
        let index = view.side.index();
        let known = &mut self.remembered[index][view.index()];
        for piece in Piece::ALL {
            let now = position.pieces(piece.color(), piece.kind());
            let before = std::mem::replace(&mut known.pieces[piece.index()], now);
            for square in Squares(now & !before) {
                change(&mut known.layer, view.input(piece, square), simd::add);
            }
            for square in Squares(before & !now) {
                change(&mut known.layer, view.input(piece, square), simd::sub);
            }
        }
        let ply = &mut self.plies[self.ply];
        ply.layers[index] = known.layer;
        ply.ready[index] = true;
    }
}

/// Clips to 0..=255, squares, and sums by weight. The input times its weight fits
/// 16 bits, which the tests check for this network.
fn weigh(layer: &Layer, weights: &Layer) -> i32 {
    let mut sum = simd::zero();
    for (values, weights) in layer.0.as_chunks().0.iter().zip(weights.0.as_chunks().0) {
        let values = simd::clamp(simd::load(values), HIDDEN_ONE as i16);
        let weighted = simd::multiply_low(values, simd::load(weights));
        sum = simd::add_wide(sum, simd::multiply_pairs(values, weighted));
    }
    simd::total(sum)
}

fn output(us: &Layer, them: &Layer) -> i32 {
    let sum = weigh(us, &WEIGHTS.outputs[0]) + weigh(them, &WEIGHTS.outputs[1]);
    (sum / HIDDEN_ONE + i32::from(WEIGHTS.output_bias)) * CENTIPAWNS / (HIDDEN_ONE * OUTPUT_ONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The network written out as its definition, one input at a time.
    fn by_definition(position: &Position) -> i32 {
        let layer = |side: Color| {
            let view = View::of(position, side);
            let mut layer = WEIGHTS.bias.0.map(i32::from);
            for piece in Piece::ALL {
                for square in Squares(position.pieces(piece.color(), piece.kind())) {
                    for (sum, weight) in layer.iter_mut().zip(view.input(piece, square).0) {
                        *sum += i32::from(weight);
                    }
                }
            }
            layer.map(|value| value.clamp(0, HIDDEN_ONE))
        };
        let us = position.side();
        let sum: i32 = [us, !us]
            .into_iter()
            .zip(&WEIGHTS.outputs)
            .map(|(side, weights)| {
                let terms = layer(side).into_iter().zip(weights.0);
                terms
                    .map(|(value, weight)| value * value * i32::from(weight))
                    .sum::<i32>()
            })
            .sum();
        (sum / 255 + i32::from(WEIGHTS.output_bias)) * 400 / (255 * 64)
    }

    #[test]
    fn weights_leave_room_for_sixteen_bit_products() {
        let weights = WEIGHTS.outputs.iter().flat_map(|layer| layer.0);
        let largest = weights.map(|weight| i32::from(weight).abs()).max().unwrap();
        assert!(largest * HIDDEN_ONE <= i32::from(i16::MAX), "{largest}");
    }

    #[test]
    fn following_random_games_matches_the_definition() {
        for (game, fen) in [
            position::STARTPOS,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
            "8/2P2k2/8/8/4p3/8/3P1K2/8 w - - 0 1",
        ]
        .into_iter()
        .enumerate()
        {
            let mut evaluator = Evaluator::new(8);
            let mut state = game as u64 + 7;
            let mut root = Position::from_fen(fen).unwrap();
            // Short lines from a moving root, evaluated at some plies only.
            for _ in 0..60 {
                evaluator.reset(&root);
                let mut line = root;
                let mut next_root = None;
                for ply in 0..8 {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    if state & 3 == 0 {
                        assert_eq!(
                            evaluator.evaluate(&line),
                            by_definition(&line),
                            "{}",
                            line.to_fen()
                        );
                    }
                    let moves = line.legal_moves();
                    if moves.is_empty() {
                        break;
                    }
                    line = evaluator.play(&line, moves[(state >> 8) as usize % moves.len()]);
                    if ply == 0 {
                        next_root = Some(line);
                    }
                }
                assert_eq!(evaluator.evaluate(&line), by_definition(&line));
                let Some(next) = next_root else { break };
                root = next;
            }
        }
    }

    #[test]
    fn a_side_that_is_a_queen_up_is_winning() {
        let value = |fen| Evaluator::of(&Position::from_fen(fen).unwrap());
        assert!(value("4k3/pppppppp/8/8/8/8/PPPPPPPP/3QK3 w - - 0 1") > 400);
        assert!(value("4k3/pppppppp/8/8/8/8/PPPPPPPP/3QK3 b - - 0 1") < -400);
    }
}
