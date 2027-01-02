//! Sounds without notes, to cover the noise around a person or to calm down.

use std::f32::consts::TAU;

use super::synth::{Dice, RATE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    White,
    Brown,
    Rain,
    Sea,
}

/// Noise without end, left and right in turn. Each side has its own, which makes it wide.
pub struct Noise {
    kind: Kind,
    dice: Dice,
    sides: [Side; 2],
    sample: u64,
}

#[derive(Clone, Copy, Default)]
struct Side {
    low: f32,
    lower: f32,
    pink: [f32; 3],
    /// A drop that is falling: its level, its phase and its step.
    drop: [f32; 3],
}

impl Noise {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            dice: Dice::new(0x1234_5677),
            sides: [Side::default(); 2],
            sample: 0,
        }
    }
}

impl Side {
    /// Noise that is equally loud in every octave.
    fn pink(&mut self, white: f32) -> f32 {
        let [a, b, c] = &mut self.pink;
        *a = 0.997_65 * *a + white * 0.099_046;
        *b = 0.963 * *b + white * 0.296_516;
        *c = 0.57 * *c + white * 1.052_691;
        (*a + *b + *c + white * 0.184_8) * 0.2
    }

    fn brown(&mut self, white: f32) -> f32 {
        self.low = (self.low + 0.02 * white) / 1.02;
        self.low * 3.5
    }

    fn rain(&mut self, dice: &mut Dice) -> f32 {
        let pink = self.pink(dice.noise());
        self.lower += 0.25 * (pink - self.lower);
        let hiss = (pink - self.lower) * 0.9 + self.lower * 0.25;
        if dice.chance(0.000_35) {
            let hertz = 1_400.0 + 2_600.0 * dice.noise().abs();
            self.drop = [0.10 + 0.14 * dice.noise().abs(), 0.0, hertz / RATE as f32];
        }
        let [level, phase, step] = &mut self.drop;
        *phase = (*phase + *step).fract();
        // A drop sounds higher as its bubble closes.
        *step *= 1.000_12;
        *level *= 0.996;
        hiss + *level * (TAU * *phase).sin()
    }

    fn sea(&mut self, dice: &mut Dice, seconds: f32, late: f32) -> f32 {
        let white = dice.noise();
        let deep = self.brown(white) * 0.5;
        // Waves of unequal length, so that no two of them are alike.
        let swell = (TAU * (seconds / 11.0 + late)).sin() + 0.6 * (TAU * seconds / 17.3).sin();
        let swell = (swell * 0.31 + 0.5).clamp(0.0, 1.0).powi(2);
        self.lower += (0.04 + 0.22 * swell) * (white - self.lower);
        deep * (0.5 + 0.5 * swell) + self.lower * swell * 0.55
    }
}

impl Iterator for Noise {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let side = (self.sample % 2) as usize;
        let seconds = (self.sample / 2) as f32 / RATE as f32;
        self.sample += 1;
        let dice = &mut self.dice;
        let voice = &mut self.sides[side];
        let sample = match self.kind {
            Kind::White => dice.noise() * 0.22,
            Kind::Brown => {
                let white = dice.noise();
                voice.brown(white) * 1.1
            }
            Kind::Rain => voice.rain(dice) * 1.1,
            Kind::Sea => voice.sea(dice, seconds, side as f32 * 0.04) * 1.3,
        };
        Some(sample.clamp(-0.95, 0.95))
    }
}
