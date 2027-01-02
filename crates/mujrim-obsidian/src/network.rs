//! Obsidian's network: pieces on squares, 1536 sums for each side, then three small
//! layers chosen by the number of pieces.

use std::sync::OnceLock;

use adapter::memory::{Plain, Zeroable, ZeroedBox};
use adapter::network::{self, Arranged};
use position::{Color, List, Piece, Position, Square, Squares};

use crate::simd::{
    Active, GROUPS, HALF, SECOND, Sums, WIDTH, activate, combine, multiply_sparse, nonzero_groups,
};

const KING_AREAS: usize = 13;
const THIRD: usize = 32;
const OUTPUTS: usize = 8;
const CENTIPAWNS: f32 = 400.0;
/// Undoes the integer scaling: two clipped values of 255 shifted by nine bits,
/// times weights of 128. The published engine rounds the divisor down.
const TO_FLOAT: f32 = 1.0 / ((255 * 255 * 128) >> 9) as f32;

#[repr(C, align(64))]
struct Aligned<T>(T);

#[repr(C)]
struct Weights {
    squares: [Sums; 768 * KING_AREAS],
    bias: Sums,
    /// In groups of four neighbouring inputs, as the product reads them.
    second: Aligned<[[[i8; 4 * SECOND]; GROUPS]; OUTPUTS]>,
    second_bias: Aligned<[[f32; SECOND]; OUTPUTS]>,
    third: Aligned<[[[f32; THIRD]; 2 * SECOND]; OUTPUTS]>,
    third_bias: Aligned<[[f32; THIRD]; OUTPUTS]>,
    last: Aligned<[[f32; THIRD]; OUTPUTS]>,
    last_bias: Aligned<[f32; OUTPUTS]>,
}

// SAFETY: all fields are numbers.
unsafe impl Zeroable for Weights {}
// SAFETY: as above, and every bit pattern is a number.
unsafe impl Plain for Weights {}

pub const FILE: adapter::network::NetworkFile = adapter::network::NetworkFile {
    name: "net87perm.bin",
    bytes: 30_905_920,
    sha256: "26cc34cc2f8df06d2c0c0cc0c2fade6cd354326c5c73e363fa6284d3e3362b16",
};

/// SHA-256 of [`Weights`] as they lie in memory.
const ARRANGED: &str = "d2926057571a22fab4da62e4f7cf827000eec2fbade8503b739bd6f4100105d3";

/// The weights, prepared on first use and kept until the program ends.
fn weights() -> Result<&'static Weights, String> {
    static LOADED: OnceLock<Result<Arranged<Weights>, String>> = OnceLock::new();
    let arrange = || {
        #[cfg(any(test, feature = "embedded-network"))]
        let content = include_bytes!("../../../networks/net87perm.bin");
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

/// Takes numbers off the front of the published file.
fn fill<T, const SIZE: usize>(
    file: &mut &[u8],
    target: &mut [T],
    number: fn([u8; SIZE]) -> T,
) -> Result<(), String> {
    let (bytes, rest) = file
        .split_at_checked(SIZE * target.len())
        .ok_or("the file ends too early")?;
    for (value, &bytes) in target.iter_mut().zip(bytes.as_chunks().0) {
        *value = number(bytes);
    }
    *file = rest;
    Ok(())
}

impl Weights {
    fn unpack(mut file: &[u8]) -> Result<ZeroedBox<Self>, String> {
        let mut network = ZeroedBox::<Self>::new();
        let weights = &mut *network;
        let file = &mut file;
        for row in &mut weights.squares {
            fill(file, &mut row.0, i16::from_le_bytes)?;
        }
        fill(file, &mut weights.bias.0, i16::from_le_bytes)?;
        let mut row = [0; SECOND];
        for set in &mut weights.second.0 {
            for input in 0..WIDTH {
                fill(file, &mut row, i8::from_le_bytes)?;
                for (output, weight) in row.into_iter().enumerate() {
                    set[input / 4][4 * output + input % 4] = weight;
                }
            }
        }
        let float = f32::from_le_bytes;
        fill(file, weights.second_bias.0.as_flattened_mut(), float)?;
        let third = weights.third.0.as_flattened_mut().as_flattened_mut();
        fill(file, third, float)?;
        fill(file, weights.third_bias.0.as_flattened_mut(), float)?;
        fill(file, weights.last.0.as_flattened_mut(), float)?;
        fill(file, &mut weights.last_bias.0, float)?;
        // The file is filled up to a multiple of 64 bytes.
        if file.len() >= 64 {
            return Err("the file has more weights than the network".to_owned());
        }
        Ok(network)
    }
}

/// The network keeps thirteen weight sets, by where the king stands as seen from
/// its own side, mirrored so that it is always on the queen's half.
fn king_area(king: Square) -> usize {
    let file = king.file().min(7 - king.file());
    match king.rank() {
        0 => file,
        1 => 4 + file,
        2 => 8 + file / 2,
        3 => 10,
        4 | 5 => 11,
        _ => 12,
    }
}

/// The output layers for a number of pieces on the board.
fn output_set(pieces: u32) -> usize {
    (pieces.saturating_sub(2) / 4) as usize % OUTPUTS
}

/// How one side looks at the board.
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
    fn square(self, piece: Piece, square: Square) -> usize {
        let flip = if self.side == Color::White { 0 } else { 56 };
        let square = square.index() ^ flip ^ usize::from(self.mirror & 7);
        let color = usize::from(piece.color() != self.side);
        let area = usize::from(self.area) % KING_AREAS;
        area * 768 + color * 384 + piece.kind().index() * 64 + square
    }
}

/// One ply of the line being searched.
#[derive(Clone)]
struct Ply {
    position: Position,
    views: [View; 2],
    sums: [Sums; 2],
    ready: [bool; 2],
}

/// The last sums for a view, with the pieces they stand for.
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
    remembered: Box<[[Remembered; View::COUNT]]>,
}

impl Evaluator {
    pub fn new(max_ply: usize) -> Result<Self, String> {
        let weights = weights()?;
        let zero = Sums([0; WIDTH]);
        let ply = Ply {
            position: Position::from_fen(position::STARTPOS)?,
            views: Color::ALL.map(|side| View {
                side,
                mirror: 0,
                area: 0,
            }),
            sums: [zero; 2],
            ready: [false; 2],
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
        ply.views = Color::ALL.map(|side| View::of(position, side));
        ply.ready = [false; 2];
    }

    #[inline]
    pub fn back(&mut self) {
        self.ply -= 1;
    }

    /// Value of the current position for the side to move, in centipawns.
    pub fn evaluate(&mut self) -> i32 {
        for side in Color::ALL {
            self.prepare(side);
        }
        let ply = &self.plies[self.ply];
        let us = ply.position.side();
        let mut active = Active([0; WIDTH]);
        for (side, output) in [us, !us]
            .into_iter()
            .zip(active.0.as_chunks_mut::<HALF>().0)
        {
            activate(&ply.sums[side.index()], output);
        }
        output(
            self.weights,
            &active,
            output_set(ply.position.occupied().count_ones()),
        )
    }

    fn prepare(&mut self, side: Color) {
        let index = side.index();
        let view = self.plies[self.ply].views[index];
        let mut known = self.ply;
        while !self.plies[known].ready[index] {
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
                    removed.push(view.square(piece, square) as u32);
                }
                if let Some(piece) = after.position.piece_on(square) {
                    added.push(view.square(piece, square) as u32);
                }
            }
            let (from, to) = (&before.sums[index], &mut after.sums[index]);
            combine(from, to, &weights.squares, &added, &removed);
            after.ready[index] = true;
        }
    }

    /// Starts from the last sums seen from this view and corrects the difference.
    fn recall(&mut self, view: View) {
        let index = view.side.index();
        let ply = &mut self.plies[self.ply];
        let known = &mut self.remembered[index][view.index()];
        let (mut added, mut removed) = (List::<u32, 32>::new(), List::<u32, 32>::new());
        for piece in Piece::ALL {
            let now = ply.position.pieces(piece.color(), piece.kind());
            let before = std::mem::replace(&mut known.pieces[piece.index()], now);
            for square in Squares(now & !before) {
                added.push(view.square(piece, square) as u32);
            }
            for square in Squares(before & !now) {
                removed.push(view.square(piece, square) as u32);
            }
        }
        let sums = &mut ply.sums[index];
        combine(&known.sums, sums, &self.weights.squares, &added, &removed);
        known.sums = *sums;
        ply.ready[index] = true;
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
fn output(weights: &Weights, active: &Active, set: usize) -> i32 {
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
    ((lanes[0] + weights.last_bias.0[set]) * CENTIPAWNS) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::plain;

    /// The network written out as its definition, one input at a time.
    fn by_definition(position: &Position) -> i32 {
        let weights = weights().unwrap();
        let mut active = Active([0; WIDTH]);
        let us = position.side();
        for (side, output) in [us, !us].into_iter().zip(active.0.as_chunks_mut().0) {
            let view = View::of(position, side);
            let mut sums = weights.bias;
            for square in Squares(position.occupied()) {
                let piece = position.piece_on(square).unwrap();
                let row = &weights.squares[view.square(piece, square)];
                let sums = sums.0.iter_mut().zip(row.0);
                sums.for_each(|(sum, weight)| *sum += weight);
            }
            plain::activate(&sums, output);
        }
        output(
            weights,
            &active,
            output_set(position.occupied().count_ones()),
        )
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
                            by_definition(&line),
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
                assert_eq!(evaluator.evaluate(), by_definition(&line));
                let Some(next) = next_root else { break };
                root = next;
            }
        }
    }

    #[test]
    fn published_values_are_reproduced() {
        // From Obsidian 16.
        for (fen, value) in [
            (position::STARTPOS, 76),
            ("8/8/2k5/2n5/8/4Q3/4K3/8 b - - 0 1", -1624),
        ] {
            let position = Position::from_fen(fen).unwrap();
            assert_eq!(by_definition(&position), value, "{fen}");
        }
    }

    #[test]
    fn damaged_files_are_reported() {
        assert!(Weights::unpack(b"").is_err());
        let content = include_bytes!("../../../networks/net87perm.bin");
        assert!(Weights::unpack(&content[..content.len() - 64]).is_err());
    }
}
