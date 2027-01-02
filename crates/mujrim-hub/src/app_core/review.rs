//! The review of a finished game: what an engine thinks of every position, and what follows from
//! it for the moves.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mujrim_protocols::{EngineSession, SearchInfo, SearchRequest};
use mujrim_study::annotation::{
    AnnotationContext, Idea, MoveAnnotation, ONLY_MOVE, win_probability,
};
use mujrim_study::durable;
use mujrim_study::exchange::{gains, in_danger, passed, value_on, won_on};
use mujrim_study::explain::Step;
use mujrim_study::pgn::resolve_uci;
use mujrim_study::principles::{Breach, Judgement, broken};
use mujrim_study::training::Puzzle;
use serde::{Deserialize, Serialize};

use super::score::is_mate;
use super::{live_analysis, logic, storage};

/// How long the engine thinks about each position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pace {
    Quick,
    #[default]
    Normal,
    Thorough,
}

impl Pace {
    pub const ALL: [Self; 3] = [Self::Quick, Self::Normal, Self::Thorough];

    pub const fn per_position(self) -> Duration {
        Duration::from_millis(match self {
            Self::Quick => 100,
            Self::Normal => 400,
            Self::Thorough => 2_000,
        })
    }
}

impl std::fmt::Display for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Quick => "Quick, 0.1 s a move",
            Self::Normal => "Normal, 0.4 s a move",
            Self::Thorough => "Thorough, 2 s a move",
        })
    }
}

/// What an engine thinks of one position.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evaluation {
    /// For White.
    pub score: i32,
    /// The best moves for both sides. Empty when the game is over.
    pub line: Vec<String>,
    /// The score of the second-best move for White, if there is one and the engine names it.
    #[serde(default)]
    pub second: Option<i32>,
    /// The score for White if the side to move could wait, where that says something: it is how
    /// zugzwang is told from a game that is lost anyway.
    #[serde(default)]
    pub waiting: Option<i32>,
}

/// What an engine has to be set to for a review, besides its memory and threads.
pub fn options() -> [(String, String); 1] {
    [("MultiPV".to_owned(), "2".to_owned())]
}

/// The positions of a game an engine has looked at, from the first one on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameReview {
    pub engine: String,
    pub evaluations: Vec<Evaluation>,
}

impl GameReview {
    /// How many of `moves` moves have their verdict.
    pub fn done(&self, moves: usize) -> usize {
        self.evaluations.len().saturating_sub(1).min(moves)
    }

    /// The saved review of this game.
    pub fn load(fen: &str, moves: &[String]) -> Option<Self> {
        let text = std::fs::read_to_string(file(fen, moves)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, fen: &str, moves: &[String]) -> Result<(), String> {
        serde_json::to_string(self)
            .map_err(|error| error.to_string())
            .and_then(|text| durable::atomic_write_text(&file(fen, moves), &text))
            .map_err(|error| format!("The review could not be saved: {error}"))?;
        SAVED.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

static SAVED: AtomicU64 = AtomicU64::new(0);

/// How many reviews were saved since the program began.
pub fn saved() -> u64 {
    SAVED.load(Ordering::Relaxed)
}

fn file(fen: &str, moves: &[String]) -> PathBuf {
    // FNV-1a over the start and the moves.
    let game = [fen, &moves.join(" ")].join("\n");
    let name = game.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    storage::data_dir()
        .join("reviews")
        .join(format!("{name:016x}.json"))
}

/// Looks at every position of the game that `known` does not hold yet. Ends early, without an
/// error, once `stop` is set.
pub fn evaluate_game(
    session: &mut EngineSession,
    fen: &str,
    moves: &[String],
    known: usize,
    per_position: Duration,
    stop: &AtomicBool,
    mut on_position: impl FnMut(Evaluation),
) -> Result<(), String> {
    types::init();
    let mut board = types::Board::from_fen(fen)?;
    for ply in 0..=moves.len() {
        if ply >= known {
            let mut look = Look {
                session: &mut *session,
                fen,
                time: per_position,
                stop: &|| stop.load(Ordering::Relaxed),
            };
            let played = moves.get(ply).map(String::as_str);
            let Some(mut evaluation) = look.at(&mut board, &moves[..ply])? else {
                return Ok(());
            };
            if let Some(played) = played {
                look.find_second(&mut evaluation, &mut board, &moves[..ply], played)?;
            }
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            on_position(evaluation);
        }
        if let Some(uci) = moves.get(ply) {
            logic::apply_uci_move(&mut board, uci)?;
        }
    }
    Ok(())
}

/// An engine that looks at the positions of one game.
pub struct Look<'a> {
    pub session: &'a mut EngineSession,
    /// Where the game begins.
    pub fen: &'a str,
    /// How long it thinks about a position.
    pub time: Duration,
    pub stop: &'a dyn Fn() -> bool,
}

impl Look<'_> {
    /// What the engine thinks of `board`, which is reached with `moves`. `None` when it was
    /// stopped.
    pub fn at(
        &mut self,
        board: &mut types::Board,
        moves: &[String],
    ) -> Result<Option<Evaluation>, String> {
        if let Some(score) = live_analysis::final_score(board) {
            return Ok(Some(Evaluation {
                score,
                ..Evaluation::default()
            }));
        }
        let Some(found) = self.search(moves.to_vec(), self.time)? else {
            return Ok(None);
        };
        // The last thing an engine says can be about its second line.
        let line = |number| {
            let mut lines = found.multipv_lines.iter();
            lines.find(|line| line.multipv == number)
        };
        let (score, pv) = line(1).map_or((found.score, &found.pv), |line| (line.score, &line.pv));
        let second = line(2).map(|line| for_white(board, line.score));
        let waiting = match without_moving(board, score) {
            Some(fen) => self.waits(fen)?,
            None => None,
        };
        let for_white = |score| for_white(board, score);
        Ok(Some(Evaluation {
            score: for_white(score),
            line: if pv.is_empty() {
                vec![found.best_move.clone()]
            } else {
                pv.clone()
            },
            second,
            waiting: waiting.map(|score| for_white(-score)),
        }))
    }

    /// Finds the score of the second-best move where the engine has not named it, and where
    /// praise for `played` depends on it: only the engine's own move can be the only good one.
    pub fn find_second(
        &mut self,
        evaluation: &mut Evaluation,
        board: &mut types::Board,
        moves: &[String],
        played: &str,
    ) -> Result<(), String> {
        let is_best = evaluation.line.first().is_some_and(|best| best == played);
        if evaluation.second.is_none() && is_best {
            let score = for_white(board, evaluation.score);
            let others = self.best_of_others(board, moves, played, score)?;
            evaluation.second = others.map(|score| for_white(board, score));
        }
        Ok(())
    }

    /// The score of a position in which the other side has passed, for the side to move there.
    fn waits(&mut self, fen: String) -> Result<Option<i32>, String> {
        let request = SearchRequest {
            movetime: Some(self.time),
            ..SearchRequest::depth_only(fen, 0)
        };
        let found = self.session.search_interruptible(&request, self.stop)?;
        Ok((!(self.stop)()).then_some(found.score))
    }

    fn search(&mut self, moves: Vec<String>, time: Duration) -> Result<Option<SearchInfo>, String> {
        let request = SearchRequest {
            movetime: Some(time),
            moves,
            ..SearchRequest::depth_only(self.fen.to_owned(), 0)
        };
        let found = self.session.search_interruptible(&request, self.stop)?;
        Ok((!(self.stop)()).then_some(found))
    }

    /// The score of the best move besides `best`, for the side to move. Engines that show one
    /// line only are asked about the other moves one by one, in the time of one position. That
    /// ends at the first move which is nearly as good: then `best` was not the only one.
    fn best_of_others(
        &mut self,
        board: &mut types::Board,
        moves: &[String],
        best: &str,
        score: i32,
    ) -> Result<Option<i32>, String> {
        let others: Vec<types::Move> = board
            .generate_legal_moves()
            .iter()
            .filter(|other| other.to_uci() != best)
            .copied()
            .collect();
        let share = self.time / others.len().max(1) as u32;
        let share = share.max(SHORTEST_LOOK);
        let good_enough = |other: i32| win_probability(score) - win_probability(other) < ONLY_MOVE;
        let mut top: Option<(i32, types::Move)> = None;
        let begun = Instant::now();
        for other in others {
            if begun.elapsed() > self.time * 2 + SHORTEST_LOOK {
                // It takes longer than it was told to, and a review has to end.
                return Ok(None);
            }
            let Some(found) = self.after(board, moves, other, share)? else {
                return Ok(None);
            };
            if top.is_none_or(|(top, _)| found > top) {
                top = Some((found, other));
            }
            if good_enough(found) {
                break;
            }
        }
        let Some((found, other)) = top else {
            return Ok(None);
        };
        if good_enough(found) {
            return Ok(Some(found));
        }
        // Before a move is called the only one, its closest rival gets a real look.
        self.after(board, moves, other, self.time)
    }

    /// The score after `other`, for the side that plays it.
    fn after(
        &mut self,
        board: &types::Board,
        moves: &[String],
        other: types::Move,
        time: Duration,
    ) -> Result<Option<i32>, String> {
        let mut next = board.clone();
        next.make_move(other);
        if let Some(score) = live_analysis::final_score(&mut next) {
            return Ok(Some(for_white(board, score)));
        }
        let mut line = moves.to_vec();
        line.push(other.to_uci());
        Ok(self.search(line, time)?.map(|found| -found.score))
    }
}

/// The position with the other side to move, where having to move could be what loses: the side to
/// move stands badly, is not in check, and has few pieces left that could wait.
fn without_moving(board: &types::Board, score: i32) -> Option<String> {
    if board.game().is_some() || score > -WINS {
        return None;
    }
    let pieces = types::Square::ALL.iter().filter(|square| {
        board.piece_on(**square).is_some_and(|(piece, color)| {
            color == board.side_to_move && !matches!(piece, types::Piece::Pawn | types::Piece::King)
        })
    });
    if pieces.count() > FEW_PIECES {
        return None;
    }
    passed(board).map(|next| next.to_fen())
}

/// Turns a score for the side to move into one for White, and back.
fn for_white(board: &types::Board, score: i32) -> i32 {
    match board.side_to_move {
        types::Color::White => score,
        types::Color::Black => -score,
    }
}

/// The score from which on a side wins.
const WINS: i32 = 200;
/// With more pieces than this somebody can nearly always wait.
const FEW_PIECES: usize = 3;
/// How long an engine looks at a move at least.
const SHORTEST_LOOK: Duration = Duration::from_millis(10);

/// The verdict on one move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JudgedMove {
    pub annotation: MoveAnnotation,
    pub by_white: bool,
    /// The scores before and after it, for White.
    pub before: i32,
    pub after: i32,
    pub san: String,
    pub uci: String,
    /// What the engine answers, in UCI form; empty when the game is over.
    pub answer_uci: String,
    /// The move the engine wanted, as in "Nf3", and in UCI form.
    pub better: String,
    pub better_uci: String,
    /// The position before it.
    pub fen: String,
    /// The principle that a weak move broke, when one explains it.
    pub broken: Option<Breach>,
    /// Why a great move is one.
    pub praise: Option<&'static str>,
}

impl JudgedMove {
    pub const fn is_costly(&self) -> bool {
        matches!(
            self.annotation,
            MoveAnnotation::Mistake | MoveAnnotation::Blunder
        )
    }

    /// The puzzle to find the better move in this position.
    pub fn puzzle(&self) -> Puzzle {
        let name = self.fen.replace([' ', '/'], "-");
        Puzzle {
            id: format!("mistake-{name}"),
            fen: self.fen.clone(),
            solution: vec![self.better_uci.clone()],
            themes: vec!["from your games".to_owned()],
            rating: 1_500,
        }
    }
}

/// The verdicts on the moves whose positions have been looked at.
pub fn judge(fen: &str, moves: &[String], evaluations: &[Evaluation]) -> Vec<JudgedMove> {
    types::init();
    Bench::at(fen).map_or_else(Vec::new, |mut bench| bench.go_on(moves, evaluations, 0))
}

/// The verdict on the last of `moves`, from what an engine thinks of the positions around it.
pub fn judge_last(
    fen: &str,
    moves: &[String],
    before: &Evaluation,
    after: &Evaluation,
) -> Option<JudgedMove> {
    let (last, earlier) = moves.split_last()?;
    let mut bench = Bench::at(fen)?;
    for uci in earlier {
        bench.pass(uci)?;
    }
    bench.judge(last, before, after)
}

/// Where the moves of a game are judged one after another.
pub struct Bench {
    board: types::Board,
    /// Where the last move went, and whether it took something there.
    moved_to: Option<(types::Square, bool)>,
}

impl Bench {
    /// The start of a game.
    pub fn at(fen: &str) -> Option<Self> {
        Some(Self {
            board: types::Board::from_fen(fen).ok()?,
            moved_to: None,
        })
    }

    /// The verdicts on the moves after the first `done`, which were judged here before.
    pub fn go_on(
        &mut self,
        moves: &[String],
        evaluations: &[Evaluation],
        done: usize,
    ) -> Vec<JudgedMove> {
        let mut verdicts = Vec::new();
        for (uci, around) in moves.iter().zip(evaluations.windows(2)).skip(done) {
            let [before, after] = around else { break };
            let Some(verdict) = self.judge(uci, before, after) else {
                break;
            };
            verdicts.push(verdict);
        }
        verdicts
    }

    /// Plays a move without a verdict.
    fn pass(&mut self, uci: &str) -> Option<()> {
        let played = logic::find_logged_move(&mut self.board, uci)?;
        self.board.make_move(played);
        self.moved_to = Some((played.to, played.is_capture()));
        Some(())
    }

    fn judge(&mut self, uci: &str, before: &Evaluation, after: &Evaluation) -> Option<JudgedMove> {
        let board = &mut self.board;
        let played = logic::find_logged_move(board, uci)?;
        let by_white = board.side_to_move == types::Color::White;
        let own = |score: i32| if by_white { score } else { -score };
        let better_uci = before.line.first().cloned().unwrap_or_default();
        let step = Step::new(board, played, None);
        let reply = after
            .line
            .first()
            .and_then(|uci| types::Move::from_uci(uci));
        let free = gains(&step.after);
        let takes_back = reply.is_some_and(|reply| reply.to == played.to);
        let takes_something_free =
            reply.is_some_and(|reply| free.iter().any(|gain| gain.by.to == reply.to));
        let context = AnnotationContext {
            best_score_cp: own(before.score),
            played_score_cp: own(after.score),
            second_best_score_cp: before.second.map(own),
            // Taking what was left there is no hard reply to find.
            trap_score_cp: after
                .second
                .filter(|_| !takes_back && !takes_something_free)
                .map(own),
            offers_bait: !free.is_empty(),
            idea: idea(&step, own(after.score), after.waiting.map(own)),
            is_best_move: better_uci == played.to_uci(),
            is_forced: board.generate_legal_moves().len() == 1,
            takes_back: self.moved_to.is_some_and(|(square, took)| {
                square == played.to && (took || value_on(board, square) >= 300)
            }),
            position_in_opening_database: false,
            move_in_opening_database: false,
        };
        let annotation = context.classify();
        // The engine's own move is never a mistake, even if it thinks less of it later.
        let annotation = if better_uci == played.to_uci() {
            match annotation {
                MoveAnnotation::Ok
                | MoveAnnotation::Good
                | MoveAnnotation::Excellent
                | MoveAnnotation::Tricky
                | MoveAnnotation::Inaccuracy
                | MoveAnnotation::Mistake
                | MoveAnnotation::Blunder => MoveAnnotation::Best,
                other => other,
            }
        } else {
            annotation
        };
        let weak = matches!(
            annotation,
            MoveAnnotation::Inaccuracy | MoveAnnotation::Mistake | MoveAnnotation::Blunder
        );
        let answer_uci = after.line.first().cloned().unwrap_or_default();
        let mates = |score: i32| is_mate(score).then_some(score > 0);
        let (was, is) = (mates(own(before.score)), mates(own(after.score)));
        let judgement = Judgement {
            better: resolve_uci(board, &better_uci),
            answer: resolve_uci(&step.after, &answer_uci),
            allows_mate: is == Some(false) && was != Some(false),
            misses_mate: was == Some(true) && is != Some(true),
        };
        let verdict = JudgedMove {
            annotation,
            broken: weak.then(|| broken(&step, judgement)).flatten(),
            praise: context.praise(),
            by_white,
            before: before.score,
            after: after.score,
            san: mujrim_study::pgn::uci_to_san(board, uci),
            uci: uci.to_owned(),
            answer_uci,
            better: mujrim_study::pgn::uci_to_san(board, &better_uci),
            better_uci,
            fen: board.to_fen(),
        };
        self.board = step.after;
        self.moved_to = Some((played.to, played.is_capture()));
        Some(verdict)
    }
}

/// The least that has to be given for a sacrifice: a rook for a knight is one, a bishop for a
/// knight is not.
const GIVEN: i32 = 150;

/// Pieces that differ by less than this are worth the same.
const SAME_WORTH: i32 = 100;

/// What a move does besides being good. `score` is for the side that plays it, and so is
/// `waiting`, the score if the opponent did not have to move.
fn idea(step: &Step, score: i32, waiting: Option<i32>) -> Option<Idea> {
    let (board, next, played) = (&step.before, &step.after, step.played);
    let loses_by_moving = |waiting: i32| {
        waiting <= WINS / 2 && win_probability(score) - win_probability(waiting) >= 2.0 * ONLY_MOVE
    };
    if score >= WINS && waiting.is_some_and(loses_by_moving) {
        Some(Idea::Zugzwang)
    } else if is_sacrifice(board, next, played) {
        Some(Idea::Sacrifice)
    } else if board.game().is_some() {
        None
    } else if is_trade(board, next, played) {
        Some(Idea::Trade)
    } else if is_quiet(board, next, played) {
        Some(Idea::Quiet)
    } else {
        None
    }
}

/// Pieces of the same worth leave the board, or can.
fn is_trade(board: &types::Board, next: &types::Board, played: types::Move) -> bool {
    let (moved, taken) = (value_on(board, played.from), value_on(board, played.to));
    let back = won_on(next, played.to);
    if played.is_capture() {
        return taken >= 300 && back > 0 && (taken - back).abs() < SAME_WORTH;
    }
    let equal = |reply: &types::Move| {
        reply.to == played.to && (value_on(next, reply.from) - moved).abs() < SAME_WORTH
    };
    moved >= 300 && back.abs() < SAME_WORTH && next.clone().generate_legal_moves().iter().any(equal)
}

fn is_quiet(board: &types::Board, next: &types::Board, played: types::Move) -> bool {
    let had_to_leave = || {
        in_danger(board)
            .iter()
            .any(|gain| gain.by.to == played.from)
    };
    let checks = board.in_check() || next.in_check();
    !played.is_capture() && played.promotion.is_none() && !checks && !had_to_leave()
}

/// A piece goes where it can be taken, and what comes back is worth less.
fn is_sacrifice(board: &types::Board, next: &types::Board, played: types::Move) -> bool {
    let value = |square| value_on(board, square);
    value(played.from) >= 300 && won_on(next, played.to) - value(played.to) >= GIVEN
}

/// How well one side played, from 0 to 100: the average over its moves of how much of the winning
/// chance each kept. Forced moves say nothing about a player.
pub fn accuracy(verdicts: &[JudgedMove], white: bool) -> Option<f64> {
    let kept: Vec<f64> = verdicts
        .iter()
        .filter(|verdict| verdict.by_white == white && verdict.annotation != MoveAnnotation::Forced)
        .map(|verdict| {
            let own = |score: i32| win_probability(if white { score } else { -score });
            let lost = (own(verdict.before) - own(verdict.after)).max(0.0) * 100.0;
            (103.167 * (-0.043_54 * lost).exp() - 3.167).clamp(0.0, 100.0)
        })
        .collect();
    (!kept.is_empty()).then(|| kept.iter().sum::<f64>() / kept.len() as f64)
}

/// "2 clown (blunders), 1 stupid (mistake), 3 sloppy (inaccuracies)" of one side.
pub fn faults(verdicts: &[JudgedMove], white: bool) -> String {
    let count = |wanted: MoveAnnotation| {
        verdicts
            .iter()
            .filter(|verdict| verdict.by_white == white && verdict.annotation == wanted)
            .count()
    };
    let parts: Vec<String> = [
        (
            count(MoveAnnotation::Blunder),
            "clown (blunder)",
            "clown (blunders)",
        ),
        (
            count(MoveAnnotation::Mistake),
            "stupid (mistake)",
            "stupid (mistakes)",
        ),
        (
            count(MoveAnnotation::Inaccuracy),
            "sloppy (inaccuracy)",
            "sloppy (inaccuracies)",
        ),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
    .collect();
    if parts.is_empty() {
        "no mistakes".to_owned()
    } else {
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mujrim_study::opening::START_FEN;

    fn moves(line: &[&str]) -> Vec<String> {
        line.iter().map(|uci| (*uci).to_owned()).collect()
    }

    fn seen(score: i32, best: &str) -> Evaluation {
        Evaluation {
            score,
            line: moves(&[best]),
            second: None,
            waiting: None,
        }
    }

    /// 1. f3 e5 2. g4 Qh4#
    fn fools_mate() -> (Vec<String>, Vec<Evaluation>) {
        (
            moves(&["f2f3", "e7e5", "g2g4", "d8h4"]),
            vec![
                seen(30, "e2e4"),
                seen(-60, "e7e5"),
                seen(-60, "g1h3"),
                seen(1 - crate::app_core::score::MATE, "d8h4"),
                Evaluation {
                    score: -crate::app_core::score::MATE,
                    ..Evaluation::default()
                },
            ],
        )
    }

    #[test]
    fn only_what_is_not_won_back_is_a_sacrifice() {
        let given = |fen: &str, uci: &str| {
            let board = types::Board::from_fen(fen).expect("a position");
            let played = logic::find_logged_move(&mut board.clone(), uci).expect("a move");
            let mut next = board.clone();
            next.make_move(played);
            is_sacrifice(&board, &next, played)
        };
        // Knights are offered for each other, and the pawn takes back.
        let trade = "4k3/8/8/8/1n6/8/2P2N2/4K3 w - - 0 1";
        assert!(!given(trade, "f2d3"));
        // The same without the pawn.
        assert!(given("4k3/8/8/8/1n6/8/5N2/4K3 w - - 0 1", "f2d3"));
        // A rook for a protected knight, and a bishop for one.
        assert!(given("4k3/8/3p4/4n3/8/8/8/4R1K1 w - - 0 1", "e1e5"));
        let guarded = "4k3/8/3p4/4n3/8/2B5/8/6K1 w - - 0 1";
        assert!(!given(guarded, "c3e5"));
        // Nothing takes it.
        assert!(!given("4k3/8/8/8/8/8/5N2/4K3 w - - 0 1", "f2d3"));
    }

    /// The verdict on one move, with the scores before it, of the second-best move, after it, and
    /// if the opponent could wait.
    fn told(fen: &str, uci: &str, scores: (i32, i32, i32, Option<i32>)) -> JudgedMove {
        let (before, second, after, waiting) = scores;
        let evaluations = [
            Evaluation {
                second: Some(second),
                ..seen(before, uci)
            },
            Evaluation {
                waiting,
                ..seen(after, "0000")
            },
        ];
        judge(fen, &moves(&[uci]), &evaluations).remove(0)
    }

    #[test]
    fn a_move_that_brings_zugzwang_is_omega() {
        // Kd5 takes the opposition. Black to move loses, and White to move could only draw.
        let fen = "8/3k4/8/8/2KP4/8/8/8 w - - 0 1";
        let found = told(fen, "c4d5", (500, 0, 500, Some(0)));
        assert_eq!(found.annotation, MoveAnnotation::Omega);
        assert!(super::super::report::words(&found).starts_with("Zugzwang"));
        // Where White wins anyway, it is only the best move.
        let found = told(fen, "c4d5", (500, 480, 500, Some(450)));
        assert_eq!(found.annotation, MoveAnnotation::Best);
        // The same for Black.
        let fen = "8/8/8/2kp4/8/8/3K4/8 b - - 0 1";
        let found = told(fen, "c5d4", (-500, 0, -500, Some(0)));
        assert_eq!(found.annotation, MoveAnnotation::Omega);
    }

    #[test]
    fn only_who_is_short_of_moves_is_asked_to_wait() {
        let asked = |fen: &str, score| {
            without_moving(&types::Board::from_fen(fen).expect("a position"), score)
        };
        let ending = "8/3k4/8/3K4/3P4/8/8/8 b - - 1 1";
        let passed = asked(ending, -500).expect("another position");
        assert!(passed.starts_with("8/3k4/8/3K4/3P4/8/8/8 w "), "{passed}");
        assert_eq!(asked(ending, -50), None);
        assert_eq!(asked(START_FEN, -500), None);
        // A king in check cannot wait.
        assert_eq!(asked("3k4/8/3K4/8/8/8/8/3R4 w - - 0 1", 500), None);
        assert_eq!(asked("3k4/8/8/1K6/8/8/8/3R4 b - - 0 1", -900), None);
    }

    #[test]
    fn a_trade_at_the_right_moment_and_a_quiet_defence_are_sigma() {
        // Rooks can be traded on d8, and the king takes back.
        let rooks = "3rk3/5ppp/8/8/8/8/5PPP/3RK3 w - - 0 1";
        let trade = told(rooks, "d1d8", (250, -150, 250, None));
        assert_eq!(trade.annotation, MoveAnnotation::Sigma);
        assert!(trade.praise.is_some_and(|why| why.contains("trade")));
        // Offered on a protected square.
        let offer = "r3k3/5ppp/8/8/8/8/3R1PPP/4K3 w - - 0 1";
        let board = types::Board::from_fen(offer).expect("a position");
        let idea_of = |uci: &str| {
            let played = logic::find_logged_move(&mut board.clone(), uci).expect("a move");
            idea(&Step::new(&board, played, None), 0, None)
        };
        assert_eq!(idea_of("d2a2"), Some(Idea::Sacrifice));
        assert_eq!(idea_of("d2d1"), Some(Idea::Quiet));
        let quiet = told(offer, "d2e2", (-10, -500, -10, None));
        assert_eq!(quiet.annotation, MoveAnnotation::Alpha, "it gives check");
        let quiet = told(offer, "d2b2", (-10, -500, -10, None));
        assert_eq!(quiet.annotation, MoveAnnotation::Sigma);
    }

    #[test]
    fn the_losing_move_is_the_blunder() {
        let (moves, evaluations) = fools_mate();
        let verdicts = judge(START_FEN, &moves, &evaluations);
        assert_eq!(verdicts.len(), 4);
        assert_eq!(verdicts[0].annotation, MoveAnnotation::Inaccuracy);
        assert_eq!(verdicts[0].better, "e4");
        assert_eq!(verdicts[2].annotation, MoveAnnotation::Blunder);
        assert!(verdicts[2].is_costly());
        assert!(!verdicts[1].is_costly() && !verdicts[3].is_costly());
        assert_eq!(
            faults(&verdicts, true),
            "1 clown (blunder), 1 sloppy (inaccuracy)"
        );
        assert_eq!(faults(&verdicts, false), "no mistakes");
        let (white, black) = (
            accuracy(&verdicts, true).expect("moves"),
            accuracy(&verdicts, false).expect("moves"),
        );
        assert!(white < 70.0 && black > 99.0, "{white} {black}");
    }

    #[test]
    fn taking_back_is_not_an_alpha_move_but_finding_the_only_one_is() {
        // 1. e4 d5 2. exd5 Qxd5: everything else leaves Black a pawn down.
        let line = moves(&["e2e4", "d7d5", "e4d5", "d8d5"]);
        let alone = |score, best: &str, second| Evaluation {
            second: Some(second),
            ..seen(score, best)
        };
        let evaluations = [
            seen(30, "e2e4"),
            seen(30, "e7e5"),
            alone(70, "e4d5", 10),
            alone(70, "d8d5", 190),
            seen(70, "b1c3"),
        ];
        let verdicts = judge(START_FEN, &line, &evaluations);
        assert_eq!(verdicts[2].annotation, MoveAnnotation::Best);
        assert_eq!(verdicts[3].annotation, MoveAnnotation::Best);
        let mut clearer = evaluations;
        clearer[2].second = Some(-120);
        let verdicts = judge(START_FEN, &line, &clearer);
        assert_eq!(verdicts[2].annotation, MoveAnnotation::Alpha);
    }

    #[test]
    fn a_trap_makes_an_inaccuracy_tricky() {
        // 1. e4 e5 2. Nf3 Nc6 3. Bc4 Nd4: taking on e5 loses, everything else is good for White.
        let line = moves(&["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "c6d4"]);
        let mut evaluations = vec![seen(30, "e2e4"); 5];
        evaluations.push(seen(20, "g8f6"));
        evaluations.push(Evaluation {
            second: Some(-150),
            ..seen(100, "c2c3")
        });
        let last = |evaluations: &[Evaluation]| {
            let verdicts = judge(START_FEN, &line, evaluations);
            verdicts.last().expect("a verdict").annotation
        };
        assert_eq!(last(&evaluations), MoveAnnotation::Tricky);
        let verdicts = judge(START_FEN, &line, &evaluations);
        assert_eq!(
            crate::app_core::report::words(&verdicts[5]),
            "A trap: Nxe5 looks good and is not. Nf6 was sounder."
        );
        // Here the one good reply takes the knight.
        evaluations[6].line = moves(&["f3d4"]);
        assert_eq!(last(&evaluations), MoveAnnotation::Inaccuracy);
        evaluations[6].line = moves(&["c2c3"]);
        evaluations[6].second = Some(60);
        assert_eq!(last(&evaluations), MoveAnnotation::Inaccuracy);
        let verdicts = judge(START_FEN, &line, &evaluations);
        assert_eq!(faults(&verdicts, false), "1 sloppy (inaccuracy)");
    }

    #[test]
    fn a_forced_move_is_named_and_does_not_count() {
        // The king in the corner can only go to b8.
        let fen = "k7/8/1K6/8/8/8/8/7R b - - 0 1";
        let line = moves(&["a8b8", "h1h8"]);
        let mate = crate::app_core::score::MATE;
        let evaluations = [
            seen(900, "a8b8"),
            seen(mate - 1, "h1h8"),
            Evaluation {
                score: mate,
                ..Evaluation::default()
            },
        ];
        let verdicts = judge(fen, &line, &evaluations);
        assert_eq!(verdicts[0].annotation, MoveAnnotation::Forced);
        assert_ne!(verdicts[1].annotation, MoveAnnotation::Forced);
        assert_eq!(accuracy(&verdicts, false), None);
        assert!(accuracy(&verdicts, true).is_some());
        let marks = crate::app_core::logic::forced_marks(fen, &line);
        assert_eq!(marks, [Some(MoveAnnotation::Forced), None]);
    }

    #[test]
    fn black_to_move_first_is_judged_for_black() {
        let fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        let verdicts = judge(
            fen,
            &moves(&["g7g5"]),
            &[seen(20, "e7e5"), seen(400, "d2d4")],
        );
        assert!(!verdicts[0].by_white);
        assert_eq!(verdicts[0].annotation, MoveAnnotation::Blunder);
        assert_eq!(accuracy(&verdicts, true), None);
    }

    #[test]
    fn a_review_that_was_stopped_judges_what_it_has() {
        let (moves, mut evaluations) = fools_mate();
        evaluations.truncate(3);
        assert_eq!(judge(START_FEN, &moves, &evaluations).len(), 2);
        let review = GameReview {
            engine: "x".to_owned(),
            evaluations,
        };
        assert_eq!(review.done(moves.len()), 2);
        assert_eq!(GameReview::load(START_FEN, &moves), None);
        review.save(START_FEN, &moves).expect("saved");
        assert_eq!(GameReview::load(START_FEN, &moves), Some(review));
        assert_eq!(GameReview::load(START_FEN, &moves[..3]), None);
    }

    #[test]
    fn a_running_review_judges_each_move_once() {
        types::init();
        let (moves, evaluations) = fools_mate();
        let mut bench = Bench::at(START_FEN).expect("a board");
        let mut verdicts = Vec::new();
        for known in 1..=evaluations.len() {
            let fresh = bench.go_on(&moves, &evaluations[..known], verdicts.len());
            assert_eq!(fresh.len(), usize::from(known > 1));
            verdicts.extend(fresh);
        }
        assert_eq!(verdicts, judge(START_FEN, &moves, &evaluations));
    }

    #[test]
    fn a_mistake_becomes_a_puzzle_that_can_be_solved() {
        let (moves, evaluations) = fools_mate();
        let puzzle = judge(START_FEN, &moves, &evaluations)[2].puzzle();
        puzzle.validate().expect("a legal puzzle");
        assert_eq!(puzzle.solution, ["g1h3"]);
    }

    #[test]
    fn reviews_saved_without_a_second_line_are_still_read() {
        let old = r#"{"engine":"x","evaluations":[{"score":12,"line":["e2e4"]}]}"#;
        let review: GameReview = serde_json::from_str(old).expect("an older review");
        assert_eq!(review.evaluations, [seen(12, "e2e4")]);
    }

    #[cfg(unix)]
    #[test]
    fn the_score_is_that_of_the_first_line() {
        use crate::app_core::storage::test_support::script;
        let engine = script(
            "twolines",
            "while read -r line; do case \"$line\" in
uci) echo \"option name MultiPV type spin default 1 min 1 max 9\"; echo uciok;;
isready) echo readyok;;
go*) echo \"info depth 5 multipv 1 score cp 50 pv e2e4\"
echo \"info depth 5 multipv 2 score cp -20 pv a2a3\"; echo \"bestmove e2e4\";;
quit) exit;; esac; done",
        );
        let mut session =
            crate::app_core::engine_check::start(&engine, 16, 1, &options()).expect("it starts");
        let (mut found, go) = (Vec::new(), AtomicBool::new(false));
        let quick = Duration::from_millis(1);
        evaluate_game(&mut session, START_FEN, &[], 0, quick, &go, |it| {
            found.push(it)
        })
        .expect("found");
        assert_eq!((found[0].score, found[0].second), (50, Some(-20)));
        assert_eq!(found[0].line, ["e2e4"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_looks_at_each_missing_position_once() {
        use crate::app_core::storage::test_support::{KNIGHTS, script};
        let engine = script("knights", KNIGHTS);
        let started =
            || crate::app_core::engine_check::start(&engine, 16, 1, &[]).expect("it starts");
        let line = moves(&["g1f3", "g8f6"]);
        let mut found = Vec::new();
        let go = AtomicBool::new(false);
        let quick = Duration::from_millis(1);
        evaluate_game(
            &mut started(),
            START_FEN,
            &line,
            1,
            quick,
            &go,
            |evaluation| {
                found.push(evaluation);
            },
        )
        .expect("the engine answers");
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].score, found[1].score), (-12, 12));

        go.store(true, Ordering::Relaxed);
        evaluate_game(&mut started(), START_FEN, &line, 0, quick, &go, |_| {
            panic!("it was stopped")
        })
        .expect("stopping is no error");
    }
}
