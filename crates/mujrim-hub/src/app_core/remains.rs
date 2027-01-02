//! What becomes of a captured piece, from the moment it is hit until nothing is left of it.
//!
//! Lengths are squares of the board and places are relative to the middle of the piece's square.

use std::f64::consts::{PI, TAU};

use super::motion::{Pose, ease_out};
use super::settings::CaptureAnimStyle;

/// The part of a picture that is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cut {
    Whole,
    /// A splinter with a number of its own, see [`splinter`].
    Splinter(u32),
    /// What lies within these edges: left, top, right and bottom, from 0 to 1.
    Window([f64; 4]),
}

/// A part of the piece that is still to be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub cut: Cut,
    pub pose: Pose,
    /// A colour over the part, and how strong it is.
    pub tint: Option<((u8, u8, u8), f64)>,
}

/// A light or a shadow beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub at: (f64, f64),
    pub shape: LightShape,
    /// The colour, or `None` for that of the captured piece.
    pub color: Option<(u8, u8, u8)>,
    pub alpha: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightShape {
    Dot(f64),
    /// A dot without an edge.
    Glow(f64),
    /// A circle, and the width of its line.
    Ring(f64, f64),
    /// A line to this offset.
    Streak(f64, f64),
    /// A shaft to this offset, and its width there.
    Beam((f64, f64), f64),
    /// A star with four points: how far they reach, and its turn in radians.
    Star(f64, f64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remains {
    /// Under the parts.
    pub smoke: Vec<Light>,
    pub parts: Vec<Part>,
    /// Over the parts.
    pub lights: Vec<Light>,
    /// The piece turns to dust, which the painter takes from its picture with [`grain`].
    pub dust: bool,
}

const WHITE: (u8, u8, u8) = (255, 255, 255);
const SMOKE: (u8, u8, u8) = (206, 201, 192);
const SPARK: (u8, u8, u8) = (255, 226, 158);
const EMBER: (u8, u8, u8) = (255, 176, 84);
const FLAME: (u8, u8, u8) = (255, 132, 44);

/// A number between 0 and 1 that is always the same for the same part.
pub fn chance(index: u32, purpose: u32) -> f64 {
    let mixed = (index * 31 + purpose * 7_919 + 17).wrapping_mul(2_654_435_761);
    f64::from((mixed ^ (mixed >> 15)) % 1_000) / 1_000.0
}

/// 1 until `from`, then down to 0 at the end.
fn fading(gone: f64, from: f64) -> f64 {
    ((1.0 - gone) / (1.0 - from)).clamp(0.0, 1.0)
}

fn part(cut: Cut, pose: Pose) -> Part {
    Part {
        cut,
        pose,
        tint: None,
    }
}

/// What is left when `gone` of its time has passed. `push` is the direction it was hit in, and
/// `weight` how much the piece was worth, around 1.
pub fn remains(style: CaptureAnimStyle, gone: f64, push: (f64, f64), weight: f64) -> Remains {
    let mut left = Remains::default();
    if gone >= 1.0 {
        return left;
    }
    if gone <= 0.0 {
        left.parts.push(part(Cut::Whole, Pose::REST));
        return left;
    }
    let length = push.0.hypot(push.1).max(1e-6);
    let push = (push.0 / length, push.1 / length);
    match style {
        CaptureAnimStyle::Instant => {}
        CaptureAnimStyle::Knock => knock(&mut left, gone, push, weight),
        CaptureAnimStyle::Slice => slice(&mut left, gone, push),
        CaptureAnimStyle::Shatter => shatter(&mut left, gone, push, weight),
        CaptureAnimStyle::Explosion => explosion(&mut left, gone, weight),
        CaptureAnimStyle::Fire => fire(&mut left, gone),
        CaptureAnimStyle::Vortex => vortex(&mut left, gone),
        CaptureAnimStyle::Dust => dust(&mut left, gone, push),
    }
    // For two frames or so, whatever was hit is white.
    let flash = 1.0 - gone / 0.09;
    if flash > 0.0 && !matches!(style, CaptureAnimStyle::Fire | CaptureAnimStyle::Dust) {
        for part in &mut left.parts {
            part.tint = Some((WHITE, 0.85 * flash));
        }
    }
    left
}

/// How far a piece is thrown off its square before it burns, blows away or is swallowed, which
/// would be hidden behind the piece that takes its place. `free` says whether there is board at a
/// place beside its square.
pub fn shoved(
    style: CaptureAnimStyle,
    gone: f64,
    push: (f64, f64),
    free: impl Fn((f64, f64)) -> bool,
) -> (f64, f64) {
    const FAR: f64 = 0.95;
    if !matches!(
        style,
        CaptureAnimStyle::Fire | CaptureAnimStyle::Vortex | CaptureAnimStyle::Dust
    ) {
        return (0.0, 0.0);
    }
    // Straight on if it can, otherwise as little to the side as the edge of the board allows.
    let ahead = push.1.atan2(push.0);
    let way = [0.0, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0, 4.0]
        .into_iter()
        .map(|eighths| ahead + eighths * PI / 4.0)
        .map(|angle| (FAR * angle.cos(), FAR * angle.sin()))
        .find(|way| free(*way))
        .unwrap_or((0.0, 0.0));
    let out = ease_out(gone / 0.22);
    (way.0 * out, way.1 * out)
}

/// Streaks that leave the point of contact, mostly the way the piece was hit.
fn sparks(left: &mut Remains, gone: f64, push: (f64, f64), count: u32, weight: f64) {
    let age = gone / 0.42;
    if age >= 1.0 {
        return;
    }
    let out = ease_out(age);
    let start = push.1.atan2(push.0);
    for index in 0..count {
        let angle = start + 2.5 * (chance(index, 1) - 0.5);
        let speed = (0.45 + 0.75 * chance(index, 2)) * weight;
        let (sin, cos) = angle.sin_cos();
        let tail = 0.24 * (1.0 - age) * speed;
        left.lights.push(Light {
            at: (
                -0.2 * push.0 + cos * out * speed,
                -0.2 * push.1 + sin * out * speed,
            ),
            shape: LightShape::Streak(-cos * tail, -sin * tail),
            color: Some(SPARK),
            alpha: 1.0 - age,
        });
    }
}

/// Puffs that spread along the board.
fn puffs(left: &mut Remains, gone: f64, base: f64, count: u32, weight: f64) {
    let out = ease_out(gone);
    for index in 0..count {
        let angle = TAU * (f64::from(index) + 0.7 * chance(index, 11)) / f64::from(count);
        let reach = out * (0.22 + 0.32 * chance(index, 12)) * weight;
        left.smoke.push(Light {
            at: (angle.cos() * reach, base + 0.45 * angle.sin() * reach),
            shape: LightShape::Glow((0.10 + 0.13 * chance(index, 13)) * (0.6 + 0.9 * out)),
            color: Some(SMOKE),
            alpha: 0.34 * (1.0 - gone).powf(1.4),
        });
    }
}

/// A wave that runs out from the middle.
fn wave(left: &mut Remains, gone: f64, over: f64, reach: f64, color: (u8, u8, u8)) {
    let age = gone / over;
    if age < 1.0 {
        let out = ease_out(age);
        left.lights.push(Light {
            at: (0.0, 0.0),
            shape: LightShape::Ring(0.12 + reach * out, 0.09 * (1.0 - age) + 0.006),
            color: Some(color),
            alpha: 0.75 * (1.0 - age),
        });
    }
}

/// The piece is thrown off, turning over as it goes.
fn knock(left: &mut Remains, gone: f64, push: (f64, f64), weight: f64) {
    let out = ease_out(gone);
    // Hit from straight above or below, it goes to one side too.
    let aside = if push.0.abs() < 0.35 { 0.35 } else { 0.0 };
    let reach = 1.35 / weight.max(0.6).sqrt();
    let spin = if push.0 < 0.0 { -1.0 } else { 1.0 };
    let height = 0.62 * (PI * gone.powf(0.8)).sin();
    left.parts.push(part(
        Cut::Whole,
        Pose {
            at: (
                (push.0 + aside) * reach * out,
                push.1 * reach * 0.8 * out - height + 0.35 * gone * gone,
            ),
            scale: (1.0 - 0.28 * gone, 1.0 - 0.28 * gone),
            turn: spin * (3.6 * out + 1.4 * gone),
            alpha: fading(gone, 0.55),
        },
    ));
    puffs(left, gone, 0.30, 9, weight);
    wave(left, gone, 0.45, 0.42 * weight, WHITE);
    sparks(left, gone, push, 9, weight);
}

/// The two halves of a cut piece, as the corners of each.
const HALVES: [[(f64, f64); 4]; 2] = [
    [(0.0, 0.0), (1.0, 0.0), (1.0, 0.30), (0.0, 0.72)],
    [(0.0, 0.72), (1.0, 0.30), (1.0, 1.0), (0.0, 1.0)],
];

/// A blade goes through, and the halves slide apart along the cut.
fn slice(left: &mut Remains, gone: f64, push: (f64, f64)) {
    let along = (1.0 / 1.0_f64.hypot(0.42), -0.42 / 1.0_f64.hypot(0.42));
    let side = if push.0 < 0.0 { -1.0 } else { 1.0 };
    // The halves stand for a moment before they part.
    let apart = ((gone - 0.10) / 0.90).max(0.0);
    let slid = ease_out(apart);
    for (index, way) in [1.0, -1.0].into_iter().enumerate() {
        let fall = if index == 0 { 0.55 } else { 0.18 };
        left.parts.push(part(
            Cut::Splinter(FACETS + index as u32),
            Pose {
                at: (
                    way * side * along.0 * 0.80 * slid,
                    way * side * along.1 * 0.80 * slid + fall * apart * apart,
                ),
                scale: (1.0, 1.0),
                turn: way * side * 0.75 * apart.powf(1.3),
                alpha: fading(gone, 0.5),
            },
        ));
    }
    let cut = gone / 0.3;
    if cut < 1.0 {
        // The blade is a streak with a tail that catches up.
        let (head, tail) = (
            ease_out(cut) * 1.7 - 0.85,
            ease_out(cut * 0.75) * 1.7 - 0.95,
        );
        let at = (along.0 * side * tail, along.1 * side * tail);
        let way = (
            along.0 * side * (head - tail),
            along.1 * side * (head - tail),
        );
        left.lights.push(Light {
            at,
            shape: LightShape::Streak(way.0, way.1),
            color: Some(WHITE),
            alpha: 1.0 - cut.powi(3),
        });
    }
    for index in 0..10 {
        let way = if index % 2 == 0 { 1.0 } else { -1.0 };
        let at = 0.9 * (chance(index, 1) - 0.5);
        let out = slid * (0.2 + 0.3 * chance(index, 2));
        left.lights.push(Light {
            at: (
                along.0 * at - along.1 * way * out,
                along.1 * at + along.0 * way * out + 0.4 * apart * apart,
            ),
            shape: LightShape::Dot(0.018 * (1.0 - gone) + 0.004),
            color: None,
            alpha: fading(gone, 0.3) * if apart > 0.0 { 1.0 } else { 0.0 },
        });
    }
}

/// It breaks, and every splinter flies and turns in its own way.
fn shatter(left: &mut Remains, gone: f64, push: (f64, f64), weight: f64) {
    let out = ease_out(gone);
    left.parts = splinters(|index, (x, y)| {
        let speed = 0.30 + 0.85 * chance(index, 1);
        let spread = 0.9 + 1.5 * chance(index, 2);
        let fall = 0.45 + 0.6 * chance(index, 8);
        Pose {
            at: (
                (push.0 * speed + x * spread) * out,
                (push.1 * speed + y * spread - 0.28 * chance(index, 9)) * out + fall * gone * gone,
            ),
            scale: (1.0 - 0.25 * gone, 1.0 - 0.25 * gone),
            turn: 7.0 * (chance(index, 3) - 0.5) * out,
            alpha: fading(gone, 0.35 + 0.4 * chance(index, 4)),
        }
    });
    for index in 0..16 {
        let angle = push.1.atan2(push.0) + 3.4 * (chance(index, 5) - 0.5);
        let reach = out * (0.35 + 0.9 * chance(index, 6));
        left.lights.push(Light {
            at: (angle.cos() * reach, angle.sin() * reach + 0.7 * gone * gone),
            shape: LightShape::Dot(0.012 + 0.018 * chance(index, 7)),
            color: None,
            alpha: 0.9 * fading(gone, 0.3),
        });
    }
    puffs(left, gone, 0.12, 6, weight);
    wave(left, gone, 0.3, 0.38, WHITE);
}

/// It bursts: a bright core, a wave, splinters, and smoke that stays longest.
fn explosion(left: &mut Remains, gone: f64, weight: f64) {
    let out = ease_out(gone);
    left.parts = splinters(|index, (x, y)| {
        let far = x.hypot(y).max(0.05);
        let speed = (0.75 + 0.9 * chance(index, 1)) * weight;
        Pose {
            at: (
                x / far * speed * out,
                y / far * speed * out + 0.5 * gone * gone,
            ),
            scale: (1.0 - 0.5 * gone, 1.0 - 0.5 * gone),
            turn: 11.0 * (chance(index, 3) - 0.5) * out,
            alpha: fading(gone, 0.2 + 0.4 * chance(index, 4)),
        }
    });
    for index in 0..11 {
        let angle = TAU * (f64::from(index) + chance(index, 11)) / 11.0;
        let reach = out * (0.18 + 0.42 * chance(index, 12)) * weight;
        // The smoke is lit from within at first.
        let lit = (1.0 - gone * 3.0).max(0.0);
        let mix = |cold: u8, hot: u8| (f64::from(cold) * (1.0 - lit) + f64::from(hot) * lit) as u8;
        left.smoke.push(Light {
            at: (angle.cos() * reach, angle.sin() * reach - 0.18 * gone),
            shape: LightShape::Glow((0.14 + 0.16 * chance(index, 13)) * (0.6 + 0.9 * out)),
            color: Some((mix(92, FLAME.0), mix(86, FLAME.1), mix(82, FLAME.2))),
            alpha: 0.55 * (1.0 - gone).powf(1.2),
        });
    }
    let core = 1.0 - gone / 0.28;
    if core > 0.0 {
        for (radius, color, alpha) in [(0.55, FLAME, 0.75), (0.30, SPARK, 0.95)] {
            left.lights.push(Light {
                at: (0.0, 0.0),
                shape: LightShape::Glow(radius * weight * (0.5 + 0.7 * ease_out(1.0 - core))),
                color: Some(color),
                alpha: alpha * core,
            });
        }
    }
    for index in 0..18 {
        let angle = TAU * (f64::from(index) + chance(index, 2)) / 18.0;
        let speed = (0.6 + 0.9 * chance(index, 14)) * weight;
        let (sin, cos) = angle.sin_cos();
        let tail = 0.26 * (1.0 - gone).powi(2) * speed;
        left.lights.push(Light {
            at: (cos * out * speed, sin * out * speed + 0.4 * gone * gone),
            shape: LightShape::Streak(-cos * tail, -sin * tail),
            color: Some(EMBER),
            alpha: fading(gone, 0.15),
        });
    }
    wave(left, gone, 0.5, 0.85 * weight, SPARK);
}

const COLUMNS: u32 = 16;

/// It burns away from below, and its embers rise.
fn fire(left: &mut Remains, gone: f64) {
    let edge = 1.04 - ease_in_out(gone) * 1.10;
    for column in 0..COLUMNS {
        let width = 1.0 / f64::from(COLUMNS);
        let x0 = f64::from(column) * width;
        let x = x0 + width / 2.0;
        // Tongues that lick upwards, each in its own time.
        let lick = 0.05 * (x * 17.0 + gone * 21.0).sin() + 0.035 * (x * 41.0 - gone * 33.0).sin();
        let bottom = (edge + lick * (gone * 8.0).min(1.0)).clamp(0.0, 1.0);
        if bottom > 0.02 {
            left.parts.push(Part {
                cut: Cut::Window([x0, 0.0, x0 + width, bottom]),
                pose: Pose::REST,
                tint: None,
            });
            // Just above the flames the piece is black already.
            let char_top = (bottom - 0.13).max(0.0);
            left.parts.push(Part {
                cut: Cut::Window([x0, char_top, x0 + width, bottom]),
                pose: Pose::REST,
                tint: Some(((28, 16, 10), 0.72)),
            });
        }
        // Nothing of a piece stands at the sides of its square.
        let inside = (1.0 - ((x - 0.5).abs() / 0.36).powi(4)).max(0.0);
        if (0.04..0.97).contains(&bottom) && inside > 0.0 {
            for (radius, color, alpha, rise) in [
                (0.085, FLAME, 0.60, 0.05),
                (0.048, EMBER, 0.85, 0.02),
                (0.022, SPARK, 1.00, 0.00),
            ] {
                left.lights.push(Light {
                    at: (x - 0.5, bottom - 0.5 - rise),
                    shape: LightShape::Glow(radius * (0.8 + 0.5 * chance(column, 1))),
                    color: Some(color),
                    alpha: alpha * inside * fading(gone, 0.75),
                });
            }
        }
    }
    for index in 0..26 {
        let born = 0.72 * chance(index, 2);
        let age = (gone - born) / (0.28 + 0.25 * chance(index, 4));
        if !(0.0..1.0).contains(&age) {
            continue;
        }
        let from = 1.04 - ease_in_out(born) * 1.10;
        let x = 0.58 * (chance(index, 3) - 0.5);
        left.lights.push(Light {
            at: (
                x + 0.07 * (age * 8.0 + f64::from(index)).sin(),
                from - 0.5 - (0.35 + 0.35 * chance(index, 5)) * age,
            ),
            shape: LightShape::Dot((0.008 + 0.014 * chance(index, 6)) * (1.0 - 0.6 * age)),
            color: Some(if index % 3 == 0 { SPARK } else { EMBER }),
            alpha: (1.0 - age * age) * fading(gone, 0.85),
        });
    }
    for index in 0..5 {
        let age = (gone * 1.3 - 0.12 * f64::from(index)).clamp(0.0, 1.0);
        left.smoke.push(Light {
            at: (0.3 * (chance(index, 7) - 0.5), edge - 0.6 - 0.45 * age),
            shape: LightShape::Glow(0.10 + 0.14 * age),
            color: Some((70, 66, 64)),
            alpha: 0.30 * (PI * age).sin() * fading(gone, 0.85),
        });
    }
}

/// It is drawn into a hole that opens under it and closes again.
fn vortex(left: &mut Remains, gone: f64) {
    let drawn = gone.powf(1.7);
    let open = (PI * gone.powf(0.7)).sin();
    left.smoke.push(Light {
        at: (0.0, 0.0),
        shape: LightShape::Glow(0.42 * open),
        color: Some((16, 14, 20)),
        alpha: 0.72 * open,
    });
    left.parts = splinters(|index, (x, y)| {
        let own = (drawn * (1.0 + 0.5 * chance(index, 1))).min(1.0);
        let (sin, cos) = (5.5 * own * own).sin_cos();
        let near = 1.0 - own;
        let (to_x, to_y) = ((x * cos - y * sin) * near, (x * sin + y * cos) * near);
        Pose {
            at: (to_x - x, to_y - y),
            scale: (near.max(0.05), near.max(0.05)),
            turn: 5.5 * own * own + 2.0 * (chance(index, 2) - 0.5) * own,
            alpha: fading(own, 0.7),
        }
    });
    for index in 0..14 {
        let age = (gone * 1.5 + chance(index, 3)).fract();
        let angle = TAU * chance(index, 4) + 4.6 * age;
        let radius = 0.62 * (1.0 - age);
        let (sin, cos) = angle.sin_cos();
        let tail = 0.16 * (1.0 - age);
        left.lights.push(Light {
            at: (cos * radius, sin * radius),
            shape: LightShape::Streak((sin + 0.35 * cos) * tail, (0.35 * sin - cos) * tail),
            color: Some((226, 222, 240)),
            alpha: 0.65 * open * (PI * age).sin(),
        });
    }
}

/// It blows away, grain by grain, beginning where it was hit.
fn dust(left: &mut Remains, gone: f64, push: (f64, f64)) {
    left.dust = true;
    // The whole rest lies behind a line that runs along the longer way of the push.
    let passed = (gone / DUST_FRONT).min(1.0);
    let window = if push.0.abs() >= push.1.abs() {
        if push.0 >= 0.0 {
            [passed, 0.0, 1.0, 1.0]
        } else {
            [0.0, 0.0, 1.0 - passed, 1.0]
        }
    } else if push.1 >= 0.0 {
        [0.0, passed, 1.0, 1.0]
    } else {
        [0.0, 0.0, 1.0, 1.0 - passed]
    };
    if passed < 1.0 {
        left.parts.push(part(Cut::Window(window), Pose::REST));
    }
}

/// The part of the time in which the whole piece has come apart.
const DUST_FRONT: f64 = 0.45;

/// A grain of a piece that turns to dust: how far it has gone, what is left of its size, and its
/// opacity. `at` is its place in the picture, from 0 to 1. `None` while it is part of the piece,
/// and when it is gone.
pub fn grain(
    index: u32,
    at: (f64, f64),
    push: (f64, f64),
    gone: f64,
) -> Option<((f64, f64), f64, f64)> {
    let along = if push.0.abs() >= push.1.abs() {
        if push.0 >= 0.0 { at.0 } else { 1.0 - at.0 }
    } else if push.1 >= 0.0 {
        at.1
    } else {
        1.0 - at.1
    };
    // Some let go a little early, which hides the line.
    let born = (along * DUST_FRONT - 0.06 * chance(index, 1)).max(0.0);
    let age = (gone - born) / (0.34 + 0.21 * chance(index, 2));
    if !(0.0..1.0).contains(&age) {
        return None;
    }
    let length = push.0.hypot(push.1).max(1e-6);
    let (px, py) = (push.0 / length, push.1 / length);
    let speed = age.powf(1.5) * (0.35 + 0.85 * chance(index, 3));
    let wind = 0.10 * (age * 6.0 + 9.0 * at.1 + 5.0 * chance(index, 4)).sin() * age;
    let offset = (
        px * speed - py * wind,
        py * speed + px * wind - 0.34 * age * age * chance(index, 5),
    );
    Some((offset, 1.0 - 0.75 * age, 1.0 - age.powi(3)))
}

fn ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Pieces break along the lines of a bent grid, whose cells are cut in two.
const GRID: u32 = 4;
const FACETS: u32 = GRID * GRID * 2;

/// The corners of a splinter within the square of the piece, from 0 to 1. After the splinters of a
/// broken piece come the two halves of a cut one.
pub fn splinter(index: u32) -> Vec<(f64, f64)> {
    if let Some(half) = index.checked_sub(FACETS) {
        return HALVES[half as usize % 2].to_vec();
    }
    let corner = |col: u32, row: u32| {
        let bend = |at: u32, purpose: u32| {
            let own = if at == 0 || at == GRID {
                0.0
            } else {
                0.62 * (chance(row * (GRID + 1) + col, purpose) - 0.5)
            };
            (f64::from(at) + own) / f64::from(GRID)
        };
        (bend(col, 6), bend(row, 7))
    };
    let cell = index / 2;
    let (col, row) = (cell % GRID, cell / GRID);
    let square = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(x, y)| corner(col + x, row + y));
    // Neighbours are cut along different diagonals.
    let turn = (cell % 2) as usize;
    let half = 2 * (index % 2) as usize;
    [0, 1, 2]
        .map(|step| square[(turn + half + step) % 4])
        .to_vec()
}

/// The middle of a splinter, about which it turns.
pub fn middle(corners: &[(f64, f64)]) -> (f64, f64) {
    let count = corners.len().max(1) as f64;
    (
        corners.iter().map(|corner| corner.0).sum::<f64>() / count,
        corners.iter().map(|corner| corner.1).sum::<f64>() / count,
    )
}

/// Breaks the piece. `posed` gives each splinter its pose, from its number and its place relative
/// to the middle.
fn splinters(posed: impl Fn(u32, (f64, f64)) -> Pose) -> Vec<Part> {
    (0..FACETS)
        .map(|index| {
            let (x, y) = middle(&splinter(index));
            part(Cut::Splinter(index), posed(index, (x - 0.5, y - 0.5)))
        })
        .filter(|part| part.pose.alpha > 0.01)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_remains_of_a_captured_piece_in_the_end() {
        for style in CaptureAnimStyle::ALL {
            let at = |gone| remains(style, gone, (1.0, 0.0), 1.0);
            let whole = part(Cut::Whole, Pose::REST);
            assert_eq!(at(0.0).parts, [whole], "{style}");
            assert_eq!(at(1.0), Remains::default(), "{style}");
            let empty = at(0.4) == Remains::default();
            assert_eq!(empty, style == CaptureAnimStyle::Instant, "{style}");
            // Just before the end hardly anything is to be seen, so nothing vanishes suddenly.
            let end = at(0.985);
            let seen = end.parts.iter().map(|part| part.pose.alpha);
            let lights = end.lights.iter().chain(&end.smoke).map(|light| light.alpha);
            for alpha in seen.chain(lights) {
                assert!(alpha < 0.16, "{style}: {alpha}");
            }
        }
    }

    #[test]
    fn no_capture_draws_nonsense_or_too_much() {
        for style in CaptureAnimStyle::ALL {
            for step in 0..=200 {
                let gone = f64::from(step) / 200.0;
                for push in [(1.0, 0.0), (-3.0, 2.0), (0.0, -1.0), (0.0, 0.0)] {
                    let left = remains(style, gone, push, 1.15);
                    for part in &left.parts {
                        let Pose {
                            at,
                            scale,
                            turn,
                            alpha,
                        } = part.pose;
                        let all = [at.0, at.1, scale.0, scale.1, turn, alpha];
                        assert!(all.iter().all(|value| value.is_finite()), "{style}");
                        assert!((0.0..=1.0).contains(&alpha) && scale.0 > 0.0, "{style}");
                        assert!(at.0.hypot(at.1) < 3.5, "{style} {gone}: {at:?}");
                    }
                    let lights = left.lights.iter().chain(&left.smoke);
                    assert!(lights.clone().count() <= 90, "{style}");
                    for light in lights {
                        assert!((-1e-9..=1.0).contains(&light.alpha), "{style} {light:?}");
                        assert!(light.at.0.is_finite() && light.at.1.is_finite());
                    }
                }
            }
        }
    }

    #[test]
    fn the_splinters_cover_the_piece_once() {
        let area = |corners: &[(f64, f64)]| {
            let next = corners.iter().cycle().skip(1);
            let twice = corners.iter().zip(next);
            0.5 * twice.map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f64>()
        };
        let areas = (0..FACETS).map(|index| area(&splinter(index)));
        let areas = areas.collect::<Vec<_>>();
        assert!(areas.iter().all(|area| *area > 0.002), "{areas:?}");
        assert!((areas.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        let halves = [FACETS, FACETS + 1].map(|index| area(&splinter(index)));
        assert!((halves.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn what_is_hit_flies_the_way_it_was_hit() {
        for style in [CaptureAnimStyle::Shatter, CaptureAnimStyle::Knock] {
            let mean = |push| {
                let parts = remains(style, 0.4, push, 1.0).parts;
                parts.iter().map(|part| part.pose.at.0).sum::<f64>() / parts.len() as f64
            };
            assert!(mean((1.0, 0.0)) > 0.1, "{style}");
            assert!(mean((-1.0, 0.0)) < -0.1, "{style}");
        }
    }

    #[test]
    fn dust_leaves_from_the_side_that_was_hit() {
        let gone = |x| grain(3, (x, 0.5), (1.0, 0.0), 0.2).is_some();
        assert!(gone(0.1) && !gone(0.9));
        let gone = |x| grain(3, (x, 0.5), (-1.0, 0.0), 0.2).is_some();
        assert!(!gone(0.1) && gone(0.9));
        for index in 0..300 {
            assert!(
                grain(index, (1.0, 1.0), (1.0, 0.0), 1.0).is_none(),
                "{index}"
            );
        }
    }

    #[test]
    fn a_piece_is_shoved_only_to_where_there_is_board() {
        let anywhere = |_: (f64, f64)| true;
        let fire = CaptureAnimStyle::Fire;
        assert_eq!(shoved(fire, 0.0, (1.0, 0.0), anywhere), (0.0, 0.0));
        let ahead = shoved(fire, 1.0, (3.0, 0.0), anywhere);
        assert!((ahead.0 - 0.95).abs() < 1e-9 && ahead.1.abs() < 1e-9);
        // On the last file of the board it goes along the edge.
        let along = shoved(fire, 1.0, (3.0, 0.0), |way| way.0 < 0.1);
        assert!(along.0.abs() < 1e-9 && (along.1.abs() - 0.95).abs() < 1e-9);
        let knock = CaptureAnimStyle::Knock;
        assert_eq!(shoved(knock, 1.0, (1.0, 0.0), anywhere), (0.0, 0.0));
    }
}
