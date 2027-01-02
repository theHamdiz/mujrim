//! Small square pictures of players.

use std::io::{BufRead, Cursor, Seek};
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageError, ImageReader, Limits, Rgba, RgbaImage};
use mujrim_study::durable;

use super::board_art::Texture;

/// The side of the picture that is kept, in pixels.
const KEPT: u32 = 160;
/// The rounding of its corners, as a part of its side. The personalities have the same.
const CORNER: f32 = 0.25;
/// The sides it is shown in, each for twice the pixels of its place.
const SIDES: [u32; 2] = [56, 80];

/// A picture with round corners, ready for the small places and for the larger ones.
#[derive(Clone, Debug)]
pub struct Portrait([Texture; 2]);

impl PartialEq for Portrait {
    fn eq(&self, other: &Self) -> bool {
        self.0[0].id == other.0[0].id
    }
}

impl Portrait {
    /// The one that fits a place `side` wide.
    pub fn for_side(&self, side: f64) -> &Texture {
        &self.0[usize::from(side * 2.0 > f64::from(SIDES[0]))]
    }

    /// Reads a picture that [`keep`] wrote.
    pub fn read(file: &Path) -> Option<Self> {
        let picture = image::open(file).ok()?;
        Some(Self(SIDES.map(|side| {
            let small = picture.resize_exact(side, side, FilterType::Triangle);
            rounded(&small.into_rgba8())
        })))
    }
}

/// Decodes a picture and turns it the way the camera was held. Pictures come from elsewhere, so
/// there is a limit to the memory that one can ask for.
pub fn decoded<R: BufRead + Seek>(mut reader: ImageReader<R>) -> Result<DynamicImage, ImageError> {
    let mut limits = Limits::default();
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let turned = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turned);
    Ok(picture)
}

/// Keeps the middle of a picture (PNG, JPEG or WebP) as a small one in `file`.
pub fn keep(bytes: &[u8], file: &Path) -> Result<(), String> {
    let fail = |error: ImageError| format!("The picture cannot be used: {error}");
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| fail(error.into()))?;
    let picture = decoded(reader).map_err(fail)?;
    // Cut first: a thin picture would become a giant one before its middle is taken.
    let (wide, high) = (picture.width(), picture.height());
    let side = wide.min(high);
    let small = picture
        .crop_imm((wide - side) / 2, (high - side) / 2, side, side)
        .resize_exact(KEPT, KEPT, FilterType::Triangle);
    let small = on_a_tile(small.into_rgba8());
    let mut png = Cursor::new(Vec::new());
    small
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(fail)?;
    durable::atomic_write(file, png.get_ref())
        .map_err(|error| format!("The picture could not be saved: {error}"))
}

/// Icons are free at the corners. They get a tile behind them, as the other pictures have one.
fn on_a_tile(picture: RgbaImage) -> RgbaImage {
    const TILE: Rgba<u8> = Rgba([0x2b, 0x3a, 0x4d, 255]);
    let (wide, high) = picture.dimensions();
    let corners = [(0, 0), (wide - 1, 0), (0, high - 1), (wide - 1, high - 1)];
    if corners.iter().any(|&(x, y)| picture[(x, y)][3] == 255) {
        return picture;
    }
    let edge = wide / 8;
    let inner = (wide - 2 * edge, high - 2 * edge);
    let icon = image::imageops::resize(&picture, inner.0, inner.1, FilterType::Triangle);
    let mut tile = RgbaImage::from_pixel(wide, high, TILE);
    image::imageops::overlay(&mut tile, &icon, i64::from(edge), i64::from(edge));
    // Mixing rounds down.
    tile.pixels_mut().for_each(|pixel| pixel[3] = 255);
    tile
}

fn rounded(picture: &RgbaImage) -> Texture {
    let (wide, high) = picture.dimensions();
    let radius = wide as f32 * CORNER;
    let pixels = picture.enumerate_pixels().flat_map(|(x, y, pixel)| {
        // How far the pixel is beyond the square on which the round corners stand.
        let beyond = |at: u32, side: u32| {
            let middle = at as f32 + 0.5 - side as f32 / 2.0;
            (middle.abs() - side as f32 / 2.0 + radius).max(0.0)
        };
        let out = beyond(x, wide).hypot(beyond(y, high)) - radius;
        let seen = (0.5 - out).clamp(0.0, 1.0) * f32::from(pixel[3]) / 255.0;
        let part = |value: u8| (f32::from(value) * seen).round() as u8;
        [part(pixel[0]), part(pixel[1]), part(pixel[2]), part(255)]
    });
    Texture::new(wide, high, pixels.collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A plain picture in PNG.
    pub fn plain(wide: u32, high: u32, color: [u8; 3]) -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(wide, high, image::Rgb(color))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("a picture");
        png.into_inner()
    }

    #[test]
    fn an_icon_stands_on_a_tile() {
        let mut icon = RgbaImage::new(64, 64);
        for (x, y) in (20..44).flat_map(|x| (20..44).map(move |y| (x, y))) {
            icon.put_pixel(x, y, Rgba([250, 200, 0, 255]));
        }
        let tile = on_a_tile(icon);
        assert!(tile.pixels().all(|pixel| pixel[3] == 255));
        assert_eq!(tile[(32, 32)], Rgba([250, 200, 0, 255]));
        assert_eq!(tile[(1, 1)], Rgba([0x2b, 0x3a, 0x4d, 255]));
        let photo = RgbaImage::from_pixel(64, 64, Rgba([1, 2, 3, 255]));
        assert_eq!(on_a_tile(photo.clone()), photo);
    }

    #[test]
    fn a_thin_picture_needs_no_more_memory_than_any_other() {
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let file = folder.join("thin.png");
        for (wide, high) in [(60_000, 1), (1, 60_000)] {
            keep(&plain(wide, high, [200, 10, 10]), &file).expect("kept");
            let kept = image::open(&file).expect("a picture").into_rgb8();
            assert_eq!(kept.dimensions(), (KEPT, KEPT));
            assert_eq!(kept[(KEPT / 2, KEPT / 2)], image::Rgb([200, 10, 10]));
        }
    }

    #[test]
    fn a_picture_becomes_small_square_and_round_at_the_corners() {
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let file = folder.join("portrait.png");
        keep(&plain(900, 300, [200, 10, 10]), &file).expect("kept");
        assert_eq!(
            image::image_dimensions(&file).expect("a size"),
            (KEPT, KEPT)
        );
        let portrait = Portrait::read(&file).expect("a portrait");
        for (place, side) in [(28.0, 56), (40.0, 80)] {
            let texture = portrait.for_side(place);
            assert_eq!((texture.wide, texture.high), (side, side));
            let alpha = |x: u32, y: u32| texture.pixels[((y * side + x) * 4 + 3) as usize];
            assert_eq!(alpha(0, 0), 0, "the corner is free");
            assert_eq!(alpha(side - 1, side - 1), 0);
            assert_eq!(alpha(side / 2, side / 2), 255);
            assert_eq!(alpha(side / 2, 0), 255, "the edge is straight");
            // Colours are multiplied already, so none is brighter than its alpha.
            assert!(texture.pixels.chunks(4).all(|pixel| pixel[0] <= pixel[3]));
        }
        assert_eq!(portrait, portrait.clone());
        assert_ne!(Some(portrait), Portrait::read(&file));
        assert!(keep(b"no picture", &file).is_err());
        assert!(Portrait::read(&folder.join("missing.png")).is_none());
    }
}
