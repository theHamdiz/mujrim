//! The search for variants: simpler than the one for chess, and the same for all of them.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use position::{Color, Kind, Square};
use variants::{Move, Position};

use super::judge::{Judge, judge};
use crate::search::{MATE, MATE_IN_MAX, MAX_PLY};
use crate::table::{Bound, Entry, Table};
use crate::time::Budget;

const INFINITE: i32 = MATE + 1;
/// Nodes a thread searches before it tells the others and looks at the clock.
const COUNTED_AT_ONCE: u64 = 1024;

pub struct Limits {
    pub depth: i32,
    pub nodes: u64,
    pub budget: Budget,
    pub lines: usize,
    /// Stop at a mate in this many moves.
    pub mate: Option<i32>,
    /// Only these first moves count, unless the list is empty.
    pub moves: Vec<Move>,
}

pub struct Shared<'a> {
    pub table: &'a Table,
    /// Set by the interface.
    pub stop: &'a AtomicBool,
    pub done: AtomicBool,
    pub nodes: AtomicU64,
}

/// One line that a search found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub depth: i32,
    pub deepest: usize,
    pub score: i32,
    pub line: Vec<Move>,
}

/// What one thread remembers.
pub struct Worker {
    nodes: u64,
    counted: u64,
    started: Instant,
    deepest: usize,
    stopped: bool,
    killers: [[Move; 2]; MAX_PLY + 2],
    /// How well quiet moves did, for each side, piece and square. Drops have rows of their own.
    history: Box<[[[i32; 64]; 12]; 2]>,
    answers: Box<[[Move; 64]; 6]>,
    /// Keys of the game and of the line that is searched.
    keys: Vec<u64>,
    line: Vec<Vec<Move>>,
}

impl Default for Worker {
    fn default() -> Self {
        Self {
            nodes: 0,
            counted: 0,
            started: Instant::now(),
            deepest: 0,
            stopped: false,
            killers: [[Move::NONE; 2]; MAX_PLY + 2],
            history: Box::new([[[0; 64]; 12]; 2]),
            answers: Box::new([[Move::NONE; 64]; 6]),
            keys: Vec::new(),
            line: vec![Vec::new(); MAX_PLY + 2],
        }
    }
}

/// The row of the history table for a move.
fn row(position: &Position, mv: Move) -> usize {
    match (mv.drop(), mv.from()) {
        (Some(kind), _) => 6 + kind.index(),
        (_, Some(from)) => position
            .piece_on(from)
            .map_or(0, |piece| piece.kind().index()),
        _ => 0,
    }
}

const fn stored(mv: Move) -> position::Move {
    position::Move::from_bits(mv.bits())
}

/// The order in which pieces are worth taking.
const TAKEN: [i32; 6] = [100, 320, 330, 500, 950, 2_000];

/// A move with the score by which it is ordered.
type Ordered = (i32, Move);

/// Moves the best of the rest to the front and returns it.
fn pick(moves: &mut [Ordered], at: usize) -> Ordered {
    let mut best = at;
    for index in at + 1..moves.len() {
        if moves[index].0 > moves[best].0 {
            best = index;
        }
    }
    moves.swap(at, best);
    moves[at]
}

impl Worker {
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Searches deeper and deeper, and calls `report` with each line that is finished.
    pub fn run<R: Judge>(
        &mut self,
        shared: &Shared,
        position: &Position,
        keys: &[u64],
        limits: &Limits,
        leads: bool,
        mut report: impl FnMut(usize, &Found, u64, Duration),
    ) -> Vec<Found> {
        self.started = Instant::now();
        (self.nodes, self.counted, self.stopped) = (0, 0, false);
        self.killers = [[Move::NONE; 2]; MAX_PLY + 2];
        self.keys.clear();
        self.keys.extend_from_slice(keys);
        for row in self.history.as_flattened_mut().as_flattened_mut() {
            *row /= 4;
        }
        let mut roots: Vec<Move> = position.legal_moves::<R>().to_vec();
        if !limits.moves.is_empty() {
            roots.retain(|mv| limits.moves.contains(mv));
        }
        let lines = limits.lines.clamp(1, roots.len().max(1));
        let mut found: Vec<Found> = vec![Found::default(); lines];
        if let Some(&first) = roots.first() {
            // Something to play, even if there is no time at all.
            found[0].line = vec![first];
        }
        let mut settled_for = 0;
        let only = roots.len() == 1 && limits.budget.is_timed();
        for depth in 1..=limits.depth {
            if roots.is_empty() {
                break;
            }
            let before = (found[0].line.first().copied(), found[0].score);
            let mut taken = Vec::new();
            for (index, slot) in found.iter_mut().enumerate() {
                let window = (depth > 4).then_some(slot.score);
                let Some(result) =
                    self.aspire::<R>(shared, position, depth, &mut roots, &taken, window, limits)
                else {
                    break;
                };
                taken.extend(result.line.first());
                if leads {
                    let nodes = shared.nodes.load(Relaxed) + self.nodes - self.counted;
                    report(index, &result, nodes, self.started.elapsed());
                }
                *slot = result;
            }
            if self.stopped {
                break;
            }
            let (best, score) = (found[0].line.first().copied(), found[0].score);
            settled_for = if best == before.0 { settled_for + 1 } else { 0 };
            if !leads {
                continue;
            }
            let drop = before.1 - score;
            let enough =
                limits
                    .budget
                    .enough(self.started.elapsed(), depth, 0.5, settled_for, drop, drop);
            let mated = limits
                .mate
                .is_some_and(|moves| score >= MATE - 2 * moves.max(1));
            let certain = limits.budget.is_timed() && MATE - score.abs() < depth / 2;
            if enough || mated || certain || (only && depth >= 4) {
                break;
            }
        }
        shared.nodes.fetch_add(self.nodes - self.counted, Relaxed);
        self.counted = self.nodes;
        found.retain(|found| !found.line.is_empty());
        found
    }

    /// Searches the root with a narrow window that opens as needed.
    #[expect(clippy::too_many_arguments, reason = "each is a part of the task")]
    fn aspire<R: Judge>(
        &mut self,
        shared: &Shared,
        position: &Position,
        depth: i32,
        roots: &mut [Move],
        taken: &[Move],
        last: Option<i32>,
        limits: &Limits,
    ) -> Option<Found> {
        let mut width = 30;
        let (mut low, mut high) = last.map_or((-INFINITE, INFINITE), |score| {
            (
                (score - width).max(-INFINITE),
                (score + width).min(INFINITE),
            )
        });
        loop {
            self.deepest = 0;
            let score =
                self.root::<R>(shared, position, depth, [low, high], roots, taken, limits)?;
            width *= 3;
            if score <= low && low > -INFINITE {
                low = (score - width).max(-INFINITE);
            } else if score >= high && high < INFINITE {
                high = (score + width).min(INFINITE);
            } else {
                return Some(Found {
                    depth,
                    deepest: self.deepest,
                    score,
                    line: self.line[0].clone(),
                });
            }
        }
    }

    #[expect(clippy::too_many_arguments, reason = "each is a part of the task")]
    fn root<R: Judge>(
        &mut self,
        shared: &Shared,
        position: &Position,
        depth: i32,
        [low, high]: [i32; 2],
        roots: &mut [Move],
        taken: &[Move],
        limits: &Limits,
    ) -> Option<i32> {
        let mut best = -INFINITE;
        let mut alpha = low;
        for index in 0..roots.len() {
            let mv = roots[index];
            if taken.contains(&mv) {
                continue;
            }
            let next = position.play::<R>(mv);
            self.keys.push(position.key());
            let mut score = -INFINITE;
            let quiet = !mv.is_capture() && mv.promotion().is_none();
            let less = i32::from(index > 4 && depth > 3 && quiet && !next.in_check::<R>());
            if best > -INFINITE {
                score = -self.search::<R>(
                    shared,
                    &next,
                    1,
                    depth - 1 - less,
                    [-alpha - 1, -alpha],
                    mv,
                    limits,
                );
            }
            if best == -INFINITE || score > alpha {
                score = -self.search::<R>(shared, &next, 1, depth - 1, [-high, -alpha], mv, limits);
            }
            self.keys.pop();
            if self.stopped {
                // A better move that was proven already may still be played.
                return None;
            }
            if score > best {
                best = score;
                if score > alpha {
                    alpha = score;
                    self.extend_line(0, mv);
                    roots[..=index].rotate_right(1);
                }
                if score >= high {
                    break;
                }
            }
        }
        Some(best)
    }

    fn extend_line(&mut self, ply: usize, mv: Move) {
        let (here, below) = self.line.split_at_mut(ply + 1);
        here[ply].clear();
        here[ply].push(mv);
        if let Some(below) = below.first() {
            here[ply].extend_from_slice(below);
        }
    }

    /// Counts a node, and now and then looks whether the time is up.
    fn count(&mut self, shared: &Shared, limits: &Limits) {
        self.nodes += 1;
        if self.nodes < self.counted + COUNTED_AT_ONCE.min(limits.nodes) {
            return;
        }
        let all = shared.nodes.fetch_add(self.nodes - self.counted, Relaxed);
        let all = all + self.nodes - self.counted;
        self.counted = self.nodes;
        self.stopped |= all >= limits.nodes
            || shared.stop.load(Relaxed)
            || shared.done.load(Relaxed)
            || limits.budget.exhausted(self.started.elapsed());
    }

    /// Whether the position was there before, as far back as it can have been.
    fn repeats(&self, position: &Position) -> bool {
        let back = usize::from(position.halfmoves());
        self.keys
            .iter()
            .rev()
            .take(back)
            .skip(1)
            .step_by(2)
            .any(|&key| key == position.key())
    }

    #[expect(clippy::too_many_arguments, reason = "each is a part of the task")]
    fn search<R: Judge>(
        &mut self,
        shared: &Shared,
        position: &Position,
        ply: usize,
        mut depth: i32,
        [mut alpha, beta]: [i32; 2],
        last: Move,
        limits: &Limits,
    ) -> i32 {
        self.line[ply].clear();
        self.count(shared, limits);
        if self.stopped {
            return 0;
        }
        self.deepest = self.deepest.max(ply);
        if let Some(verdict) = R::decided(position) {
            return match verdict.winner {
                None => 0,
                Some(winner) if winner == position.side() => MATE - ply as i32,
                Some(_) => ply as i32 - MATE,
            };
        }
        let fifty = R::FIFTY_MOVES && position.halfmoves() >= 100;
        if fifty || self.repeats(position) {
            return 0;
        }
        if ply >= MAX_PLY - 1 {
            return judge::<R>(position);
        }
        let checked = position.in_check::<R>();
        if checked {
            depth += 1;
        }
        if depth <= 0 {
            return self.calm::<R>(shared, position, ply, [alpha, beta], FORCED, limits);
        }
        let on_line = beta - alpha > 1;
        let known = shared.table.read(position.key(), ply);
        if let Some(entry) = known
            && !on_line
            && entry.depth >= depth
            && (entry.bound.proves(entry.score, beta) && entry.score >= beta
                || entry.bound.proves(entry.score, alpha + 1) && entry.score <= alpha)
        {
            return entry.score;
        }
        let known_move = known.map_or(Move::NONE, |entry| Move::from_bits(entry.mv.bits()));
        let eval = known
            .filter(|entry| entry.eval != 0)
            .map_or_else(|| judge::<R>(position), |entry| entry.eval);
        let far_from_mate = beta.abs() < MATE_IN_MAX;
        if !on_line && !checked && far_from_mate && !R::MUST_CAPTURE {
            // So far ahead that the other side will not let it come to this.
            if depth <= 6 && eval - 110 * depth >= beta {
                return eval;
            }
            let has_pieces = position.pieces(position.side(), Kind::Pawn)
                | position.pieces(position.side(), Kind::King)
                != position.color(position.side());
            if R::MAY_PASS && depth >= 3 && eval >= beta && has_pieces && last.is_some() {
                let next = position.pass();
                let less = 3 + depth / 4 + ((eval - beta) / 200).min(3);
                self.keys.push(position.key());
                let score = -self.search::<R>(
                    shared,
                    &next,
                    ply + 1,
                    depth - less,
                    [-beta, -beta + 1],
                    Move::NONE,
                    limits,
                );
                self.keys.pop();
                if self.stopped {
                    return 0;
                }
                if score >= beta {
                    return if score >= MATE_IN_MAX { beta } else { score };
                }
            }
        }
        if depth >= 5 && !known_move.is_some() {
            depth -= 1;
        }

        let pseudo = position.pseudo_moves::<R>(false);
        let mut moves = [(0, Move::NONE); 512];
        let moves = &mut moves[..pseudo.len()];
        let side = position.side();
        let answer = self.answer_to(position, last);
        for (slot, &mv) in moves.iter_mut().zip(pseudo.iter()) {
            *slot = (
                if mv == known_move {
                    i32::MAX
                } else {
                    self.promise::<R>(position, mv, ply, answer)
                },
                mv,
            );
        }
        let before = alpha;
        let (mut best, mut best_move) = (-INFINITE, Move::NONE);
        let (mut legal, mut quiets) = (0, 0_usize);
        let mut tried = [Move::NONE; 32];
        for index in 0..moves.len() {
            let (_, mv) = pick(moves, index);
            let quiet = !mv.is_capture() && mv.promotion().is_none();
            if quiet && !on_line && !checked && best > -MATE_IN_MAX && !R::MUST_CAPTURE {
                let most = 6 + depth * depth * if R::DROPS { 2 } else { 1 };
                let hopeless = depth <= 5 && eval + 120 + 110 * depth <= alpha;
                if depth <= 7 && (quiets as i32 >= most || hopeless) && quiets > 2 {
                    continue;
                }
            }
            let Some(next) = position.after::<R>(mv) else {
                continue;
            };
            shared.table.prefetch(next.key());
            legal += 1;
            self.keys.push(position.key());
            let mut score = -INFINITE;
            let mut full = on_line && legal == 1;
            if !full {
                let mut less = 0;
                if depth >= 3 && legal > 3 && quiet && !checked {
                    less = reduction(depth, legal) - i32::from(on_line);
                    less -= (self.history[side.index()][row(position, mv)][mv.to().index()]
                        / 5_000)
                        .clamp(-1, 2);
                    less -= i32::from(next.in_check::<R>());
                    less = less.clamp(0, depth - 2);
                }
                let window = [-alpha - 1, -alpha];
                score =
                    -self.search::<R>(shared, &next, ply + 1, depth - 1 - less, window, mv, limits);
                if score > alpha && less > 0 {
                    score =
                        -self.search::<R>(shared, &next, ply + 1, depth - 1, window, mv, limits);
                }
                full = on_line && score > alpha;
            }
            if full {
                let window = [-beta, -alpha];
                score = -self.search::<R>(shared, &next, ply + 1, depth - 1, window, mv, limits);
            }
            self.keys.pop();
            if self.stopped {
                return 0;
            }
            if score > best {
                best = score;
                best_move = mv;
                if score > alpha {
                    alpha = score;
                    self.extend_line(ply, mv);
                }
                if score >= beta {
                    if quiet {
                        self.praise(position, mv, &tried[..quiets.min(32)], ply, depth, last);
                    }
                    break;
                }
            }
            if quiet {
                if let Some(slot) = tried.get_mut(quiets) {
                    *slot = mv;
                }
                quiets += 1;
            }
        }
        if legal == 0 {
            return match (R::MUST_CAPTURE, checked) {
                (true, _) => MATE - ply as i32,
                (false, true) => ply as i32 - MATE,
                (false, false) => 0,
            };
        }
        let bound = if best >= beta {
            Bound::Lower
        } else if best > before {
            Bound::Exact
        } else {
            Bound::Upper
        };
        shared.table.write(
            position.key(),
            ply,
            Entry {
                mv: stored(if bound == Bound::Upper {
                    Move::NONE
                } else {
                    best_move
                }),
                score: best,
                eval,
                depth,
                bound,
                on_line,
            },
        );
        best
    }

    /// Plays out captures until the position is calm enough to be judged. Of captures that are a
    /// duty it follows only `forced_left` with a choice, as they would never end.
    fn calm<R: Judge>(
        &mut self,
        shared: &Shared,
        position: &Position,
        ply: usize,
        [mut alpha, beta]: [i32; 2],
        forced_left: i32,
        limits: &Limits,
    ) -> i32 {
        let moves = position.pseudo_moves::<R>(true);
        // Where taking is a duty, one cannot decline.
        let forced = R::MUST_CAPTURE && moves.iter().any(|mv| mv.is_capture());
        if forced && forced_left == 0 {
            return judge::<R>(position);
        }
        let forced_left = forced_left - i32::from(forced && moves.len() > 1);
        let mut best = -INFINITE;
        if !forced {
            best = judge::<R>(position);
            if best >= beta {
                return best;
            }
            alpha = alpha.max(best);
        }
        let standing = best;
        let mut list = [(0, Move::NONE); 512];
        let list = &mut list[..moves.len()];
        for (slot, &mv) in list.iter_mut().zip(moves.iter()) {
            *slot = (self.promise::<R>(position, mv, ply, Move::NONE), mv);
        }
        for index in 0..list.len() {
            let (promise, mv) = pick(list, index);
            if !forced {
                let gain = self.gain::<R>(position, mv);
                let losing = promise < LOSING;
                if losing || (standing + gain + 180 <= alpha && mv.promotion().is_none()) {
                    continue;
                }
            }
            let Some(next) = position.after::<R>(mv) else {
                continue;
            };
            self.keys.push(position.key());
            self.line[ply + 1].clear();
            self.count(shared, limits);
            self.deepest = self.deepest.max(ply + 1);
            let score = if let Some(verdict) = R::decided(&next) {
                match verdict.winner {
                    None => 0,
                    Some(winner) if winner == position.side() => MATE - 1 - ply as i32,
                    Some(_) => 1 + ply as i32 - MATE,
                }
            } else if ply + 1 >= MAX_PLY - 1 {
                -judge::<R>(&next)
            } else {
                -self.calm::<R>(shared, &next, ply + 1, [-beta, -alpha], forced_left, limits)
            };
            self.keys.pop();
            if self.stopped {
                return 0;
            }
            if score > best {
                best = score;
                if score > alpha {
                    alpha = score;
                    self.extend_line(ply, mv);
                }
                if score >= beta {
                    break;
                }
            }
        }
        best
    }

    /// What a capture wins at once.
    #[expect(clippy::unused_self, reason = "reads like its neighbours")]
    fn gain<R: Judge>(&self, position: &Position, mv: Move) -> i32 {
        let worth = |square: Square| {
            position
                .piece_on(square)
                .map_or(TAKEN[0], |piece| TAKEN[piece.kind().index()])
        };
        let mut gain = if mv.is_capture() { worth(mv.to()) } else { 0 };
        if R::EXPLOSIONS && mv.is_capture() {
            let us = position.side();
            let near = position::king(mv.to()) & !position.pieces(us, Kind::Pawn);
            for square in position::Squares(near & !position.pieces(!us, Kind::Pawn)) {
                let Some(piece) = position.piece_on(square) else {
                    continue;
                };
                // The piece that takes is counted below.
                if Some(square) != mv.from() {
                    let value = TAKEN[piece.kind().index()];
                    gain += if piece.color() == us { -value } else { value };
                }
            }
            gain -= mv.from().map_or(0, worth);
        } else if R::DROPS {
            gain *= 2;
        }
        gain
    }

    /// How early to try a move. Captures that lose something are below [`LOSING`].
    fn promise<R: Judge>(&self, position: &Position, mv: Move, ply: usize, answer: Move) -> i32 {
        let crowned = mv.promotion().map_or(0, |kind| {
            if kind == Kind::Queen {
                900_000
            } else {
                -900_000
            }
        });
        if mv.is_capture() {
            let gain = self.gain::<R>(position, mv);
            if R::EXPLOSIONS {
                return crowned
                    + if gain >= 0 {
                        1_000_000 + gain
                    } else {
                        LOSING - 1_000 + gain
                    };
            }
            let attacker = mv
                .from()
                .and_then(|from| position.piece_on(from))
                .map_or(0, |piece| TAKEN[piece.kind().index()]);
            if R::MUST_CAPTURE {
                return 1_000_000 + attacker - gain;
            }
            let taken = if R::DROPS { gain / 2 } else { gain };
            let defended = attacker > taken + 50 && self.is_covered(position, mv.to());
            return crowned
                + if defended {
                    LOSING - 1_000 + taken - attacker
                } else {
                    1_000_000 + gain * 16 - attacker
                };
        }
        if crowned != 0 {
            return crowned;
        }
        let [first, second] = self.killers[ply];
        if mv == first {
            return 800_000;
        }
        if mv == second {
            return 790_000;
        }
        if mv == answer {
            return 780_000;
        }
        self.history[position.side().index()][row(position, mv)][mv.to().index()]
    }

    /// Whether a pawn of the other side guards a square.
    #[expect(clippy::unused_self, reason = "reads like its neighbours")]
    fn is_covered(&self, position: &Position, square: Square) -> bool {
        let us = position.side();
        position::pawn(us, square) & position.pieces(!us, Kind::Pawn) != 0
            || position::knight(square) & position.pieces(!us, Kind::Knight) != 0
            || position::king(square) & position.pieces(!us, Kind::King) != 0
            || position::bishop(square, position.occupied()) & position.pieces(!us, Kind::Bishop)
                != 0
    }

    fn answer_to(&self, position: &Position, last: Move) -> Move {
        if !last.is_some() {
            return Move::NONE;
        }
        position.piece_on(last.to()).map_or(Move::NONE, |piece| {
            self.answers[piece.kind().index()][last.to().index()]
        })
    }

    /// Remembers a quiet move that refuted the last one, and the others that did not.
    fn praise(
        &mut self,
        position: &Position,
        mv: Move,
        others: &[Move],
        ply: usize,
        depth: i32,
        last: Move,
    ) {
        let [first, _] = self.killers[ply];
        if first != mv {
            self.killers[ply] = [mv, first];
        }
        if last.is_some()
            && let Some(piece) = position.piece_on(last.to())
        {
            self.answers[piece.kind().index()][last.to().index()] = mv;
        }
        let side: Color = position.side();
        let bonus = (depth * depth * 12 + 60 * depth).min(1_800);
        let mut adjust = |mv: Move, by: i32| {
            let slot = &mut self.history[side.index()][row(position, mv)][mv.to().index()];
            *slot += by - *slot * by.abs() / 16_384;
        };
        adjust(mv, bonus);
        others.iter().for_each(|&other| adjust(other, -bonus));
    }
}

/// Choices between captures that are followed where taking is a duty.
const FORCED: i32 = 3;

/// Captures with less promise than this lose more than they win.
const LOSING: i32 = -100_000;

/// How much less deep to look at a move that comes late.
fn reduction(depth: i32, count: i32) -> i32 {
    let log = |value: i32| f64::from(value).ln();
    (0.6 + log(depth) * log(count) / 2.2) as i32
}
