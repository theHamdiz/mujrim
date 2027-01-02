//! What is heard in a video: the pieces, and music that goes on under them.

use std::collections::HashMap;

use super::{Film, Shot, Sound};
use crate::app_core::acclaim::{self, Honour};
use crate::app_core::audio::{self, SfxKind};

pub const RATE: u32 = 44_100;

/// How loud the music is beside the pieces.
const UNDER: f32 = 0.45;
/// Milliseconds in which the music comes and goes.
const FADES: f32 = 1_500.0;

/// Every sound of the pieces with its time in milliseconds.
fn heard(film: &Film, shots: &[Shot], pictures: u32) -> Vec<(f64, SfxKind)> {
    let mut heard = Vec::new();
    let mut shown = 0;
    let mut known = 0;
    for shot in shots {
        if shot.ply > known {
            known = shot.ply;
            let step = &film.steps[shot.ply - 1];
            let began = f64::from(shown - shot.after.min(shown)) * 1_000.0 / f64::from(pictures);
            let lands = began + step.arrives();
            let slide = step.slide;
            let kind = match slide {
                slide if slide.mate => SfxKind::Checkmate,
                slide if slide.checked.is_some() => SfxKind::Check,
                slide if slide.rook_from.is_some() => SfxKind::Castle,
                slide if slide.promoted.is_some() => SfxKind::Promote,
                slide if slide.strikes() => SfxKind::Capture,
                _ => SfxKind::Move,
            };
            heard.push((lands, kind));
            if slide.mate {
                heard.push((lands + acclaim::KING_HITS, SfxKind::KingFalls));
            }
            let honour = step.verdict.map(Honour::of);
            if let Some(kind) = honour.and_then(SfxKind::of_honour) {
                heard.push((lands, kind));
            }
        }
        shown += shot.stays;
    }
    heard
}

fn add(track: &mut [f32], at: usize, samples: impl Iterator<Item = f32>) {
    for (slot, sample) in track.iter_mut().skip(at).zip(samples) {
        *slot += sample;
    }
}

fn floats(wav: &[u8]) -> Vec<f32> {
    let (samples, rate) = audio::samples(wav);
    debug_assert_eq!(rate, RATE, "every sound of the app has this rate");
    samples
        .into_iter()
        .map(|sample| f32::from(sample) / 32_768.0)
        .collect()
}

/// The sound of a film that is cut into `shots` with `pictures` a second, as a WAV file. `None`
/// when nothing is to be heard.
pub fn mix(film: &Film, shots: &[Shot], pictures: u32, sound: Sound) -> Option<Vec<u8>> {
    if sound.moves.is_none() && sound.music.is_none() {
        return None;
    }
    let shown: u32 = shots.iter().map(|shot| shot.stays).sum();
    let length = u64::from(shown) * u64::from(RATE) / u64::from(pictures);
    let mut track = vec![0.0_f32; length as usize];
    if let Some(tune) = sound.music {
        // A film has one channel.
        let music = tune.play().step_by(2);
        let fades = FADES / 1_000.0 * RATE as f32;
        let total = track.len() as f32;
        let faded = music.enumerate().map(|(index, sample)| {
            let index = index as f32;
            let edge = (index / fades).min((total - index) / fades);
            sample * UNDER * edge.clamp(0.0, 1.0)
        });
        add(&mut track, 0, faded);
    }
    if let Some(theme) = sound.moves {
        let mut made = HashMap::new();
        for (millis, kind) in heard(film, shots, pictures) {
            let samples = made
                .entry(kind)
                .or_insert_with(|| floats(&audio::effect(kind, theme)));
            let at = (millis / 1_000.0 * f64::from(RATE)) as usize;
            add(&mut track, at, samples.iter().copied());
        }
    }
    // Where voices come together they are bent, not cut off.
    let samples: Vec<i16> = track
        .into_iter()
        .map(|sample| {
            let size = sample.abs();
            let bent = if size > 0.8 {
                0.8 + 0.2 * ((size - 0.8) / 0.2).tanh()
            } else {
                size
            };
            (bent.copysign(sample) * 32_767.0) as i16
        })
        .collect();
    Some(audio::encode_wav(&samples, RATE))
}

#[cfg(test)]
mod tests {
    use super::super::tests::fools_mate;
    use super::super::{Tempo, cut};
    use super::*;
    use crate::app_core::audio::SoundTheme;
    use crate::app_core::music::Tune;

    const PICTURES: u32 = 30;

    fn film() -> (Film, Vec<Shot>) {
        let film = Film::new(fools_mate()).expect("a game");
        let shots = cut(&film, Tempo::Normal, PICTURES);
        (film, shots)
    }

    #[test]
    fn each_move_is_heard_when_its_piece_lands() {
        let (film, shots) = film();
        let heard = heard(&film, &shots, PICTURES);
        let kinds: Vec<_> = heard.iter().map(|(_, kind)| *kind).collect();
        assert_eq!(
            kinds,
            [
                SfxKind::Move,
                SfxKind::Move,
                SfxKind::Move,
                SfxKind::Checkmate,
                SfxKind::KingFalls
            ]
        );
        // The first position stands for a second.
        let first = heard[0].0 - film.steps[0].arrives();
        assert!((first - 1_000.0).abs() < 40.0, "{first}");
        let apart = heard[1].0 - heard[0].0;
        assert!((apart - 1_100.0).abs() < 120.0, "{apart}");
    }

    #[test]
    fn the_sound_is_as_long_as_the_pictures() {
        let (film, shots) = film();
        let shown: u32 = shots.iter().map(|shot| shot.stays).sum();
        let (moves, music) = (Some(SoundTheme::Wood), Some(Tune::Drive));
        let loud = |sound: Sound| {
            let wav = mix(&film, &shots, PICTURES, sound).expect("a sound");
            let (samples, rate) = audio::samples(&wav);
            assert_eq!(samples.len() as u32, shown * (rate / PICTURES));
            // Half a second after the beginning only the music plays.
            let early = &samples[rate as usize / 2..rate as usize * 3 / 4];
            (
                early.iter().any(|sample| sample.abs() > 100),
                samples.iter().any(|sample| sample.abs() > 3_000),
            )
        };
        let only_moves = Sound { moves, music: None };
        assert_eq!(loud(only_moves), (false, true));
        assert!(loud(Sound { moves: None, music }).0);
        assert_eq!(loud(Sound { moves, music }), (true, true));
        let silent = Sound {
            moves: None,
            music: None,
        };
        assert_eq!(mix(&film, &shots, PICTURES, silent), None);
    }
}
