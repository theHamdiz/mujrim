//! What a centipawn of another engine is worth in the scores of our training data. Engines count
//! in different units, and targets of two kinds would pull the network to and fro.

use position::Position;
use serde::{Deserialize, Serialize};

use crate::model::expectation;
use crate::record::Record;

/// Fewer positions say too little.
pub const LEAST: usize = 500;
/// How far a good engine may be from the data on average.
const MOST_ERROR: f32 = 0.12;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scale {
    /// Scores of the engine are multiplied with this.
    pub factor: f32,
    /// Chance to win by which the engine and the data differ on average afterwards.
    pub error: f32,
}

fn error(factor: f32, pairs: &[(i32, i16)]) -> f32 {
    let differences = pairs.iter().map(|&(theirs, ours)| {
        (expectation(theirs as f32 * factor) - expectation(f32::from(ours))).abs()
    });
    differences.sum::<f32>() / pairs.len() as f32
}

/// Finds the factor from scores of the engine and of the data for the same positions.
pub fn fit(pairs: &[(i32, i16)]) -> Result<Scale, String> {
    if pairs.len() < LEAST {
        return Err(format!(
            "only {} positions of the training data could be scored, and {LEAST} are needed",
            pairs.len()
        ));
    }
    // The error has a single valley, so its bottom is found by narrowing it down.
    let (mut low, mut high) = (0.05f32.ln(), 20f32.ln());
    for _ in 0..60 {
        let third = (high - low) / 3.0;
        let (left, right) = (low + third, high - third);
        if error(left.exp(), pairs) < error(right.exp(), pairs) {
            high = right;
        } else {
            low = left;
        }
    }
    let factor = f32::midpoint(low, high).exp();
    let error = error(factor, pairs);
    if error > MOST_ERROR {
        return Err(format!(
            "the scores of the judge do not fit the training data (they differ by {:.0} % on \
             average); choose a stronger engine or give it more nodes",
            error * 100.0
        ));
    }
    Ok(Scale { factor, error })
}

/// Asks the engine about positions of the data.
pub fn compare(
    records: &[Record],
    mut judge: impl FnMut(&Position) -> Result<i32, String>,
) -> Result<Vec<(i32, i16)>, String> {
    let pairs = records.iter().filter_map(|record| {
        let position = record.position();
        // Winning or losing for sure says nothing about the unit.
        (record.score.abs() < 2_000 && !position.legal_moves().is_empty())
            .then(|| Ok((judge(&position)?, record.score)))
    });
    pairs.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::Random;

    fn pairs(factor: f32, noise: usize) -> Vec<(i32, i16)> {
        let mut random = Random::new(&[3]);
        let mut pair = || {
            let score = random.below(1_600) as i32 - 800;
            let wrong = random.below(2 * noise + 1) as i32 - noise as i32;
            (
                ((score + wrong) as f32 / factor) as i32,
                i16::try_from(score).unwrap(),
            )
        };
        (0..2_000).map(|_| pair()).collect()
    }

    #[test]
    fn the_unit_of_an_engine_is_found() {
        for factor in [0.3, 1.0, 2.1] {
            let scale = fit(&pairs(factor, 40)).unwrap();
            assert!((scale.factor / factor - 1.0).abs() < 0.05, "{scale:?}");
            assert!(scale.error < 0.05, "{scale:?}");
        }
    }

    #[test]
    fn scores_that_mean_nothing_are_refused() {
        assert!(fit(&pairs(1.0, 3_000)).is_err());
        assert!(fit(&pairs(1.0, 1)[..100]).is_err());
    }
}
