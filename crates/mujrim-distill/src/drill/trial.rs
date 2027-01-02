//! What a network has to pass before it may take the place of the one it came from.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ateed::network::Weights;
use mujrim_benchmarker::strength::stats::{
    GameOutcome, PairCount, Sprt, SprtDecision, paired_elo_interval, score_to_elo,
};
use serde::{Deserialize, Serialize};

use super::Plan;
use super::game::{self, Engine, Ours, Player};
use super::journal::Journal;
use super::practice::spread;
use crate::model;
use crate::random::Random;
use crate::record::Record;

/// Openings of matches have to be playable for both sides.
const BALANCED: i32 = 120;
/// Keep apart what the same numbers are used for, also from the practice games.
const MATCH: u64 = 11;
const STRANGER: u64 = 12;
/// How much worse the network may get on the usual training data.
const TOLERATED: f64 = 1.001;

/// Errors of the old network and of the new one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Exam {
    /// On positions of the training data that no network has seen.
    pub data: [f64; 2],
    /// On games of the practice that nothing was learnt from.
    pub games: [f64; 2],
}

impl Exam {
    pub fn sit(
        networks: [&Weights; 2],
        data: &[Record],
        games: &[Record],
        result_share: f32,
        threads: usize,
    ) -> Self {
        let errors = |records: &[Record]| {
            networks.map(|network| model::error(network, records, result_share, threads))
        };
        Self {
            data: errors(data),
            games: errors(games),
        }
    }

    /// Why the new network is not good enough.
    pub fn failure(&self) -> Option<&'static str> {
        let worse = |[old, new]: [f64; 2], factor: f64| {
            // An error that is no number is a failure as well.
            !matches!(new.partial_cmp(&(old * factor)), Some(order) if order.is_le())
        };
        if worse(self.data, TOLERATED) {
            Some("it forgot some of what it knew before")
        } else if worse(self.games, 1.0) || self.games[0] <= self.games[1] {
            Some("it does no better in games that it had not seen")
        } else {
            None
        }
    }
}

/// Two games with one opening, each side once White. Results are for the first player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub number: u64,
    pub results: [i8; 2],
}

/// Results of a match.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub games: u64,
    /// Wins, draws and losses.
    pub results: [u64; 3],
    pub elo: f64,
    pub low: f64,
    pub high: f64,
}

const fn outcome(result: i8) -> GameOutcome {
    match result {
        1 => GameOutcome::Win,
        -1 => GameOutcome::Loss,
        _ => GameOutcome::Draw,
    }
}

impl Score {
    fn of(pairs: &[Pair]) -> Self {
        let outcomes: Vec<_> = pairs
            .iter()
            .map(|pair| (outcome(pair.results[0]), outcome(pair.results[1])))
            .collect();
        let all = pairs.iter().flat_map(|pair| pair.results);
        let results = [1, 0, -1].map(|wanted| {
            let found = all.clone().filter(|&result| result == wanted);
            found.count() as u64
        });
        let games = 2 * pairs.len() as u64;
        let points = results[0] as f64 + results[1] as f64 / 2.0;
        let (low, high) = paired_elo_interval(&outcomes);
        Self {
            games,
            results,
            elo: score_to_elo(points / games.max(1) as f64),
            low,
            high,
        }
    }
}

/// The pairs from the first one on without a gap. Threads finish out of order, and what a match
/// says must not depend on which of them was quicker.
fn in_order(pairs: &BTreeMap<u64, [i8; 2]>) -> Vec<Pair> {
    let numbered = (0..).zip(pairs);
    numbered
        .take_while(|(wanted, (number, _))| wanted == *number)
        .map(|(number, (_, &results))| Pair { number, results })
        .collect()
}

/// Where the sequential test ends, counted in pairs, and what it says there.
fn decide(pairs: &[Pair], sprt: Sprt) -> (usize, SprtDecision) {
    let mut count = PairCount::default();
    for (index, pair) in pairs.iter().enumerate() {
        count.push(outcome(pair.results[0]), outcome(pair.results[1]));
        let decision = sprt.paired_decision(count);
        if decision != SprtDecision::Continue {
            return (index + 1, decision);
        }
    }
    (pairs.len(), SprtDecision::Continue)
}

struct Match<'a> {
    file: &'a Path,
    seed: [u64; 2],
    pairs: u64,
    threads: usize,
    stop: &'a AtomicBool,
}

impl Match<'_> {
    /// Plays the pairs that are missing until `enough` of them in a row are there.
    fn play<A: Player, B: Player>(
        &self,
        players: impl Fn() -> Result<(A, B), String> + Sync,
        enough: impl Fn(&[Pair]) -> bool + Sync,
        report: impl Fn(u64, &dyn Fn() -> Score) + Sync,
    ) -> Result<Vec<Pair>, String> {
        let mut pairs = BTreeMap::new();
        let journal = Journal::open(self.file, |pair: Pair| {
            pairs.insert(pair.number, pair.results);
        })?;
        let done: HashSet<u64> = pairs.keys().copied().collect();
        let over = AtomicBool::new(enough(&in_order(&pairs)));
        report(pairs.len() as u64, &|| Score::of(&in_order(&pairs)));
        let pairs = Mutex::new(pairs);
        spread(
            self.threads,
            self.pairs,
            &done,
            || self.stop.load(Ordering::Relaxed) || over.load(Ordering::Relaxed),
            &players,
            |(first, second), number| {
                let random = Random::new(&[self.seed[0], number, self.seed[1]]);
                let opening = game::opening(random, first, BALANCED)?;
                let white = game::play(opening.clone(), first, second)?.1;
                let black = -game::play(opening, second, first)?.1;
                let results = [white, black];
                journal.add(&Pair { number, results })?;
                let mut pairs = pairs.lock().unwrap_or_else(PoisonError::into_inner);
                pairs.insert(number, results);
                report(pairs.len() as u64, &|| Score::of(&in_order(&pairs)));
                if enough(&in_order(&pairs)) {
                    over.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
        )?;
        journal.sync()?;
        let pairs = pairs.into_inner().unwrap_or_else(PoisonError::into_inner);
        Ok(in_order(&pairs))
    }
}

/// How the new network does against the old one. Nothing is said if it was stopped.
pub fn duel(
    plan: &Plan,
    [old, new]: [&'static Weights; 2],
    file: &Path,
    threads: usize,
    stop: &AtomicBool,
    report: impl Fn(u64, &dyn Fn() -> Score) + Sync,
) -> Result<Option<(Score, bool)>, String> {
    let sprt = Sprt {
        elo0: 0.0,
        elo1: plan.wanted_elo,
        ..Sprt::default()
    };
    let pairs = plan.match_games.div_ceil(2);
    let played = Match {
        file,
        seed: [plan.seed, MATCH],
        pairs,
        threads,
        stop,
    }
    .play(
        || {
            let player = |weights| Ours::new(weights, plan.match_nodes);
            Ok((player(new)?, player(old)?))
        },
        |pairs| decide(pairs, sprt).1 != SprtDecision::Continue,
        report,
    )?;
    let (end, decision) = decide(&played, sprt);
    let over = decision != SprtDecision::Continue || played.len() as u64 >= pairs;
    Ok(over.then(|| {
        let score = Score::of(&played[..end]);
        (score, decision == SprtDecision::AcceptH1)
    }))
}

/// Plays one network against an engine that taught it nothing.
pub fn meet(
    plan: &Plan,
    weights: &'static Weights,
    stranger: &Path,
    file: &Path,
    threads: usize,
    stop: &AtomicBool,
    report: impl Fn(u64, &dyn Fn() -> Score) + Sync,
) -> Result<Option<Score>, String> {
    let pairs = plan.stranger_games.div_ceil(2);
    let played = Match {
        file,
        // Both networks get the same openings.
        seed: [plan.seed, STRANGER],
        pairs,
        threads,
        stop,
    }
    .play(
        || {
            Ok((
                Ours::new(weights, plan.match_nodes)?,
                Engine::start(stranger, plan.match_nodes)?,
            ))
        },
        |_| false,
        report,
    )?;
    Ok((played.len() as u64 >= pairs).then(|| Score::of(&played)))
}

/// Whether the new network does clearly worse than the old one against the same engine. What both
/// scores can be wrong by is taken together, since they come from separate games.
pub fn lost_ground(old: &Score, new: &Score) -> bool {
    let margin = (old.high - old.low).hypot(new.high - new.low) / 2.0;
    new.elo < old.elo - margin
}

#[cfg(test)]
mod tests {
    use super::super::game::tests::Greedy;
    use super::super::tests::temporary;
    use super::*;

    fn pairs(results: impl IntoIterator<Item = [i8; 2]>) -> Vec<Pair> {
        (0..)
            .zip(results)
            .map(|(number, results)| Pair { number, results })
            .collect()
    }

    #[test]
    fn an_exam_is_passed_only_by_learning_without_forgetting() {
        let exam = |data, games| Exam { data, games }.failure();
        assert_eq!(exam([1.0, 1.0], [1.0, 0.9]), None);
        assert!(exam([1.0, 1.01], [1.0, 0.9]).is_some());
        assert!(exam([1.0, 0.9], [1.0, 1.0]).is_some());
        assert!(exam([1.0, 0.9], [1.0, 1.1]).is_some());
        assert!(exam([1.0, f64::NAN], [1.0, 0.9]).is_some());
        assert!(exam([1.0, 0.9], [1.0, f64::NAN]).is_some());
    }

    #[test]
    fn a_match_ends_as_soon_as_it_is_clear() {
        let sprt = Sprt {
            elo0: 0.0,
            elo1: 5.0,
            ..Sprt::default()
        };
        let better = [[1, 0], [0, 0], [1, 0], [0, -1], [1, 0]];
        let many = |one: &[[i8; 2]]| pairs(one.iter().copied().cycle().take(4_000));
        let (end, decision) = decide(&many(&better), sprt);
        assert_eq!(decision, SprtDecision::AcceptH1);
        assert!(end < 4_000);
        let worse: Vec<_> = better.iter().map(|pair| pair.map(|one: i8| -one)).collect();
        assert_eq!(decide(&many(&worse), sprt).1, SprtDecision::AcceptH0);
        assert_eq!(decide(&many(&better)[..3], sprt).1, SprtDecision::Continue);
    }

    #[test]
    fn a_gap_hides_what_comes_after_it() {
        let mut found = BTreeMap::from([(0, [1, 0]), (1, [0, 0]), (3, [1, 1])]);
        assert_eq!(in_order(&found).len(), 2);
        found.insert(2, [0, 0]);
        assert_eq!(in_order(&found).len(), 4);
    }

    #[test]
    fn scores_are_counted_for_the_first_player() {
        let score = Score::of(&pairs([[1, 0], [1, -1], [0, 0], [1, 1]]));
        assert_eq!((score.games, score.results), (8, [4, 3, 1]));
        assert!(score.elo > 0.0 && score.low < score.elo && score.elo < score.high);
        let other = Score::of(&pairs([[-1, 0], [-1, 1], [0, 0], [-1, -1]]));
        // Four pairs prove nothing.
        assert!(!lost_ground(&score, &other));
        let sure = |elo| Score {
            elo,
            low: elo - 10.0,
            high: elo + 10.0,
            ..score
        };
        assert!(lost_ground(&sure(0.0), &sure(-20.0)));
        assert!(!lost_ground(&sure(0.0), &sure(-10.0)));
    }

    #[test]
    fn an_interrupted_match_goes_on() {
        let folder = temporary("match");
        let file = folder.join("match.jsonl");
        let play = |pairs, stop: bool| {
            Match {
                file: &file,
                seed: [5, MATCH],
                pairs,
                threads: 2,
                stop: &AtomicBool::new(stop),
            }
            .play(|| Ok((Greedy, Greedy)), |_| false, |_, _| ())
            .unwrap()
        };
        assert!(play(4, true).is_empty());
        let first = play(2, false);
        assert_eq!(first.len(), 2);
        let all = play(4, false);
        assert_eq!(all.len(), 4);
        assert_eq!(all[..2], first[..]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn equal_networks_are_no_gain() {
        let folder = temporary("duel");
        let weights: &'static Weights = Box::leak(Box::new(Weights::zeroed()));
        let plan = Plan {
            match_games: 8,
            match_nodes: 300,
            ..super::super::tests::plan(2)
        };
        let file = folder.join("match.jsonl");
        let stop = AtomicBool::new(false);
        let (score, better) = duel(&plan, [weights; 2], &file, 2, &stop, |_, _| ())
            .unwrap()
            .unwrap();
        assert_eq!(score.games, 8);
        // The same player on both sides plays the same game twice.
        assert!(score.elo.abs() < 1e-6, "{score:?}");
        assert!(!better);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
