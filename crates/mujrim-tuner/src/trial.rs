//! Plays one set of constants against another to measure a single change.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::spsa::{State, mix};
use crate::{Allowance, Parameter, Player, game};

/// Both sides start from the defaults, or from a saved tuning run.
#[derive(Debug, Default, PartialEq)]
pub struct Trial {
    candidate: Side,
    reference: Side,
}

#[derive(Debug, Default, PartialEq)]
pub struct Side {
    from: Option<PathBuf>,
    pub changes: Vec<(String, i32)>,
}

impl Side {
    /// Reads `name=value` pairs and paths of saved runs, separated by commas.
    pub fn parse(text: &str) -> Option<Self> {
        let mut side = Self::default();
        for part in text.split(',').filter(|part| !part.is_empty()) {
            match part.split_once('=') {
                Some((name, value)) => {
                    side.changes.push((name.to_owned(), value.parse().ok()?));
                }
                None => side.from = Some(part.into()),
            }
        }
        Some(side)
    }

    fn values(&self, parameters: &[Parameter]) -> Result<Vec<i32>, String> {
        let mut values = match &self.from {
            Some(path) if !path.is_file() => {
                return Err(format!("{} does not exist", path.display()));
            }
            Some(path) => State::open(path, parameters, 1)?.rounded(),
            None => parameters
                .iter()
                .map(|parameter| parameter.default)
                .collect(),
        };
        for (index, value) in self.changes(parameters)? {
            values[index] = value;
        }
        Ok(values)
    }

    /// The changes by the numbers of their constants.
    pub fn changes(&self, parameters: &[Parameter]) -> Result<Vec<(usize, i32)>, String> {
        let find = |(name, value): &(String, i32)| {
            parameters
                .iter()
                .position(|parameter| parameter.name == name)
                .map(|index| (index, *value))
                .ok_or_else(|| format!("there is no constant {name}"))
        };
        self.changes.iter().map(find).collect()
    }
}

impl Trial {
    /// Reads `candidate` or `candidate:reference`.
    pub fn parse(text: &str) -> Option<Self> {
        let (candidate, reference) = text.split_once(':').unwrap_or((text, ""));
        Some(Self {
            candidate: Side::parse(candidate)?,
            reference: Side::parse(reference)?,
        })
    }
}

/// Finished pairs of games by the candidate's wins minus losses, from -2 to 2.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score([u64; 5]);

impl Score {
    /// Counts a pair by wins minus losses.
    pub fn add(&mut self, wins: i32) {
        self.0[(wins + 2).clamp(0, 4) as usize] += 1;
    }

    pub fn pairs(&self) -> u64 {
        self.0.iter().sum()
    }

    /// The Elo difference and its error at 95% confidence. Counting pairs keeps
    /// the advantage of an unbalanced opening out of the error.
    pub fn elo(&self) -> (f64, f64) {
        let pairs = (self.pairs() as f64).max(1.0);
        let shares = [0.0, 0.25, 0.5, 0.75, 1.0];
        let weighted = |value: &dyn Fn(f64) -> f64| {
            let sum = shares
                .iter()
                .zip(self.0)
                .map(|(&share, count)| value(share) * count as f64);
            sum.sum::<f64>() / pairs
        };
        let mean = weighted(&|share| share);
        let variance = weighted(&|share| (share - mean) * (share - mean));
        let error = 1.96 * (variance / pairs).sqrt();
        let elo = |share: f64| {
            let share = share.clamp(1e-4, 1.0 - 1e-4);
            -400.0 * (1.0 / share - 1.0).log10()
        };
        (
            elo(mean),
            f64::midpoint(elo(mean + error), -elo(mean - error)),
        )
    }

    fn print(&self) {
        let (elo, error) = self.elo();
        println!(
            "{} games: {elo:+.1} ± {error:.1} Elo, pairs {:?}",
            2 * self.pairs(),
            self.0
        );
    }
}

pub fn run<P: Player>(
    trial: &Trial,
    pairs: u64,
    allowance: Allowance,
    threads: usize,
) -> Result<(), String> {
    let candidate = trial.candidate.values(P::parameters())?;
    let reference = trial.reference.values(P::parameters())?;
    let (issued, score) = (AtomicU64::new(0), Mutex::new(Score::default()));
    let work = || {
        let mut players = [P::new()?, P::new()?];
        loop {
            let round = issued.fetch_add(1, Ordering::Relaxed);
            if round >= pairs {
                return Ok(());
            }
            let seed = mix(round ^ 0x5EED_0000_0000);
            let opening = game::opening(seed, &mut players[1], &reference, allowance);
            let mut wins = 0;
            for candidate_is_white in [true, false] {
                players[0].start(&candidate);
                players[1].start(&reference);
                wins += game::play(&opening, &mut players, candidate_is_white, allowance);
            }
            let mut score = score.lock().map_err(|error| error.to_string())?;
            score.add(wins);
            if score.pairs().is_multiple_of(1000) {
                score.print();
            }
        }
    };
    crate::in_parallel(threads, &work)?;
    let score = score.into_inner().map_err(|error| error.to_string())?;
    score.print();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMETERS: [Parameter; 2] = [
        Parameter {
            name: "a",
            default: 1,
            min: 0,
            max: 9,
        },
        Parameter {
            name: "b",
            default: 2,
            min: 0,
            max: 9,
        },
    ];

    #[test]
    fn sides_change_the_defaults() {
        let trial = Trial::parse("b=7:a=3,b=4").unwrap();
        assert_eq!(trial.candidate.values(&PARAMETERS).unwrap(), [1, 7]);
        assert_eq!(trial.reference.values(&PARAMETERS).unwrap(), [3, 4]);
        let trial = Trial::parse("a=5").unwrap();
        assert_eq!(trial.reference.values(&PARAMETERS).unwrap(), [1, 2]);
        assert!(Trial::parse("a=x").is_none());
        let unknown = Trial::parse("c=1").unwrap();
        assert!(unknown.candidate.values(&PARAMETERS).is_err());
        let missing = Trial::parse("/no/such/run.json").unwrap();
        assert!(missing.candidate.values(&PARAMETERS).is_err());
    }

    #[test]
    fn a_score_becomes_an_elo_difference() {
        let (elo, error) = Score([100, 200, 400, 200, 100]).elo();
        assert!(elo.abs() < 1e-9);
        assert!((10.0..15.0).contains(&error), "{error}");
        let (elo, _) = Score([0, 0, 100, 0, 100]).elo();
        assert!((elo - 190.8).abs() < 0.1, "{elo}");
    }
}
