//! The picture behind the app and the one behind the board: our own scenes, or a picture of the
//! person. Pictures are kept small and are made ready away from the window.

use std::fmt::{Display, Formatter};
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageReader, RgbImage};

use super::board_art::{Texture, chance, hills, noise};
use super::board_look::Ground;
use super::festive_art::{self, Paints};
use super::palette::{READABLE, Rgba, Theme};
use super::portrait;
use super::settings::AppSettings;
use super::storage;

/// What is behind the pages of the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Scene {
    #[default]
    None,
    Dunes,
    Contours,
    Stars,
    Linen,
    Fireworks,
    Lanterns,
    Crescent,
    Pilgrims,
    StillWater,
    Own,
}

impl Scene {
    pub const ALL: [Self; 11] = [
        Self::None,
        Self::Dunes,
        Self::Contours,
        Self::Stars,
        Self::Linen,
        Self::Fireworks,
        Self::Lanterns,
        Self::Crescent,
        Self::Pilgrims,
        Self::StillWater,
        Self::Own,
    ];
}

impl Display for Scene {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Dunes => "Dunes",
            Self::Contours => "Contours",
            Self::Stars => "Stars",
            Self::Linen => "Linen",
            Self::Fireworks => "Fireworks",
            Self::Lanterns => "Lanterns",
            Self::Crescent => "Crescent",
            Self::Pilgrims => "Pilgrims",
            Self::StillWater => "Still water",
            Self::Own => "Your picture",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Blur {
    #[default]
    None,
    Soft,
    Strong,
}

impl Blur {
    pub const ALL: [Self; 3] = [Self::None, Self::Soft, Self::Strong];

    const fn sigma(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Soft => 5.0,
            Self::Strong => 18.0,
        }
    }
}

impl Display for Blur {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Soft => "Soft",
            Self::Strong => "Strong",
        })
    }
}

/// The least and the greatest strength of a picture behind the app, in percent.
pub const STRENGTH: (i32, i32) = (10, 100);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Backdrop {
    pub scene: Scene,
    /// How much of it is seen, in percent.
    pub strength: i32,
    pub blur: Blur,
    /// Goes up with each new picture of the person, so that the app sees the change.
    pub edition: u32,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self {
            scene: Scene::None,
            strength: 60,
            blur: Blur::None,
            edition: 0,
        }
    }
}

/// Where a picture of the person goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    App,
    Board,
}

impl Place {
    /// Has the settings show the picture that was just kept.
    pub const fn show(self, settings: &mut AppSettings) {
        match self {
            Self::App => {
                settings.backdrop.scene = Scene::Own;
                settings.backdrop.edition = settings.backdrop.edition.wrapping_add(1);
            }
            Self::Board => {
                settings.board.ground = Ground::Own;
                settings.board.ground_edition = settings.board.ground_edition.wrapping_add(1);
            }
        }
    }

    /// The app keeps a small copy, so the picture may be moved or deleted.
    pub fn file(self) -> PathBuf {
        storage::data_dir().join("pictures").join(match self {
            Self::App => "app.png",
            Self::Board => "board.png",
        })
    }

    /// The size its copy has at most. Larger ones cost memory and show no more behind a page.
    const fn most(self) -> (u32, u32) {
        match self {
            Self::App => (1280, 800),
            Self::Board => (768, 768),
        }
    }
}

/// Reads the picture at `path` and keeps a small copy of it for `place`.
pub fn keep(path: &Path, place: Place) -> Result<(), String> {
    let fail = |error: &dyn Display| format!("{} cannot be used: {error}", path.display());
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|error| fail(&error))?;
    let picture = portrait::decoded(reader).map_err(|error| fail(&error))?;
    let (wide, high) = place.most();
    // It covers its place, and what is beyond that is never seen.
    let (wide, high) = match place {
        Place::App => covering((picture.width(), picture.height()), (wide, high)),
        Place::Board => (wide.min(picture.width()), high.min(picture.height())),
    };
    let small = match place {
        Place::App => picture.resize_exact(wide, high, image::imageops::FilterType::Triangle),
        Place::Board => {
            let side = wide.min(high);
            picture.resize_to_fill(side, side, image::imageops::FilterType::Triangle)
        }
    };
    let file = place.file();
    let folder = file.parent().ok_or("there is no folder for pictures")?;
    std::fs::create_dir_all(folder).map_err(|error| fail(&error))?;
    let part = file.with_extension("part");
    small
        .into_rgb8()
        .save_with_format(&part, image::ImageFormat::Png)
        .map_err(|error| fail(&error))?;
    std::fs::rename(&part, &file).map_err(|error| fail(&error))
}

/// The least size with the shape of `own` that covers `place`, but never a larger one than `own`.
fn covering(own: (u32, u32), place: (u32, u32)) -> (u32, u32) {
    let share = |own: u32, place: u32| f64::from(place) / f64::from(own.max(1));
    let scale = share(own.0, place.0).max(share(own.1, place.1)).min(1.0);
    // A long strip would still be too much for the memory of a picture.
    let scale = scale.min(2048.0 / f64::from(own.0.max(own.1).max(1)));
    let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (scaled(own.0), scaled(own.1))
}

fn kept(place: Place) -> Result<RgbImage, String> {
    let file = place.file();
    image::open(&file)
        .map(DynamicImage::into_rgb8)
        .map_err(|error| format!("The picture cannot be read: {error}"))
}

/// The picture behind the board, as it is.
pub fn board_ground() -> Result<Texture, String> {
    let picture = kept(Place::Board)?;
    let (wide, high) = picture.dimensions();
    let pixels = picture
        .pixels()
        .flat_map(|image::Rgb([r, g, b])| [*r, *g, *b, 255]);
    Ok(Texture::new(wide, high, pixels.collect()))
}

/// The picture behind the app in the colours of its theme. Nothing in it is so bright, or so dark
/// in a light theme, that text on it could not be read.
pub fn prepare(backdrop: Backdrop, theme: Theme) -> Result<Option<Texture>, String> {
    let pal = Theme {
        over_picture: true,
        ..theme
    }
    .gui_palette();
    let picture = match backdrop.scene {
        Scene::None => return Ok(None),
        Scene::Own => kept(Place::App)?,
        scene => painted(scene, pal.bg, pal.accent),
    };
    let picture = match backdrop.blur.sigma() {
        sigma if sigma > 0.0 => image::imageops::fast_blur(&picture, sigma),
        _ => picture,
    };
    let strength = backdrop.strength.clamp(STRENGTH.0, STRENGTH.1) as f32 / 100.0;
    let tone = Tone::new(pal.bg, pal.text_secondary, strength);
    let (wide, high) = picture.dimensions();
    let pixels = picture
        .pixels()
        .flat_map(|image::Rgb(pixel)| tone.of(*pixel));
    Ok(Some(Texture::new(wide, high, pixels.collect())))
}

/// Brings the colours of a picture into the range that text leaves free.
struct Tone {
    page: [f32; 3],
    strength: f32,
    /// The light of each of the 256 steps of a colour.
    linear: [f32; 256],
    /// The step for each of 4096 amounts of light.
    steps: Vec<u8>,
    /// How much light a point may have, or has to have on a light page.
    limit: f32,
    light: bool,
}

const WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

fn to_light(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn to_step(light: f32) -> f32 {
    if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055f32.mul_add(light.powf(1.0 / 2.4), -0.055)
    }
}

impl Tone {
    fn new(page: Rgba, text: Rgba, strength: f32) -> Self {
        let parts = |color: Rgba| [color.r, color.g, color.b].map(to_light);
        let amount = |light: [f32; 3]| light.iter().zip(WEIGHTS).map(|(a, b)| a * b).sum::<f32>();
        let (page, text) = (parts(page), amount(parts(text)));
        let light = amount(page) > text;
        // A little more than is asked for, since colours are rounded in the end.
        let wanted = READABLE * 1.03;
        let limit = if light {
            (text + 0.05).mul_add(wanted, -0.05)
        } else {
            (text + 0.05) / wanted - 0.05
        };
        Self {
            page,
            strength,
            linear: std::array::from_fn(|step| to_light(step as f32 / 255.0)),
            steps: (0..4096)
                .map(|at| (to_step(at as f32 / 4095.0) * 255.0).round() as u8)
                .collect(),
            limit: limit.clamp(0.0, 1.0),
            light,
        }
    }

    fn of(&self, pixel: [u8; 3]) -> [u8; 4] {
        let mut light: [f32; 3] = std::array::from_fn(|part| {
            let own = self.linear[usize::from(pixel[part])];
            self.page[part] + (own - self.page[part]) * self.strength
        });
        let amount: f32 = light.iter().zip(WEIGHTS).map(|(a, b)| a * b).sum();
        if self.light {
            let wanted = 1.0 - eased(1.0 - amount, 1.0 - self.limit);
            let share = ((wanted - amount) / (1.0 - amount).max(1e-4)).clamp(0.0, 1.0);
            light = light.map(|part| part + (1.0 - part) * share);
        } else {
            let share = eased(amount, self.limit) / amount.max(1e-4);
            light = light.map(|part| part * share.min(1.0));
        }
        let [r, g, b] = light.map(|part| self.steps[(part.clamp(0.0, 1.0) * 4095.0) as usize]);
        [r, g, b, 255]
    }
}

/// `value` as it is while it is small, and never more than `limit` however large it is.
fn eased(value: f32, limit: f32) -> f32 {
    let free = limit * 0.35;
    if value <= free {
        return value;
    }
    let rest = limit - free;
    rest.mul_add(1.0 - (-(value - free) / rest).exp(), free)
}

// --- Scenes --------------------------------------------------------------------------------

const SIZE: (u32, u32) = if cfg!(test) { (160, 100) } else { (1280, 800) };

fn painted(scene: Scene, page: Rgba, accent: Rgba) -> RgbImage {
    let (wide, high) = SIZE;
    let light = page.contrast(Rgba::rgb(0.0, 0.0, 0.0)) > 8.0;
    let ink = if light {
        Rgba::rgb(0.0, 0.0, 0.0)
    } else {
        Rgba::rgb(1.0, 1.0, 1.0)
    };
    let paints = Paints { page, accent, ink };
    RgbImage::from_fn(wide, high, |x, y| {
        // Both from 0, and 1.6 wide.
        let (x, y) = (
            (x as f32 + 0.5) / high as f32,
            (y as f32 + 0.5) / high as f32,
        );
        let color = match scene {
            Scene::None | Scene::Own => page,
            Scene::Dunes => dunes(x, y, page, accent, ink),
            Scene::Contours => contours(x, y, page, accent, ink),
            Scene::Stars => stars(x, y, page, accent, ink),
            Scene::Linen => linen(x, y, page, ink),
            Scene::Fireworks => festive_art::fireworks(x, y, paints),
            Scene::Lanterns => festive_art::lanterns(x, y, paints),
            Scene::Crescent => festive_art::crescent_night(x, y, paints),
            Scene::Pilgrims => festive_art::pilgrims(x, y, paints),
            Scene::StillWater => festive_art::still_water(x, y, paints),
        };
        let [r, g, b, _] = color.to_u8();
        image::Rgb([r, g, b])
    })
}

/// Ridges behind ridges, the far ones pale in the last light.
fn dunes(x: f32, y: f32, page: Rgba, accent: Rgba, ink: Rgba) -> Rgba {
    let glow = (1.0 - (x - 1.12).hypot((y - 0.34) * 1.4) * 1.1).max(0.0);
    let sky = page.mix(accent, 0.07 + glow * glow * 0.34);
    let mut color = sky;
    for ridge in 0..5u32 {
        let near = ridge as f32 / 4.0;
        let bend = hills(
            x * (1.1 + near * 0.7) + ridge as f32 * 7.3,
            0.5,
            211 + ridge,
            3,
        );
        let top = 0.34 + near * 0.46 + (bend - 0.5) * (0.24 + near * 0.16);
        // The crest is a soft line over about two pixels.
        let covered = ((y - top) * 320.0).clamp(0.0, 1.0);
        if covered > 0.0 {
            let deep = (y - top).min(0.3);
            let sand = page
                .mix(accent, 0.20 * (1.0 - near))
                .mix(ink, 0.16 * (1.0 - near) * (1.0 - deep * 3.0).max(0.0));
            let crest = (1.0 - (y - top) * 90.0).clamp(0.0, 1.0) * 0.16;
            color = color.mix(sand.mix(accent, crest), covered);
        }
    }
    color
}

/// The lines of a map.
fn contours(x: f32, y: f32, page: Rgba, accent: Rgba, ink: Rgba) -> Rgba {
    let height = |x: f32, y: f32| hills(x * 1.7 + 3.0, y * 1.7 + 8.0, 223, 3) * 17.0;
    let here = height(x, y);
    let step = 0.0015;
    let slope = (height(x + step, y) - here)
        .hypot(height(x, y + step) - here)
        .max(1e-5)
        / step;
    let level = here.round();
    let far = (here - level).abs() / slope * 800.0;
    let index = (level as i32).rem_euclid(5) == 0;
    let line = (1.0 - (far - if index { 0.9 } else { 0.4 })).clamp(0.0, 1.0);
    let ground = page.mix(ink, 0.03 * (here / 17.0));
    if index {
        ground.mix(accent, line * 0.42)
    } else {
        ground.mix(ink, line * 0.15)
    }
}

fn stars(x: f32, y: f32, page: Rgba, accent: Rgba, ink: Rgba) -> Rgba {
    // The band of the Milky Way goes from one corner to the other.
    let across = (x * 0.62 - y + 0.06) * 0.85;
    let band = (-across * across * 20.0).exp();
    let cloud = hills(x * 3.1, y * 3.1, 227, 5);
    let dust = hills(x * 5.0 + 9.0, y * 5.0, 229, 4);
    let mut color = page
        .mix(accent, band * cloud * 0.26)
        .mix(ink, band * (cloud - dust * 0.55).max(0.0) * 0.34);
    // Dark stars on a light page would look like dirt.
    let strength = if ink.r < 0.5 { 0.3 } else { 1.0 };
    for (cells, seed, most) in [(46.0, 233, 0.55), (21.0, 239, 1.0)] {
        let (column, row) = ((x * cells).floor() as i32, (y * cells).floor() as i32);
        let there = chance(column, row, seed);
        if there > 0.62 - band * 0.35 {
            let at_x = column as f32 + 0.15 + 0.7 * chance(column, row, seed + 1);
            let at_y = row as f32 + 0.15 + 0.7 * chance(column, row, seed + 2);
            let far = (x * cells - at_x).hypot(y * cells - at_y) / cells * 800.0;
            let bright = chance(column, row, seed + 3).powi(4) * most;
            let shine = (1.3 - far).clamp(0.0, 1.0) * (0.25 + bright)
                + (-far * far / 6.0).exp() * bright * 0.25;
            let tint = ink.mix(accent, chance(column, row, seed + 4) * 0.5);
            color = color.mix(tint, shine * strength);
        }
    }
    color
}

fn linen(x: f32, y: f32, page: Rgba, ink: Rgba) -> Rgba {
    let down = noise(x * 320.0, y * 7.0, 241) * 0.6 + noise(x * 900.0, y * 3.0, 251) * 0.4;
    let over = noise(x * 7.0, y * 320.0, 257) * 0.6 + noise(x * 3.0, y * 900.0, 263) * 0.4;
    let fall = (1.0 - (x - 0.5).hypot(y - 0.25) * 0.7).max(0.0);
    page.mix(ink, (down * over) * 0.20 + fall * 0.07)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::palette::BoardTheme;

    fn rgb(pixel: &[u8]) -> Rgba {
        let part = |at: usize| f32::from(pixel[at]) / 255.0;
        Rgba::rgb(part(0), part(1), part(2))
    }

    fn save(path: &Path, size: (u32, u32), paint: impl Fn(u32, u32) -> [u8; 3]) {
        RgbImage::from_fn(size.0, size.1, |x, y| image::Rgb(paint(x, y)))
            .save(path)
            .expect("a picture");
    }

    #[test]
    fn text_can_be_read_over_every_picture_in_every_theme() {
        // The worst there is: black beside white, and every strong colour.
        let folder = storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let path = folder.join("wild.png");
        save(&path, (64, 40), |x, y| {
            [(x % 2) * 255, (y % 2) * 255, (x / 2 % 2) * 255].map(|part| part as u8)
        });
        keep(&path, Place::App).expect("kept");
        for colors in BoardTheme::ALL {
            for light in [false, true] {
                let theme = Theme {
                    colors,
                    light,
                    over_picture: true,
                };
                let text = theme.gui_palette();
                for scene in Scene::ALL {
                    let backdrop = Backdrop {
                        scene,
                        strength: 100,
                        ..Backdrop::default()
                    };
                    let Some(picture) = prepare(backdrop, theme).expect("a picture") else {
                        assert!(scene == Scene::None);
                        continue;
                    };
                    for pixel in picture.pixels.as_chunks::<4>().0 {
                        for ink in [text.text_primary, text.text_secondary] {
                            let contrast = rgb(pixel).contrast(ink);
                            assert!(contrast >= READABLE, "{scene} {theme:?}: {contrast}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_weak_picture_is_nearly_the_page() {
        let theme = Theme {
            colors: BoardTheme::Classic,
            light: false,
            over_picture: true,
        };
        let page = theme.gui_palette().bg;
        let change = |strength| {
            let backdrop = Backdrop {
                scene: Scene::Dunes,
                strength,
                ..Backdrop::default()
            };
            let picture = prepare(backdrop, theme)
                .expect("a picture")
                .expect("a picture");
            let all = picture
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| f64::from(rgb(pixel).contrast(page)));
            all.sum::<f64>() / f64::from(picture.wide * picture.high)
        };
        assert!(change(10) < 1.1, "{}", change(10));
        assert!(change(100) > change(10) + 0.1, "{}", change(100));
    }

    #[test]
    fn a_kept_picture_is_small_and_outlives_its_file() {
        let folder = storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let path = folder.join("large.png");
        save(&path, (2600, 1300), |x, _| {
            if x < 1300 {
                [200, 40, 40]
            } else {
                [40, 40, 200]
            }
        });
        keep(&path, Place::App).expect("kept");
        keep(&path, Place::Board).expect("kept");
        std::fs::remove_file(&path).expect("removed");
        assert_eq!(
            kept(Place::App).expect("a picture").dimensions(),
            (1600, 800)
        );
        let board = board_ground().expect("a picture");
        assert_eq!((board.wide, board.high), (768, 768));

        std::fs::write(&path, b"no picture").expect("a file");
        assert!(keep(&path, Place::App).is_err());
        // What was there before is still there.
        assert!(kept(Place::App).is_ok());
    }

    #[test]
    fn a_picture_covers_its_place_and_is_never_made_larger() {
        assert_eq!(covering((4000, 3000), (1280, 800)), (1280, 960));
        assert_eq!(covering((300, 200), (1280, 800)), (300, 200));
        assert_eq!(covering((20_000, 100), (1280, 800)), (2048, 10));
        assert_eq!(eased(0.1, 1.0), 0.1);
        assert!(eased(50.0, 0.4) <= 0.4);
    }
}
