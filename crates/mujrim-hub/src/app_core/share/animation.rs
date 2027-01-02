//! Writes a film as an animated GIF with one palette, so that nothing flickers, and only the part
//! of each picture that changed.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::path::Path;

use resvg::tiny_skia::Pixmap;

use super::studio::Studio;
use super::{Film, Progress, STOPPED, Shot, Step, Tempo, cut};

/// Pictures a second. Programs that show GIFs slow down shorter times than this.
const RATE: u32 = 25;
/// Hundredths of a second for each of them.
const EACH: u32 = 100 / RATE;

/// Colours are told apart by this many bits of each part when they are looked up.
const BITS: u32 = 6;
/// One place of the palette stands for "as before".
const AS_BEFORE: u8 = 255;

type Rgb = [u8; 3];

struct Palette {
    colors: Vec<Rgb>,
    nearest: HashMap<Rgb, u8>,
}

/// Colours that lie close together, with how often each is used.
struct Group(Vec<(Rgb, u32)>);

impl Group {
    /// The part of the colours that differs most, and by how much, weighed by their use.
    fn spread(&self) -> (usize, u64) {
        let used: u64 = self.0.iter().map(|(_, count)| u64::from(*count)).sum();
        (0..3)
            .map(|part| {
                let parts = || self.0.iter().map(|(color, _)| color[part]);
                let range = parts().max().unwrap_or(0) - parts().min().unwrap_or(0);
                // The root keeps large plain places from taking the colours of small ones.
                (
                    part,
                    u64::from(range) * u64::from(range) * (used.isqrt() + 1),
                )
            })
            .max_by_key(|(_, spread)| *spread)
            .unwrap_or((0, 0))
    }

    /// Cuts the group where half of its use lies on each side.
    fn halves(mut self, part: usize) -> [Self; 2] {
        self.0.sort_unstable_by_key(|(color, _)| color[part]);
        let used: u64 = self.0.iter().map(|(_, count)| u64::from(*count)).sum();
        let mut seen = 0;
        let middle = self
            .0
            .iter()
            .position(|(_, count)| {
                seen += u64::from(*count);
                seen * 2 >= used
            })
            .unwrap_or(0);
        let rest = self.0.split_off((middle + 1).min(self.0.len() - 1));
        [self, Self(rest)]
    }

    /// The colour that is used most when it stands out, otherwise the middle of all.
    fn color(&self) -> Rgb {
        let used: u64 = self.0.iter().map(|(_, count)| u64::from(*count)).sum();
        if let Some((color, count)) = self.0.iter().max_by_key(|(_, count)| *count)
            && u64::from(*count) * 2 >= used
        {
            return *color;
        }
        [0, 1, 2].map(|part| {
            let sum: u64 = self
                .0
                .iter()
                .map(|(color, count)| u64::from(color[part]) * u64::from(*count))
                .sum();
            (sum / used.max(1)) as u8
        })
    }
}

impl Palette {
    /// The colours that are closest to those in `counts`.
    fn of(counts: HashMap<Rgb, u32>) -> Self {
        let mut all: Vec<_> = counts.into_iter().collect();
        // The order of a map is another one each time, and equal films give equal files.
        all.sort_unstable();
        let mut groups = vec![Group(all)];
        while groups.len() < usize::from(AS_BEFORE) {
            let widest = groups
                .iter()
                .enumerate()
                .map(|(index, group)| (index, group.spread()))
                .max_by_key(|(_, (_, spread))| *spread);
            let Some((index, (part, 1..))) = widest else {
                break;
            };
            let group = groups.swap_remove(index);
            groups.extend(group.halves(part));
        }
        Self {
            colors: groups.iter().map(Group::color).collect(),
            nearest: HashMap::new(),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut bytes = self.colors.concat();
        bytes.resize(256 * 3, 0);
        bytes
    }

    fn index(&mut self, color: Rgb) -> u8 {
        // Plain colours are found exactly, and mixed ones with their neighbours.
        let key = if self.nearest.contains_key(&color) || self.colors.contains(&color) {
            color
        } else {
            color.map(|part| part >> (8 - BITS) << (8 - BITS) | 1 << (7 - BITS))
        };
        let colors = &self.colors;
        *self.nearest.entry(key).or_insert_with(|| {
            let far = |other: &Rgb| -> i32 {
                (0..3)
                    .map(|part| (i32::from(other[part]) - i32::from(key[part])).pow(2))
                    .sum()
            };
            let best = colors
                .iter()
                .enumerate()
                .min_by_key(|(_, other)| far(other));
            best.map_or(0, |(index, _)| index as u8)
        })
    }
}

/// The colours of a picture with four bytes a pixel.
fn colors(pixels: &[u8]) -> impl Iterator<Item = Rgb> + '_ {
    pixels
        .as_chunks()
        .0
        .iter()
        .map(|[red, green, blue, _]| [*red, *green, *blue])
}

/// Adds the colours of a picture to `counts`.
fn count(pixels: &[u8], counts: &mut HashMap<Rgb, u32>) {
    let mut run: Option<(Rgb, u32)> = None;
    for color in colors(pixels) {
        match &mut run {
            Some((same, times)) if *same == color => *times += 1,
            _ => {
                if let Some((color, times)) = run.replace((color, 1)) {
                    *counts.entry(color).or_default() += times;
                }
            }
        }
    }
    if let Some((color, times)) = run {
        *counts.entry(color).or_default() += times;
    }
}

/// A palette for this picture alone, and the place of each pixel in it.
pub fn with_own_palette(pixels: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut counts = HashMap::new();
    count(pixels, &mut counts);
    let mut palette = Palette::of(counts);
    let places = colors(pixels).map(|color| palette.index(color)).collect();
    (palette.bytes(), places)
}

/// The part of a picture that changed: left, top, width and height.
fn changed(before: &Pixmap, now: &Pixmap) -> Option<[usize; 4]> {
    let (wide, line) = (now.width() as usize, now.width() as usize * 4);
    let rows = || {
        let pairs = before
            .data()
            .chunks_exact(line)
            .zip(now.data().chunks_exact(line));
        pairs.enumerate().filter(|(_, (old, new))| old != new)
    };
    let (top, _) = rows().next()?;
    let (mut left, mut right, mut bottom) = (wide, 0, top);
    for (row, (old, new)) in rows() {
        let differs = |x: &usize| old[x * 4..x * 4 + 4] != new[x * 4..x * 4 + 4];
        left = (0..left).find(differs).unwrap_or(left);
        right = (right..wide).rev().find(differs).unwrap_or(right);
        bottom = row;
    }
    Some([left, top, right - left + 1, bottom - top + 1])
}

/// The time of a shot in milliseconds after its move began.
fn millis(shot: Shot) -> f64 {
    f64::from(shot.after * 1_000) / f64::from(RATE)
}

pub fn write(
    film: &Film,
    studio: &mut Studio<'_>,
    tempo: Tempo,
    path: &Path,
    progress: Progress<'_>,
) -> Result<(), String> {
    let file = std::fs::File::create(path)
        .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
    encode(film, studio, tempo, BufWriter::new(file), progress)
}

fn encode(
    film: &Film,
    studio: &mut Studio<'_>,
    tempo: Tempo,
    out: impl Write,
    progress: Progress<'_>,
) -> Result<(), String> {
    let failed = |error: gif::EncodingError| format!("the GIF could not be written: {error}");
    let mut counts = HashMap::new();
    for (ply, step) in std::iter::once(None)
        .chain(film.steps.iter().map(Some))
        .enumerate()
    {
        let stands = step.map_or(0.0, Step::lasts);
        count(studio.show(ply, stands)?.data(), &mut counts);
    }
    let mut palette = Palette::of(counts);
    let (wide, high) = studio.size();
    let sizes = (wide as u16, high as u16);
    let mut gif = gif::Encoder::new(out, sizes.0, sizes.1, &palette.bytes()).map_err(failed)?;
    gif.set_repeat(gif::Repeat::Infinite).map_err(failed)?;
    let shots = cut(film, tempo, RATE);
    let mut before: Option<Pixmap> = None;
    // The picture that waits for its time: others that look the same make it longer.
    let mut waiting: Option<gif::Frame<'static>> = None;
    for (number, shot) in shots.iter().enumerate() {
        let now = studio.show(shot.ply, millis(*shot))?;
        let delay = (shot.stays * EACH) as u16;
        let part = before
            .as_ref()
            .map_or(Some([0, 0, wide as usize, high as usize]), |before| {
                changed(before, now)
            });
        let Some([left, top, width, height]) = part else {
            if let Some(frame) = &mut waiting {
                frame.delay = frame.delay.saturating_add(delay);
            }
            continue;
        };
        let pixel = |picture: &Pixmap, x: usize, y: usize| -> Rgb {
            let at = (y * wide as usize + x) * 4;
            let data = picture.data();
            [data[at], data[at + 1], data[at + 2]]
        };
        let mut buffer = Vec::with_capacity(width * height);
        for y in top..top + height {
            for x in left..left + width {
                let color = pixel(now, x, y);
                let same = before
                    .as_ref()
                    .is_some_and(|before| pixel(before, x, y) == color);
                buffer.push(if same {
                    AS_BEFORE
                } else {
                    palette.index(color)
                });
            }
        }
        if let Some(frame) = waiting.take() {
            gif.write_frame(&frame).map_err(failed)?;
        }
        waiting = Some(gif::Frame {
            delay,
            dispose: gif::DisposalMethod::Keep,
            transparent: before.is_some().then_some(AS_BEFORE),
            left: left as u16,
            top: top as u16,
            width: width as u16,
            height: height as u16,
            buffer: Cow::Owned(buffer),
            ..gif::Frame::default()
        });
        match &mut before {
            Some(before) => before.data_mut().copy_from_slice(now.data()),
            None => before = Some(now.clone()),
        }
        if !progress((number + 1) as f32 / shots.len() as f32) {
            return Err(STOPPED.to_owned());
        }
    }
    if let Some(frame) = waiting {
        gif.write_frame(&frame).map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::studio::tests::look;
    use super::super::tests::fools_mate;
    use super::*;

    fn gif_of(film: &Film, tempo: Tempo) -> Vec<u8> {
        let mut studio = Studio::new(film, look(), 20).expect("a studio");
        let mut bytes = Vec::new();
        encode(film, &mut studio, tempo, &mut bytes, &mut |_| true).expect("a GIF");
        bytes
    }

    /// Plays a GIF and gives its last picture and how long it takes.
    fn played(bytes: &[u8]) -> (Vec<Rgb>, u32) {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut reader = options.read_info(bytes).expect("a GIF");
        let wide = usize::from(reader.width());
        let mut screen = vec![[0; 3]; wide * usize::from(reader.height())];
        let mut lasts = 0;
        while let Some(frame) = reader.read_next_frame().expect("a picture") {
            lasts += u32::from(frame.delay) * 10;
            for (index, pixel) in frame.buffer.as_chunks::<4>().0.iter().enumerate() {
                if pixel[3] > 0 {
                    let x = usize::from(frame.left) + index % usize::from(frame.width);
                    let y = usize::from(frame.top) + index / usize::from(frame.width);
                    screen[y * wide + x] = [pixel[0], pixel[1], pixel[2]];
                }
            }
        }
        (screen, lasts)
    }

    #[test]
    fn a_gif_ends_with_the_last_position_and_takes_its_time() {
        let film = Film::new(fools_mate()).expect("a game");
        let (screen, lasts) = played(&gif_of(&film, Tempo::Normal));
        let mut studio = Studio::new(&film, look(), 20).expect("a studio");
        let end = studio.show(4, 60_000.0).expect("a picture");
        let far = |a: Rgb, b: Rgb| (0..3).map(|part| a[part].abs_diff(b[part])).max();
        let wrong = screen
            .iter()
            .zip(colors(end.data()))
            .filter(|(shown, wanted)| far(**shown, *wanted) > Some(24))
            .count();
        assert!(wrong * 100 < screen.len(), "{wrong} of {}", screen.len());
        let planned: u32 = cut(&film, Tempo::Normal, RATE)
            .iter()
            .map(|shot| shot.stays)
            .sum();
        assert_eq!(lasts, planned * EACH * 10);
    }

    #[test]
    fn the_same_game_gives_the_same_file() {
        let film = Film::new(fools_mate()).expect("a game");
        assert_eq!(gif_of(&film, Tempo::Fast), gif_of(&film, Tempo::Fast));
    }

    #[test]
    fn plain_colours_are_kept_exactly() {
        let mut counts = HashMap::from([([240, 217, 181], 90_000), ([181, 136, 99], 80_000)]);
        counts.extend((0..=255).map(|shade| ([shade, shade / 2, 255 - shade], 3)));
        let mut palette = Palette::of(counts);
        assert!(palette.colors.len() <= usize::from(AS_BEFORE));
        for color in [[240, 217, 181], [181, 136, 99]] {
            let index = usize::from(palette.index(color));
            assert_eq!(palette.colors[index], color);
        }
    }

    #[test]
    fn a_stopped_gif_says_so() {
        let film = Film::new(fools_mate()).expect("a game");
        let mut studio = Studio::new(&film, look(), 16).expect("a studio");
        let stopped = encode(&film, &mut studio, Tempo::Fast, Vec::new(), &mut |_| false);
        assert_eq!(stopped, Err(STOPPED.to_owned()));
    }
}
