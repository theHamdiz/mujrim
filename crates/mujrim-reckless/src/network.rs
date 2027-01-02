//! Reckless's network: piece-square and threat inputs, 768 sums for each side,
//! then three small layers chosen by the number of pieces.

use adapter::memory::{Plain, Zeroable};
use position::{Attack, Attacks, Color, List, Piece, Position, Square, Squares, attack_changes};

use crate::simd::{
    Active, GROUPS, HALF, SECOND, SmallWeights, Sums, WIDTH, activate, combine, combine_small,
    multiply_sparse, nonzero_groups, prefetch,
};
use crate::threats::{self, INPUTS};

const KING_AREAS: usize = 10;
const THIRD: usize = 32;
const OUTPUTS: usize = 8;
const CENTIPAWNS: f32 = 380.0;
/// Undoes the integer scaling: two clipped values of 255 shifted by nine bits,
/// times weights of 64.
const TO_FLOAT: f32 = 512.0 / (255 * 255 * 64) as f32;

#[repr(C, align(64))]
struct Aligned<T>(T);

/// Field order and padding are those of the published file.
#[repr(C)]
struct Weights {
    threats: [SmallWeights; INPUTS],
    squares: [Sums; 768 * KING_AREAS],
    bias: Sums,
    second: Aligned<[[[i8; 4 * SECOND]; GROUPS]; OUTPUTS]>,
    second_bias: Aligned<[[f32; SECOND]; OUTPUTS]>,
    third: Aligned<[[[f32; THIRD]; SECOND]; OUTPUTS]>,
    third_bias: Aligned<[[f32; THIRD]; OUTPUTS]>,
    last: Aligned<[[f32; THIRD]; OUTPUTS]>,
    last_bias: Aligned<[f32; OUTPUTS]>,
}

// SAFETY: all fields are numbers.
unsafe impl Zeroable for Weights {}
// SAFETY: as above, and every bit pattern is a number.
unsafe impl Plain for Weights {}

pub const FILE: adapter::network::NetworkFile = adapter::network::NetworkFile {
    name: "v60-7f587dfb.nnue",
    bytes: size_of::<Weights>() as u64,
    sha256: "7f587dfb1fe5d74d53909328afa6fd51650c8c7f45907602db7fbb1e52948c61",
};

/// The weights inside the program file, which all its processes share.
#[cfg(any(test, feature = "embedded-network"))]
fn weights() -> Result<&'static Weights, String> {
    static CONTENT: Aligned<[u8; size_of::<Weights>()]> =
        Aligned(*include_bytes!("../../../networks/reckless_v60.nnue"));
    const { assert!(align_of::<Weights>() <= align_of::<Aligned<u8>>()) };
    // SAFETY: size and alignment fit, and all fields are numbers, for which
    // every bit pattern is valid.
    Ok(unsafe { &*(&raw const CONTENT).cast::<Weights>() })
}

/// The weights, opened on first use and kept until the program ends.
#[cfg(not(any(test, feature = "embedded-network")))]
fn weights() -> Result<&'static Weights, String> {
    use adapter::memory::Mapped;
    use std::sync::OnceLock;

    static LOADED: OnceLock<Result<Mapped<Weights>, String>> = OnceLock::new();
    let loaded = LOADED.get_or_init(|| FILE.open());
    loaded.as_deref().map_err(Clone::clone)
}

/// The network keeps ten weight sets, by where the king stands as seen from its
/// own side, mirrored so that it is always on the queen's half.
fn king_area(king: Square) -> usize {
    let file = king.file().min(7 - king.file());
    match king.rank() {
        0 => file,
        1 => 4 + file,
        2 => 8,
        _ => 9,
    }
}

/// The output layers for a number of pieces on the board.
fn output_set(pieces: u32) -> usize {
    match pieces {
        0..=8 => 0,
        9..=12 => 1,
        13..=16 => 2,
        17..=19 => 3,
        20..=22 => 4,
        23..=25 => 5,
        26..=28 => 6,
        _ => 7,
    }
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

    #[inline]
    fn threat(self, threat: Attack) -> usize {
        threats::input(threat, self.side, usize::from(self.mirror & 7))
    }
}

/// The threats of one move, or a part of all, as inputs.
type Threats = List<u32, 128>;

/// One ply of the line being searched.
#[derive(Clone)]
struct Ply {
    position: Position,
    views: [View; 2],
    squares: [Sums; 2],
    threats: [Sums; 2],
    squares_ready: [bool; 2],
    threats_ready: [bool; 2],
    /// Threats that differ from the ply before, once somebody asked.
    gone: Attacks,
    new: Attacks,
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
            squares: [zero; 2],
            threats: [zero; 2],
            squares_ready: [false; 2],
            threats_ready: [false; 2],
            gone: Attacks::new(),
            new: Attacks::new(),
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
        ply.views = Color::ALL.map(|side| View::of(position, side));
        ply.squares_ready = [false; 2];
        ply.threats_ready = [false; 2];
        ply.changes_known = false;
    }

    #[inline]
    pub fn back(&mut self) {
        self.ply -= 1;
    }

    /// Value of the current position for the side to move, in centipawns.
    pub fn evaluate(&mut self) -> i32 {
        for side in Color::ALL {
            self.prepare_threats(side);
            self.prepare_squares(side);
        }
        let ply = &self.plies[self.ply];
        let us = ply.position.side();
        let mut active = Active([0; WIDTH]);
        for (side, output) in [us, !us]
            .into_iter()
            .zip(active.0.as_chunks_mut::<HALF>().0)
        {
            activate(
                &ply.squares[side.index()],
                &ply.threats[side.index()],
                output,
            );
        }
        output(
            self.weights,
            &active,
            output_set(ply.position.occupied().count_ones()),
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
                    removed.push(view.square(piece, square) as u32);
                }
                if let Some(piece) = after.position.piece_on(square) {
                    added.push(view.square(piece, square) as u32);
                }
            }
            let (from, to) = (&before.squares[index], &mut after.squares[index]);
            combine(from, to, &weights.squares, &added, &removed);
            after.squares_ready[index] = true;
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
        let sums = &mut ply.squares[index];
        combine(&known.sums, sums, &self.weights.squares, &added, &removed);
        known.sums = *sums;
        ply.squares_ready[index] = true;
    }

    fn prepare_threats(&mut self, side: Color) {
        let index = side.index();
        let view = self.plies[self.ply].views[index];
        let mut known = self.ply;
        while !self.plies[known].threats_ready[index] {
            if known == 0 || self.plies[known - 1].views[index].mirror != view.mirror {
                return self.count_threats(view);
            }
            known -= 1;
        }
        for ply in known + 1..=self.ply {
            let (before, after) = self.plies.split_at_mut(ply);
            let (before, after) = (&before[ply - 1], &mut after[0]);
            if !after.changes_known {
                let (gone, new) = (&mut after.gone, &mut after.new);
                attack_changes(&before.position, &after.position, gone, new);
                after.changes_known = true;
            }
            let weights = &self.weights.threats;
            let (mut added, mut removed) = (Threats::new(), Threats::new());
            for (inputs, attacks) in [(&mut added, &after.new), (&mut removed, &after.gone)] {
                for &attack in attacks.iter() {
                    let input = view.threat(attack);
                    if let Some(row) = weights.get(input) {
                        prefetch(row);
                    }
                    inputs.push_if(input < INPUTS, input as u32);
                }
            }
            let (from, to) = (&before.threats[index], &mut after.threats[index]);
            combine_small(from, to, weights, &added, &removed);
            after.threats_ready[index] = true;
        }
    }

    /// Adds up all threats from nothing.
    fn count_threats(&mut self, view: View) {
        let ply = &mut self.plies[self.ply];
        // Positions set up by hand may hold more threats than fit at once.
        let weights = &self.weights.threats;
        let mut rows = Threats::new();
        let mut sums = Sums([0; WIDTH]);
        threats::all(&ply.position, |threat| {
            let input = view.threat(threat);
            rows.push_if(input < INPUTS, input as u32);
            if rows.len() == 128 {
                let partial = sums;
                combine_small(&partial, &mut sums, weights, &rows, &[]);
                rows.clear();
            }
        });
        let index = view.side.index();
        combine_small(&sums, &mut ply.threats[index], weights, &rows, &[]);
        ply.threats_ready[index] = true;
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
    let second: [f32; SECOND] =
        std::array::from_fn(|i| fused(sums[i] as f32, TO_FLOAT, bias[i]).clamp(0.0, 1.0));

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
            let (mut squares, mut threats) = (weights.bias, Sums([0; WIDTH]));
            for square in Squares(position.occupied()) {
                let piece = position.piece_on(square).unwrap();
                let row = &weights.squares[view.square(piece, square)];
                squares
                    .0
                    .iter_mut()
                    .zip(row.0)
                    .for_each(|(sum, weight)| *sum += weight);
            }
            threats::all(position, |threat| {
                if let Some(row) = weights.threats.get(view.threat(threat)) {
                    let sums = threats.0.iter_mut().zip(row.0);
                    sums.for_each(|(sum, weight)| *sum += i16::from(weight));
                }
            });
            plain::activate(&squares, &threats, output);
        }
        output(
            weights,
            &active,
            output_set(position.occupied().count_ones()),
        )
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
        // From another program that runs this network.
        for (fen, value) in [
            (position::STARTPOS, 80),
            (
                "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
                -444,
            ),
            (
                "rnbqkb1r/pp2pppp/3p1n2/8/3NP3/8/PPP2PPP/RNBQKB1R b KQkq - 1 5",
                92,
            ),
            ("8/2P2k2/8/8/4p3/8/3P1K2/8 w - - 0 1", 2247),
            ("8/5pk1/4p1p1/3pP2p/3P1P1P/2r3P1/1R4K1/8 b - - 3 40", 17),
        ] {
            let position = Position::from_fen(fen).unwrap();
            assert!(
                (Evaluator::of(&position).unwrap() - value).abs() <= 1,
                "{fen}"
            );
        }
    }
}
