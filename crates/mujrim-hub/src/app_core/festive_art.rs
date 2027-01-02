//! The scenes of holidays. Each is a colour for a point, `x` from 0 to 1.6 and `y` from 0 at the
//! top to 1, in the colours of the theme.

use super::board_art::{chance, hills};
use super::palette::Rgba;

/// The colours that a scene is made of.
#[derive(Clone, Copy)]
pub struct Paints {
    pub page: Rgba,
    pub accent: Rgba,
    /// White on a dark page, black on a light one.
    pub ink: Rgba,
}

impl Paints {
    /// On a light page a light in the sky has to be a tint.
    fn is_light(&self) -> bool {
        self.ink.r < 0.5
    }

    fn sky(&self, y: f32) -> Rgba {
        self.page.mix(self.accent, 0.03 + 0.15 * y * y)
    }

    fn shade(&self, part: f32) -> Rgba {
        if self.is_light() {
            self.page
                .mix(self.accent, 0.20 * part)
                .mix(self.ink, 0.13 * part)
        } else {
            self.page.mix(Rgba::rgb(0.0, 0.0, 0.0), 0.62 * part)
        }
    }

    fn stars(&self, x: f32, y: f32, most: f32) -> f32 {
        const CELLS: f32 = 34.0;
        let (column, row) = ((x * CELLS).floor() as i32, (y * CELLS).floor() as i32);
        if chance(column, row, 307) < 0.72 {
            return 0.0;
        }
        let at = |seed| 0.15 + 0.7 * chance(column, row, seed);
        let far = (x * CELLS - column as f32 - at(311)).hypot(y * CELLS - row as f32 - at(313));
        let far = far / CELLS * 800.0;
        let bright = chance(column, row, 317).powi(3);
        let strength = if self.is_light() { 0.35 } else { 1.0 };
        (1.35 - far).clamp(0.0, 1.0) * (0.22 + bright) * most * strength
    }
}

/// 1 inside, 0 outside, over about two points at the edge. `far` is below 0 inside.
fn inside(far: f32) -> f32 {
    (0.5 - far * 420.0).clamp(0.0, 1.0)
}

fn near(far: f32, size: f32) -> f32 {
    (-(far * far) / (size * size)).exp()
}

/// Rockets that burst over hills.
pub fn fireworks(x: f32, y: f32, paints: Paints) -> Rgba {
    const BURSTS: [(f32, f32, f32, u32); 6] = [
        (1.18, 0.27, 0.25, 26),
        (0.34, 0.33, 0.20, 22),
        (0.74, 0.17, 0.13, 18),
        (1.47, 0.52, 0.12, 16),
        (0.10, 0.62, 0.10, 14),
        (0.83, 0.52, 0.09, 14),
    ];
    let mut color = paints.sky(y);
    color = color.mix(paints.ink, paints.stars(x, y, 0.5));
    for (number, (at_x, at_y, reach, rays)) in BURSTS.into_iter().enumerate() {
        let (dx, dy) = (x - at_x, y - at_y);
        // Sparks fall a little on their way out.
        let dy = dy - dx.hypot(dy).powi(2) * 0.6;
        let far = dx.hypot(dy);
        let tint = match number % 3 {
            0 => paints.accent,
            1 if paints.is_light() => paints.accent.mix(paints.ink, 0.25),
            1 => paints.ink.mix(paints.accent, 0.45),
            _ => paints.accent.mix(Rgba::rgb(0.91, 0.42, 0.38), 0.55),
        };
        color = color.mix(tint, near(far, reach * 0.75) * 0.15);
        if far > reach * 1.25 {
            continue;
        }
        for (ring, share) in [(0, 1.0f32), (1, 0.58)] {
            let count = rays as f32;
            let turn = (dy.atan2(dx) / std::f32::consts::TAU + 0.5) * count + ring as f32 * 0.5;
            let ray = turn.floor();
            let own = chance(ray as i32, ring, 331 + number as u32);
            let end = reach * share * (0.82 + 0.3 * own);
            let along = far / end;
            if !(0.12..=1.04).contains(&along) {
                continue;
            }
            let aside = (turn - ray - 0.5).abs() / count * std::f32::consts::TAU * far;
            // The trail grows brighter towards its spark.
            let trail = (1.0 - aside * 620.0).clamp(0.0, 1.0) * along.powi(2) * 0.75;
            let spark = near((far - end).hypot(aside), 0.0042);
            color = color.mix(tint, (trail * inside(far - end) + spark).min(1.0) * 0.9);
        }
    }
    let top = 0.86 + (hills(x * 1.8, 0.5, 337, 3) - 0.5) * 0.16;
    color.mix(paints.shade(1.0), inside(top - y))
}

/// A mosque and the town around it. Returns how far `y` is above the roofs, below 0 in them.
fn skyline(x: f32, y: f32) -> f32 {
    // The middle, half of the width, the height of the walls, and the height of the dome.
    const DOMES: [(f32, f32, f32, f32); 7] = [
        (0.22, 0.055, 0.07, 0.055),
        (0.50, 0.040, 0.06, 0.040),
        (0.98, 0.115, 0.12, 0.130),
        (0.82, 0.050, 0.10, 0.050),
        (1.14, 0.050, 0.10, 0.050),
        (1.40, 0.060, 0.07, 0.060),
        (0.03, 0.050, 0.05, 0.045),
    ];
    const MINARETS: [(f32, f32); 5] = [
        (0.70, 0.36),
        (1.26, 0.36),
        (0.34, 0.25),
        (1.51, 0.24),
        (0.11, 0.20),
    ];
    let ground = 0.90;
    let town = {
        let house = (x * 19.0).floor() as i32;
        0.018 + 0.045 * chance(house, 3, 347)
    };
    let mut top = ground - town;
    for (middle, half, walls, dome) in DOMES {
        let aside = (x - middle).abs() / half;
        if aside < 1.12 {
            top = top.min(ground - walls);
        }
        if aside < 1.0 {
            // Round below and drawn up to a point.
            let round = (1.0 - aside * aside).sqrt() * 0.84 + (1.0 - aside).powi(3) * 0.30;
            top = top.min(ground - walls - dome * round);
        }
        if (x - middle).abs() < 0.0016 {
            top = top.min(ground - walls - dome * 1.42);
        }
    }
    for (middle, height) in MINARETS {
        let aside = (x - middle).abs();
        let wide = height * 0.030;
        let cap = height * 0.20;
        if aside < wide {
            top = top.min(ground - height + cap * (aside / wide));
        }
        let gallery = (y - (ground - height * 0.70)).abs() < height * 0.014;
        if gallery && aside < wide * 1.9 {
            return -1.0;
        }
    }
    top - y
}

/// The moon of the first evening of a month.
fn crescent(x: f32, y: f32, (at_x, at_y): (f32, f32), size: f32) -> f32 {
    let moon = (x - at_x).hypot(y - at_y) - size;
    let shadow = (x - at_x - size * 0.38).hypot(y - at_y + size * 0.20) - size * 0.86;
    inside(moon) * (1.0 - inside(shadow))
}

/// A lantern on a cord: how much of it is there, and how much light is around it.
fn lantern(x: f32, y: f32, (at_x, cord): (f32, f32), size: f32) -> (f32, f32, f32) {
    let (dx, dy) = ((x - at_x).abs() / size, (y - cord) / size);
    let line = if dy < 0.0 {
        inside((x - at_x).abs() - 0.0009)
    } else {
        0.0
    };
    // Half of its width at each height: a ring, a cap, the glass and a foot.
    let half = match dy {
        d if !(0.0..2.5).contains(&d) => -1.0,
        d if d < 0.55 => 0.08 + 0.62 * (d / 0.55).powf(1.6),
        d if d < 0.66 => 0.76,
        d if d < 1.95 => {
            let part = (d - 0.66) / 1.29;
            0.60 + 0.16 * (std::f32::consts::PI * part).sin() - 0.16 * part
        }
        d if d < 2.06 => 0.60,
        d => 0.46 * (1.0 - (d - 2.06) / 0.44),
    };
    let body = inside((dx - half) * size);
    let glass = if (0.72..1.90).contains(&dy) {
        let bars = (dx * 3.2 - 1.0).abs().min(dx * 3.2);
        inside((dx - half + 0.09) * size) * (bars * 14.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let glow = near((x - at_x).hypot(y - cord - size * 1.3), size * 3.1);
    (body.max(line), glass, glow)
}

/// Lanterns over the roofs of a town.
pub fn lanterns(x: f32, y: f32, paints: Paints) -> Rgba {
    const HUNG: [(f32, f32, f32); 7] = [
        (0.13, 0.20, 0.052),
        (0.36, 0.08, 0.036),
        (0.57, 0.27, 0.042),
        (0.80, 0.06, 0.030),
        (1.08, 0.21, 0.046),
        (1.29, 0.09, 0.036),
        (1.47, 0.30, 0.056),
    ];
    let mut color = paints.sky(y);
    color = color.mix(paints.ink, paints.stars(x, y, 0.55) * (1.0 - y));
    color = color.mix(paints.shade(0.9), inside(skyline(x, y)));
    for (at_x, cord, size) in HUNG {
        let (body, glass, glow) = lantern(x, y, (at_x, cord), size);
        color = color.mix(paints.accent, glow * 0.34);
        let metal = paints.shade(0.6).mix(paints.accent, 0.50);
        color = color.mix(metal, body);
        let flame = near(
            (x - at_x).hypot((y - cord - size * 1.35) * 0.8),
            size * 0.62,
        );
        let light = paints.accent.mix(Rgba::rgb(1.0, 0.95, 0.82), flame * 0.6);
        color = color.mix(light, glass * (0.45 + 0.5 * flame));
    }
    color
}

/// A new moon over a mosque.
pub fn crescent_night(x: f32, y: f32, paints: Paints) -> Rgba {
    const MOON: (f32, f32) = (1.20, 0.27);
    let glow = near((x - MOON.0).hypot(y - MOON.1), 0.34);
    let mut color = paints.sky(y).mix(paints.accent, glow * 0.24);
    color = color.mix(paints.ink, paints.stars(x, y, 0.9) * (1.0 - glow));
    let moon = paints.accent.mix(Rgba::rgb(1.0, 0.97, 0.86), 0.45);
    color = color.mix(moon, crescent(x, y, MOON, 0.105) * 0.95);
    color.mix(paints.shade(1.0), inside(skyline(x, y)))
}

/// Tents between dunes under a moon that is nearly full.
pub fn pilgrims(x: f32, y: f32, paints: Paints) -> Rgba {
    const MOON: (f32, f32) = (0.36, 0.24);
    let far = (x - MOON.0).hypot(y - MOON.1);
    let mut color = paints.sky(y).mix(paints.accent, near(far, 0.36) * 0.26);
    color = color.mix(paints.ink, paints.stars(x, y, 0.8) * (1.0 - near(far, 0.3)));
    let moon = paints.accent.mix(Rgba::rgb(1.0, 0.97, 0.90), 0.55);
    // The ninth and the tenth evening of a month: a little of the left side is still dark.
    let rim = (0.062f32.powi(2) - (y - MOON.1).powi(2)).max(0.0).sqrt();
    let waxing = inside(far - 0.062) * inside(MOON.0 - x - rim * 0.55);
    color = color.mix(moon, waxing * 0.9);
    for ridge in 0..3u32 {
        let depth = ridge as f32 / 2.0;
        let bend = hills(
            x * (1.0 + depth * 0.5) + ridge as f32 * 5.1,
            0.5,
            353 + ridge,
            2,
        );
        let base = 0.62 + depth * 0.21;
        let top = base + (bend - 0.5) * 0.17;
        let sand = paints
            .shade(0.45 + 0.5 * depth)
            .mix(paints.accent, 0.20 - 0.10 * depth);
        // The tents stand on the ridge, so they are drawn before the sand in front of them.
        let cells = 6.5 - 1.5 * depth;
        let place = x * cells + ridge as f32 * 0.37;
        let number = place.floor();
        if chance(number as i32, ridge as i32, 367) > 0.38 {
            let middle = (number + 0.5 - ridge as f32 * 0.37) / cells;
            let bend = hills(
                middle * (1.0 + depth * 0.5) + ridge as f32 * 5.1,
                0.5,
                353 + ridge,
                2,
            );
            let foot = base + (bend - 0.5) * 0.17 + 0.018;
            let (half, high) = (0.046 + 0.022 * depth, 0.055 + 0.026 * depth);
            let aside = (x - middle).abs() / half;
            let roof = foot - high * (1.0 - aside).max(0.0).powf(0.82);
            if aside < 1.0 && y < foot + 0.03 {
                let cloth = sand.mix(moon, if x < middle { 0.30 } else { 0.14 });
                let door = inside((aside - 0.22 * ((y - roof) / high)) * half) * 0.75;
                let cloth = cloth.mix(paints.accent, door * inside(foot - high * 0.72 - y));
                color = color.mix(cloth, inside(roof - y));
            }
        }
        color = color.mix(sand, inside(top - y));
    }
    color
}

/// The sea at night, with nothing on it.
pub fn still_water(x: f32, y: f32, paints: Paints) -> Rgba {
    const MOON: (f32, f32) = (0.98, 0.25);
    const SHORE: f32 = 0.56;
    let white = if paints.is_light() { 0.82 } else { 0.35 };
    let moon = paints.accent.mix(Rgba::rgb(1.0, 1.0, 1.0), white);
    if y < SHORE {
        let far = (x - MOON.0).hypot(y - MOON.1);
        let haze = near(SHORE - y, 0.16) * 0.12;
        return paints
            .sky(y)
            .mix(paints.accent, near(far, 0.30) * 0.22 + haze)
            .mix(
                paints.ink,
                paints.stars(x, y, 0.55) * (1.0 - near(far, 0.3)),
            )
            .mix(moon, inside(far - 0.050) * 0.85);
    }
    let down = (y - SHORE) / (1.0 - SHORE);
    let water = paints.shade(0.30 + 0.45 * down).mix(paints.accent, 0.07);
    // Waves are long and flat far away, and closer together near the shore.
    let wave = hills(x * (5.0 - 2.0 * down), 17.0 / (down + 0.14), 373, 2);
    let path = near(x - MOON.0, 0.05 + 0.20 * down);
    let glint = ((wave - 0.52) * 9.0).clamp(0.0, 1.0);
    water
        .mix(moon, path * glint * 0.62)
        .mix(paints.ink, (wave - 0.5).max(0.0) * 0.12)
}
