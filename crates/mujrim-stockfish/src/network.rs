//! The Stockfish network: inputs for pieces on squares and for relations between
//! them, 1024 sums for each side, then three small layers chosen by the number of
//! pieces. Every input also adds to the result directly.

use std::sync::OnceLock;

use adapter::memory::{Plain, Zeroable, ZeroedBox};
use adapter::network::{self, Arranged};
use position::{Color, List, Piece, Position, Squares};

use crate::inputs::{self, Changes, Inputs, KING_AREAS, RELATION_INPUTS, SQUARE_INPUTS, View};
use crate::simd::{
    Active, GROUPS, HALF, SECOND, SmallWeights, Sums, THIRD_GROUPS, Totals, WIDTH, activate,
    combine, combine_small, multiply_groups, nonzero_groups, prefetch, tally,
};

const OUTPUTS: usize = 8;
/// Everything the last layer sees: the outputs of the two layers before it, each
/// squared and as they are.
const LAST: usize = 4 * SECOND;
/// A thousandth of the network's own unit in centipawns. Scores of this size suit
/// the margins of the search.
const CENTIPAWNS: i32 = 1150;

#[repr(C, align(64))]
struct Aligned<T>(T);

/// The weights of the small layers are kept in groups of four neighbouring
/// inputs, as the products read them.
#[repr(C)]
struct Weights {
    squares: [Sums; SQUARE_INPUTS],
    relations: [SmallWeights; RELATION_INPUTS],
    square_totals: [Totals; SQUARE_INPUTS],
    relation_totals: [Totals; RELATION_INPUTS],
    bias: Sums,
    layers: [Layers; OUTPUTS],
}

#[repr(C)]
struct Layers {
    second: Aligned<[[i8; 4 * SECOND]; GROUPS]>,
    second_bias: Aligned<[i32; SECOND]>,
    third: Aligned<[[i8; 4 * SECOND]; THIRD_GROUPS]>,
    third_bias: Aligned<[i32; SECOND]>,
    last: Aligned<[i8; LAST]>,
    last_bias: i32,
}

// SAFETY: all fields are numbers.
unsafe impl Zeroable for Weights {}
// SAFETY: as above, and every bit pattern is a number.
unsafe impl Plain for Weights {}

pub const FILE: adapter::network::NetworkFile = adapter::network::NetworkFile {
    name: "nn-1a298aa575a0.nnue",
    bytes: 98_511_183,
    sha256: "1a298aa575a085434d29027978dc36867fe9c5bcea9376654b7a8eba1e52dfc2",
};

/// SHA-256 of [`Weights`] as they lie in memory.
const ARRANGED: &str = "2bbe41042030a20d471635c5f9787d517e6777f8b160cc9e02498c4cb237aa61";

/// The weights, prepared on first use and kept until the program ends.
fn weights() -> Result<&'static Weights, String> {
    static LOADED: OnceLock<Result<Arranged<Weights>, String>> = OnceLock::new();
    let arrange = || {
        #[cfg(any(test, feature = "embedded-network"))]
        let content = include_bytes!("../../../networks/nn-1a298aa575a0.nnue");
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

/// Reads the published file from front to back.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        let (bytes, rest) = self
            .0
            .split_at_checked(count)
            .ok_or("the file ends too early")?;
        self.0 = rest;
        Ok(bytes)
    }

    fn number(&mut self) -> Result<u32, String> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_le_bytes(std::array::from_fn(|i| bytes[i])))
    }

    fn fill_i8(&mut self, target: &mut [i8]) -> Result<(), String> {
        let bytes = self.bytes(target.len())?;
        for (value, &byte) in target.iter_mut().zip(bytes) {
            *value = byte as i8;
        }
        Ok(())
    }

    fn fill_i32(&mut self, target: &mut [i32]) -> Result<(), String> {
        for value in target {
            *value = self.number()? as i32;
        }
        Ok(())
    }

    /// Numbers written seven bits at a time, lowest first. The top bit says that
    /// more follow, and the last one before it is the sign.
    fn packed(&mut self, mut each: impl FnMut(usize, i32), count: usize) -> Result<(), String> {
        if self.bytes(17)? != b"COMPRESSED_LEB128" {
            return Err("a table does not start where it should".to_owned());
        }
        let length = self.number()? as usize;
        let mut bytes = self.bytes(length)?.iter();
        for index in 0..count {
            let (mut value, mut shift) = (0i64, 0);
            loop {
                let &byte = bytes.next().ok_or("a table is too short")?;
                value |= i64::from(byte & 0x7F) << shift;
                shift += 7;
                if byte & 0x80 == 0 {
                    if byte & 0x40 != 0 {
                        value -= 1 << shift;
                    }
                    break;
                }
                if shift > 28 {
                    return Err("a number is too long".to_owned());
                }
            }
            each(index, value as i32);
        }
        match bytes.next() {
            None => Ok(()),
            Some(_) => Err("a table is too long".to_owned()),
        }
    }

    /// A small layer, listed by outputs. `place` tells where a weight belongs.
    fn layer<const OUT: usize>(
        &mut self,
        inputs: usize,
        bias: &mut [i32; OUT],
        mut place: impl FnMut(usize, usize, i8),
    ) -> Result<(), String> {
        self.fill_i32(bias)?;
        for output in 0..OUT {
            for (input, &weight) in self.bytes(inputs)?.iter().enumerate() {
                place(input, output, weight as i8);
            }
        }
        Ok(())
    }
}

impl Weights {
    const VERSION: u32 = 0x6A44_8AFA;
    const ATTACKS: usize = inputs::ATTACK_INPUTS;

    fn unpack(content: &[u8]) -> Result<ZeroedBox<Self>, String> {
        let mut network = ZeroedBox::<Self>::new();
        let weights = &mut *network;
        let mut file = Reader(content);
        if file.number()? != Self::VERSION {
            return Err("the format is not the expected one".to_owned());
        }
        // Checksums of the layout, which the sizes below verify as well.
        file.number()?;
        let description = file.number()? as usize;
        file.bytes(description)?;
        file.number()?;

        file.packed(|index, value| weights.bias.0[index] = value as i16, WIDTH)?;
        let (attacks, pairs) = weights.relations.split_at_mut(Self::ATTACKS);
        let (attack_totals, pair_totals) = weights.relation_totals.split_at_mut(Self::ATTACKS);
        for (rows, totals) in [(attacks, attack_totals), (pairs, pair_totals)] {
            for row in rows {
                file.fill_i8(&mut row.0)?;
            }
            let count = OUTPUTS * totals.len();
            file.packed(|i, value| totals[i / OUTPUTS].0[i % OUTPUTS] = value, count)?;
        }
        let squares = &mut weights.squares;
        let place = |i: usize, value| squares[i / WIDTH].0[i % WIDTH] = value as i16;
        file.packed(place, WIDTH * SQUARE_INPUTS)?;
        let totals = &mut weights.square_totals;
        let place = |i: usize, value| totals[i / OUTPUTS].0[i % OUTPUTS] = value;
        file.packed(place, OUTPUTS * SQUARE_INPUTS)?;

        for layers in &mut weights.layers {
            file.number()?;
            let second = &mut layers.second.0;
            file.layer(WIDTH, &mut layers.second_bias.0, |input, output, weight| {
                second[input / 4][4 * output + input % 4] = weight;
            })?;
            let third = &mut layers.third.0;
            let bias = &mut layers.third_bias.0;
            file.layer(2 * SECOND, bias, |input, output, weight| {
                third[input / 4][4 * output + input % 4] = weight;
            })?;
            let last = &mut layers.last.0;
            let bias = std::array::from_mut(&mut layers.last_bias);
            file.layer(LAST, bias, |input, _, weight| last[input] = weight)?;
        }
        if !file.0.is_empty() {
            return Err("the file has more weights than the network".to_owned());
        }
        Ok(network)
    }
}

/// The output layers for a number of pieces on the board.
fn output_set(pieces: u32) -> usize {
    (pieces.saturating_sub(1) / 4) as usize % OUTPUTS
}

/// One ply of the line being searched.
#[derive(Clone)]
struct Ply {
    position: Position,
    views: [View; 2],
    squares: [Sums; 2],
    relations: [Sums; 2],
    square_totals: [Totals; 2],
    relation_totals: [Totals; 2],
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
    totals: Totals,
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
            square_totals: [Totals([0; OUTPUTS]); 2],
            relation_totals: [Totals([0; OUTPUTS]); 2],
            squares_ready: [false; 2],
            relations_ready: [false; 2],
            changes: Changes::NONE,
            changes_known: false,
        };
        let remembered = Remembered {
            sums: weights.bias,
            totals: Totals([0; OUTPUTS]),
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
        let total = |side: Color| {
            let index = side.index();
            ply.square_totals[index].0[set] + ply.relation_totals[index].0[set]
        };
        to_centipawns(
            (total(us) - total(!us)) / 2,
            output(self.weights, &active, set),
        )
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
            let from = before.square_totals[index];
            let totals = tally(from, &weights.square_totals, &added, &removed);
            after.square_totals[index] = totals;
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
        let weights = self.weights;
        let sums = &mut ply.squares[index];
        combine(&known.sums, sums, &weights.squares, &added, &removed);
        known.sums = *sums;
        known.totals = tally(known.totals, &weights.square_totals, &added, &removed);
        ply.square_totals[index] = known.totals;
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
            let from = before.relation_totals[index];
            let totals = tally(from, &weights.relation_totals, &added, &removed);
            after.relation_totals[index] = totals;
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
        let mut totals = Totals([0; OUTPUTS]);
        inputs::relations(&ply.position, view, |input| {
            if rows.len() == MOST {
                let partial = sums;
                combine_small(&partial, &mut sums, &weights.relations, &rows, &[]);
                rows.clear();
            }
            rows.push(input as u32);
            totals = tally(totals, &weights.relation_totals, &[input as u32], &[]);
        });
        let index = view.side().index();
        let to = &mut ply.relations[index];
        combine_small(&sums, to, &weights.relations, &rows, &[]);
        ply.relation_totals[index] = totals;
        ply.relations_ready[index] = true;
    }
}

/// Squares of the values and the values themselves, both clipped to 0..=127.
/// `BITS` is the binary scale of the values over that of the result.
#[inline(always)]
fn activate_small<const BITS: u32>(values: &[i32; SECOND], output: &mut [u8; 2 * SECOND]) {
    let (squared, clipped) = output.split_at_mut(SECOND);
    for ((&value, squared), clipped) in values.iter().zip(squared).zip(clipped) {
        // Larger values give 127 in any case, and their squares would overflow.
        let short = value.clamp(-32_768, 32_767);
        *squared = ((short * short) >> (2 * BITS + 7)).min(127) as u8;
        *clipped = (short >> BITS).clamp(0, 127) as u8;
    }
}

/// The three layers behind the sums, in 9600ths of the network's own unit.
fn output(weights: &Weights, active: &Active, set: usize) -> i32 {
    const ALL: [u16; THIRD_GROUPS] = {
        let mut all = [0; THIRD_GROUPS];
        let mut group = 0;
        while group < THIRD_GROUPS {
            all[group] = group as u16;
            group += 1;
        }
        all
    };
    let layers = &weights.layers[set % OUTPUTS];
    let mut groups = [0; GROUPS];
    let count = nonzero_groups(active, &mut groups);
    let groups = &groups[..count.min(GROUPS)];
    let add = |mut sums: [i32; SECOND], bias: &[i32; SECOND]| {
        for (sum, bias) in sums.iter_mut().zip(bias) {
            *sum += bias;
        }
        sums
    };
    let second = add(
        multiply_groups(&active.0, groups, &layers.second.0),
        &layers.second_bias.0,
    );
    let mut values = Aligned([0u8; LAST]);
    let (first, rest) = values.0.split_at_mut(2 * SECOND);
    let first: &mut [u8; 2 * SECOND] = first.try_into().expect("half of the values");
    activate_small::<7>(&second, first);
    let third = add(
        multiply_groups(first.as_slice(), &ALL, &layers.third.0),
        &layers.third_bias.0,
    );
    activate_small::<6>(&third, rest.try_into().expect("the other half"));

    let products = values.0.iter().zip(&layers.last.0);
    let sum: i32 = products
        .map(|(&value, &weight)| i32::from(value) * i32::from(weight))
        .sum();
    // The last two values of the second layer also count directly.
    let sum = sum + layers.last_bias + second[SECOND - 2] - second[SECOND - 1];
    (i64::from(sum) * 9_600 / (2 * 128 * 64)) as i32
}

/// Both parts of the result are in sixteenths of the published scale.
fn published(direct: i32, layered: i32) -> i32 {
    direct / 16 + layered / 16
}

fn to_centipawns(direct: i32, layered: i32) -> i32 {
    published(direct, layered) * CENTIPAWNS / 1000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::plain;

    /// The network written out as its definition, one input at a time.
    fn by_definition(position: &Position) -> i32 {
        let weights = weights().unwrap();
        let mut active = Active([0; WIDTH]);
        let set = output_set(position.occupied().count_ones());
        let mut direct = 0;
        let us = position.side();
        for (side, output) in [us, !us].into_iter().zip(active.0.as_chunks_mut().0) {
            let view = View::of(position.king(side), side);
            let sign = if side == us { 1 } else { -1 };
            let (mut squares, mut relations) = (weights.bias, Sums([0; WIDTH]));
            for square in Squares(position.occupied()) {
                let piece = position.piece_on(square).unwrap();
                let input = view.piece(piece, square);
                direct += sign * weights.square_totals[input].0[set];
                let row = &weights.squares[input];
                squares
                    .0
                    .iter_mut()
                    .zip(row.0)
                    .for_each(|(sum, weight)| *sum += weight);
            }
            inputs::relations(position, view, |input| {
                direct += sign * weights.relation_totals[input].0[set];
                let sums = relations.0.iter_mut().zip(weights.relations[input].0);
                sums.for_each(|(sum, weight)| *sum += i16::from(weight));
            });
            plain::activate(&squares, &relations, output);
        }
        published(direct / 2, output(weights, &active, set))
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
                            by_definition(&line) * CENTIPAWNS / 1000,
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
                assert_eq!(
                    evaluator.evaluate(),
                    by_definition(&line) * CENTIPAWNS / 1000
                );
                let Some(next) = next_root else { break };
                root = next;
            }
        }
    }

    #[test]
    fn published_values_are_reproduced() {
        // From Stockfish 19, in its internal units.
        for (fen, value) in [
            (position::STARTPOS, -1),
            ("8/8/2k5/2n5/8/4Q3/4K3/8 b - - 0 1", -2113),
        ] {
            let position = Position::from_fen(fen).unwrap();
            assert_eq!(by_definition(&position), value, "{fen}");
        }
    }

    #[test]
    fn damaged_files_are_reported() {
        assert!(Weights::unpack(b"").is_err());
        let content = include_bytes!("../../../networks/nn-1a298aa575a0.nnue");
        assert!(Weights::unpack(&content[..content.len() - 1]).is_err());
    }
}
