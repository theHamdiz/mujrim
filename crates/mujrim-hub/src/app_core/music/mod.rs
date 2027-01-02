//! What can be heard in the background: pieces that are played by a synthesizer, noise to
//! concentrate, and radio stations.

mod noise;
mod pieces;
mod synth;

use std::num::NonZero;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use noise::{Kind, Noise};
use synth::{Player, RATE};

pub const SAMPLE_RATE: NonZero<u32> = NonZero::new(RATE).expect("a rate");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tune {
    #[default]
    Drive,
    Caravan,
    Arcade,
    Blitz,
    March,
    Cafe,
    Night,
    Rain,
    Sea,
    BrownNoise,
    WhiteNoise,
}

impl Tune {
    pub const ALL: [Self; 11] = [
        Self::Drive,
        Self::Caravan,
        Self::Arcade,
        Self::Blitz,
        Self::March,
        Self::Cafe,
        Self::Night,
        Self::Rain,
        Self::Sea,
        Self::BrownNoise,
        Self::WhiteNoise,
    ];

    /// Plays it without end: samples at [`SAMPLE_RATE`], left and right in turn.
    pub fn play(self) -> Endless {
        Endless(match self {
            Self::Drive => Box::new(Player::new::<pieces::Drive>()),
            Self::Caravan => Box::new(Player::new::<pieces::Caravan>()),
            Self::Arcade => Box::new(Player::new::<pieces::Arcade>()),
            Self::Blitz => Box::new(Player::new::<pieces::Blitz>()),
            Self::March => Box::new(Player::new::<pieces::March>()),
            Self::Cafe => Box::new(Player::new::<pieces::Cafe>()),
            Self::Night => Box::new(Player::new::<pieces::Night>()),
            Self::Rain => Box::new(Noise::new(Kind::Rain)),
            Self::Sea => Box::new(Noise::new(Kind::Sea)),
            Self::BrownNoise => Box::new(Noise::new(Kind::Brown)),
            Self::WhiteNoise => Box::new(Noise::new(Kind::White)),
        })
    }
}

/// A tune that is being played.
pub struct Endless(Box<dyn Iterator<Item = f32> + Send>);

impl Iterator for Endless {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.0.next()
    }
}

impl rodio::Source for Endless {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZero<u16> {
        const { NonZero::new(2).expect("two sides") }
    }

    fn sample_rate(&self) -> NonZero<u32> {
        SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl std::fmt::Display for Tune {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Drive => "Night drive",
            Self::Caravan => "Caravan",
            Self::Arcade => "Arcade",
            Self::Blitz => "Blitz",
            Self::March => "March",
            Self::Cafe => "Café",
            Self::Night => "Quiet night",
            Self::Rain => "Rain",
            Self::Sea => "Sea",
            Self::BrownNoise => "Brown noise",
            Self::WhiteNoise => "White noise",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(tune: Tune, count: usize) -> Vec<f32> {
        tune.play().take(count * 2 * RATE as usize).collect()
    }

    fn level(samples: &[f32]) -> f32 {
        let power: f32 = samples.iter().map(|sample| sample * sample).sum();
        (power / samples.len() as f32).sqrt()
    }

    #[test]
    fn all_are_about_as_loud_and_none_is_cut() {
        for tune in Tune::ALL {
            let heard = seconds(tune, 40);
            let loud = level(&heard[heard.len() / 2..]);
            assert!((0.05..0.25).contains(&loud), "{tune}: {loud}");
            let most = heard.iter().fold(0.0f32, |most, now| most.max(now.abs()));
            assert!(most < 0.96, "{tune}: {most}");
            let middle = heard.iter().sum::<f32>() / heard.len() as f32;
            assert!(middle.abs() < 0.01, "{tune}: {middle}");
        }
    }

    #[test]
    fn a_tune_is_the_same_each_time_and_wide() {
        for tune in Tune::ALL {
            let heard = seconds(tune, 3);
            assert_eq!(heard, seconds(tune, 3), "{tune}");
            assert!(
                heard.as_chunks::<2>().0.iter().any(|[l, r]| l != r),
                "{tune}"
            );
        }
    }

    #[test]
    fn no_two_sound_alike() {
        let heard = Tune::ALL.map(|tune| seconds(tune, 1));
        for (at, one) in heard.iter().enumerate() {
            assert!(heard[at + 1..].iter().all(|other| other != one));
        }
    }
}
