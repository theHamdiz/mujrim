//! Principal variation search tuned around the Ateed network.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use adapter::memory::ZeroedBox;
use adapter::{Ending, Tables};
use position::{Color, Kind, Move, Position, between, connecting_move};

use crate::history::{FOLLOWS, History, Step};
use crate::network::Evaluator;
use crate::picker::{Picker, Stage, VALUES};
use crate::table::{Bound, Entry, Table};
use crate::time::Budget;
use crate::tuning as t;

pub const MAX_PLY: usize = 128;
pub const MATE: i32 = 32_000;
/// Scores beyond this are mates found within the search.
pub const MATE_IN_MAX: i32 = MATE - MAX_PLY as i32;
const INFINITE: i32 = 32_500;
const EVAL_LIMIT: i32 = 20_000;
/// A win that the endgame tables know: more than any evaluation, less than a mate.
const TABLE_WIN: i32 = 25_000;
/// A score that is an even chance to win, measured against Stockfish 19 on positions of games.
const PAWN: i32 = 215;
/// Stands for the missing static evaluation of a position in check.
const UNKNOWN: i32 = -INFINITE;

/// Reductions are counted in fractions of a ply.
const ONE: i32 = 1024;
/// Frames before the root, so that looking back never needs a check.
const BEFORE: usize = 6;

#[derive(Clone, Copy)]
struct Line {
    moves: [Move; MAX_PLY],
    len: usize,
}

impl Line {
    const EMPTY: Self = Self {
        moves: [Move::NONE; MAX_PLY],
        len: 0,
    };

    fn as_slice(&self) -> &[Move] {
        &self.moves[..self.len.min(MAX_PLY)]
    }

    fn set(&mut self, first: Move, rest: &Self) {
        let len = rest.len.min(MAX_PLY - 1);
        self.moves[0] = first;
        self.moves[1..=len].copy_from_slice(&rest.moves[..len]);
        self.len = len + 1;
    }
}

/// What the search remembers about one ply of the current line.
#[derive(Clone)]
struct Frame {
    /// The move played from here.
    mv: Move,
    step: Step,
    /// Squares the opponent attacked before that move.
    attacked: u64,
    /// Corrected static evaluation.
    eval: i32,
    /// Move left out while testing whether it is the only good one.
    excluded: Move,
    /// How often children of this node failed high.
    cutoffs: u32,
    /// Plies removed from the move that led on from here.
    reduction: i32,
    /// Extra plies granted along the line so far.
    extended: i32,
    /// Moves since the last capture, pawn move or passed turn.
    reversible: usize,
    on_line: bool,
    line: Line,
}

impl Frame {
    const NEW: Self = Self {
        mv: Move::NONE,
        step: Step::NONE,
        attacked: 0,
        eval: UNKNOWN,
        excluded: Move::NONE,
        cutoffs: 0,
        reduction: 0,
        extended: 0,
        reversible: 0,
        on_line: false,
        line: Line::EMPTY,
    };
}

/// What all threads of one search share.
pub struct Shared<'a> {
    pub table: &'a Table,
    /// The endgame tables, if the interface gave any.
    pub endings: Option<&'a Tables>,
    /// Set by the interface.
    pub stop: &'a AtomicBool,
    /// Set when the main thread is done.
    pub done: AtomicBool,
    /// Of all threads, brought up to date every [`COUNTED_AT_ONCE`] nodes.
    pub nodes: AtomicU64,
}

impl<'a> Shared<'a> {
    pub fn new(table: &'a Table, endings: Option<&'a Tables>, stop: &'a AtomicBool) -> Self {
        Self {
            table,
            endings,
            stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        }
    }
}

/// Nodes a thread searches before it tells the others and looks at the clock.
const COUNTED_AT_ONCE: u64 = 1024;

#[derive(Clone)]
pub struct Limits {
    pub depth: i32,
    /// For all threads together.
    pub nodes: u64,
    pub budget: Budget,
    pub lines: usize,
    /// Stop when a mate in this many moves is found.
    pub mate: Option<i32>,
    /// Only these first moves count, unless none of them is legal.
    pub moves: Vec<Move>,
}

impl Limits {
    /// The same with a part of the nodes and of the time.
    pub fn share(&self, part: f64) -> Self {
        let nodes = match self.nodes {
            u64::MAX => u64::MAX,
            nodes => ((nodes as f64 * part) as u64).max(1),
        };
        Self {
            nodes,
            budget: self.budget.scaled(part),
            ..self.clone()
        }
    }

    pub fn no_deeper_than(self, depth: i32) -> Self {
        Self {
            depth: self.depth.min(depth.max(1)),
            ..self
        }
    }

    /// Whether the search will end without being told to.
    pub fn is_limited(&self) -> bool {
        self.nodes < u64::MAX || self.budget != Budget::UNLIMITED || self.depth < MAX_PLY as i32 - 1
    }

    pub const NONE: Self = Self {
        depth: MAX_PLY as i32 - 1,
        nodes: u64::MAX,
        budget: Budget::UNLIMITED,
        lines: 1,
        mate: None,
        moves: Vec::new(),
    };
}

#[derive(Debug, Clone, Copy)]
pub struct Outcome {
    pub mv: Move,
    pub score: i32,
}

/// What one thread found out.
#[derive(Debug, Clone)]
pub struct Finding {
    pub mv: Move,
    pub score: i32,
    /// Of the last finished iteration.
    pub depth: i32,
    pub deepest: usize,
    /// Starts with `mv`.
    pub line: Vec<Move>,
}

impl From<&Report<'_>> for Finding {
    fn from(report: &Report) -> Self {
        Self {
            mv: report.line.first().copied().unwrap_or(Move::NONE),
            score: report.score,
            depth: report.depth,
            deepest: report.deepest,
            line: report.line.to_vec(),
        }
    }
}

/// The number of the finding to trust. Every thread votes for its move, with more
/// weight the deeper it searched and the better it thinks of the move.
pub fn elect(findings: &[Finding]) -> usize {
    const HEADSTART: i64 = 12;
    let lowest = findings.iter().map(|finding| finding.score).min();
    let weight = |finding: &Finding| {
        let above = i64::from(finding.score - lowest.unwrap_or(0));
        (above + HEADSTART) * i64::from(finding.depth)
    };
    let votes = |mv: Move| -> i64 {
        let same = findings.iter().filter(|finding| finding.mv == mv);
        same.map(weight).sum()
    };
    let rank = |finding: &Finding| {
        // A mate that was found needs no majority, and the shortest is best.
        let mate = finding.score.max(MATE_IN_MAX - 1);
        (mate, votes(finding.mv), weight(finding))
    };
    let mut best = 0;
    for (index, finding) in findings.iter().enumerate() {
        if finding.mv.is_some() && rank(finding) > rank(&findings[best]) {
            best = index;
        }
    }
    best
}

fn reductions() -> Box<[[i32; 64]; 64]> {
    let mut table = Box::new([[0; 64]; 64]);
    for (depth, row) in table.iter_mut().enumerate().skip(1) {
        for (count, reduction) in row.iter_mut().enumerate().skip(1) {
            let product = (depth as f64).ln() * (count as f64).ln();
            *reduction = t::reduction_base() + (product * f64::from(t::reduction_slope())) as i32;
        }
    }
    table
}

/// One search thread, with everything it learns. Several are stored in a row, and
/// each has cache lines of its own, which processors fetch in pairs.
#[repr(align(128))]
pub struct Worker {
    history: ZeroedBox<History>,
    evaluator: Evaluator<'static>,
    frames: Box<[Frame]>,
    /// Keys of all positions before the current one.
    keys: Vec<u64>,
    reductions: Box<[[i32; 64]; 64]>,
    /// Nodes spent below each root move.
    effort: Box<[u64; 4096]>,
    /// Root moves already reported when several lines are wanted.
    reported: Vec<Move>,
    /// Root moves to choose from.
    allowed: Vec<Move>,
    /// Whether that leaves out legal ones.
    restricted: bool,
    root: Outcome,
    /// Whether `root` was found in the iteration that is still running.
    improved: bool,
    nodes: u64,
    unreported_nodes: u64,
    node_limit: u64,
    budget: Budget,
    started: Instant,
    /// Of the last search in this game.
    last_score: Option<i32>,
    deepest: usize,
    is_main: bool,
    /// No passed turns before this ply while one is being verified.
    pass_from: usize,
}

impl Worker {
    pub fn new() -> Result<Self, String> {
        Ok(Self::with(Evaluator::new(MAX_PLY)?))
    }

    /// A thread that judges with a given evaluator, which has room for [`MAX_PLY`] moves.
    pub fn with(evaluator: Evaluator<'static>) -> Self {
        Self {
            history: History::new(),
            evaluator,
            frames: vec![Frame::NEW; MAX_PLY + BEFORE + 2].into_boxed_slice(),
            keys: Vec::with_capacity(1024),
            reductions: reductions(),
            effort: Box::new([0; 4096]),
            reported: Vec::new(),
            allowed: Vec::new(),
            restricted: false,
            root: Outcome {
                mv: Move::NONE,
                score: 0,
            },
            improved: false,
            nodes: 0,
            unreported_nodes: 0,
            node_limit: u64::MAX,
            budget: Budget::UNLIMITED,
            started: Instant::now(),
            last_score: None,
            deepest: 0,
            is_main: true,
            pass_from: 0,
        }
    }

    pub fn forget(&mut self) {
        self.last_score = None;
        self.history.clear();
        // The constants may have changed since the last game while tuning.
        self.reductions = reductions();
    }

    pub fn nodes(&self) -> u64 {
        self.nodes
    }

    /// Searches ever deeper until a limit is reached. The main thread calls
    /// `report` with the main line after each finished iteration.
    pub fn run(
        &mut self,
        shared: &Shared,
        position: &Position,
        keys: &[u64],
        limits: &Limits,
        is_main: bool,
        mut report: impl FnMut(&Report),
    ) -> Finding {
        self.keys.clear();
        self.keys.extend_from_slice(keys);
        self.evaluator.reset(position);
        self.effort.fill(0);
        for frame in &mut self.frames {
            *frame = Frame::NEW;
        }
        self.frame(0).reversible = position.halfmoves().min(keys.len());
        self.nodes = 0;
        self.unreported_nodes = 0;
        self.node_limit = limits.nodes;
        self.budget = limits.budget;
        self.started = Instant::now();
        self.is_main = is_main;
        self.pass_from = 0;
        self.improved = false;
        // Without a legal move nothing will replace it.
        self.root = Outcome {
            mv: Move::NONE,
            score: 0,
        };
        self.history.forget_root();
        self.history.fade(t::learn_fade());

        let legal = position.legal_moves();
        let chosen = |mv: &&Move| limits.moves.contains(mv);
        self.allowed.clear();
        self.allowed.extend(legal.iter().filter(chosen));
        if self.allowed.is_empty() {
            self.allowed.extend_from_slice(&legal);
        }
        self.restricted = self.allowed.len() < legal.len();
        let choices = self.allowed.len();
        let lines = limits.lines.clamp(1, choices.max(1));
        let first = self.allowed.first().copied().unwrap_or(Move::NONE);
        let mut best = Finding {
            mv: first,
            score: 0,
            depth: 0,
            deepest: 0,
            line: vec![first],
        };
        // The end of the game needs only one look.
        let deepest = if choices == 0 { 1 } else { limits.depth };
        let mut scores = vec![0; lines];
        let mut settled_for = 0;
        for depth in 1..=deepest {
            self.reported.clear();
            let mut finished = Vec::with_capacity(lines);
            for (index, score) in scores.iter_mut().enumerate() {
                self.deepest = 0;
                let found = self.aspire(shared, position, depth, *score);
                if self.halted(shared) {
                    // A better move found before time ran out still counts.
                    if index == 0 && self.improved && found.mv.is_some() {
                        let depth = best.depth;
                        best = self.finding(found, depth);
                    }
                    break;
                }
                *score = found.score;
                self.reported.push(found.mv);
                finished.push(self.finding(found, depth));
                if self.is_main {
                    report(&Report {
                        depth,
                        deepest: self.deepest,
                        index,
                        score: found.score,
                        nodes: shared.nodes.load(Relaxed) + self.unreported_nodes,
                        elapsed: self.started.elapsed(),
                        fullness: shared.table.fullness(),
                        line: self.frame(0).line.as_slice(),
                    });
                }
            }
            self.improved = false;
            if finished.is_empty() {
                break;
            }
            let first = finished.swap_remove(0);
            settled_for = if first.mv == best.mv {
                settled_for + 1
            } else {
                0
            };
            let drop = best.score - first.score;
            let falling = self.last_score.map_or(0, |last| last - first.score);
            best = first;
            if self.halted(shared) {
                break;
            }
            // Mates are counted in plies here and in moves by the interface.
            let mate = limits
                .mate
                .is_some_and(|moves| best.score.abs() >= MATE - 2 * moves);
            if mate {
                break;
            }
            let effort = self.effort[best.mv.from_to()] as f64 / self.nodes.max(1) as f64;
            if self.is_main
                && self
                    .budget
                    .enough(self.spent(), depth, effort, settled_for, drop, falling)
            {
                break;
            }
            if choices <= 1 && limits.budget.is_timed() {
                break;
            }
        }
        self.last_score = Some(best.score).filter(|score| score.abs() < MATE_IN_MAX);
        best
    }

    /// The outcome of an iteration with the line it was found with.
    fn finding(&self, outcome: Outcome, depth: i32) -> Finding {
        let Outcome { mv, score } = outcome;
        let line = self.frames[BEFORE].line.as_slice();
        Finding {
            mv,
            score,
            depth,
            deepest: self.deepest,
            line: if line.first() == Some(&mv) {
                line.to_vec()
            } else {
                vec![mv]
            },
        }
    }

    /// Searches with a narrow window around the last score, widening it on demand.
    fn aspire(&mut self, shared: &Shared, position: &Position, depth: i32, last: i32) -> Outcome {
        let mut width = t::window() + last.abs() / 400;
        let (mut alpha, mut beta) = (-INFINITE, INFINITE);
        if depth >= 5 {
            alpha = (last - width).max(-INFINITE);
            beta = (last + width).min(INFINITE);
        }
        let mut reduced = 0;
        loop {
            let score = self.search::<true>(
                shared,
                position,
                0,
                alpha,
                beta,
                (depth - reduced).max(1),
                false,
            );
            if self.halted(shared) {
                return self.root;
            }
            if score <= alpha && alpha > -INFINITE {
                beta = (alpha + beta) / 2;
                alpha = (score - width).max(-INFINITE);
                reduced = 0;
            } else if score >= beta && beta < INFINITE {
                beta = (score + width).min(INFINITE);
                reduced = (reduced + 1).min(3);
            } else {
                self.root.score = score;
                return self.root;
            }
            width *= 2;
        }
    }

    fn frame(&mut self, ply: usize) -> &mut Frame {
        &mut self.frames[ply + BEFORE]
    }

    fn steps(&self, ply: usize) -> [Step; 4] {
        FOLLOWS.map(|back| self.frames[ply + BEFORE - back].step)
    }

    /// Whether a root move belongs to the line that is being searched.
    fn is_wanted(&self, mv: Move) -> bool {
        !self.reported.contains(&mv) && (!self.restricted || self.allowed.contains(&mv))
    }

    fn halted(&self, shared: &Shared) -> bool {
        shared.done.load(Relaxed)
    }

    /// What the budget counts.
    fn spent(&self) -> Duration {
        if self.budget.counts_nodes() {
            Duration::from_micros(self.nodes)
        } else {
            self.started.elapsed()
        }
    }

    /// Counts a node and looks at the limits now and then.
    #[inline]
    fn count(&mut self, shared: &Shared) {
        self.nodes += 1;
        self.unreported_nodes += 1;
        if self.nodes >= self.node_limit {
            shared.done.store(true, Relaxed);
        }
        if self.unreported_nodes == COUNTED_AT_ONCE {
            let before = shared.nodes.fetch_add(COUNTED_AT_ONCE, Relaxed);
            self.unreported_nodes = 0;
            if before + COUNTED_AT_ONCE >= self.node_limit {
                shared.done.store(true, Relaxed);
            }
            if self.is_main && (shared.stop.load(Relaxed) || self.budget.exhausted(self.spent())) {
                shared.done.store(true, Relaxed);
            }
        }
    }

    #[inline]
    fn play(&mut self, shared: &Shared, position: &Position, ply: usize, mv: Move) -> Position {
        let step = Step::new(position, mv);
        let next = position.play(mv, &mut ());
        self.evaluator.follow(&next);
        shared.table.prefetch(next.key());
        self.keys.push(position.key());
        let reversible = self.frames[ply + BEFORE].reversible;
        let frame = self.frame(ply);
        frame.mv = mv;
        frame.step = step;
        frame.attacked = position.threats();
        self.frame(ply + 1).reversible = if next.halfmoves() == 0 {
            0
        } else {
            reversible + 1
        };
        self.count(shared);
        next
    }

    fn undo(&mut self) {
        self.keys.pop();
        self.evaluator.back();
    }

    fn is_draw(&self, position: &Position, ply: usize) -> bool {
        if position.is_dead_draw() {
            return true;
        }
        if position.halfmoves() >= 100
            && !(position.in_check() && position.legal_moves().is_empty())
        {
            return true;
        }
        let reach = self.frames[ply + BEFORE].reversible.min(self.keys.len());
        let mut seen = 0;
        for back in (4..=reach).step_by(2) {
            if self.keys[self.keys.len() - back] == position.key() {
                seen += 1;
                // Once is enough inside the search, where either side could repeat again.
                if back < ply || seen == 2 {
                    return true;
                }
            }
        }
        false
    }

    /// Whether the side to move can bring back a position of the line searched.
    #[inline]
    fn can_repeat(&self, position: &Position, ply: usize) -> bool {
        let reach = self.frames[ply + BEFORE].reversible.min(self.keys.len());
        // Positions before the root would have to come up twice more.
        (3..=reach.min(ply.saturating_sub(1)))
            .step_by(2)
            .any(|back| {
                let key = self.keys[self.keys.len() - back];
                connecting_move(position.key(), key).is_some_and(|[one, other]| {
                    let own = position.color(position.side());
                    (one.bit() | other.bit()) & own != 0
                        && between(one, other) & position.occupied() == 0
                })
            })
    }

    /// The score of a position in the endgame tables. Sooner wins count for more.
    #[inline]
    fn known_ending(&self, shared: &Shared, position: &Position, ply: usize) -> Option<i32> {
        let ply = ply as i32;
        Some(match shared.endings?.outcome(position)? {
            Ending::Win => TABLE_WIN - ply,
            Ending::SpoiledWin => 2,
            Ending::Draw => self.draw_score(),
            Ending::SavedLoss => -2,
            Ending::Loss => ply - TABLE_WIN,
        })
    }

    /// A draw, with a little noise so that the search does not go in circles.
    fn draw_score(&self) -> i32 {
        (self.nodes & 2) as i32 - 1
    }

    /// The network's value, adjusted to what usually becomes of an advantage.
    fn evaluate(&mut self, position: &Position) -> i32 {
        let value = self.evaluator.evaluate();
        #[cfg(test)]
        assert_eq!(
            value,
            self.evaluator.afresh(position),
            "{}",
            position.to_fen()
        );
        let material: i32 = [Kind::Knight, Kind::Bishop, Kind::Rook, Kind::Queen]
            .into_iter()
            .map(|kind| position.kind(kind).count_ones() as i32 * VALUES[kind.index()])
            .sum();
        let value = value * (t::material_base() + material * t::material_share() / 1024) / 1024;
        value.clamp(-EVAL_LIMIT, EVAL_LIMIT)
    }

    /// Evaluates a position the table does not know and stores the value at once.
    /// Many nodes end before they have a result to store, and are visited again.
    fn first_evaluation(
        &mut self,
        shared: &Shared,
        position: &Position,
        ply: usize,
        on_line: bool,
    ) -> i32 {
        let eval = self.evaluate(position);
        let entry = Entry {
            mv: Move::NONE,
            score: 0,
            eval,
            depth: 0,
            bound: Bound::None,
            on_line,
        };
        shared.table.write(position.key(), ply, entry);
        eval
    }

    fn corrected(position: &Position, raw: i32, correction: i32) -> i32 {
        // Advantages fade as the fifty-move limit comes closer.
        let faded = raw * (t::fade() - position.halfmoves().min(100) as i32) / t::fade();
        (faded + correction).clamp(-EVAL_LIMIT, EVAL_LIMIT)
    }

    #[expect(clippy::too_many_arguments, clippy::too_many_lines)]
    fn search<const ON_LINE: bool>(
        &mut self,
        shared: &Shared,
        position: &Position,
        ply: usize,
        mut alpha: i32,
        mut beta: i32,
        mut depth: i32,
        expect_cut: bool,
    ) -> i32 {
        if ON_LINE {
            self.frame(ply).line.len = 0;
            self.deepest = self.deepest.max(ply);
        }
        if depth <= 0 {
            return self.quiesce::<ON_LINE>(shared, position, ply, alpha, beta);
        }
        if self.halted(shared) {
            return 0;
        }
        let at_root = ply == 0;
        let in_check = position.in_check();
        if !at_root {
            if self.is_draw(position, ply) {
                return self.draw_score();
            }
            if ply >= MAX_PLY - 1 {
                return if in_check { 0 } else { self.evaluate(position) };
            }
            // Even the fastest mate from here may not matter any more.
            alpha = alpha.max(ply as i32 - MATE);
            beta = beta.min(MATE - ply as i32 - 1);
            if alpha >= beta {
                return alpha;
            }
            // With a repetition at hand, the side to move is not worse than drawing.
            if alpha < 0 && self.can_repeat(position, ply) {
                alpha = self.draw_score();
                if alpha >= beta {
                    return alpha;
                }
            }
            if let Some(score) = self.known_ending(shared, position, ply) {
                return score;
            }
        }

        let excluded = self.frame(ply).excluded;
        let testing = excluded.is_some();
        let steps = self.steps(ply);
        let entry = if testing {
            None
        } else {
            shared.table.read(position.key(), ply)
        };
        let known = entry
            .map(|entry| entry.mv)
            .filter(|&mv| position.is_legal(mv))
            .unwrap_or(Move::NONE);
        let was_on_line = ON_LINE || entry.is_some_and(|entry| entry.on_line);
        self.frame(ply).on_line = was_on_line;

        if let Some(entry) = entry
            && !ON_LINE
            && entry.depth >= depth + i32::from(entry.score >= beta)
            && entry.bound.proves(entry.score, beta)
            && position.halfmoves() < 90
            && (expect_cut == (entry.score >= beta) || depth > 5)
        {
            if entry.score >= beta && known.is_some() && !known.is_noisy() {
                self.history
                    .learn_quiet(position, known, &steps, ply, (120 * depth).min(1200));
            }
            return entry.score;
        }

        // Static evaluation and, where the table knows better, an estimate.
        let raw = match entry {
            _ if in_check || testing => UNKNOWN,
            Some(entry) if entry.eval.abs() <= EVAL_LIMIT => entry.eval,
            Some(_) => self.evaluate(position),
            None => self.first_evaluation(shared, position, ply, was_on_line),
        };
        let correction = if in_check {
            0
        } else {
            self.history.correction(position, &steps)
        };
        let eval = match () {
            () if in_check => UNKNOWN,
            () if testing => self.frame(ply).eval,
            () => Self::corrected(position, raw, correction),
        };
        self.frame(ply).eval = eval;
        let mut estimate = eval;
        if let Some(entry) = entry
            && !in_check
            && entry.bound.proves(entry.score, eval)
            && entry.score.abs() < MATE_IN_MAX
        {
            estimate = entry.score;
        }

        let earlier = [2, 4]
            .into_iter()
            .map(|back| self.frames[ply + BEFORE - back].eval)
            .find(|&eval| eval != UNKNOWN);
        let improving = !in_check && earlier.is_some_and(|earlier| eval > earlier);
        let previous = self.frames[ply + BEFORE - 1].eval;
        let previous_reduction = self.frames[ply + BEFORE - 1].reduction;
        self.frame(ply + 1).cutoffs = 0;
        self.frame(ply + 1).excluded = Move::NONE;

        // The evaluation tells whether the opponent's last move was good for them.
        let last = self.frames[ply + BEFORE - 1].mv;
        if !in_check && !testing && previous != UNKNOWN && last.is_some() && !last.is_noisy() {
            let swing = -(eval + previous) * t::swing_share() / 100;
            let bonus = swing.clamp(-t::swing_most(), t::swing_most());
            let attacked = self.frames[ply + BEFORE - 1].attacked;
            self.history
                .learn_simple(!position.side(), last, attacked, bonus);
        }

        // The reduced move that led here turned out better or worse than expected.
        if !in_check && !testing && !at_root && previous != UNKNOWN {
            if previous_reduction >= 2 && eval < -previous {
                depth += 1;
            } else if previous_reduction >= 2
                && depth >= 2
                && eval + previous > t::previous_reduction_gain()
            {
                depth -= 1;
            }
        }

        if !ON_LINE && !in_check && !testing {
            // Hopelessly behind: only captures could help.
            if estimate < alpha - t::hopeless_base() - t::hopeless_depth() * depth * depth
                && alpha.abs() < 2_000
            {
                let score = self.quiesce::<false>(shared, position, ply, alpha, alpha + 1);
                if score <= alpha {
                    return score;
                }
            }

            // So far ahead that the opponent will not catch up.
            let gained = previous != UNKNOWN && eval > -previous;
            let margin = t::ahead_depth() * depth
                - t::ahead_improving() * i32::from(improving)
                - t::ahead_gained() * i32::from(gained)
                + correction.abs() * t::ahead_correction() / 32;
            if depth <= 9
                && estimate - margin >= beta
                && estimate < MATE_IN_MAX
                && beta > -MATE_IN_MAX
                && (!known.is_some() || known.is_noisy())
            {
                return beta + (estimate - beta) * t::ahead_share() / 1024;
            }

            // Still ahead after letting the opponent move twice.
            if expect_cut
                && depth >= 3
                && estimate >= beta
                && eval >= beta - t::pass_margin_depth() * depth + t::pass_margin()
                && ply >= self.pass_from
                && self.frames[ply + BEFORE - 1].mv.is_some()
                && position.has_pieces_besides_pawns(position.side())
                && beta > -MATE_IN_MAX
            {
                let reduction = (t::pass_base() + t::pass_depth() * depth) / ONE
                    + ((estimate - beta) / t::pass_lead()).min(3);
                let score = self.pass(shared, position, ply, beta, depth - reduction);
                if self.halted(shared) {
                    return 0;
                }
                if score >= beta {
                    let score = if score >= MATE_IN_MAX { beta } else { score };
                    if depth < 14 || self.pass_from > 0 {
                        return score;
                    }
                    // Deep down, make sure that this is not a case of zugzwang.
                    self.pass_from = ply + (depth - reduction).max(4) as usize * 3 / 4;
                    let verified = self.search::<false>(
                        shared,
                        position,
                        ply,
                        beta - 1,
                        beta,
                        depth - reduction,
                        false,
                    );
                    self.pass_from = 0;
                    if verified >= beta {
                        return score;
                    }
                }
            }
        }

        // Without a move to start from, a shallower search finds one first.
        if (ON_LINE || expect_cut) && depth >= 4 && !known.is_some() && !testing {
            depth -= 1;
        }

        // A capture that beats a raised limit in a shallow search will also do here.
        let raised = beta + t::capture_margin() - t::capture_improving() * i32::from(improving);
        if !ON_LINE
            && !in_check
            && !testing
            && depth >= 5
            && beta.abs() < MATE_IN_MAX
            && entry.is_none_or(|entry| entry.depth < depth - 3 || entry.score >= raised)
        {
            let remembered = if known.is_capture() {
                known
            } else {
                Move::NONE
            };
            let mut picker = Picker::winning_captures(remembered, ply, raised - eval);
            while let Some(mv) = picker.next(position, &self.history, &steps) {
                if picker.stage >= Stage::LosingNoisy {
                    break;
                }
                let next = self.play(shared, position, ply, mv);
                let mut score =
                    -self.quiesce::<false>(shared, &next, ply + 1, -raised, -raised + 1);
                if score >= raised && depth > 5 {
                    score = -self.search::<false>(
                        shared,
                        &next,
                        ply + 1,
                        -raised,
                        -raised + 1,
                        depth - 4,
                        !expect_cut,
                    );
                }
                self.undo();
                if self.halted(shared) {
                    return 0;
                }
                if score >= raised {
                    let entry = Entry {
                        mv,
                        score,
                        eval: raw,
                        depth: depth - 3,
                        bound: Bound::Lower,
                        on_line: was_on_line,
                    };
                    shared.table.write(position.key(), ply, entry);
                    return if score < MATE_IN_MAX {
                        score - (raised - beta)
                    } else {
                        score
                    };
                }
            }
        }

        // The table knows a score so high that a slightly deeper search would agree.
        if let Some(entry) = entry
            && !ON_LINE
            && matches!(entry.bound, Bound::Lower | Bound::Exact)
            && entry.depth >= depth - 4
            && entry.score >= beta + t::table_margin()
            && entry.score.abs() < MATE_IN_MAX
            && beta.abs() < MATE_IN_MAX
        {
            return beta + t::table_margin();
        }

        let original_alpha = alpha;
        let mut best = -INFINITE;
        let mut best_move = Move::NONE;
        let mut count = 0;
        let mut tried_quiet = Tried::new();
        let mut tried_noisy = Tried::new();
        let mut picker = Picker::new(known, ply);
        while let Some(mv) = picker.next(position, &self.history, &steps) {
            if mv == excluded || at_root && !self.is_wanted(mv) {
                continue;
            }
            count += 1;
            let noisy = mv.is_noisy();
            let merit = if noisy {
                self.history.noisy(position, mv)
            } else {
                self.history.quiet_merit(position, mv, &steps)
            };
            let mut reduction = self.reductions[depth.min(63) as usize][count.min(63)];
            if noisy {
                reduction = reduction * t::reduction_noisy() / ONE;
            }

            let checks = !noisy && picker.gives_check(position, mv);
            if !at_root && best > -MATE_IN_MAX && position.has_pieces_besides_pawns(position.side())
            {
                let reduced_depth = (depth - reduction / ONE).max(0);
                if !noisy {
                    let enough = (t::enough_base() + depth * depth * t::enough_depth() / 1024)
                        / (2 - i32::from(improving));
                    if count as i32 > enough && !checks {
                        picker.skip_quiets();
                    }
                    if !in_check
                        && !checks
                        && reduced_depth <= 8
                        && estimate
                            + t::futile_base()
                            + t::futile_depth() * reduced_depth
                            + merit / t::futile_merit()
                            <= alpha
                    {
                        picker.skip_quiets();
                        continue;
                    }
                    let remaining = reduced_depth.max(1);
                    if remaining <= 5 && merit < -t::bad_merit() * remaining {
                        continue;
                    }
                    let threshold = -t::quiet_loss() * reduced_depth * reduced_depth;
                    if depth <= 9 && !position.exchange_gains(mv, threshold, &VALUES) {
                        continue;
                    }
                } else {
                    let allowed = -t::noisy_loss() * depth - merit / t::noisy_loss_merit();
                    if picker.stage > Stage::Noisy
                        && depth <= 7
                        && !position.exchange_gains(mv, allowed, &VALUES)
                    {
                        continue;
                    }
                }
            }

            // Is the known move much better than everything else?
            let mut extension = 0;
            if mv == known
                && depth < 6
                && !in_check
                && !testing
                && expect_cut
                && estimate <= alpha - 25
            {
                extension = 1;
            }
            if mv == known
                && !at_root
                && !testing
                && depth >= 6
                && ply < MAX_PLY / 2
                && let Some(entry) = entry
                && entry.depth >= depth - 3
                && matches!(entry.bound, Bound::Lower | Bound::Exact)
                && entry.score.abs() < MATE_IN_MAX
            {
                let slack = t::single_margin()
                    + if was_on_line && !ON_LINE {
                        t::single_line()
                    } else {
                        0
                    };
                let limit = entry.score - depth * slack / 1024;
                self.frame(ply).excluded = mv;
                let score = self.search::<false>(
                    shared,
                    position,
                    ply,
                    limit - 1,
                    limit,
                    (depth - 1) / 2,
                    expect_cut,
                );
                self.frame(ply).excluded = Move::NONE;
                if self.halted(shared) {
                    return 0;
                }
                if score < limit {
                    extension = 1;
                    if score < limit - t::double_margin() - 100 * i32::from(ON_LINE)
                        && self.frame(ply).extended < 12
                    {
                        extension = 2 + i32::from(!noisy && score < limit - t::triple_margin());
                    }
                } else if limit >= beta && !ON_LINE {
                    // Several moves are good enough.
                    return limit;
                } else if entry.score >= beta {
                    extension = -2;
                } else if expect_cut {
                    extension = -1;
                }
            }

            let nodes_before = self.nodes;
            let next = self.play(shared, position, ply, mv);
            let extended = self.frame(ply).extended + extension.max(1) - 1;
            self.frame(ply + 1).extended = extended;
            let mut new_depth = depth - 1 + extension;

            let mut score = 0;
            let mut full = !ON_LINE || count > 1;
            if depth >= 2 && count > 1 + usize::from(at_root) {
                let merit_scale = if noisy {
                    t::reduction_noisy_merit()
                } else {
                    t::reduction_quiet_merit()
                };
                reduction -= merit * ONE / merit_scale;
                reduction += if expect_cut { t::reduction_cut() } else { 0 };
                reduction += if improving {
                    -t::reduction_improving()
                } else {
                    t::reduction_worsening()
                };
                if was_on_line {
                    reduction -= t::reduction_line();
                    reduction -= if ON_LINE { t::reduction_on_line() } else { 0 };
                }
                if let Some(earlier) = earlier
                    && !in_check
                {
                    let gained = (eval - earlier).clamp(-150, 150);
                    reduction -= gained * t::reduction_gain() / 128;
                }
                reduction -= if next.in_check() {
                    t::reduction_check()
                } else {
                    0
                };
                reduction += if known.is_capture() {
                    t::reduction_known_capture()
                } else {
                    0
                };
                if entry.is_some_and(|entry| entry.bound != Bound::None && entry.score <= alpha) {
                    reduction += t::reduction_known_low();
                }
                let cutoffs = self.frame(ply + 1).cutoffs;
                reduction += if cutoffs > 2 {
                    t::reduction_cutoffs()
                } else {
                    0
                };
                // The evaluation is not to be trusted here, so look closer.
                reduction -= correction.abs() * t::reduction_correction() / 64;
                let reduced =
                    (new_depth - reduction / ONE).clamp(1, new_depth.max(1) + i32::from(ON_LINE));
                self.frame(ply).reduction = new_depth - reduced;
                score = -self.search::<false>(
                    shared,
                    &next,
                    ply + 1,
                    -alpha - 1,
                    -alpha,
                    reduced,
                    true,
                );
                self.frame(ply).reduction = 0;
                full = score > alpha && reduced < new_depth;
                if full {
                    new_depth += i32::from(score > best + t::deeper_base() + 2 * new_depth);
                    new_depth -= i32::from(score < best + new_depth);
                    full = reduced < new_depth;
                }
            }
            if full {
                score = -self.search::<false>(
                    shared,
                    &next,
                    ply + 1,
                    -alpha - 1,
                    -alpha,
                    new_depth,
                    !expect_cut,
                );
                if !noisy && (score <= alpha || score >= beta) {
                    let bonus = if score >= beta {
                        reward(depth)
                    } else {
                        -penalty(depth)
                    };
                    self.history
                        .learn_following(Step::new(position, mv), &steps, bonus / 2);
                }
            }
            if ON_LINE && (count == 1 || score > alpha) {
                score =
                    -self.search::<true>(shared, &next, ply + 1, -beta, -alpha, new_depth, false);
            }
            self.undo();
            if self.halted(shared) {
                return 0;
            }

            if at_root {
                self.effort[mv.from_to()] += self.nodes - nodes_before;
            }
            if score > best {
                best = score;
                if score > alpha {
                    best_move = mv;
                    if ON_LINE {
                        let (above, below) = self.frames.split_at_mut(ply + BEFORE + 1);
                        above[ply + BEFORE].line.set(mv, &below[0].line);
                    }
                    if at_root {
                        self.root = Outcome { mv, score };
                        self.improved = true;
                    }
                    if score >= beta {
                        self.frame(ply).cutoffs += 1;
                        break;
                    }
                    alpha = score;
                    // One good move found; the others get less attention.
                    if depth > 3 && depth < 12 && score.abs() < MATE_IN_MAX {
                        depth -= 2;
                    }
                }
            }
            if mv != best_move {
                if noisy {
                    tried_noisy.push(mv);
                } else {
                    tried_quiet.push(mv);
                }
            }
        }

        if count == 0 {
            return match () {
                () if testing => alpha,
                () if in_check => ply as i32 - MATE,
                () => 0,
            };
        }

        if best >= beta && best.abs() < MATE_IN_MAX && beta.abs() < MATE_IN_MAX {
            best = (best * depth + beta) / (depth + 1);
        }
        if best_move.is_some() {
            let (good, bad) = (reward(depth), penalty(depth));
            if best_move.is_noisy() {
                self.history.learn_noisy(position, best_move, good);
            } else {
                self.history
                    .learn_quiet(position, best_move, &steps, ply, good);
                for &mv in tried_quiet.as_slice() {
                    self.history.learn_quiet(position, mv, &steps, ply, -bad);
                }
            }
            for &mv in tried_noisy.as_slice() {
                self.history.learn_noisy(position, mv, -bad);
            }
        } else if !testing && !at_root && best <= original_alpha {
            // Nothing helped, so the opponent's last move was a good one.
            let (last, step) = {
                let frame = &self.frames[ply + BEFORE - 1];
                (frame.mv, frame.step)
            };
            if last.is_some() && !last.is_noisy() {
                let bonus = reward(depth) * t::refuted_alone() / 1024;
                let attacked = self.frames[ply + BEFORE - 1].attacked;
                self.history
                    .learn_simple(!position.side(), last, attacked, bonus);
                let before = self.steps(ply - 1);
                self.history.learn_following(
                    step,
                    &before,
                    reward(depth) * t::refuted_share() / 1024,
                );
            }
        }

        if testing {
            return best;
        }
        let was_on_line = was_on_line
            || best <= original_alpha && !at_root && self.frames[ply + BEFORE - 1].on_line;
        let bound = match () {
            () if best >= beta => Bound::Lower,
            () if best > original_alpha => Bound::Exact,
            () => Bound::Upper,
        };
        if !(at_root && (self.restricted || !self.reported.is_empty())) {
            let entry = Entry {
                mv: best_move,
                score: best,
                eval: raw,
                depth,
                bound,
                on_line: was_on_line,
            };
            shared.table.write(position.key(), ply, entry);
        }
        // Learn how far the evaluation was off, unless tactics explain it.
        if !in_check
            && !best_move.is_noisy()
            && best.abs() < MATE_IN_MAX
            && match bound {
                Bound::Lower => best > eval,
                Bound::Upper => best < eval,
                _ => true,
            }
        {
            self.history
                .learn_correction(position, &steps, depth, best - eval);
        }
        best
    }

    /// Lets the opponent move twice and searches the result with a null window.
    fn pass(
        &mut self,
        shared: &Shared,
        position: &Position,
        ply: usize,
        beta: i32,
        depth: i32,
    ) -> i32 {
        let next = position.pass();
        shared.table.prefetch(next.key());
        self.evaluator.follow(&next);
        self.keys.push(position.key());
        let frame = self.frame(ply);
        frame.mv = Move::NONE;
        frame.step = Step::NONE;
        let extended = frame.extended;
        let child = self.frame(ply + 1);
        child.reversible = 0;
        child.extended = extended;
        self.count(shared);
        let score = -self.search::<false>(shared, &next, ply + 1, -beta, -beta + 1, depth, false);
        self.undo();
        score
    }

    /// Follows captures until the position is quiet enough to evaluate.
    fn quiesce<const ON_LINE: bool>(
        &mut self,
        shared: &Shared,
        position: &Position,
        ply: usize,
        mut alpha: i32,
        beta: i32,
    ) -> i32 {
        if self.halted(shared) {
            return 0;
        }
        if ON_LINE {
            self.frame(ply).line.len = 0;
            self.deepest = self.deepest.max(ply);
        }
        if self.is_draw(position, ply) {
            return self.draw_score();
        }
        let in_check = position.in_check();
        if ply >= MAX_PLY - 1 {
            return if in_check { 0 } else { self.evaluate(position) };
        }
        if alpha < 0 && self.can_repeat(position, ply) {
            alpha = self.draw_score();
            if alpha >= beta {
                return alpha;
            }
        }

        let entry = shared.table.read(position.key(), ply);
        if let Some(entry) = entry
            && !ON_LINE
            && entry.bound.proves(entry.score, beta)
        {
            return entry.score;
        }
        let known = entry
            .map(|entry| entry.mv)
            .filter(|&mv| (in_check || mv.is_noisy()) && position.is_legal(mv))
            .unwrap_or(Move::NONE);

        let steps = self.steps(ply);
        let mut raw = UNKNOWN;
        let mut best = -INFINITE;
        let mut hopeless = -INFINITE;
        if !in_check {
            raw = match entry {
                Some(entry) if entry.eval.abs() <= EVAL_LIMIT => entry.eval,
                Some(_) => self.evaluate(position),
                None => self.first_evaluation(shared, position, ply, false),
            };
            best = Self::corrected(position, raw, self.history.correction(position, &steps));
            if let Some(entry) = entry
                && entry.bound.proves(entry.score, best)
                && entry.score.abs() < MATE_IN_MAX
            {
                best = entry.score;
            }
            if best >= beta {
                return if best < MATE_IN_MAX {
                    (best + beta) / 2
                } else {
                    best
                };
            }
            alpha = alpha.max(best);
            hopeless = best + t::follow_margin();
        }

        let mut best_move = Move::NONE;
        let mut count = 0;
        let mut picker = if in_check {
            Picker::new(known, ply)
        } else {
            Picker::winning_captures(known, ply, 0)
        };
        while let Some(mv) = picker.next(position, &self.history, &steps) {
            count += 1;
            if best > -MATE_IN_MAX {
                if in_check {
                    // One escape is known; look only at captures from here on.
                    picker.skip_quiets();
                    if !mv.is_noisy() {
                        continue;
                    }
                }
                if picker.stage >= Stage::LosingNoisy && !in_check {
                    break;
                }
                if !in_check && count > 3 && !position.exchange_gains(mv, 1, &VALUES) {
                    continue;
                }
                if hopeless > -INFINITE
                    && hopeless <= alpha
                    && !position.exchange_gains(mv, 1, &VALUES)
                {
                    best = best.max(hopeless);
                    continue;
                }
            }
            let next = self.play(shared, position, ply, mv);
            let score = -self.quiesce::<ON_LINE>(shared, &next, ply + 1, -beta, -alpha);
            self.undo();
            if self.halted(shared) {
                return 0;
            }
            if score > best {
                best = score;
                if score > alpha {
                    best_move = mv;
                    if ON_LINE {
                        let (above, below) = self.frames.split_at_mut(ply + BEFORE + 1);
                        above[ply + BEFORE].line.set(mv, &below[0].line);
                    }
                    if score >= beta {
                        break;
                    }
                    alpha = score;
                }
            }
        }
        if in_check && count == 0 {
            return ply as i32 - MATE;
        }
        if best >= beta && best.abs() < MATE_IN_MAX {
            best = (best + beta) / 2;
        }
        let entry = Entry {
            mv: best_move,
            score: best,
            eval: raw,
            depth: 0,
            bound: if best >= beta {
                Bound::Lower
            } else {
                Bound::Upper
            },
            on_line: entry.is_some_and(|entry| entry.on_line),
        };
        shared.table.write(position.key(), ply, entry);
        best
    }
}

fn reward(depth: i32) -> i32 {
    (t::reward_depth() * depth - t::reward_base()).min(t::reward_most())
}

fn penalty(depth: i32) -> i32 {
    (t::penalty_depth() * depth - t::penalty_base()).min(t::penalty_most())
}

/// Moves searched without success.
struct Tried {
    moves: [Move; 32],
    len: usize,
}

impl Tried {
    fn new() -> Self {
        Self {
            moves: [Move::NONE; 32],
            len: 0,
        }
    }

    fn push(&mut self, mv: Move) {
        if let Some(slot) = self.moves.get_mut(self.len) {
            *slot = mv;
            self.len += 1;
        }
    }

    fn as_slice(&self) -> &[Move] {
        &self.moves[..self.len.min(32)]
    }
}

/// One line of progress for the interface.
pub struct Report<'a> {
    pub depth: i32,
    pub deepest: usize,
    /// Which of several requested lines this is, from zero.
    pub index: usize,
    pub score: i32,
    pub nodes: u64,
    pub elapsed: std::time::Duration,
    pub fullness: usize,
    pub line: &'a [Move],
}

impl Report<'_> {
    pub fn to_uci(&self, chess960: bool) -> String {
        use std::fmt::Write;
        let score = if self.score.abs() < MATE_IN_MAX {
            format!("cp {}", adapter::centipawns(self.score, PAWN))
        } else {
            let plies = MATE - self.score.abs();
            format!("mate {}", (plies + 1) / 2 * self.score.signum())
        };
        let seconds = self.elapsed.as_secs_f64().max(1e-6);
        let mut text = format!(
            "info depth {} seldepth {} multipv {} score {score} nodes {} nps {} hashfull {} time {} pv",
            self.depth,
            self.deepest + 1,
            self.index + 1,
            self.nodes,
            (self.nodes as f64 / seconds) as u64,
            self.fullness,
            self.elapsed.as_millis(),
        );
        for mv in self.line {
            let _ = write!(text, " {}", mv.to_uci(chess960));
        }
        text
    }
}

/// The side to move as an index, for clocks given per colour.
pub fn side_index(position: &Position) -> usize {
    usize::from(position.side() == Color::Black)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(fen: &str, depth: i32, lines: usize) -> (Finding, Vec<String>) {
        let limits = Limits {
            depth,
            lines,
            ..Limits::NONE
        };
        run(fen, &limits)
    }

    fn run(fen: &str, limits: &Limits) -> (Finding, Vec<String>) {
        let position = Position::from_fen(fen).unwrap();
        let (table, stop) = (Table::new(4), AtomicBool::new(false));
        let shared = Shared {
            table: &table,
            endings: None,
            stop: &stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        };
        let mut reports = Vec::new();
        let outcome = Worker::new()
            .unwrap()
            .run(&shared, &position, &[], limits, true, |report| {
                // Every reported line can be played.
                let mut position = position;
                for &mv in report.line {
                    assert!(position.is_legal(mv), "{}", report.to_uci(false));
                    position = position.play(mv, &mut ());
                }
                reports.push(report.to_uci(false));
            });
        (outcome, reports)
    }

    #[test]
    fn evaluations_are_kept_when_a_node_ends_early() {
        let fen = "r1bqkbnr/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 0 1";
        let position = Position::from_fen(fen).unwrap();
        for depth in [0, 1] {
            let (table, stop) = (Table::new(1), AtomicBool::new(false));
            let shared = Shared {
                table: &table,
                endings: None,
                stop: &stop,
                done: AtomicBool::new(false),
                nodes: AtomicU64::new(0),
            };
            let mut worker = Worker::new().unwrap();
            worker.evaluator.reset(&position);
            // The side to move is ahead by far more than was asked for.
            let score = worker.search::<false>(&shared, &position, 1, -2_001, -2_000, depth, true);
            assert!(score >= -2_000 && worker.nodes == 0);
            let entry = table.read(position.key(), 1).unwrap();
            assert_eq!(entry.eval, worker.evaluate(&position));
        }
    }

    /// `Worker::evaluate` compares every value with a fresh evaluation here.
    #[test]
    fn the_search_evaluates_the_position_it_is_in() {
        for fen in [
            position::STARTPOS,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        ] {
            search(fen, 6, 1);
        }
    }

    #[test]
    fn mates_are_found_and_counted_in_moves() {
        for (fen, mate) in [
            ("6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1", "mate 1 "),
            ("7k/8/8/8/8/8/R7/1R4K1 w - - 0 1", "mate 2 "),
            ("7k/8/6K1/8/8/8/8/R7 b - - 0 1", "mate -1 "),
        ] {
            let (_, reports) = search(fen, 24, 1);
            assert!(reports.last().unwrap().contains(mate), "{reports:?}");
        }
    }

    #[test]
    fn endgame_tables_decide_what_the_search_reaches() {
        // Whoever has the only piece wins.
        let tables = Tables::by_rule(3, |board| {
            let ours = [board.black, board.white][usize::from(board.white_to_move)];
            Some(if (board.white | board.black).count_ones() < 3 {
                Ending::Draw
            } else if ours & !board.kings != 0 {
                Ending::Win
            } else {
                Ending::Loss
            })
        });
        let position = Position::from_fen("8/8/8/n2k4/8/8/8/R3K3 w - - 0 1").unwrap();
        for (endings, known) in [(None, false), (Some(&tables), true)] {
            let (table, stop) = (Table::new(1), AtomicBool::new(false));
            let shared = Shared {
                table: &table,
                endings,
                stop: &stop,
                done: AtomicBool::new(false),
                nodes: AtomicU64::new(0),
            };
            let limits = Limits {
                depth: 6,
                ..Limits::NONE
            };
            let found = Worker::new()
                .unwrap()
                .run(&shared, &position, &[], &limits, true, |_| {});
            assert_eq!(found.score == TABLE_WIN - 1, known, "{}", found.score);
            assert!(!known || found.mv == position.parse_move("a1a5").unwrap());
        }
    }

    #[test]
    fn stalemate_and_bare_kings_are_draws() {
        let (outcome, _) = search("8/8/8/8/8/5k2/5p2/5K2 b - - 0 1", 8, 1);
        assert!(outcome.score.abs() < MATE_IN_MAX && outcome.mv.is_some());
        let (outcome, _) = search("8/8/4k3/8/8/3K4/8/8 w - - 0 1", 8, 1);
        assert!(outcome.score.abs() <= 1);
    }

    #[test]
    fn a_move_back_to_an_earlier_position_is_seen() {
        let mut position = Position::from_fen("4k3/8/8/8/8/8/4P3/R3K3 w - - 0 1").unwrap();
        let (table, stop) = (Table::new(1), AtomicBool::new(false));
        let shared = Shared {
            table: &table,
            endings: None,
            stop: &stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        };
        let mut worker = Worker::new().unwrap();
        worker.evaluator.reset(&position);
        // Only from the last one can the rook return to where it was.
        let moves = ["a1a2", "e8d8", "a2a3", "d8e8"];
        for (ply, (name, seen)) in moves.iter().zip([false, false, false, true]).enumerate() {
            let mv = position.parse_move(name).unwrap();
            position = worker.play(&shared, &position, ply, mv);
            assert_eq!(worker.can_repeat(&position, ply + 1), seen, "{name}");
        }
    }

    #[test]
    fn several_lines_start_with_different_moves() {
        let (_, reports) = search(position::STARTPOS, 5, 3);
        let first = |text: &String| text.split(" pv ").nth(1).unwrap()[..4].to_string();
        let last: Vec<String> = reports.iter().rev().take(3).map(first).collect();
        assert!(last[0] != last[1] && last[1] != last[2] && last[0] != last[2]);
    }

    #[test]
    fn only_chosen_moves_are_searched_and_nothing_else_is_remembered() {
        let position = Position::from_fen(position::STARTPOS).unwrap();
        let mv = |name| position.parse_move(name).unwrap();
        let limits = Limits {
            depth: 5,
            lines: 3,
            moves: vec![mv("a2a3"), mv("h2h4")],
            ..Limits::NONE
        };
        let (finding, reports) = run(position::STARTPOS, &limits);
        assert!(limits.moves.contains(&finding.mv));
        assert_eq!(finding.line[0], finding.mv);
        assert_eq!(reports.len(), 10, "{reports:?}");
        let chosen = |line: &String| line.contains(" pv a2a3") || line.contains(" pv h2h4");
        assert!(reports.iter().all(chosen), "{reports:?}");
    }

    #[test]
    fn a_wanted_mate_and_the_end_of_the_game_end_the_search() {
        let limits = Limits {
            mate: Some(2),
            ..Limits::NONE
        };
        let (finding, _) = run("7k/8/8/8/8/8/R7/1R4K1 w - - 0 1", &limits);
        assert_eq!(finding.score, MATE - 3);
        let (finding, reports) = run("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", &Limits::NONE);
        assert!(!finding.mv.is_some() && reports.len() == 1);
    }

    #[test]
    fn threads_elect_the_move_most_of_them_trust() {
        let finding = |mv: u16, score, depth| Finding {
            mv: Move::from_bits(mv),
            score,
            depth,
            deepest: 0,
            line: Vec::new(),
        };
        assert_eq!(elect(&[finding(1, 10, 9)]), 0);
        let two_against_one = [finding(1, 30, 12), finding(2, 28, 12), finding(2, 27, 13)];
        assert_eq!(elect(&two_against_one), 1);
        let deeper = [finding(1, 10, 9), finding(2, 10, 14)];
        assert_eq!(elect(&deeper), 1);
        let equal = [finding(1, 10, 9), finding(2, 10, 9)];
        assert_eq!(elect(&equal), 0);
        let mates = [
            finding(1, 90, 20),
            finding(1, 90, 20),
            finding(2, MATE - 9, 12),
            finding(3, MATE - 5, 11),
        ];
        assert_eq!(elect(&mates), 3);
        let lost = [finding(1, -MATE + 4, 12), finding(2, -MATE + 8, 12)];
        assert_eq!(elect(&lost), 1);
        // Without any legal move there is nothing to choose.
        assert_eq!(elect(&[finding(0, 0, 1), finding(0, 0, 1)]), 0);
    }

    /// Up to 15 queens a side, kings anywhere, pawns on the point of promotion.
    fn random_position(random: &mut impl FnMut(u64) -> u64) -> Option<Position> {
        let mut board = ['1'; 64];
        let mut place = |piece: char, random: &mut dyn FnMut(u64) -> u64| {
            let square = random(64) as usize;
            let on_edge = !(8..56).contains(&square);
            if board[square] == '1' && !(on_edge && piece.eq_ignore_ascii_case(&'p')) {
                board[square] = piece;
            }
        };
        place('K', random);
        place('k', random);
        let kinds = [b"QQQQQQqqqqqq".as_slice(), b"PNBRQpnbrq", b"PPPNRpppnr"];
        let kinds = kinds[random(3) as usize];
        for _ in 0..random(36) {
            place(
                char::from(kinds[random(kinds.len() as u64) as usize]),
                random,
            );
        }
        let ranks: Vec<String> = board.chunks(8).map(|rank| rank.iter().collect()).collect();
        let side = ["w", "b"][random(2) as usize];
        let clock = [0, 40, 97, 99, 100, 255][random(6) as usize];
        Position::from_fen(&format!("{} {side} KQkq - {clock} 1", ranks.join("/"))).ok()
    }

    #[test]
    fn no_position_is_too_strange_to_search() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) % below
        };
        let mut table = Table::new(1);
        let mut workers = [Worker::new().unwrap(), Worker::new().unwrap()];
        let stop = AtomicBool::new(false);
        let mut searched = 0;
        while searched < 1500 {
            let Some(position) = random_position(&mut random) else {
                continue;
            };
            searched += 1;
            table.start_search();
            let shared = Shared {
                table: &table,
                endings: None,
                stop: &stop,
                done: AtomicBool::new(false),
                nodes: AtomicU64::new(0),
            };
            let limits = Limits {
                nodes: [1, 40, 400, 1500][random(4) as usize],
                lines: 1 + random(3) as usize,
                ..Limits::NONE
            };
            let [main, other] = &mut workers;
            let found = std::thread::scope(|scope| {
                let help = || other.run(&shared, &position, &[], &limits, false, |_| {});
                let helper = scope.spawn(help);
                let found = main.run(&shared, &position, &[], &limits, true, |_| {});
                shared.done.store(true, Relaxed);
                [found, helper.join().unwrap()]
            });
            let choices = position.legal_moves();
            for finding in &found {
                assert!(
                    choices.contains(&finding.mv) || choices.is_empty() && !finding.mv.is_some(),
                    "{} {finding:?} of {:?} with {} nodes and {} lines",
                    position.to_fen(),
                    choices
                        .iter()
                        .map(|mv| mv.to_uci(false))
                        .collect::<Vec<_>>(),
                    limits.nodes,
                    limits.lines
                );
            }
        }
    }
}
