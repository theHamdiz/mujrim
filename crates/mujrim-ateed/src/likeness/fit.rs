//! Finds the weights under which the moves that were played are the most likely ones.

use super::features::{COUNT, Features, SQUARES};

pub type Weights = [f32; COUNT];

/// A position with all its moves, one of which was played.
pub struct Choice {
    /// Of every move, one after the other.
    features: Vec<(u16, f32)>,
    /// Where those of each move end.
    ends: Vec<u32>,
    /// What each move costs.
    pub losses: Vec<f32>,
    pub played: usize,
}

impl Choice {
    pub fn new(options: &[(Features, f32)], played: usize) -> Self {
        let mut choice = Self {
            features: Vec::with_capacity(options.iter().map(|(one, _)| one.len()).sum()),
            ends: Vec::with_capacity(options.len()),
            losses: options.iter().map(|&(_, loss)| loss).collect(),
            played,
        };
        for (features, _) in options {
            choice.features.extend(features);
            choice.ends.push(choice.features.len() as u32);
        }
        choice
    }

    fn moves(&self) -> impl Iterator<Item = &[(u16, f32)]> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let part = start..end as usize;
            start = part.end;
            &self.features[part]
        })
    }

    /// How likely each move is.
    pub fn chances(&self, weights: &Weights) -> Vec<f32> {
        chances(self.moves(), weights)
    }
}

/// How likely each of these moves is, all together one.
pub fn chances<'a>(moves: impl Iterator<Item = &'a [(u16, f32)]>, weights: &Weights) -> Vec<f32> {
    let worth = |features: &[(u16, f32)]| -> f32 {
        let parts = features.iter();
        parts
            .map(|&(at, value)| weights[usize::from(at)] * value)
            .sum()
    };
    let mut all: Vec<f32> = moves.map(worth).collect();
    let most = all.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    all.iter_mut()
        .for_each(|worth| *worth = (*worth - most).exp());
    let sum: f32 = all.iter().sum();
    all.iter_mut().for_each(|chance| *chance /= sum);
    all
}

/// What is thought of the weights before anything is known.
#[derive(Clone, Copy)]
pub struct Before<'a> {
    pub weights: &'a Weights,
    /// How far a weight is from there as likely as not.
    pub usual: f32,
    /// The same for a piece on a square. There are many of them, and few games say much about one.
    pub usual_on_square: f32,
}

impl Before<'_> {
    pub const NOTHING: Self = Self {
        weights: &[0.0; COUNT],
        usual: 2.0,
        usual_on_square: 0.5,
    };
}

/// How the surprise about these choices changes with each weight.
fn slope(weights: &Weights, choices: &[&Choice]) -> Weights {
    let mut slope = [0.0_f32; COUNT];
    for choice in choices {
        let chances = choice.chances(weights);
        for (index, (features, chance)) in choice.moves().zip(chances).enumerate() {
            let miss = chance - f32::from(index == choice.played);
            for &(at, value) in features {
                slope[usize::from(at)] += miss * value;
            }
        }
    }
    slope
}

/// The same with the work shared among the processors.
fn slope_together(weights: &Weights, choices: &[&Choice], threads: usize) -> Weights {
    const FEWEST: usize = 1_000;
    let part = choices.len().div_ceil(threads.max(1)).max(FEWEST);
    if choices.len() <= part {
        return slope(weights, choices);
    }
    std::thread::scope(|scope| {
        let parts = choices.chunks(part);
        let running: Vec<_> = parts
            .map(|part| (part, scope.spawn(move || slope(weights, part))))
            .collect();
        let mut all = [0.0; COUNT];
        for (part, thread) in running {
            let found = thread.join().unwrap_or_else(|_| slope(weights, part));
            all.iter_mut().zip(found).for_each(|(sum, one)| *sum += one);
        }
        all
    })
}

/// Goes on from `weights` for that many rounds over all choices.
pub fn improve(weights: &mut Weights, choices: &[&Choice], before: Before, rounds: i32) {
    const STEP: f32 = 0.05;
    const KEPT: f32 = 0.9;
    const KEPT_SQUARES: f32 = 0.999;
    if choices.is_empty() {
        return;
    }
    let count = choices.len() as f32;
    let pull = |at: usize| {
        let usual = if at < SQUARES {
            before.usual
        } else {
            before.usual_on_square
        };
        1.0 / (usual * usual * count)
    };
    let threads = std::thread::available_parallelism().map_or(1, |all| all.get());
    let (mut mean, mut squares) = ([0.0_f32; COUNT], [0.0_f32; COUNT]);
    for round in 1..=rounds {
        let slope = slope_together(weights, choices, threads);
        for at in 0..COUNT {
            let slope = slope[at] / count + pull(at) * (weights[at] - before.weights[at]);
            mean[at] = KEPT * mean[at] + (1.0 - KEPT) * slope;
            squares[at] = KEPT_SQUARES * squares[at] + (1.0 - KEPT_SQUARES) * slope * slope;
            let mean = mean[at] / (1.0 - KEPT.powi(round));
            let size = (squares[at] / (1.0 - KEPT_SQUARES.powi(round))).sqrt();
            weights[at] -= STEP * mean / (size + 1e-8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_habit_is_found() {
        // Two moves: the one with the first mark is played three times in four, whatever the
        // second mark says.
        let choices: Vec<Choice> = (0..400)
            .map(|number| {
                let second = [(1, f32::from(number % 3 == 0))];
                let first = [(0, 1.0)];
                let options = [(first.to_vec(), 0.0), (second.to_vec(), 0.0)];
                Choice::new(&options, usize::from(number % 4 == 0))
            })
            .collect();
        let mut weights = [0.0; COUNT];
        let all: Vec<&Choice> = choices.iter().collect();
        improve(&mut weights, &all, Before::NOTHING, 600);
        assert!((weights[0] - 3.0_f32.ln()).abs() < 0.1, "{}", weights[0]);
        assert!(weights[1].abs() < 0.25, "{}", weights[1]);
        assert!(weights[2..].iter().all(|weight| *weight == 0.0));
        let chances = choices[1].chances(&weights);
        assert!((chances[0] - 0.75).abs() < 0.03, "{chances:?}");
        assert!((chances.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn nothing_to_learn_from_changes_nothing() {
        let mut weights = [0.5; COUNT];
        improve(&mut weights, &[], Before::NOTHING, 10);
        assert_eq!(weights, [0.5; COUNT]);
    }

    #[test]
    fn few_choices_stay_near_what_was_thought_before() {
        let choice = Choice::new(&[(vec![(0, 1.0)], 0.0), (vec![(1, 1.0)], 0.0)], 0);
        let known = [1.0; COUNT];
        let after = |usual: f32, times: usize| {
            let before = Before {
                weights: &known,
                usual,
                usual_on_square: usual,
            };
            let mut weights = known;
            improve(&mut weights, &vec![&choice; times], before, 300);
            weights[0] - 1.0
        };
        assert!(after(0.1, 5) < 0.05 && after(0.1, 5) > 0.0);
        assert!(after(0.1, 500) > 4.0 * after(0.1, 5), "many convince");
        assert!(after(1.0, 5) > 4.0 * after(0.1, 5));
    }

    #[test]
    fn many_find_the_same_as_one() {
        let choices: Vec<Choice> = (0..5_000)
            .map(|number| {
                let options = [0, 1].map(|at| (vec![(at, (number % 7) as f32)], 0.0));
                Choice::new(&options, number % 2)
            })
            .collect();
        let all: Vec<&Choice> = choices.iter().collect();
        let mut weights = [0.0; COUNT];
        weights[0] = 0.3;
        let (one, many) = (slope(&weights, &all), slope_together(&weights, &all, 4));
        for (one, many) in one.iter().zip(many) {
            assert!((one - many).abs() < 0.1, "{one} {many}");
        }
    }
}
