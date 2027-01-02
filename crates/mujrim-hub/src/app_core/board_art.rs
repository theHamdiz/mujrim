//! The materials of a board as one see-through picture over all of its squares. They are computed,
//! the same at every start, and know nothing of the colours of the board.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use super::board_look::Material;

/// Pixels of a picture: red, green, blue and alpha, already multiplied.
#[derive(Clone, Debug)]
pub struct Texture {
    pub wide: u32,
    pub high: u32,
    pub pixels: Arc<[u8]>,
    /// A number that no other picture has, by which the renderer knows it again.
    pub id: u64,
}

impl Texture {
    pub fn new(wide: u32, high: u32, pixels: Vec<u8>) -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        debug_assert_eq!(pixels.len(), (wide * high * 4) as usize);
        Self {
            wide,
            high,
            pixels: pixels.into(),
            id: LAST.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The picture in half the size, each pixel the mean of four.
    fn halved(&self) -> Self {
        let (wide, high) = (self.wide / 2, self.high / 2);
        let mut pixels = Vec::with_capacity((wide * high * 4) as usize);
        let at = |x: u32, y: u32, part: u32| {
            u32::from(self.pixels[((y * self.wide + x) * 4 + part) as usize])
        };
        for y in 0..high {
            for x in 0..wide {
                let (x, y) = (x * 2, y * 2);
                for part in 0..4 {
                    let sum = at(x, y, part)
                        + at(x + 1, y, part)
                        + at(x, y + 1, part)
                        + at(x + 1, y + 1, part);
                    pixels.push(((sum + 2) / 4) as u8);
                }
            }
        }
        Self::new(wide, high, pixels)
    }
}

/// A material in the sizes it is drawn in. Scaled down by more than half it would flicker.
#[derive(Debug)]
pub struct Art {
    pub material: Material,
    whole: Texture,
    half: Texture,
    small: Texture,
}

impl Art {
    /// The picture for a board whose side is `side` pixels.
    pub fn for_side(&self, side: f64) -> &Texture {
        [&self.small, &self.half]
            .into_iter()
            .find(|picture| side <= f64::from(picture.wide) * 1.25)
            .unwrap_or(&self.whole)
    }
}

/// The side of a board in its largest picture.
const SIDE: u32 = if cfg!(test) { 256 } else { 1024 };

/// The material of the board that is in use. Only one is kept, since each takes five megabytes.
static IN_USE: RwLock<Option<Arc<Art>>> = RwLock::new(None);
/// A small picture of each, for the boards among which one is chosen.
static SAMPLES: [OnceLock<Texture>; Material::ALL.len()] =
    [const { OnceLock::new() }; Material::ALL.len()];

/// What is known of a point of the board before its material is.
#[derive(Clone, Copy)]
struct Spot {
    /// In squares from the upper left corner of the board.
    x: f32,
    y: f32,
    /// Within the square, from 0 to 1.
    u: f32,
    v: f32,
    light: bool,
    /// A number that belongs to the square.
    seed: u32,
}

/// How dark (below 0) or bright (above 0) the material makes a point, from -1 to 1.
type Shade = fn(Spot) -> f32;

const fn shade(material: Material) -> Option<Shade> {
    Some(match material {
        Material::Plain | Material::Hatched | Material::Bevelled => return None,
        Material::Wood => wood,
        Material::Marble => marble,
        Material::Stone => stone,
        Material::Leather => leather,
        Material::Linen => linen,
        Material::Metal => metal,
        Material::Glass => glass,
    })
}

/// The ink of dark and of bright places. Wood is brown in its depth, the rest is neutral.
const fn inks(material: Material) -> ([f32; 3], [f32; 3]) {
    match material {
        Material::Wood => ([0.20, 0.10, 0.04], [1.00, 0.93, 0.78]),
        Material::Leather => ([0.10, 0.06, 0.04], [1.00, 0.96, 0.90]),
        _ => ([0.03, 0.04, 0.06], [1.00, 1.00, 1.00]),
    }
}

/// The picture of `material` for a board of this size, if it was made before.
pub fn made(material: Material, side: f64) -> Option<Texture> {
    shade(material)?;
    let in_use = IN_USE.read().ok()?;
    let art = in_use.as_ref().filter(|art| art.material == material);
    match art {
        Some(art) => Some(art.for_side(side).clone()),
        None => SAMPLES[material as usize].get().cloned(),
    }
}

/// The picture of the person that is seen through the squares.
static GROUND: RwLock<Option<Texture>> = RwLock::new(None);

pub fn set_ground(picture: Option<Texture>) {
    if let Ok(mut ground) = GROUND.write() {
        *ground = picture;
    }
}

pub fn ground() -> Option<Texture> {
    GROUND.read().ok()?.clone()
}

/// Whether `use_material` has something to do.
pub fn is_missing(material: Material) -> bool {
    let in_use = |art: &Option<Arc<Art>>| art.as_ref().is_some_and(|art| art.material == material);
    shade(material).is_some() && !IN_USE.read().is_ok_and(|art| in_use(&art))
}

/// Makes the picture of `material`, which takes a moment, and keeps it until another is used.
pub fn use_material(material: Material) -> Option<Arc<Art>> {
    if !is_missing(material) {
        return IN_USE
            .read()
            .ok()?
            .clone()
            .filter(|art| art.material == material);
    }
    let whole = painted(material, SIDE)?;
    let half = whole.halved();
    let small = half.halved();
    let art = Arc::new(Art {
        material,
        whole,
        half,
        small,
    });
    if let Ok(mut in_use) = IN_USE.write() {
        *in_use = Some(Arc::clone(&art));
    }
    Some(art)
}

/// Makes the small picture of every material. False if they were there already.
pub fn make_samples() -> bool {
    let mut new = false;
    for material in Material::ALL.iter().copied() {
        let place = &SAMPLES[material as usize];
        if place.get().is_none()
            && let Some(picture) = painted(material, SIDE / 2)
        {
            new |= place.set(picture.halved()).is_ok();
        }
    }
    new
}

fn painted(material: Material, side: u32) -> Option<Texture> {
    let shade = shade(material)?;
    let (dark, bright) = inks(material);
    let square = side / 8;
    let mut pixels = vec![0; (side * side * 4) as usize];
    let rows = pixels.chunks_exact_mut((side * 4) as usize);
    for (row, line) in rows.enumerate() {
        for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (row, column) = (row as u32, column as u32);
            let (rank, file) = (row / square, column / square);
            let inside = |at: u32| ((at % square) as f32 + 0.5) / square as f32;
            let spot = Spot {
                x: (column as f32 + 0.5) / square as f32,
                y: (row as f32 + 0.5) / square as f32,
                u: inside(column),
                v: inside(row),
                light: (rank + file).is_multiple_of(2),
                seed: hash(file, rank, 77),
            };
            // The light falls from the upper left on all of them.
            let fall = 0.05 - (spot.x + spot.y) * 0.00625;
            let value = (shade(spot) + fall).clamp(-0.9, 0.9);
            let (ink, alpha) = if value < 0.0 {
                (dark, -value)
            } else {
                (bright, value)
            };
            for (part, ink) in pixel.iter_mut().zip(ink) {
                *part = (ink * alpha * 255.0).round() as u8;
            }
            pixel[3] = (alpha * 255.0).round() as u8;
        }
    }
    Some(Texture::new(side, side, pixels))
}

// --- Noise ---------------------------------------------------------------------------------

/// A number that looks like chance and is the same for the same place.
pub(super) const fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let mut value = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA77))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE3D));
    value = (value ^ (value >> 15)).wrapping_mul(0x2C1B_3C6D);
    value = (value ^ (value >> 12)).wrapping_mul(0x297A_2D39);
    value ^ (value >> 15)
}

/// The same from 0 to 1.
pub(super) fn chance(x: i32, y: i32, seed: u32) -> f32 {
    (hash(x.cast_unsigned(), y.cast_unsigned(), seed) >> 8) as f32 / (1u32 << 24) as f32
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn between(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Soft hills from 0 to 1, about one to each whole number.
pub(super) fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (left, top) = (x.floor(), y.floor());
    let (u, v) = (smooth(x - left), smooth(y - top));
    let (left, top) = (left as i32, top as i32);
    let at = |x, y| chance(x, y, seed);
    between(
        between(at(left, top), at(left + 1, top), u),
        between(at(left, top + 1), at(left + 1, top + 1), u),
        v,
    )
}

/// Hills with smaller hills on them, from 0 to 1.
pub(super) fn hills(x: f32, y: f32, seed: u32, sizes: u32) -> f32 {
    let (mut sum, mut all, mut part, mut scale) = (0.0, 0.0, 1.0, 1.0);
    for size in 0..sizes {
        sum += noise(x * scale, y * scale, seed.wrapping_add(size * 131)) * part;
        all += part;
        part *= 0.5;
        scale *= 2.03;
    }
    sum / all
}

/// How far the nearest and the second nearest of scattered points are.
fn cells(x: f32, y: f32, seed: u32) -> (f32, f32) {
    let (column, row) = (x.floor() as i32, y.floor() as i32);
    let (mut first, mut second) = (f32::MAX, f32::MAX);
    for down in -1..=1 {
        for across in -1..=1 {
            let (at_x, at_y) = (column + across, row + down);
            let to_x = at_x as f32 + chance(at_x, at_y, seed) - x;
            let to_y = at_y as f32 + chance(at_x, at_y, seed ^ 0x55) - y;
            let far = to_x.hypot(to_y);
            if far < first {
                (first, second) = (far, first);
            } else if far < second {
                second = far;
            }
        }
    }
    (first, second)
}

/// How a surface of this height is lit at a point, from the upper left.
fn relief(height: impl Fn(f32, f32) -> f32, x: f32, y: f32, step: f32) -> f32 {
    height(x + step, y + step) - height(x - step, y - step)
}

// --- Materials -----------------------------------------------------------------------------

/// Boards cut from two woods, the dark ones set upright. Every square is a piece of its own.
fn wood(spot: Spot) -> f32 {
    let (along, across) = if spot.light {
        (spot.u, spot.v)
    } else {
        (spot.v, spot.u)
    };
    let apart = (spot.seed % 997) as f32;
    let (along, across) = (along + apart, across + apart * 0.37);
    // The rings of the tree, cut lengthwise, and the pores between them.
    let bend = hills(along * 0.9, across * 1.6, 11, 3) * 2.4;
    let ring = ((across * 6.5 + bend * 2.2) * std::f32::consts::TAU * 0.5).sin();
    let ring = ring.abs().powf(1.6) - 0.5;
    let pores = noise(along * 9.0, across * 118.0, 23);
    let pores = (pores - 0.62).max(0.0) * 1.1;
    let fibre = noise(along * 2.6, across * 46.0, 31) - 0.5;
    let tone = (chance(0, 0, spot.seed) - 0.5) * 0.13;
    let value = -ring * 0.15 - pores * 0.55 + fibre * 0.13 + tone;
    // The joint between two pieces.
    let edge = spot.u.min(spot.v).min(1.0 - spot.u).min(1.0 - spot.v);
    value - (1.0 - edge / 0.012).max(0.0) * 0.3
}

/// Polished slabs with veins. No vein goes on in the next square.
fn marble(spot: Spot) -> f32 {
    let (x, y) = (spot.u + (spot.seed % 613) as f32, spot.v + 3.7);
    let bend_x = hills(x * 1.7, y * 1.7, 41, 4) * 1.9;
    let bend_y = hills(x * 1.7 + 9.2, y * 1.7 + 4.1, 43, 4) * 1.9;
    let vein = |size: f32, seed| {
        let hill = hills(x * size + bend_x, y * size + bend_y, seed, 4);
        1.0 - ((hill - 0.5).abs() * 9.0).min(1.0)
    };
    let (broad, fine) = (vein(1.1, 47).powi(2), vein(2.3, 53).powi(5));
    let cloud = hills(x * 1.2 + bend_y, y * 1.2, 59, 3) - 0.5;
    let veins = broad * 0.13 + fine * 0.34;
    if spot.light {
        cloud * 0.20 - veins
    } else {
        cloud * 0.22 + veins * 0.85
    }
}

fn stone(spot: Spot) -> f32 {
    let (x, y) = (spot.x + (spot.seed % 211) as f32, spot.y);
    let height = |x: f32, y: f32| hills(x * 7.0, y * 7.0, 61, 5);
    let lit = relief(height, x, y, 0.012) * 1.7;
    let grit = noise(x * 62.0, y * 62.0, 67) - 0.5;
    lit + grit * 0.12 + (hills(x * 1.4, y * 1.4, 71, 2) - 0.5) * 0.16
}

fn leather(spot: Spot) -> f32 {
    let height = |x: f32, y: f32| {
        let bend = noise(x * 5.0, y * 5.0, 73) * 0.6;
        let (first, second) = cells(x * 15.0 + bend, y * 15.0 - bend, 79);
        ((second - first) * 2.6).min(1.0)
    };
    let fold = (1.0 - height(spot.x, spot.y)).powi(2);
    relief(height, spot.x, spot.y, 0.008) * 0.20 - fold * 0.24
        + (hills(spot.x * 1.3, spot.y * 1.3, 83, 3) - 0.5) * 0.2
}

/// Woven cloth, each thread over one and under the next.
fn linen(spot: Spot) -> f32 {
    const THREADS: f32 = 21.0;
    let (x, y) = (spot.x * THREADS, spot.y * THREADS);
    let over = ((x.floor() + y.floor()) as i32).rem_euclid(2) == 0;
    let (across, along, seed) = if over {
        (y.fract(), x, y.floor())
    } else {
        (x.fract(), y, x.floor())
    };
    let round = (across * std::f32::consts::PI).sin();
    let thick = noise(along * 0.35, seed * 7.3, 89) - 0.5;
    (round - 0.62) * 0.30 + thick * 0.20
}

/// Brushed plates, the dark ones turned.
fn metal(spot: Spot) -> f32 {
    let (along, across) = if spot.light {
        (spot.x, spot.y)
    } else {
        (spot.y + 31.0, spot.x)
    };
    let brush = noise(along * 1.6, across * 128.0, 97) - 0.5;
    let coarse = noise(along * 0.9, across * 37.0, 101) - 0.5;
    let sheen = ((spot.u + spot.v - 0.8) * 2.2).powi(2);
    brush * 0.17 + coarse * 0.10 + (0.17 - sheen * 0.16).max(-0.14)
}

/// Panes with a bright edge and the light of a window in them.
fn glass(spot: Spot) -> f32 {
    let edge = spot.u.min(spot.v).min(1.0 - spot.u).min(1.0 - spot.v);
    let rim = (1.0 - edge / 0.03).max(0.0);
    let upper = spot.u + spot.v < 1.0;
    let light = smooth((1.0 - (spot.u + spot.v) * 0.85).clamp(0.0, 1.0)) * 0.26;
    let window = smooth(((0.96 - spot.u - spot.v) * 16.0).clamp(0.0, 1.0)) * 0.06;
    light + window + if upper { rim * 0.34 } else { rim * -0.28 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_material_leaves_the_colours_of_the_board_clear() {
        for material in Material::ALL.iter().copied() {
            let Some(Texture {
                wide, high, pixels, ..
            }) = painted(material, 128)
            else {
                assert!(use_material(material).is_none() && !is_missing(material));
                continue;
            };
            assert_eq!((wide, high, pixels.len()), (128, 128, 128 * 128 * 4));
            // Multiplied pixels are never brighter than they are dense.
            let mut all = pixels.as_chunks::<4>().0.iter();
            assert!(all.all(|pixel| pixel[..3].iter().all(|part| *part <= pixel[3])));
            let dense: f64 = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| f64::from(pixel[3]))
                .sum();
            let mean = dense / (128.0 * 128.0 * 255.0);
            assert!((0.01..0.25).contains(&mean), "{material}: {mean}");
        }
    }

    #[test]
    fn squares_of_one_colour_differ() {
        for material in [Material::Wood, Material::Marble, Material::Stone] {
            let picture = painted(material, 128).expect("a picture");
            let square = |file: u32, rank: u32| {
                (0..16 * 16)
                    .map(|at| {
                        let (x, y) = (file * 16 + at % 16, rank * 16 + at / 16);
                        picture.pixels[((y * 128 + x) * 4 + 3) as usize]
                    })
                    .collect::<Vec<_>>()
            };
            assert_ne!(square(0, 0), square(2, 0), "{material}");
            assert_ne!(square(0, 0), square(1, 1), "{material}");
        }
    }

    #[test]
    fn a_small_board_takes_a_small_picture() {
        make_samples();
        assert!(!make_samples());
        let art = use_material(Material::Linen).expect("a picture");
        let side = f64::from(SIDE);
        for (board, picture) in [(side, SIDE), (side * 0.6, SIDE / 2), (40.0, SIDE / 4)] {
            assert_eq!(art.for_side(board).wide, picture);
        }
        // Every picture is known by a number of its own.
        assert_ne!(art.whole.id, art.half.id);
        assert!(made(Material::Plain, side).is_none() && !is_missing(Material::Plain));
        assert!(made(Material::Glass, side).is_some());
    }

    #[test]
    fn chance_is_the_same_at_every_start() {
        assert_eq!(hash(3, 4, 5), hash(3, 4, 5));
        let all: Vec<_> = (0..1000).map(|at| chance(at, -at, 9)).collect();
        let mean = all.iter().sum::<f32>() / 1000.0;
        assert!((0.45..0.55).contains(&mean), "{mean}");
        assert!(all.iter().all(|value| (0.0..1.0).contains(value)));
    }
}
