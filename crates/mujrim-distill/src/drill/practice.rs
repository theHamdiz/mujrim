//! Games against stronger engines in which every position is scored by one of them.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ateed::network::Weights;
use position::Color;
use serde::{Deserialize, Serialize};

use super::Plan;
use super::game::{self, Engine, Line, Ours, Player};
use super::journal::Journal;
use crate::model;
use crate::random::Random;

/// Openings that are worse than this for one side teach nothing about chess.
const BALANCED: i32 = 120;
/// Where the network misses this much of a chance to win, the moves around are looked at too.
const MISSED: f32 = 0.1;
const DETOURS: usize = 2;
/// Games between two times the disk is waited for.
const SYNCED: u64 = 32;

/// A game with what the judge said, as it is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Practice {
    pub number: u64,
    /// Which of the teachers it was played against.
    pub teacher: usize,
    pub ours_is_white: bool,
    /// For White.
    pub result: i8,
    pub moves: String,
    /// What the judge said after each move, the first one after the opening.
    pub scores: Vec<Verdict>,
    /// Positions beside the game.
    #[serde(default)]
    pub detours: Vec<Detour>,
}

/// A score for the side to move in centipawns of the judge, and whether the position is quiet: no
/// check, and the best move takes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict(pub i32, pub bool);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Detour {
    /// Moves of the game before it leaves.
    pub after: usize,
    pub moves: String,
    pub score: i32,
}

impl Practice {
    /// Two games in a row have the same opening with the colours exchanged.
    pub const fn pair(number: u64) -> u64 {
        number / 2
    }

    /// Every tenth opening belongs to the exam, and nothing is ever learnt from its games.
    pub fn is_for_exam(number: u64, seed: u64) -> bool {
        Random::new(&[seed, Self::pair(number), EXAM])
            .next()
            .is_multiple_of(10)
    }

    /// Every scored position of the game with the moves before it, from the opening on.
    pub fn walk(&self, mut each: impl FnMut(&Line, usize, Verdict)) -> Result<(), String> {
        let mut line = Line::start();
        let names: Vec<&str> = self.moves.split_whitespace().collect();
        let first = (names.len() + 1)
            .checked_sub(self.scores.len())
            .ok_or_else(|| self.broken())?;
        for ply in 0..=names.len() {
            if let Some(score) = ply.checked_sub(first).map(|at| self.scores[at]) {
                each(&line, ply, score);
            }
            if let Some(name) = names.get(ply) {
                let mv = line
                    .position
                    .parse_move(name)
                    .ok_or_else(|| self.broken())?;
                line.play(mv);
            }
        }
        Ok(())
    }

    fn broken(&self) -> String {
        format!("game {} makes no sense", self.number)
    }
}

/// Keep apart what the same numbers are used for.
const EXAM: u64 = 1;
const OPENING: u64 = 2;
const DETOUR: u64 = 3;

/// Calls `work` on all threads until the numbers below `end` that are not in `done` are used up,
/// `stop` says so or one fails.
pub fn spread<S>(
    threads: usize,
    end: u64,
    done: &HashSet<u64>,
    stop: impl Fn() -> bool + Sync,
    prepare: impl Fn() -> Result<S, String> + Sync,
    work: impl Fn(&mut S, u64) -> Result<(), String> + Sync,
) -> Result<(), String> {
    let next = AtomicU64::new(0);
    let failure = Mutex::new(None);
    let over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                let run = || -> Result<(), String> {
                    let mut state = None;
                    loop {
                        let number = next.fetch_add(1, Ordering::Relaxed);
                        let ended = stop() || over.load(Ordering::Relaxed);
                        if number >= end || ended {
                            return Ok(());
                        }
                        if done.contains(&number) {
                            continue;
                        }
                        let ready = match &mut state {
                            Some(ready) => ready,
                            empty => empty.insert(prepare()?),
                        };
                        if work(ready, number).is_err() {
                            // An engine that died is started once more.
                            work(state.insert(prepare()?), number)?;
                        }
                    }
                };
                if let Err(error) = run() {
                    over.store(true, Ordering::Relaxed);
                    let mut failure = failure.lock().unwrap_or_else(PoisonError::into_inner);
                    failure.get_or_insert(error);
                }
            });
        }
    });
    let failure = failure.into_inner().unwrap_or_else(PoisonError::into_inner);
    failure.map_or(Ok(()), Err)
}

/// Scores the line from the opening on, and some positions beside it where the network is wrong.
fn score(
    game: &Line,
    from: usize,
    ours: &mut ateed::network::Evaluator,
    judge: &mut impl Player,
    scale: f32,
    random: &mut Random,
) -> Result<(Vec<Verdict>, Vec<Detour>), String> {
    let (mut scores, mut detours) = (Vec::new(), Vec::new());
    let mut line = Line::start();
    judge.new_game()?;
    for ply in 0..=game.moves().len() {
        if ply >= from {
            let over = line.position.legal_moves().is_empty();
            let verdict = match (over, line.position.in_check()) {
                (true, true) => Verdict(-29_000, false),
                (true, false) => Verdict(0, false),
                (false, in_check) => {
                    let choice = judge.choose(&line)?;
                    Verdict(choice.score, !in_check && !choice.mv.is_noisy())
                }
            };
            scores.push(verdict);
            if verdict.1 {
                ours.reset(&line.position);
                let value = model::expectation(ours.evaluate() as f32);
                let truth = model::expectation(verdict.0 as f32 * scale);
                if (value - truth).abs() >= MISSED {
                    for _ in 0..DETOURS {
                        detours.extend(detour(&line, ply, judge, random)?);
                    }
                }
            }
        }
        if let Some(name) = game.moves().get(ply) {
            let mv = line.position.parse_move(name);
            line.play(mv.ok_or("a move of the game is not legal")?);
        }
    }
    Ok((scores, detours))
}

/// A quiet position two random moves away.
fn detour(
    from: &Line,
    after: usize,
    judge: &mut impl Player,
    random: &mut Random,
) -> Result<Option<Detour>, String> {
    let mut line = from.clone();
    if line.stray(2, random).is_none() || line.position.in_check() {
        return Ok(None);
    }
    let choice = judge.choose(&line)?;
    Ok((!choice.mv.is_noisy()).then(|| Detour {
        after,
        moves: line.moves()[from.moves().len()..].join(" "),
        score: choice.score,
    }))
}

/// Plays and scores the games that are still missing.
pub fn play(
    plan: &Plan,
    weights: &'static Weights,
    scale: f32,
    file: &Path,
    threads: usize,
    stop: &AtomicBool,
    report: impl Fn(u64) + Sync,
) -> Result<(), String> {
    let judge = plan.judge()?;
    play_with(plan, weights, scale, file, threads, stop, report, || {
        let start = |path| Engine::start(path, plan.play_nodes);
        let teachers = plan.teachers.iter().map(|path| start(path));
        Ok((
            teachers.collect::<Result<Vec<_>, _>>()?,
            Engine::start(judge, plan.judge_nodes)?,
        ))
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "only the tests and `play` call it"
)]
fn play_with<T: Player, J: Player>(
    plan: &Plan,
    weights: &'static Weights,
    scale: f32,
    file: &Path,
    threads: usize,
    stop: &AtomicBool,
    report: impl Fn(u64) + Sync,
    engines: impl Fn() -> Result<(Vec<T>, J), String> + Sync,
) -> Result<(), String> {
    let mut done = HashSet::new();
    let journal = Journal::open(file, |game: Practice| {
        done.insert(game.number);
    })?;
    let count = AtomicU64::new(done.len() as u64);
    report(done.len() as u64);
    let prepare = || {
        let (teachers, judge) = engines()?;
        let ours = Ours::new(weights, plan.play_nodes)?;
        let start = Line::start().position;
        let evaluator = ateed::network::Evaluator::with(weights, &start, 0);
        Ok((teachers, judge, ours, evaluator))
    };
    spread(
        threads,
        plan.games,
        &done,
        || stop.load(Ordering::Relaxed),
        prepare,
        |(teachers, judge, ours, evaluator), number| {
            let pair = Practice::pair(number);
            let random = |what| Random::new(&[plan.seed, pair, what]);
            let opening = game::opening(random(OPENING), judge, BALANCED)?;
            let from = opening.moves().len();
            let teacher = pair as usize % teachers.len();
            let ours_is_white = number.is_multiple_of(2);
            let other = &mut teachers[teacher];
            let (line, result) = if ours_is_white {
                game::play(opening, ours, other)?
            } else {
                game::play(opening, other, ours)?
            };
            let mut random = Random::new(&[plan.seed, number, DETOUR]);
            let (scores, detours) = score(&line, from, evaluator, judge, scale, &mut random)?;
            journal.add(&Practice {
                number,
                teacher,
                ours_is_white,
                result,
                moves: line.moves().join(" "),
                scores,
                detours,
            })?;
            let played = count.fetch_add(1, Ordering::Relaxed) + 1;
            if played.is_multiple_of(SYNCED) {
                journal.sync()?;
            }
            report(played);
            Ok(())
        },
    )?;
    journal.sync()
}

/// Whether the game was won, drawn or lost for the side to move, from its result for White.
pub const fn for_side(result: i8, side: Color) -> i8 {
    match side {
        Color::White => result,
        Color::Black => -result,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::game::tests::Greedy;
    use super::super::tests::{plan, temporary};
    use super::*;

    pub fn greedy_games(plan: &Plan, file: &Path, stop: &AtomicBool) -> Result<(), String> {
        let weights: &'static Weights = Box::leak(Box::new(Weights::zeroed()));
        play_with(
            plan,
            weights,
            1.0,
            file,
            3,
            stop,
            |_| (),
            || Ok((vec![Greedy, Greedy], Greedy)),
        )
    }

    fn read(file: &Path) -> Vec<Practice> {
        let mut games = Vec::new();
        Journal::open(file, |game| games.push(game)).unwrap();
        games.sort_by_key(|game: &Practice| game.number);
        games
    }

    #[test]
    fn an_interrupted_practice_plays_only_what_is_missing() {
        let folder = temporary("practice");
        let file = folder.join("games.jsonl");
        let plan = plan(6);
        greedy_games(&plan, &file, &AtomicBool::new(true)).unwrap();
        assert!(read(&file).is_empty());
        greedy_games(&plan, &file, &AtomicBool::new(false)).unwrap();
        let games = read(&file);
        let numbers: Vec<_> = games.iter().map(|game| game.number).collect();
        assert_eq!(numbers, [0, 1, 2, 3, 4, 5]);

        // The last two are lost and come back exactly as they were.
        let text = std::fs::read_to_string(&file).unwrap();
        let kept: String = text
            .lines()
            .filter(|line| !line.starts_with("{\"number\":4") && !line.starts_with("{\"number\":5"))
            .map(|line| format!("{line}\n"))
            .collect();
        std::fs::write(&file, kept).unwrap();
        greedy_games(&plan, &file, &AtomicBool::new(false)).unwrap();
        assert_eq!(read(&file), games);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn two_games_share_an_opening_and_every_position_has_a_score() {
        let folder = temporary("pairs");
        let file = folder.join("games.jsonl");
        greedy_games(&plan(2), &file, &AtomicBool::new(false)).unwrap();
        let games = read(&file);
        let opening = |game: &Practice| {
            let names: Vec<_> = game.moves.split(' ').map(str::to_owned).collect();
            names[..names.len() + 1 - game.scores.len()].to_vec()
        };
        assert_eq!(opening(&games[0]), opening(&games[1]));
        assert!(games[0].ours_is_white && !games[1].ours_is_white);
        for game in &games {
            let mut count = 0;
            game.walk(|line, ply, _| {
                assert_eq!(line.moves().len(), ply);
                count += 1;
            })
            .unwrap();
            assert_eq!(count, game.scores.len());
        }
        let broken = Practice {
            moves: "e2e5".to_owned(),
            ..games[0].clone()
        };
        assert!(broken.walk(|_, _, _| ()).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn both_games_of_an_opening_go_to_the_same_side() {
        let exam = |number| Practice::is_for_exam(number, 1);
        assert!((0..2_000).step_by(2).all(|one| exam(one) == exam(one + 1)));
        let share = (0..20_000).filter(|&number| exam(number)).count();
        assert!((1_500..2_500).contains(&share), "{share}");
    }

    #[test]
    fn an_engine_that_dies_twice_ends_the_work_with_its_error() {
        let result = spread(
            2,
            10,
            &HashSet::new(),
            || false,
            || Ok(()),
            |(), number| {
                if number == 3 {
                    Err("gone".to_owned())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err("gone".to_owned()));
    }
}
