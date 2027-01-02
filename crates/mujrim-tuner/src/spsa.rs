use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Parameter;

/// Decay of the step and of the shift, as usual for this method.
const STEP_DECAY: f64 = 0.602;
const SHIFT_DECAY: f64 = 0.101;
/// Share of the planned rounds over which the first steps are damped.
const DAMPING: f64 = 0.1;
/// Shift at the end, as a share of a constant's range.
const LAST_SHIFT: f64 = 1.0 / 20.0;
/// Learning rate at the end.
const LAST_RATE: f64 = 0.002;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct State {
    names: Vec<String>,
    values: Vec<f64>,
    pub pairs_done: u64,
    pub pairs_planned: u64,
    /// Rounds handed out, which can be more than were finished.
    issued: u64,
    #[serde(skip)]
    pub pairs_this_run: u64,
    #[serde(skip)]
    in_play: u64,
    /// Whether each constant keeps its value.
    #[serde(skip)]
    fixed: Vec<bool>,
}

pub struct Round {
    pub seed: u64,
    pub plus: Vec<i32>,
    pub minus: Vec<i32>,
    /// Shift of every constant, with its direction.
    shifts: Vec<f64>,
    rates: Vec<f64>,
}

impl State {
    /// Continues the run saved at `path`, or starts one from the defaults.
    /// Constants that are new since then start at their defaults.
    pub fn open(path: &Path, parameters: &[Parameter], pairs: u64) -> Result<Self, String> {
        let saved = match std::fs::read_to_string(path) {
            Ok(text) => Some(
                serde_json::from_str::<Self>(&text)
                    .map_err(|error| format!("{} is damaged: {error}", path.display()))?,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
        };
        let known = |parameter: &Parameter| {
            let saved = saved.as_ref()?;
            let index = saved.names.iter().position(|name| name == parameter.name)?;
            saved.values.get(index).copied()
        };
        let values = parameters
            .iter()
            .map(|parameter| {
                let value = known(parameter).unwrap_or(f64::from(parameter.default));
                value.clamp(f64::from(parameter.min), f64::from(parameter.max))
            })
            .collect();
        let done = saved.as_ref().map_or(0, |saved| saved.pairs_done);
        Ok(Self {
            names: parameters
                .iter()
                .map(|parameter| parameter.name.to_owned())
                .collect(),
            values,
            pairs_done: done,
            pairs_planned: saved
                .as_ref()
                .map_or(pairs, |saved| saved.pairs_planned.max(pairs)),
            issued: saved.as_ref().map_or(0, |saved| saved.issued),
            pairs_this_run: 0,
            in_play: 0,
            fixed: vec![false; parameters.len()],
        })
    }

    /// Tunes only constants whose names begin with one of `starts`, if there are any.
    pub fn tune_only(&mut self, starts: &[String]) -> Result<(), String> {
        let wanted = |name: &String| starts.iter().any(|start| name.starts_with(start.as_str()));
        self.fixed = self
            .names
            .iter()
            .map(|name| !starts.is_empty() && !wanted(name))
            .collect();
        if !self.fixed.is_empty() && self.fixed.iter().all(|&fixed| fixed) {
            return Err(format!("no constant begins with {}", starts.join(" or ")));
        }
        Ok(())
    }

    /// The values as an engine plays them.
    pub fn rounded(&self) -> Vec<i32> {
        self.values
            .iter()
            .map(|value| value.round() as i32)
            .collect()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        save(path, self)
    }

    pub fn next_round(&mut self, parameters: &[Parameter]) -> Option<Round> {
        if self.pairs_done + self.in_play >= self.pairs_planned {
            return None;
        }
        let (round, planned) = (self.pairs_done as f64 + 1.0, self.pairs_planned as f64);
        self.issued += 1;
        self.in_play += 1;
        let seed = mix(self.issued);
        let mut directions = seed;
        let mut result = Round {
            seed,
            plus: Vec::new(),
            minus: Vec::new(),
            shifts: Vec::new(),
            rates: Vec::new(),
        };
        let values = self.values.iter().zip(&self.fixed);
        for (parameter, (&value, &fixed)) in parameters.iter().zip(values) {
            if fixed {
                result.plus.push(value.round() as i32);
                result.minus.push(value.round() as i32);
                result.shifts.push(0.0);
                result.rates.push(0.0);
                continue;
            }
            directions = mix(directions);
            let direction = if directions & 1 == 0 { 1.0 } else { -1.0 };
            let range = f64::from(parameter.max - parameter.min);
            let last_shift = (range * LAST_SHIFT).max(0.5);
            let shift = last_shift * (planned / round).powf(SHIFT_DECAY);
            let damping = DAMPING * planned;
            let step = LAST_RATE
                * last_shift
                * last_shift
                * ((damping + planned) / (damping + round)).powf(STEP_DECAY);
            let round_to = |value: f64, chance: u64| {
                // Rounded up or down at random, so that small shifts still count.
                let up = (chance >> 32) as f64 / f64::from(u32::MAX);
                let value = (value + up).floor() as i32;
                value.clamp(parameter.min, parameter.max)
            };
            result
                .plus
                .push(round_to(value + direction * shift, directions));
            result
                .minus
                .push(round_to(value - direction * shift, mix(directions)));
            result.shifts.push(direction * shift);
            result.rates.push(step / (shift * shift));
        }
        Some(result)
    }

    /// `wins` is wins minus losses of the `plus` side in the two games.
    pub fn learn(&mut self, round: &Round, wins: i32, parameters: &[Parameter]) {
        self.in_play -= 1;
        self.pairs_done += 1;
        self.pairs_this_run += 1;
        let moves = round.shifts.iter().zip(&round.rates).zip(parameters);
        for (value, ((shift, rate), parameter)) in self.values.iter_mut().zip(moves) {
            *value = (*value + rate * shift * f64::from(wins))
                .clamp(f64::from(parameter.min), f64::from(parameter.max));
        }
    }

    pub fn print(&self, parameters: &[Parameter]) {
        println!("after {} of {} pairs:", self.pairs_done, self.pairs_planned);
        for (parameter, value) in parameters.iter().zip(&self.values) {
            println!(
                "{} = {:.0} (was {})",
                parameter.name, value, parameter.default
            );
        }
    }
}

/// Replaces the file in one step, so that it is complete at any moment.
pub fn save(path: &Path, state: &impl Serialize) -> Result<(), String> {
    let describe = |error: std::io::Error| format!("cannot write {}: {error}", path.display());
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
    let partial = path.with_extension("partial");
    let mut file = std::fs::File::create(&partial).map_err(describe)?;
    file.write_all(text.as_bytes()).map_err(describe)?;
    file.sync_all().map_err(describe)?;
    std::fs::rename(&partial, path).map_err(describe)
}

/// SplitMix64: a well mixed number from a counter.
pub fn mix(value: u64) -> u64 {
    let mut z = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ z >> 31
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMETERS: [Parameter; 3] = [
        Parameter {
            name: "a",
            default: 50,
            min: 0,
            max: 200,
        },
        Parameter {
            name: "b",
            default: 900,
            min: 0,
            max: 1000,
        },
        Parameter {
            name: "c",
            default: 3,
            min: 1,
            max: 9,
        },
    ];

    /// Plays "games" won by whoever is closer to a = 120, b = 400, c = 6.
    fn tune(state: &mut State, pairs: u64) {
        let distance = |values: &[i32]| {
            let off = |index: usize, best: f64, range: f64| {
                ((f64::from(values[index]) - best) / range).powi(2)
            };
            off(0, 120.0, 200.0) + off(1, 400.0, 1000.0) + off(2, 6.0, 8.0)
        };
        for _ in 0..pairs {
            let Some(round) = state.next_round(&PARAMETERS) else {
                return;
            };
            let chance = (distance(&round.minus) - distance(&round.plus)) * 4.0;
            let luck = (mix(round.seed) % 1000) as f64 / 500.0 - 1.0;
            state.learn(&round, if luck < chance { 1 } else { -1 }, &PARAMETERS);
        }
    }

    #[test]
    fn finds_the_best_values_and_survives_an_interruption() {
        let path = std::env::temp_dir().join(format!("mujrim-tuner-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut state = State::open(&path, &PARAMETERS, 40_000).unwrap();
        tune(&mut state, 15_000);
        state.save(&path).unwrap();
        let mut resumed = State::open(&path, &PARAMETERS, 40_000).unwrap();
        assert_eq!(resumed.pairs_done, 15_000);
        assert_eq!(resumed.values, state.values);
        tune(&mut resumed, u64::MAX);
        assert_eq!(resumed.pairs_done, 40_000);
        for (value, (best, tolerance)) in
            resumed
                .values
                .iter()
                .zip([(120.0, 30.0), (400.0, 150.0), (6.0, 1.5)])
        {
            assert!((value - best).abs() < tolerance, "{:?}", resumed.values);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_damaged_file_is_reported_and_kept() {
        let path = std::env::temp_dir().join(format!("mujrim-damaged-{}.json", std::process::id()));
        std::fs::write(&path, "{").unwrap();
        assert!(State::open(&path, &PARAMETERS, 10).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
        std::fs::remove_file(path).unwrap();
    }
}
