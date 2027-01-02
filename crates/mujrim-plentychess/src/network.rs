//! The PlentyChess network: inputs for pieces on squares and for relations
//! between them, 640 sums for each side, then three small layers chosen by the
//! number of pieces.

use std::sync::OnceLock;

use adapter::memory::{Plain, Zeroable, ZeroedBox};
use adapter::network::{self, Arranged};
use position::{Color, List, Piece, Position, Squares};

use crate::inputs::{self, Changes, Inputs, KING_AREAS, RELATION_INPUTS, SQUARE_INPUTS, View};
use crate::simd::{
    Active, GROUPS, HALF, SECOND, SmallWeights, Sums, WIDTH, activate, combine, combine_small,
    multiply_sparse, nonzero_groups, prefetch,
};

const THIRD: usize = 32;
/// Everything the last layer sees: the third layer, then what that one sees.
const LAST: usize = THIRD + 2 * SECOND;
const OUTPUTS: usize = 8;
/// The published scale is 287. Scores this size suit the margins of the search.
const CENTIPAWNS: f32 = 350.0;
/// Undoes the integer scaling: two clipped values of 255 shifted by nine bits,
/// times weights of 64.
const TO_FLOAT: f32 = 512.0 / (255 * 255 * 64) as f32;

#[repr(C, align(64))]
struct Aligned<T>(T);

/// Weights of the small layers are grouped by the chosen set, those of the second
/// layer also by four neighbouring inputs, as the product reads them.
#[repr(C)]
struct Weights {
    squares: [Sums; SQUARE_INPUTS],
    relations: [SmallWeights; RELATION_INPUTS],
    bias: Sums,
    second: Aligned<[[[i8; 4 * SECOND]; GROUPS]; OUTPUTS]>,
    second_bias: Aligned<[[f32; SECOND]; OUTPUTS]>,
    third: Aligned<[[[f32; THIRD]; 2 * SECOND]; OUTPUTS]>,
    third_bias: Aligned<[[f32; THIRD]; OUTPUTS]>,
    last: Aligned<[[f32; LAST]; OUTPUTS]>,
    last_bias: Aligned<[f32; OUTPUTS]>,
}

// SAFETY: all fields are numbers.
unsafe impl Zeroable for Weights {}
// SAFETY: as above, and every bit pattern is a number.
unsafe impl Plain for Weights {}

pub const FILE: adapter::network::NetworkFile = adapter::network::NetworkFile {
    name: "0178r.bin",
    bytes: 47_804_242,
    sha256: "663e0531ac71c6c7c6d3bc4f1fac923bf69136f9786fa1da5c4ac25382aee54b",
};

/// SHA-256 of [`Weights`] as they lie in memory.
const ARRANGED: &str = "5cedef19778f1bb784e181fc013543127d1fdcde227795710b1a48f6e53d79cd";

/// The weights, prepared on first use and kept until the program ends.
fn weights() -> Result<&'static Weights, String> {
    static LOADED: OnceLock<Result<Arranged<Weights>, String>> = OnceLock::new();
    let arrange = || {
        #[cfg(any(test, feature = "embedded-network"))]
        let content = include_bytes!("../../../networks/0178r.bin");
        #[cfg(not(any(test, feature = "embedded-network")))]
        let content = FILE.read()?;
        Weights::unpack(content.as_ref()).map_err(|error| format!("{}: {error}", FILE.name))
    };
    let load = || {
        if cfg!(test) {
            return arrange().map(Arranged::Own);
        }
        network::arranged(FILE.name, ARRANGED, arrange)
    };
    LOADED.get_or_init(load).as_deref().map_err(Clone::clone)
}

/// Reads numbers written seven bits at a time, lowest first. The top bit says that
/// more follow.
struct Packed<'a>(std::slice::Iter<'a, u8>);

impl Packed<'_> {
    /// The bits and how many there are.
    fn bits(&mut self) -> Result<(u64, u32), String> {
        let (mut value, mut count) = (0, 0);
        loop {
            let &byte = self.0.next().ok_or("the file ends too early")?;
            value |= u64::from(byte & 0x7F) << count;
            count += 7;
            if byte & 0x80 == 0 {
                return Ok((value, count));
            }
            if count > 28 {
                return Err("a number is too long".to_owned());
            }
        }
    }

    /// A whole number, whose highest bit is its sign.
    fn whole(&mut self) -> Result<i32, String> {
        let (value, count) = self.bits()?;
        let unused = u64::BITS - count;
        Ok(((value << unused) as i64 >> unused) as i32)
    }

    fn fill_i16(&mut self, target: &mut [i16]) -> Result<(), String> {
        for value in target {
            *value = self.whole()? as i16;
        }
        Ok(())
    }

    /// The bits of a float are packed like a whole number.
    fn float(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.bits()?.0 as u32))
    }

    fn fill_f32(&mut self, target: &mut [f32]) -> Result<(), String> {
        for value in target {
            *value = self.float()?;
        }
        Ok(())
    }
}

impl Weights {
    fn unpack(content: &[u8]) -> Result<ZeroedBox<Self>, String> {
        let mut network = ZeroedBox::<Self>::new();
        let weights = &mut *network;
        let mut file = Packed(content.iter());
        for row in &mut weights.squares {
            file.fill_i16(&mut row.0)?;
        }
        for row in &mut weights.relations {
            for weight in &mut row.0 {
                *weight = file.whole()? as i8;
            }
        }
        file.fill_i16(&mut weights.bias.0)?;
        // The small layers are listed by input first, then by set.
        for input in 0..WIDTH {
            for set in &mut weights.second.0 {
                for output in 0..SECOND {
                    set[input / 4][4 * output + input % 4] = file.whole()? as i8;
                }
            }
        }
        file.fill_f32(weights.second_bias.0.as_flattened_mut())?;
        for input in 0..2 * SECOND {
            for set in &mut weights.third.0 {
                file.fill_f32(&mut set[input])?;
            }
        }
        file.fill_f32(weights.third_bias.0.as_flattened_mut())?;
        for input in 0..LAST {
            for set in &mut weights.last.0 {
                set[input] = file.float()?;
            }
        }
        file.fill_f32(&mut weights.last_bias.0)?;
        if !file.0.as_slice().is_empty() {
            return Err("the file has more weights than the network".to_owned());
        }
        Ok(network)
    }
}

/// The output layers for a number of pieces on the board.
fn output_set(pieces: u32) -> usize {
    (pieces.saturating_sub(2) / 4) as usize % OUTPUTS
}

/// One ply of the line being searched.
#[derive(Clone)]
struct Ply {
    position: Position,
    views: [View; 2],
    squares: [Sums; 2],
    relations: [Sums; 2],
    squares_ready: [bool; 2],
    relations_ready: [bool; 2],
    /// Relations that differ from the ply before, once somebody asked.
    changes: Changes,
    changes_known: bool,
}

/// The last piece-square sums for a view, with the pieces they stand for.
#[derive(Clone)]
struct Remembered {
    sums: Sums,
    pieces: [u64; 12],
}

/// Evaluates positions along one line of play. Nothing is computed for a
/// position until its value is asked for.
pub struct Evaluator {
    weights: &'static Weights,
    plies: Box<[Ply]>,
    ply: usize,
    remembered: Box<[[Remembered; 2 * KING_AREAS]]>,
}

impl Evaluator {
    pub fn new(max_ply: usize) -> Result<Self, String> {
        let weights = weights()?;
        let position = Position::from_fen(position::STARTPOS)?;
        let zero = Sums([0; WIDTH]);
        let ply = Ply {
            position,
            views: Color::ALL.map(|side| View::of(position.king(side), side)),
            squares: [zero; 2],
            relations: [zero; 2],
            squares_ready: [false; 2],
            relations_ready: [false; 2],
            changes: Changes::NONE,
            changes_known: false,
        };
        let remembered = Remembered {
            sums: weights.bias,
            pieces: [0; 12],
        };
        Ok(Self {
            weights,
            plies: vec![ply; max_ply + 1].into_boxed_slice(),
            ply: 0,
            remembered: vec![std::array::from_fn(|_| remembered.clone()); 2].into_boxed_slice(),
        })
    }

    /// The value of a single position.
    pub fn of(position: &Position) -> Result<i32, String> {
        let mut evaluator = Self::new(0)?;
        evaluator.reset(position);
        Ok(evaluator.evaluate())
    }

    pub fn reset(&mut self, position: &Position) {
        self.ply = 0;
        self.enter(position);
    }

    /// Follows the search to the position after a move or a passed turn.
    #[inline]
    pub fn follow(&mut self, position: &Position) {
        self.ply += 1;
        self.enter(position);
    }

    #[inline]
    fn enter(&mut self, position: &Position) {
        let ply = &mut self.plies[self.ply];
        ply.position = *position;
        ply.views = Color::ALL.map(|side| View::of(position.king(side), side));
        ply.squares_ready = [false; 2];
        ply.relations_ready = [false; 2];
        ply.changes_known = false;
    }

    #[inline]
    pub fn back(&mut self) {
        self.ply -= 1;
    }

    /// Value of the current position for the side to move, in centipawns.
    pub fn evaluate(&mut self) -> i32 {
        for side in Color::ALL {
            self.prepare_relations(side);
            self.prepare_squares(side);
        }
        let ply = &self.plies[self.ply];
        let us = ply.position.side();
        let mut active = Active([0; WIDTH]);
        for (side, output) in [us, !us]
            .into_iter()
            .zip(active.0.as_chunks_mut::<HALF>().0)
        {
            let index = side.index();
            activate(&ply.squares[index], &ply.relations[index], output);
        }
        let set = output_set(ply.position.occupied().count_ones());
        (output(self.weights, &active, set) * CENTIPAWNS) as i32
    }

    fn prepare_squares(&mut self, side: Color) {
        let index = side.index();
        let view = self.plies[self.ply].views[index];
        let mut known = self.ply;
        while !self.plies[known].squares_ready[index] {
            if known == 0 || self.plies[known - 1].views[index] != view {
                return self.recall(view);
            }
            known -= 1;
        }
        let weights = self.weights;
        for ply in known + 1..=self.ply {
            let (before, after) = self.plies.split_at_mut(ply);
            let (before, after) = (&before[ply - 1], &mut after[0]);
            let (mut added, mut removed) = (List::<u32, 2>::new(), List::<u32, 2>::new());
            for square in Squares(before.position.changed(&after.position)) {
                if let Some(piece) = before.position.piece_on(square) {
                    removed.push(view.piece(piece, square) as u32);
                }
                if let Some(piece) = after.position.piece_on(square) {
                    added.push(view.piece(piece, square) as u32);
                }
            }
            let (from, to) = (&before.squares[index], &mut after.squares[index]);
            combine(from, to, &weights.squares, &added, &removed);
            after.squares_ready[index] = true;
        }
    }

    /// Starts from the last sums seen from this view and corrects the difference.
    fn recall(&mut self, view: View) {
        let index = view.side().index();
        let ply = &mut self.plies[self.ply];
        let known = &mut self.remembered[index][view.index()];
        let (mut added, mut removed) = (List::<u32, 32>::new(), List::<u32, 32>::new());
        for piece in Piece::ALL {
            let now = ply.position.pieces(piece.color(), piece.kind());
            let before = std::mem::replace(&mut known.pieces[piece.index()], now);
            for square in Squares(now & !before) {
                added.push(view.piece(piece, square) as u32);
            }
            for square in Squares(before & !now) {
                removed.push(view.piece(piece, square) as u32);
            }
        }
        let sums = &mut ply.squares[index];
        combine(&known.sums, sums, &self.weights.squares, &added, &removed);
        known.sums = *sums;
        ply.squares_ready[index] = true;
    }

    fn prepare_relations(&mut self, side: Color) {
        let index = side.index();
        let view = self.plies[self.ply].views[index];
        let mut known = self.ply;
        while !self.plies[known].relations_ready[index] {
            if known == 0 || !self.plies[known - 1].views[index].shares_relations(view) {
                return self.count_relations(view);
            }
            known -= 1;
        }
        let weights = self.weights;
        for ply in known + 1..=self.ply {
            let (before, after) = self.plies.split_at_mut(ply);
            let (before, after) = (&before[ply - 1], &mut after[0]);
            if !after.changes_known {
                after.changes.find(&before.position, &after.position);
                after.changes_known = true;
            }
            let ask = |input: usize| prefetch(&weights.relations[input]);
            let (mut added, mut removed) = (Inputs::new(), Inputs::new());
            after.changes.inputs(view, &mut added, &mut removed, ask);
            let (from, to) = (&before.relations[index], &mut after.relations[index]);
            combine_small(from, to, &weights.relations, &added, &removed);
            after.relations_ready[index] = true;
        }
    }

    /// Adds up all relations from nothing.
    fn count_relations(&mut self, view: View) {
        let ply = &mut self.plies[self.ply];
        let weights = self.weights;
        // Positions set up by hand may hold more relations than fit at once.
        const MOST: usize = 64;
        let mut rows = List::<u32, MOST>::new();
        let mut sums = Sums([0; WIDTH]);
        inputs::relations(&ply.position, view, |input| {
            if rows.len() == MOST {
                let partial = sums;
                combine_small(&partial, &mut sums, &weights.relations, &rows, &[]);
                rows.clear();
            }
            rows.push(input as u32);
        });
        let index = view.side().index();
        let to = &mut ply.relations[index];
        combine_small(&sums, to, &weights.relations, &rows, &[]);
        ply.relations_ready[index] = true;
    }
}

/// `a * b + c`, in one step where the CPU has one.
#[inline(always)]
fn fused(a: f32, b: f32, c: f32) -> f32 {
    if cfg!(any(target_feature = "fma", target_feature = "neon")) {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// The three layers behind the sums.
fn output(weights: &Weights, active: &Active, set: usize) -> f32 {
    let set = set % OUTPUTS;
    let mut groups = [0; GROUPS];
    let count = nonzero_groups(active, &mut groups);
    let groups = &groups[..count.min(GROUPS)];
    let sums = multiply_sparse(active, groups, &weights.second.0[set]);
    let bias = &weights.second_bias.0[set];
    // The outputs of this layer count as they are and squared.
    let mut second = [0f32; 2 * SECOND];
    for (i, (sum, bias)) in sums.into_iter().zip(bias).enumerate() {
        let value = fused(sum as f32, TO_FLOAT, *bias);
        second[i] = value.clamp(0.0, 1.0);
        second[i + SECOND] = (value * value).min(1.0);
    }

    let mut third = weights.third_bias.0[set];
    for (input, row) in second.iter().zip(&weights.third.0[set]) {
        for (sum, weight) in third.iter_mut().zip(row) {
            *sum = fused(*weight, *input, *sum);
        }
    }

    // Four rows of sixteen, folded in halves.
    let last = &weights.last.0[set];
    let clipped = |i: usize| third[i].clamp(0.0, 1.0);
    let mut lanes: [f32; 16] = std::array::from_fn(|i| {
        let first = last[i] * (clipped(i) * clipped(i));
        let sum = fused(last[i + 16], clipped(i + 16) * clipped(i + 16), first);
        let sum = fused(last[i + 32], second[i], sum);
        fused(last[i + 48], second[i + 16], sum)
    });
    let mut half = 8;
    while half > 0 {
        for lane in 0..half {
            lanes[lane] += lanes[lane + half];
        }
        half /= 2;
    }
    lanes[0] + weights.last_bias.0[set]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::plain;

    /// The network written out as its definition, one input at a time.
    fn by_definition(position: &Position, scale: f32) -> i32 {
        let weights = weights().unwrap();
        let mut active = Active([0; WIDTH]);
        let us = position.side();
        for (side, output) in [us, !us].into_iter().zip(active.0.as_chunks_mut().0) {
            let view = View::of(position.king(side), side);
            let (mut squares, mut relations) = (weights.bias, Sums([0; WIDTH]));
            for square in Squares(position.occupied()) {
                let piece = position.piece_on(square).unwrap();
                let row = &weights.squares[view.piece(piece, square)];
                squares
                    .0
                    .iter_mut()
                    .zip(row.0)
                    .for_each(|(sum, weight)| *sum += weight);
            }
            inputs::relations(position, view, |input| {
                let sums = relations.0.iter_mut().zip(weights.relations[input].0);
                sums.for_each(|(sum, weight)| *sum += i16::from(weight));
            });
            plain::activate(&squares, &relations, output);
        }
        let value = output(
            weights,
            &active,
            output_set(position.occupied().count_ones()),
        );
        (value * scale) as i32
    }

    #[test]
    fn the_arranged_weights_have_the_digest_they_are_stored_under() {
        assert_eq!(network::digest_of(weights().unwrap()), ARRANGED);
    }

    #[test]
    fn following_random_games_matches_the_definition() {
        let mut evaluator = Evaluator::new(8).unwrap();
        for (game, fen) in [
            position::STARTPOS,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
            "8/2P2k2/8/8/4p3/8/3P1K2/8 w - - 0 1",
            "QQQQQQQ1/QQQQQQQ1/8/8/k7/8/8/K7 b - - 0 1",
        ]
        .into_iter()
        .enumerate()
        {
            let mut state = game as u64 + 7;
            let mut root = Position::from_fen(fen).unwrap();
            // Short lines from a moving root, evaluated at some plies only.
            for _ in 0..40 {
                evaluator.reset(&root);
                let mut line = root;
                let mut next_root = None;
                for ply in 0..8 {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    if state & 3 == 0 {
                        assert_eq!(
                            evaluator.evaluate(),
                            by_definition(&line, CENTIPAWNS),
                            "{}",
                            line.to_fen()
                        );
                    }
                    let moves = line.legal_moves();
                    if moves.is_empty() {
                        break;
                    }
                    line = if state >> 60 == 0 && !line.in_check() {
                        line.pass()
                    } else {
                        line.play(moves[(state >> 8) as usize % moves.len()], &mut ())
                    };
                    evaluator.follow(&line);
                    if ply == 0 {
                        next_root = Some(line);
                    }
                }
                assert_eq!(evaluator.evaluate(), by_definition(&line, CENTIPAWNS));
                let Some(next) = next_root else { break };
                root = next;
            }
        }
    }

    #[test]
    fn published_values_are_reproduced() {
        // From PlentyChess 8.
        for (fen, value) in [
            (position::STARTPOS, 45),
            (
                "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
                -535,
            ),
            ("8/5pk1/4p1p1/3pP2p/3P1P1P/2r3P1/1R4K1/8 b - - 3 40", -1),
            ("4k3/8/8/8/8/8/4P3/4K3 w - - 0 1", 49),
            ("8/8/2k5/2n5/8/4Q3/4K3/8 b - - 0 1", -1619),
        ] {
            let position = Position::from_fen(fen).unwrap();
            assert_eq!(by_definition(&position, 287.0), value, "{fen}");
        }
    }

    #[test]
    fn damaged_files_are_reported() {
        let content = include_bytes!("../../../networks/0178r.bin");
        assert!(Weights::unpack(&content[..content.len() - 1]).is_err());
    }
}
