//! The sounds of a sigma move and of a mate, made from sines and noise.

use std::f64::consts::TAU;

pub const RATE: u32 = 44_100;

/// Voices that are added up and written as one sound.
struct Mix {
    samples: Vec<f64>,
    noise: u32,
}

impl Mix {
    fn new(millis: f64) -> Self {
        let length = millis / 1_000.0 * f64::from(RATE);
        Self {
            samples: vec![0.0; length as usize],
            noise: 0x2545_f491,
        }
    }

    /// Adds `voice`, which gets the seconds since `from` (in milliseconds).
    fn voice(&mut self, from: f64, mut voice: impl FnMut(f64) -> f64) {
        let first = (from / 1_000.0 * f64::from(RATE)) as usize;
        for (index, sample) in self.samples.iter_mut().skip(first).enumerate() {
            *sample += voice(index as f64 / f64::from(RATE));
        }
    }

    /// A tone that is struck and rings off. Its upper partials ring for a shorter time.
    fn bell(&mut self, from: f64, hz: f64, rings: f64, gain: f64) {
        for (partial, loud, part) in [(1.0, 1.0, 1.0), (2.0, 0.42, 0.6), (3.01, 0.20, 0.35)] {
            self.voice(from, |t| {
                let begins = (t / 0.004).min(1.0);
                gain * loud * begins * (-t / (rings * part)).exp() * (TAU * hz * partial * t).sin()
            });
        }
    }

    /// A blow on something heavy: a low tone that falls, and the crack at its beginning.
    fn thud(&mut self, from: f64, hz: f64, rings: f64, gain: f64) {
        let mut phase = 0.0;
        self.voice(from, |t| {
            let now = hz * (1.0 + 2.2 * (-t / 0.028).exp());
            phase += TAU * now / f64::from(RATE);
            gain * (t / 0.002).min(1.0) * (-t / rings).exp() * phase.sin()
        });
        self.hiss(from, |t| 0.55 * gain * (-t / 0.016).exp(), |_| 2_600.0);
    }

    /// Noise below `cut` hertz, as loud as `loud` says. Both get the seconds since its beginning.
    fn hiss(&mut self, from: f64, loud: impl Fn(f64) -> f64, cut: impl Fn(f64) -> f64) {
        let mut state = self.noise;
        let (mut low, mut lower) = (0.0, 0.0);
        self.voice(from, |t| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let white = f64::from(state) / f64::from(u32::MAX) * 2.0 - 1.0;
            let part = 1.0 - (-TAU * cut(t) / f64::from(RATE)).exp();
            low += part * (white - low);
            lower += part * (low - lower);
            lower * loud(t)
        });
        self.noise = state;
    }

    /// The finished sound. Its loudest place is at `peak`, and it ends in silence.
    fn finish(mut self, peak: f64) -> Vec<i16> {
        let count = self.samples.len();
        let fade = (count / 8).max(1);
        for (left, sample) in self.samples.iter_mut().rev().take(fade).enumerate() {
            *sample *= left as f64 / fade as f64;
        }
        // Loud places are rounded off, so that a hit sounds full and not broken.
        let round = |sample: f64| (1.2 * sample).tanh();
        let loudest = self
            .samples
            .iter()
            .fold(1e-9, |most: f64, sample| most.max(round(*sample).abs()));
        self.samples
            .iter()
            .map(|sample| (round(*sample) / loudest * peak * 32_767.0) as i16)
            .collect()
    }
}

/// Air that rushes by while the piece leaps, and holds its breath before the blow.
pub fn leap(millis: f64) -> Vec<i16> {
    let whole = millis / 1_000.0;
    let mut mix = Mix::new(millis);
    mix.hiss(
        0.0,
        |t| {
            let part = t / whole;
            let rush = (-((part - 0.44) / 0.17).powi(2)).exp();
            2.6 * rush + 0.25 * part
        },
        |t| 240.0 + 2_900.0 * (t / whole).powf(1.4),
    );
    let mut phase = 0.0;
    mix.voice(0.0, |t| {
        let part = t / whole;
        phase += TAU * (130.0 + 260.0 * part * part) / f64::from(RATE);
        0.10 * part * phase.sin()
    });
    mix.finish(0.34)
}

/// The blow, the wave that rolls away over the board, and a chord that lights up in it.
pub fn blow(omega: bool) -> Vec<i16> {
    let (length, depth) = if omega {
        (2_300.0, 46.0)
    } else {
        (1_700.0, 55.0)
    };
    let mut mix = Mix::new(length);
    mix.thud(0.0, depth, if omega { 0.34 } else { 0.24 }, 1.3);
    mix.hiss(
        20.0,
        |t| 1.5 * (t / 0.05).min(1.0) * (-t / 0.30).exp(),
        |t| 300.0 + 3_400.0 * (-t / 0.35).exp(),
    );
    // D major with its ninth, from below, and for an omega move an octave more.
    let chord: &[f64] = if omega {
        &[293.66, 440.0, 587.33, 739.99, 880.0, 1_318.51, 1_760.0]
    } else {
        &[587.33, 739.99, 880.0, 1_318.51]
    };
    for (index, hz) in chord.iter().enumerate() {
        let from = 70.0 + 62.0 * index as f64;
        mix.bell(from, *hz, if omega { 0.55 } else { 0.38 }, 0.20);
    }
    mix.finish(if omega { 0.72 } else { 0.62 })
}

/// Two clear notes for an alpha move.
pub fn alpha() -> Vec<i16> {
    let mut mix = Mix::new(620.0);
    mix.bell(0.0, 783.99, 0.12, 0.5);
    mix.bell(85.0, 1_174.66, 0.20, 0.5);
    mix.finish(0.34)
}

/// The king strikes the board, bounces once and lies still.
pub fn king_falls() -> Vec<i16> {
    let mut mix = Mix::new(620.0);
    mix.thud(0.0, 92.0, 0.10, 1.0);
    mix.thud(190.0, 118.0, 0.05, 0.34);
    mix.finish(0.60)
}

/// The crown of the side that has won.
pub fn crown() -> Vec<i16> {
    let mut mix = Mix::new(1_500.0);
    for (index, hz) in [392.0, 523.25, 659.26, 783.99, 1_046.5].iter().enumerate() {
        mix.bell(78.0 * index as f64, *hz, 0.36, 0.3);
    }
    mix.finish(0.42)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loudness(samples: &[i16]) -> f64 {
        let sum: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
        (sum / samples.len().max(1) as f64).sqrt()
    }

    #[test]
    fn every_sound_is_audible_never_too_loud_and_ends_in_silence() {
        let sounds = [
            ("leap", leap(640.0)),
            ("sigma", blow(false)),
            ("omega", blow(true)),
            ("alpha", alpha()),
            ("king", king_falls()),
            ("crown", crown()),
        ];
        for (name, sound) in &sounds {
            let loudest = sound.iter().map(|s| s.unsigned_abs()).max().expect(name);
            assert!((9_000..=24_000).contains(&loudest), "{name}: {loudest}");
            assert!(loudness(sound) > 300.0, "{name}");
            assert!(sound.last().expect(name).unsigned_abs() < 40, "{name}");
            // Nothing jumps, which would be heard as a click at the beginning.
            assert!(sound[0].unsigned_abs() < 2_500, "{name}: {}", sound[0]);
        }
    }

    #[test]
    fn a_blow_is_loudest_at_once_and_a_leap_before_it_holds_its_breath() {
        for sound in [blow(false), blow(true), king_falls()] {
            let part = sound.len() / 5;
            assert!(loudness(&sound[..part]) > 1.5 * loudness(&sound[3 * part..]));
        }
        let air = leap(640.0);
        let part = air.len() / 10;
        assert!(loudness(&air[4 * part..5 * part]) > 2.0 * loudness(&air[8 * part..9 * part]));
    }

    #[test]
    fn an_omega_move_sounds_longer_and_deeper_than_a_sigma_one() {
        assert!(blow(true).len() > blow(false).len());
        assert_ne!(blow(true)[..2_000], blow(false)[..2_000]);
    }
}
