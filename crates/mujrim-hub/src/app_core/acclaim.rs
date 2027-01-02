//! How the board honours a strong move, and the one that ends the game.
//!
//! A sigma move is a scene of its own: the lights go down, the piece leaps, hangs over its
//! square and comes down on it. The blow sends a wave over the board, which puts the lights on
//! again and throws up every piece that it passes.
//!
//! Lengths are squares of the board, and places are relative to the middle of the piece's square.

use std::f64::consts::{PI, TAU};

use mujrim_study::annotation::MoveAnnotation;

use super::motion::{Pose, ease_out};
use super::remains::{Light, LightShape, chance};

type Rgb = (u8, u8, u8);

const PALE: Rgb = (236, 255, 250);

/// How much is made of a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Honour {
    /// Only its badge appears.
    Badge,
    Alpha,
    Sigma,
    Omega,
}

impl Honour {
    pub fn of(verdict: MoveAnnotation) -> Self {
        match verdict {
            MoveAnnotation::Alpha => Self::Alpha,
            MoveAnnotation::Sigma => Self::Sigma,
            MoveAnnotation::Omega => Self::Omega,
            _ => Self::Badge,
        }
    }

    /// Whether the move is played as a scene of its own.
    pub fn is_scene(self) -> bool {
        self >= Self::Sigma
    }

    /// Milliseconds after the piece has come down, at the normal pace.
    pub const fn lasts(self) -> f64 {
        match self {
            Self::Badge => 320.0,
            Self::Alpha => 620.0,
            Self::Sigma => 2_200.0,
            Self::Omega => 2_600.0,
        }
    }

    /// The word beside the badge.
    pub const fn word(self) -> Option<&'static str> {
        match self {
            Self::Badge | Self::Alpha => None,
            Self::Sigma => Some("SIGMA"),
            Self::Omega => Some("OMEGA"),
        }
    }

    /// The light of its blow.
    const fn light(self) -> Rgb {
        match self {
            Self::Omega => (255, 244, 214),
            _ => PALE,
        }
    }

    const fn force(self) -> f64 {
        match self {
            Self::Badge | Self::Alpha => 0.0,
            Self::Sigma => 1.0,
            Self::Omega => 1.35,
        }
    }
}

/// Milliseconds from the first movement of a leap to the blow.
pub const LEAP: f64 = 640.0;

/// Milliseconds that the wave needs for one square.
const PER_SQUARE: f64 = 80.0;
/// Milliseconds that a square shines after the wave has come to it.
const SHINES: f64 = 420.0;
/// Milliseconds that a piece is in the air.
const HOPS: f64 = 345.0;

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A leaping piece: how far along its way it is, how high over the board, and its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leap {
    pub along: f64,
    pub lift: f64,
    pub scale: f64,
}

pub fn leap(t: f64) -> Leap {
    // It gathers itself, leaps to a place over its square, hangs there and comes down hard.
    let (ready, there, drops) = (0.20, 0.52, 0.84);
    if t < ready {
        let part = smooth(t / ready);
        return Leap {
            along: 0.0,
            lift: 0.0,
            scale: 1.0 + 0.06 * part,
        };
    }
    let way = ease_out((t - ready) / (there - ready));
    let fall = ((t - drops) / (1.0 - drops)).clamp(0.0, 1.0).powi(2);
    Leap {
        along: way,
        lift: 0.86 * way * (1.0 - fall),
        scale: 1.06 + 0.12 * way - 0.18 * fall,
    }
}

/// How dark the board is while a piece leaps.
pub fn hush(honour: Honour, t: f64) -> f64 {
    darkness(honour) * smooth(t / 0.24)
}

const fn darkness(honour: Honour) -> f64 {
    match honour {
        Honour::Badge | Honour::Alpha => 0.0,
        Honour::Sigma => 0.48,
        Honour::Omega => 0.56,
    }
}

/// How dark a square still is, `away` from the blow and `millis` after it.
pub fn shade(honour: Honour, away: f64, millis: f64) -> f64 {
    darkness(honour) * (1.0 - smooth((millis - away * PER_SQUARE) / 120.0))
}

/// How strongly a square shines in the colour of the verdict.
pub fn shine(honour: Honour, away: f64, millis: f64) -> f64 {
    let since = (millis - away * PER_SQUARE) / SHINES;
    if !honour.is_scene() || !(0.0..1.0).contains(&since) {
        return 0.0;
    }
    let weaker = 1.0 - 0.05 * away;
    0.85 * weaker * smooth(since / 0.2) * (1.0 - smooth((since - 0.2) / 0.8))
}

/// How a piece that stands at `offset` from the blow is thrown up by it.
pub fn hop(honour: Honour, offset: (f64, f64), millis: f64) -> Pose {
    let away = offset.0.hypot(offset.1);
    let t = (millis - away * PER_SQUARE) / HOPS;
    thrown(honour.force(), offset, t)
}

/// A hop, `t` of its time after it began: away from the blow, up, and down on its foot.
fn thrown(force: f64, offset: (f64, f64), t: f64) -> Pose {
    if !(0.0..1.0).contains(&t) || force <= 0.0 {
        return Pose::REST;
    }
    let away = offset.0.hypot(offset.1).max(1.0);
    let size = force * (0.34 / away.sqrt()).min(0.26);
    let air = (PI * (t / 0.72).min(1.0)).sin();
    let give = if t > 0.72 {
        0.45 * size * (PI * (t - 0.72) / 0.28).sin()
    } else {
        0.0
    };
    Pose {
        at: (
            0.35 * size * air * offset.0 / away,
            0.25 * size * air * offset.1 / away - size * air + 0.42 * give,
        ),
        scale: (1.0 + give, 1.0 - give),
        turn: 0.45 * size * air * offset.0 / away,
        ..Pose::REST
    }
}

/// How far the board gives under the blow.
pub fn quake(honour: Honour, millis: f64) -> f64 {
    0.055 * honour.force() * (-millis / 85.0).exp() * (millis / 21.0).sin()
}

/// The piece that came down.
pub fn blow(honour: Honour, millis: f64) -> Pose {
    let t = millis / 300.0;
    if !honour.is_scene() || t >= 1.0 {
        return Pose::REST;
    }
    let give = 0.17 * (1.0 - t).powi(2) * (8.0 * t).cos();
    Pose {
        at: (0.0, 0.42 * give),
        scale: (1.0 + give, 1.0 - give),
        ..Pose::REST
    }
}

/// From nothing to more than its size, and back to it.
pub fn popped(millis: f64) -> f64 {
    let back = (millis / 320.0).clamp(0.0, 1.0) - 1.0;
    1.0 + 3.2 * back.powi(3) + 2.2 * back.powi(2)
}

/// How far the word beside the badge has slid out.
pub fn unrolled(honour: Honour, millis: f64) -> f64 {
    if honour.word().is_none() {
        return 0.0;
    }
    smooth((millis - 90.0) / 260.0) * smooth((honour.lasts() - millis) / 260.0)
}

/// The light over the board, from the middle of the square.
pub fn burst(honour: Honour, own: Rgb, millis: f64) -> Vec<Light> {
    let (mut lights, pale) = (Vec::new(), honour.light());
    if !honour.is_scene() {
        return lights;
    }
    glow(&mut lights, 1.1, pale, 0.9 * (1.0 - millis / 260.0));
    let waves: &[f64] = if honour == Honour::Omega {
        &[0.0, 210.0, 420.0]
    } else {
        &[0.0]
    };
    for delay in waves {
        let radius = (millis - delay) / PER_SQUARE;
        let fades = 1.0 - radius / FURTHEST;
        if radius <= 0.0 || fades <= 0.0 {
            continue;
        }
        // A bright edge, and a wide haze that runs behind it.
        for (behind, width, alpha) in [(0.0, 0.07, 0.75), (0.16, 0.30, 0.22), (0.45, 0.60, 0.10)] {
            if radius > behind {
                lights.push(Light {
                    at: (0.0, 0.0),
                    shape: LightShape::Ring(radius - behind, width),
                    color: Some(pale),
                    alpha: alpha * fades.sqrt() * (1.0 - delay / 800.0),
                });
            }
        }
    }
    let (count, reach) = if honour == Honour::Omega {
        beams(&mut lights, millis / 1_900.0, 14, 2.4, own, 0.5);
        (26, 2.3)
    } else {
        (14, 1.5)
    };
    streaks(&mut lights, millis / 620.0, count, reach, pale);
    stars(&mut lights, millis / 1_500.0, count, reach * 0.85, pale);
    lights
}

/// The rings that an alpha move draws around its badge.
pub fn rings(honour: Honour, own: Rgb, millis: f64) -> Vec<Light> {
    let mut lights = Vec::new();
    if honour == Honour::Alpha {
        for (begins, lasts, reach) in [(60.0, 420.0, 0.62), (150.0, 440.0, 0.86)] {
            let age = (millis - begins) / lasts;
            if (0.0..1.0).contains(&age) {
                lights.push(Light {
                    at: (0.0, 0.0),
                    shape: LightShape::Ring(reach * ease_out(age), 0.055 * (1.0 - age) + 0.01),
                    color: Some(own),
                    alpha: 0.95 * (1.0 - age),
                });
            }
        }
    }
    lights
}

/// How long the board celebrates a mate, in milliseconds at the normal pace.
pub const MATE_LASTS: f64 = 2_300.0;
/// When the king strikes the board.
pub const KING_HITS: f64 = 560.0;

/// How far a square that the king cannot flee to is covered, `t` of the time after the move.
pub fn sealed(t: f64) -> f64 {
    let millis = t * MATE_LASTS;
    ease_out((millis - 80.0) / 360.0) * (1.0 - smooth((millis - 1_250.0) / 420.0))
}

/// The light on the row and the column of the fallen king: how far it has come from there, in
/// squares, and how strong it is.
pub fn crossed(t: f64) -> Option<(f64, f64)> {
    const LASTS: f64 = 520.0;
    let since = (t * MATE_LASTS - KING_HITS) / LASTS;
    (0.0..1.0).contains(&since).then(|| {
        let reach = 0.5 + 7.5 * ease_out(since / 0.45);
        (
            reach,
            0.30 * smooth(since / 0.15) * (1.0 - smooth((since - 0.3) / 0.7)),
        )
    })
}

/// The light around the king that has won.
pub fn crowning(t: f64) -> Vec<Light> {
    let gold = (250, 184, 44);
    let mut lights = Vec::new();
    let t = (t * MATE_LASTS - CROWNED) / (MATE_LASTS - CROWNED);
    if (0.0..1.0).contains(&t) {
        beams(&mut lights, t, 12, 1.5, gold, 0.42);
        glow(&mut lights, 0.75, gold, 0.7 * smooth(t / 0.2) * (1.0 - t));
        stars(&mut lights, t, 16, 1.1, (255, 240, 196));
    }
    lights
}

/// When the winner gets the crown.
pub const CROWNED: f64 = 820.0;

/// How large the crown is beside the king that has won.
pub fn crown(t: f64) -> f64 {
    let millis = t * MATE_LASTS - CROWNED;
    if millis < 0.0 { 0.0 } else { popped(millis) }
}

/// The wave that runs over the board from where the king has fallen.
pub fn tremor(t: f64) -> Vec<Light> {
    let radius = (t * MATE_LASTS - KING_HITS) / PER_SQUARE;
    if !(0.0..FURTHEST).contains(&radius) {
        return Vec::new();
    }
    vec![Light {
        at: (0.0, 0.0),
        shape: LightShape::Ring(radius, 0.10),
        color: Some(PALE),
        alpha: 0.42 * (1.0 - radius / FURTHEST),
    }]
}

/// How a piece at `offset` from the fallen king is thrown up.
pub fn jolted(offset: (f64, f64), t: f64) -> Pose {
    let away = offset.0.hypot(offset.1);
    let since = t * MATE_LASTS - KING_HITS - away * PER_SQUARE;
    thrown(0.75, offset, since / HOPS)
}

/// Beyond the opposite corner.
const FURTHEST: f64 = 11.5;

fn glow(lights: &mut Vec<Light>, radius: f64, color: Rgb, alpha: f64) {
    if alpha > 0.0 {
        lights.push(Light {
            at: (0.0, 0.0),
            shape: LightShape::Glow(radius),
            color: Some(color),
            alpha,
        });
    }
}

/// Shafts of light that turn slowly behind a piece.
fn beams(lights: &mut Vec<Light>, t: f64, count: u32, reach: f64, color: Rgb, alpha: f64) {
    if t >= 1.0 {
        return;
    }
    let strength = alpha * smooth(t / 0.12) * smooth((1.0 - t) / 0.6);
    let grown = ease_out(t / 0.25);
    for index in 0..count {
        let angle = TAU * (f64::from(index) + 0.3 * chance(index, 21)) / f64::from(count) + 0.7 * t;
        let long = reach * grown * (0.65 + 0.35 * chance(index, 22));
        lights.push(Light {
            at: (0.0, 0.0),
            shape: LightShape::Beam((long * angle.cos(), long * angle.sin()), 0.10 * long),
            color: Some(color),
            alpha: strength * (0.55 + 0.45 * chance(index, 23)),
        });
    }
}

fn streaks(lights: &mut Vec<Light>, age: f64, count: u32, reach: f64, color: Rgb) {
    if age >= 1.0 {
        return;
    }
    let out = ease_out(age);
    for index in 0..count {
        let angle = TAU * (f64::from(index) + 0.6 * chance(index, 24)) / f64::from(count);
        let far = reach * (0.55 + 0.45 * chance(index, 25)) * out;
        let (sin, cos) = angle.sin_cos();
        let tail = 0.40 * (1.0 - age);
        lights.push(Light {
            at: (cos * far, sin * far),
            shape: LightShape::Streak(-cos * tail, -sin * tail),
            color: Some(color),
            alpha: 1.0 - age * age,
        });
    }
}

/// Stars that glitter for a moment and rise.
fn stars(lights: &mut Vec<Light>, t: f64, count: u32, reach: f64, color: Rgb) {
    for index in 0..count {
        let born = 0.05 + 0.50 * chance(index, 26);
        let age = (t - born) / 0.42;
        if !(0.0..1.0).contains(&age) {
            continue;
        }
        let angle = TAU * (f64::from(index) * 0.618 + 0.2 * chance(index, 27));
        let far = reach * (0.35 + 0.65 * chance(index, 28));
        let size = (0.05 + 0.08 * chance(index, 29)) * (PI * age).sin();
        lights.push(Light {
            at: (far * angle.cos(), far * angle.sin() - 0.30 * age),
            shape: LightShape::Star(size, 0.9 * age),
            color: Some(color),
            alpha: smooth(age / 0.2) * smooth((1.0 - age) / 0.5),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOWN: [Honour; 4] = [Honour::Badge, Honour::Alpha, Honour::Sigma, Honour::Omega];
    const TEAL: Rgb = (27, 172, 166);

    #[test]
    fn the_rarer_a_move_the_more_is_made_of_it() {
        for pair in SHOWN.windows(2) {
            assert!(pair[0].lasts() < pair[1].lasts());
            assert!(pair[0].force() <= pair[1].force());
        }
        assert_eq!(Honour::of(MoveAnnotation::Omega), Honour::Omega);
        assert_eq!(Honour::of(MoveAnnotation::Blunder), Honour::Badge);
        assert!(!Honour::Alpha.is_scene() && Honour::Sigma.is_scene());
    }

    #[test]
    fn a_leap_begins_on_one_square_and_ends_on_the_other() {
        let (first, last) = (leap(0.0), leap(1.0));
        assert_eq!((first.along, first.lift, first.scale), (0.0, 0.0, 1.0));
        assert!((last.along - 1.0).abs() < 1e-9 && last.lift < 1e-9);
        assert!((last.scale - 1.0).abs() < 1e-9);
        // It hangs over its square before it comes down, and never jumps in between.
        assert!(leap(0.8).along > 0.99 && leap(0.8).lift > 0.8);
        for step in 1..=200 {
            let (before, now) = (
                leap(f64::from(step - 1) / 200.0),
                leap(f64::from(step) / 200.0),
            );
            assert!(
                (now.lift - before.lift).abs() < 0.08 && (now.along - before.along).abs() < 0.08
            );
        }
    }

    #[test]
    fn the_wave_puts_the_lights_on_from_the_middle_outwards() {
        let dark = hush(Honour::Sigma, 1.0);
        assert!((shade(Honour::Sigma, 3.0, 0.0) - dark).abs() < 1e-9);
        let now = 300.0;
        assert!(shade(Honour::Sigma, 1.0, now) < shade(Honour::Sigma, 5.0, now));
        for honour in SHOWN {
            // The furthest corner is light again long before the end, and everything stands.
            assert!(shade(honour, 9.9, honour.lasts()) < 1e-9);
            assert!(shine(honour, 9.9, honour.lasts()) < 1e-9);
            assert_eq!(hop(honour, (7.0, 7.0), honour.lasts()), Pose::REST);
            assert_eq!(blow(honour, honour.lasts()), Pose::REST);
            assert!(quake(honour, honour.lasts()).abs() < 1e-4);
            assert!(unrolled(honour, honour.lasts()) < 1e-9);
        }
    }

    #[test]
    fn every_light_stays_within_its_bounds_and_goes_out() {
        for honour in SHOWN {
            for step in 0..=200 {
                let millis = honour.lasts() * f64::from(step) / 200.0;
                let mut lights = burst(honour, TEAL, millis);
                lights.extend(rings(honour, TEAL, millis));
                for light in &lights {
                    assert!((-1e-9..=1.0).contains(&light.alpha), "{honour:?} {light:?}");
                }
                if step == 200 {
                    assert!(lights.iter().all(|light| light.alpha < 0.05), "{honour:?}");
                }
            }
        }
    }

    #[test]
    fn a_mate_throws_up_every_piece_once_and_lets_it_stand() {
        for offset in [(1.0, 0.0), (-3.0, 2.0), (7.0, 7.0)] {
            let moved = (0..=200)
                .filter(|step| jolted(offset, f64::from(*step) / 200.0) != Pose::REST)
                .count();
            assert!(moved > 10, "{offset:?}: {moved}");
            assert_eq!(jolted(offset, 1.0), Pose::REST);
        }
        assert_eq!((crown(0.0), crown(1.0)), (0.0, 1.0));
        assert_eq!((sealed(0.0), sealed(1.0)), (0.0, 0.0));
        assert!(sealed(0.3) > 0.9);
        assert!(crowning(1.0).is_empty() && tremor(1.0).is_empty());
        assert_eq!((crossed(0.0), crossed(1.0)), (None, None));
        let pulse: Vec<(f64, f64)> = (0..=1_000)
            .filter_map(|step| crossed(f64::from(step) / 1_000.0))
            .collect();
        let strongest = pulse.iter().map(|(_, alpha)| *alpha).fold(0.0, f64::max);
        assert!((0.25..=0.31).contains(&strongest), "seen, but not loud");
        assert!(pulse.iter().any(|(reach, _)| *reach > 7.9), "to the edges");
    }
}
