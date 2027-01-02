//! The network: two sets of sums for each side, one for pieces on squares and
//! one for relations between pieces, then three small layers chosen by the
//! number of pieces on the board.

use std::sync::OnceLock;

use adapter::memory::{Plain, Zeroable, ZeroedBox};
use position::{Color, List, Piece, Position, Squares};

use crate::inputs::{self, Changes, Inputs, KING_AREAS, RELATION_INPUTS, SQUARE_INPUTS, View};
use crate::simd::{
    Active, GROUPS, SmallWeights, Sums, activate, combine, combine_small, multiply_sparse,
    nonzero_groups, prefetch,
};

pub use crate::simd::{HALF, SECOND, WIDTH};

pub const THIRD: usize = 32;
/// Copies of the layers behind the sums.
pub const OUTPUTS: usize = 8;
/// Weight of one in the first layer.
pub const FIRST_ONE: i32 = 255;
/// Weight of one in the second layer.
pub const SECOND_ONE: i32 = 64;
/// Products of the first layer lose this many bits to fit a byte.
pub const PRODUCT_SHIFT: i32 = 9;
const TO_FLOAT: f32 = (1 << PRODUCT_SHIFT) as f32 / (FIRST_ONE * FIRST_ONE * SECOND_ONE) as f32;
/// Centipawns for an output of one.
pub const CENTIPAWNS: f32 = 400.0;

/// Name of the network file the engine looks for.
pub const FILE: &str = "ateed.nnue";
const MAGIC: [u8; 8] = *b"ATEED002";
const WRONG_FORMAT: &str = "this is not an Ateed network of the current format";

#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub struct Aligned<T>(pub T);

/// The weights as they are stored in a file.
#[repr(C)]
pub struct Weights {
    magic: Aligned<[u8; 8]>,
    pub squares: [Sums; SQUARE_INPUTS],
    pub relations: [SmallWeights; RELATION_INPUTS],
    pub bias: Sums,
    /// By groups of four values, as the sparse product reads them.
    pub second: Aligned<[[[i8; 4 * SECOND]; GROUPS]; OUTPUTS]>,
    pub second_bias: Aligned<[[f32; SECOND]; OUTPUTS]>,
    /// The second layer's values clipped, then their squares clipped.
    pub third: Aligned<[[[f32; THIRD]; 2 * SECOND]; OUTPUTS]>,
    pub third_bias: Aligned<[[f32; THIRD]; OUTPUTS]>,
    pub last: Aligned<[[f32; THIRD]; OUTPUTS]>,
    pub last_bias: Aligned<[f32; OUTPUTS]>,
}

// SAFETY: all fields are numbers.
unsafe impl Zeroable for Weights {}

// SAFETY: as above, and every bit pattern is a number.
unsafe impl Plain for Weights {}

/// The network in the program itself. The system brings it into memory with the code, once for all
/// engines that run.
#[cfg(feature = "embedded-network")]
fn embedded() -> &'static Weights {
    static CONTENT: Aligned<[u8; size_of::<Weights>()]> =
        Aligned(*include_bytes!("../../../nnue/ateed.nnue"));
    const {
        assert!(align_of::<Weights>() == align_of::<Aligned<u8>>());
    }
    // SAFETY: the size and the alignment are those of the weights, and all fields are numbers, for
    // which every bit pattern is valid.
    unsafe { &*CONTENT.0.as_ptr().cast() }
}

/// The weights in the program, unless somebody chose others.
#[cfg(all(not(test), feature = "embedded-network"))]
fn weights() -> Result<&'static Weights, String> {
    use adapter::memory::Mapped;

    static CHOSEN: OnceLock<Result<Option<Mapped<Weights>>, String>> = OnceLock::new();
    let chosen = CHOSEN.get_or_init(|| adapter::network::open_chosen(FILE));
    let weights = match chosen {
        Ok(Some(network)) => network,
        Ok(None) => embedded(),
        Err(error) => return Err(error.clone()),
    };
    if weights.magic.0 == MAGIC {
        Ok(weights)
    } else {
        Err(WRONG_FORMAT.to_owned())
    }
}

/// The weights, opened on first use and kept until the program ends.
#[cfg(all(not(test), not(feature = "embedded-network")))]
fn weights() -> Result<&'static Weights, String> {
    use adapter::memory::Mapped;

    static LOADED: OnceLock<Result<Mapped<Weights>, String>> = OnceLock::new();
    let load = || {
        let network = adapter::network::open_named::<Weights>(FILE)?;
        if network.magic.0 != MAGIC {
            return Err(WRONG_FORMAT.to_owned());
        }
        Ok(network)
    };
    LOADED.get_or_init(load).as_deref().map_err(Clone::clone)
}

#[cfg(test)]
fn weights() -> Result<&'static Weights, String> {
    static RANDOM: OnceLock<ZeroedBox<Weights>> = OnceLock::new();
    Ok(RANDOM.get_or_init(tests::random_network))
}

impl Weights {
    /// A network that knows nothing.
    pub fn zeroed() -> ZeroedBox<Self> {
        let mut weights = ZeroedBox::<Self>::new();
        weights.magic.0 = MAGIC;
        weights
    }

    /// Reads the content of a network file.
    pub fn from_bytes(content: &[u8]) -> Result<ZeroedBox<Self>, String> {
        if !content.starts_with(&MAGIC) {
            return Err(WRONG_FORMAT.to_owned());
        }
        if content.len() != size_of::<Self>() {
            return Err(format!(
                "the network has {} bytes instead of {}",
                content.len(),
                size_of::<Self>()
            ));
        }
        let mut weights = ZeroedBox::<Self>::new();
        // SAFETY: the sizes are equal, and all fields are numbers, for which
        // every bit pattern is valid.
        unsafe {
            let target = (&raw mut *weights).cast();
            std::ptr::copy_nonoverlapping(content.as_ptr(), target, content.len());
        }
        Ok(weights)
    }

    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: the fields are numbers. The padding after `magic` is zero, as
        // both constructors write all bytes, and no other field has any.
        unsafe { std::slice::from_raw_parts((&raw const *self).cast(), size_of::<Self>()) }
    }
}

const _: () = assert!(
    size_of::<Weights>().is_multiple_of(64)
        && size_of::<[[f32; SECOND]; OUTPUTS]>().is_multiple_of(64)
);

/// The output layers for a number of pieces on the board.
pub const fn output_set(pieces: u32) -> usize {
    (pieces.saturating_sub(1) / 4) as usize % OUTPUTS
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
pub struct Evaluator<'w> {
    weights: &'w Weights,
    plies: Box<[Ply]>,
    ply: usize,
    remembered: Box<[[Remembered; 2 * KING_AREAS]]>,
}

impl<'w> Evaluator<'w> {
    pub fn new(max_ply: usize) -> Result<Self, String> {
        let start = Position::from_fen(position::STARTPOS)?;
        Ok(Self::with(weights()?, &start, max_ply))
    }

    /// The value of a single position.
    pub fn of(position: &Position) -> Result<i32, String> {
        let mut evaluator = Self::with(weights()?, position, 0);
        evaluator.reset(position);
        Ok(evaluator.evaluate())
    }

    /// What these weights say when nothing is known from the positions before.
    #[cfg(test)]
    pub fn afresh(&self, position: &Position) -> i32 {
        let mut evaluator = Self::with(self.weights, position, 0);
        evaluator.reset(position);
        evaluator.evaluate()
    }

    /// Uses other weights than those of the file.
    pub fn with(weights: &'w Weights, position: &Position, max_ply: usize) -> Self {
        let zero = Sums([0; WIDTH]);
        let ply = Ply {
            position: *position,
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
        Self {
            weights,
            plies: vec![ply; max_ply + 1].into_boxed_slice(),
            ply: 0,
            remembered: vec![std::array::from_fn(|_| remembered.clone()); 2].into_boxed_slice(),
        }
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
    let second: [f32; SECOND] = std::array::from_fn(|i| fused(sums[i] as f32, TO_FLOAT, bias[i]));

    let mut third = weights.third_bias.0[set];
    let clipped = second.iter().map(|value| value.clamp(0.0, 1.0));
    let squared = second.iter().map(|value| (value * value).min(1.0));
    for (input, row) in clipped.chain(squared).zip(&weights.third.0[set]) {
        for (sum, weight) in third.iter_mut().zip(row) {
            *sum = fused(*weight, input, *sum);
        }
    }

    // Two rows of sixteen, folded in halves.
    let last = &weights.last.0[set];
    let mut lanes: [f32; 16] = std::array::from_fn(|i| {
        let first = last[i] * third[i].clamp(0.0, 1.0);
        fused(last[i + 16], third[i + 16].clamp(0.0, 1.0), first)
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

    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 >> 8
        }

        /// A number from `-most` to `most`.
        fn within(&mut self, most: i64) -> i64 {
            (self.next() as i64) % (2 * most + 1) - most
        }

        fn float(&mut self) -> f32 {
            self.within(1000) as f32 / 1000.0
        }
    }

    #[cfg(feature = "embedded-network")]
    #[test]
    fn the_network_in_the_program_is_whole() {
        let weights = embedded();
        assert_eq!(weights.magic.0, MAGIC);
        let queen_up = "rnb1kbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let position = Position::from_fen(queen_up).unwrap();
        assert!(Evaluator::with(weights, &position, 4).evaluate() > 300);
    }

    pub fn random_network() -> ZeroedBox<Weights> {
        let mut random = Random(11);
        let mut network = Weights::zeroed();
        let weights = &mut *network;
        let sums = weights.squares.iter_mut().chain([&mut weights.bias]);
        for value in sums.flat_map(|row| &mut row.0) {
            *value = random.within(40) as i16;
        }
        for value in weights.relations.iter_mut().flat_map(|row| &mut row.0) {
            *value = random.within(20) as i8;
        }
        for value in weights.second.0.as_flattened_mut().as_flattened_mut() {
            *value = random.within(60) as i8;
        }
        let floats = [
            weights.second_bias.0.as_flattened_mut(),
            weights.third.0.as_flattened_mut().as_flattened_mut(),
            weights.third_bias.0.as_flattened_mut(),
            weights.last.0.as_flattened_mut(),
            &mut weights.last_bias.0,
        ];
        for value in floats.into_iter().flatten() {
            *value = random.float();
        }
        network
    }

    /// The network written out as its definition, one input at a time.
    fn by_definition(weights: &Weights, position: &Position) -> i32 {
        let mut active = Active([0; WIDTH]);
        let us = position.side();
        for (side, output) in [us, !us].into_iter().zip(active.0.as_chunks_mut().0) {
            let view = View::of(position.king(side), side);
            let (mut squares, mut relations) = (weights.bias, Sums([0; WIDTH]));
            for square in Squares(position.occupied()) {
                let piece = position.piece_on(square).unwrap();
                let row = &weights.squares[view.piece(piece, square)];
                for (sum, weight) in squares.0.iter_mut().zip(row.0) {
                    *sum += weight;
                }
            }
            inputs::relations(position, view, |input| {
                for (sum, weight) in relations.0.iter_mut().zip(weights.relations[input].0) {
                    *sum += i16::from(weight);
                }
            });
            plain::activate(&squares, &relations, output);
        }
        let set = output_set(position.occupied().count_ones());
        (output(weights, &active, set) * CENTIPAWNS) as i32
    }

    #[test]
    fn following_random_games_matches_the_definition() {
        let weights: &'static Weights = Box::leak(Box::new(random_network()));
        let mut random = Random(3);
        let mut values = std::collections::HashSet::new();
        for fen in [
            position::STARTPOS,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
            "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        ] {
            let mut root = Position::from_fen(fen).unwrap();
            let mut evaluator = Evaluator::with(weights, &root, 8);
            // Short lines from a moving root, evaluated at some plies only.
            for _ in 0..40 {
                evaluator.reset(&root);
                let mut line = root;
                let mut next_root = None;
                for _ in 0..8 {
                    if random.next() & 3 == 0 {
                        let expected = by_definition(weights, &line);
                        assert_eq!(evaluator.evaluate(), expected, "{}", line.to_fen());
                        values.insert(expected);
                    }
                    let moves = line.legal_moves();
                    if moves.is_empty() {
                        break;
                    }
                    line = if random.next().is_multiple_of(16) && !line.in_check() {
                        line.pass()
                    } else {
                        line.play(moves[random.next() as usize % moves.len()], &mut ())
                    };
                    evaluator.follow(&line);
                    next_root.get_or_insert(line);
                }
                assert_eq!(evaluator.evaluate(), by_definition(weights, &line));
                let Some(next) = next_root else { break };
                root = next;
            }
        }
        assert!(values.len() > 100, "the values hardly differ");
    }

    #[test]
    fn more_relations_than_a_list_holds_are_counted() {
        let weights: &'static Weights = Box::leak(Box::new(random_network()));
        let crowded = "QNRQNRQN/RQNRQNRK/8/8/8/8/rqnrqnrk/qnrqnrqn b - - 0 1";
        let position = Position::from_fen(crowded).unwrap();
        let mut count = 0;
        let view = View::of(position.king(Color::White), Color::White);
        inputs::relations(&position, view, |_| count += 1);
        assert!(count > 64, "{count}");
        let mut evaluator = Evaluator::with(weights, &position, 0);
        assert_eq!(evaluator.evaluate(), by_definition(weights, &position));
    }

    #[test]
    fn a_network_survives_its_file() {
        let weights = random_network();
        let read = Weights::from_bytes(weights.as_bytes()).unwrap();
        assert!(read.as_bytes() == weights.as_bytes());
        assert!(Weights::from_bytes(&weights.as_bytes()[..1000]).is_err());
        assert!(Weights::from_bytes(b"ATEED001").is_err());
    }

    #[test]
    fn every_piece_count_has_its_layers() {
        assert_eq!(output_set(2), 0);
        assert_eq!(output_set(32), OUTPUTS - 1);
        assert!((2..=32).is_sorted_by_key(output_set));
    }
}
