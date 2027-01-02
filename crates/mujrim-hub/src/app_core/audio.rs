//! The sounds of the board and the music behind it. All of them are made here; only radio comes
//! from elsewhere.

use std::collections::HashMap;
use std::num::NonZero;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rodio::buffer::SamplesBuffer;

use super::acclaim::{Honour, LEAP};
use super::music::Tune;
use super::radio::{self, Radio, Report, Station};
use super::scene_sound;

/// Short board sound palette.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SoundTheme {
    #[default]
    Wood,
    Crystal,
    Soft,
    Marble,
    Digital,
    Arena,
    Glass,
}

impl SoundTheme {
    pub const ALL: [Self; 7] = [
        Self::Wood,
        Self::Crystal,
        Self::Soft,
        Self::Marble,
        Self::Digital,
        Self::Arena,
        Self::Glass,
    ];
}

impl std::fmt::Display for SoundTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Wood => f.write_str("Wood"),
            Self::Crystal => f.write_str("Crystal"),
            Self::Soft => f.write_str("Soft"),
            Self::Marble => f.write_str("Marble"),
            Self::Digital => f.write_str("Digital"),
            Self::Arena => f.write_str("Arena"),
            Self::Glass => f.write_str("Glass"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SfxKind {
    Move,
    Capture,
    Check,
    Castle,
    Promote,
    Checkmate,
    Resign,
    Forfeit,
    TournamentOver,
    /// A piece leaps to its square for a sigma move.
    Leap,
    Alpha,
    Sigma,
    Omega,
    /// A mated king strikes the board.
    KingFalls,
    Crown,
    /// A move that is not the answer.
    Refused,
}

impl SfxKind {
    pub fn from_move(mv: types::Move, captured: bool, gives_check: bool) -> Self {
        if gives_check {
            Self::Check
        } else if mv.is_castling() {
            Self::Castle
        } else if mv.is_promotion() {
            Self::Promote
        } else if captured || mv.is_capture() {
            Self::Capture
        } else {
            Self::Move
        }
    }

    /// What is heard when the board begins to honour a move.
    pub fn of_honour(honour: Honour) -> Option<Self> {
        match honour {
            Honour::Badge => None,
            Honour::Alpha => Some(Self::Alpha),
            Honour::Sigma => Some(Self::Sigma),
            Honour::Omega => Some(Self::Omega),
        }
    }
}

/// What is heard in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Music {
    Tune(Tune),
    Radio(Station),
}

/// Without a sound for this long the sound card may rest.
const RESTS_AFTER: Duration = Duration::from_secs(30);

struct Playing {
    music: Music,
    player: rodio::Player,
    /// Hangs up on a station.
    _end: Option<radio::End>,
}

/// Plays sounds and music. A sound is made when it is first heard, and the sound card is held only
/// while something is played.
pub struct SoundEngine {
    output: Option<rodio::MixerDeviceSink>,
    sounds: HashMap<SfxKind, Arc<[u8]>>,
    theme: SoundTheme,
    playing: Option<Playing>,
    volume: f32,
    last_heard: Instant,
}

impl SoundEngine {
    pub fn new() -> Self {
        Self {
            output: None,
            sounds: HashMap::new(),
            theme: SoundTheme::Wood,
            playing: None,
            volume: 0.15,
            last_heard: Instant::now(),
        }
    }

    /// The sound card, or nothing on a computer without one.
    fn mixer(&mut self) -> Option<&rodio::mixer::Mixer> {
        if self.output.is_none() {
            let mut output = rodio::DeviceSinkBuilder::open_default_sink().ok()?;
            output.log_on_drop(false);
            self.output = Some(output);
        }
        self.last_heard = Instant::now();
        self.output.as_ref().map(rodio::MixerDeviceSink::mixer)
    }

    pub fn play_sfx(&mut self, kind: SfxKind) {
        if self.is_muted() {
            return;
        }
        let theme = self.theme;
        let sound = self
            .sounds
            .entry(kind)
            .or_insert_with(|| effect(kind, theme));
        if let Some(source) = decode(sound)
            && let Some(mixer) = self.mixer()
        {
            mixer.add(source);
        }
    }

    /// Plays this and nothing else. What is playing already goes on. `tell` hears what becomes of a
    /// station.
    pub fn play(&mut self, music: Music, tell: impl Fn(Report) + Send + Sync + 'static) {
        if self.playing.as_ref().is_some_and(|now| now.music == music) {
            return;
        }
        self.stop();
        if self.is_muted() {
            return;
        }
        let volume = self.music_volume();
        let Some(mixer) = self.mixer() else { return };
        let player = rodio::Player::connect_new(mixer);
        player.set_volume(volume);
        let end = match &music {
            Music::Tune(tune) => {
                player.append(tune.play());
                None
            }
            Music::Radio(station) => {
                let radio = Radio::tune_in(&station.url, tell);
                let end = radio.end();
                player.append(radio);
                Some(end)
            }
        };
        self.playing = Some(Playing {
            music,
            player,
            _end: end,
        });
    }

    pub fn stop(&mut self) {
        if let Some(playing) = self.playing.take() {
            playing.player.stop();
            self.last_heard = Instant::now();
        }
    }

    /// Ends all sound at once and lets go of the sound card and of a station.
    pub fn close(&mut self) {
        self.stop();
        self.output = None;
    }

    /// With the volume at nothing there is nothing to play.
    pub fn is_muted(&self) -> bool {
        self.volume <= 0.0
    }

    /// Lets go of the sound card after a while of silence. Says when to ask again, if at all.
    pub fn rest(&mut self) -> Option<Duration> {
        if self.playing.is_some() || self.output.is_none() {
            return None;
        }
        let left = RESTS_AFTER.saturating_sub(self.last_heard.elapsed());
        if left.is_zero() {
            self.output = None;
            return None;
        }
        Some(left)
    }

    pub fn set_sound_theme(&mut self, theme: SoundTheme) {
        self.theme = theme;
        self.sounds.remove(&SfxKind::Move);
        self.sounds.remove(&SfxKind::Capture);
    }

    /// From 0 to 1.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(Playing { player, .. }) = &self.playing {
            player.set_volume(self.music_volume());
        }
    }

    /// Music stays behind the pieces. Ears hear half the steps as half as loud only when the steps
    /// grow.
    fn music_volume(&self) -> f32 {
        self.volume * self.volume * 0.8
    }
}

/// A sound as a WAV file. Only moves and captures sound different in each theme.
pub fn effect(kind: SfxKind, theme: SoundTheme) -> Arc<[u8]> {
    let scene = |samples: Vec<i16>| encode_wav(&samples, scene_sound::RATE);
    match kind {
        SfxKind::Move => generate_move_sound(theme),
        SfxKind::Capture => generate_capture_sound(theme),
        SfxKind::Check => generate_motif_wav(&[(880.0, 70), (1_174.7, 110)], 0.46),
        SfxKind::Castle => generate_tone_wav(330.0, 495.0, 160, 0.38),
        SfxKind::Promote => generate_tone_wav(523.0, 784.0, 180, 0.48),
        SfxKind::Checkmate => generate_motif_wav(&[(392.0, 140), (311.1, 160), (246.9, 280)], 0.48),
        SfxKind::Resign => generate_motif_wav(&[(196.0, 180), (146.8, 320)], 0.42),
        SfxKind::Forfeit => generate_motif_wav(&[(164.8, 160), (130.8, 140), (98.0, 340)], 0.46),
        SfxKind::TournamentOver => generate_motif_wav(
            &[(523.3, 90), (659.3, 90), (783.9, 110), (1046.5, 280)],
            0.44,
        ),
        SfxKind::Leap => scene(scene_sound::leap(LEAP)),
        SfxKind::Alpha => scene(scene_sound::alpha()),
        SfxKind::Sigma => scene(scene_sound::blow(false)),
        SfxKind::Omega => scene(scene_sound::blow(true)),
        SfxKind::KingFalls => scene(scene_sound::king_falls()),
        SfxKind::Crown => scene(scene_sound::crown()),
        SfxKind::Refused => generate_motif_wav(&[(233.1, 80), (174.6, 170)], 0.36),
    }
    .into()
}

/// The samples of a WAV file made here, and how many make a second.
pub fn samples(wav: &[u8]) -> (Vec<i16>, u32) {
    let rate = wav
        .get(24..28)
        .and_then(|bytes| bytes.try_into().ok())
        .map_or(0, u32::from_le_bytes);
    let data = wav.get(WAV_HEADER..).unwrap_or_default();
    let samples = data
        .as_chunks()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect();
    (samples, rate)
}

const WAV_HEADER: usize = 44;

/// What the sound card plays of a WAV file made here.
fn decode(wav: &[u8]) -> Option<SamplesBuffer> {
    let (samples, rate) = samples(wav);
    let samples = samples
        .into_iter()
        .map(|sample| f32::from(sample) / 32_768.0);
    Some(SamplesBuffer::new(
        NonZero::<u16>::MIN,
        NonZero::new(rate)?,
        samples.collect::<Vec<_>>(),
    ))
}

// ── Procedural WAV generation ───────────────────────────────────

fn generate_move_wav() -> Vec<u8> {
    let sr = 44100u32;
    let n = (sr as usize * 80) / 1000;
    let mut s = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let tone = (2.0 * std::f64::consts::PI * 400.0 * t).sin();
        let tone2 = (2.0 * std::f64::consts::PI * 800.0 * t).sin() * 0.3;
        let env = (-t / 0.015).exp();
        s.push(((tone + tone2) * env * 0.6 * 32767.0) as i16);
    }
    encode_wav(&s, sr)
}

fn generate_capture_wav() -> Vec<u8> {
    let sr = 44100u32;
    let n = (sr as usize * 100) / 1000;
    let mut s = Vec::with_capacity(n);
    let mut rng: u32 = 12345;
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let tone = (2.0 * std::f64::consts::PI * 600.0 * t).sin();
        let tone2 = (2.0 * std::f64::consts::PI * 1200.0 * t).sin() * 0.4;
        let noise = if t < 0.010 {
            rng = rng.wrapping_mul(1103515245).wrapping_add(12345);
            ((rng >> 16) as f64 / 32768.0 - 1.0) * 0.5
        } else {
            0.0
        };
        let env = (-t / 0.012).exp();
        s.push(((tone + tone2 + noise) * env * 0.7 * 32767.0) as i16);
    }
    encode_wav(&s, sr)
}

fn generate_move_sound(theme: SoundTheme) -> Vec<u8> {
    match theme {
        SoundTheme::Wood => generate_move_wav(),
        SoundTheme::Crystal => generate_tone_wav(720.0, 1_440.0, 65, 0.45),
        SoundTheme::Soft => generate_tone_wav(260.0, 390.0, 70, 0.22),
        SoundTheme::Marble => generate_tone_wav(210.0, 420.0, 90, 0.34),
        SoundTheme::Digital => generate_tone_wav(980.0, 1_960.0, 55, 0.3),
        SoundTheme::Arena => generate_tone_wav(140.0, 280.0, 110, 0.5),
        SoundTheme::Glass => generate_tone_wav(1_176.0, 2_352.0, 70, 0.28),
    }
}

fn generate_capture_sound(theme: SoundTheme) -> Vec<u8> {
    match theme {
        SoundTheme::Wood => generate_capture_wav(),
        SoundTheme::Crystal => generate_tone_wav(520.0, 1_560.0, 95, 0.55),
        SoundTheme::Soft => generate_tone_wav(190.0, 310.0, 100, 0.28),
        SoundTheme::Marble => generate_tone_wav(160.0, 640.0, 120, 0.4),
        SoundTheme::Digital => generate_tone_wav(740.0, 1_480.0, 80, 0.36),
        SoundTheme::Arena => generate_tone_wav(90.0, 360.0, 140, 0.55),
        SoundTheme::Glass => generate_tone_wav(988.0, 1_976.0, 95, 0.32),
    }
}

fn generate_motif_wav(notes: &[(f64, usize)], gain: f64) -> Vec<u8> {
    let sample_rate = 44_100u32;
    let total_ms: usize = notes.iter().map(|(_, ms)| *ms).sum();
    let sample_count = sample_rate as usize * total_ms.max(1) / 1_000;
    let mut samples = vec![0i16; sample_count];
    let mut cursor = 0usize;
    for &(hz, duration_ms) in notes {
        let count = sample_rate as usize * duration_ms / 1_000;
        for index in 0..count {
            let time = index as f64 / f64::from(sample_rate);
            let envelope = (-time / (duration_ms as f64 / 3_200.0)).exp();
            let sample = (std::f64::consts::TAU * hz * time).sin()
                + 0.22 * (std::f64::consts::TAU * hz * 2.0 * time).sin();
            if let Some(slot) = samples.get_mut(cursor + index) {
                *slot = (sample * envelope * gain * 32_767.0) as i16;
            }
        }
        cursor = cursor.saturating_add(count);
    }
    encode_wav(&samples, sample_rate)
}

pub fn game_end_sfx(board: &types::Board, white_score: f64) -> Option<SfxKind> {
    if let Some(end) = board.verdict() {
        end.winner.map(|_| SfxKind::Checkmate)
    } else if (white_score - 0.0).abs() < f64::EPSILON || (white_score - 1.0).abs() < f64::EPSILON {
        Some(SfxKind::Forfeit)
    } else {
        None
    }
}

fn generate_tone_wav(base_hz: f64, overtone_hz: f64, duration_ms: usize, gain: f64) -> Vec<u8> {
    let sample_rate = 44_100u32;
    let sample_count = sample_rate as usize * duration_ms / 1_000;
    let mut samples = Vec::with_capacity(sample_count);
    for index in 0..sample_count {
        let time = index as f64 / f64::from(sample_rate);
        let envelope = (-time / (duration_ms as f64 / 4_000.0)).exp();
        let sample = (std::f64::consts::TAU * base_hz * time).sin()
            + 0.25 * (std::f64::consts::TAU * overtone_hz * time).sin();
        samples.push((sample * envelope * gain * 32_767.0) as i16);
    }
    encode_wav(&samples, sample_rate)
}

pub fn encode_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_size = (samples.len() * 2) as u32;
    let file_size = 36 + data_size;
    let mut wav = Vec::with_capacity(44 + data_size as usize);

    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&file_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    for &s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use rodio::Source;

    use super::*;

    #[test]
    fn wood_is_the_default_sound_theme() {
        assert_eq!(SoundTheme::default(), SoundTheme::Wood);
    }

    #[test]
    fn test_move_wav() {
        let w = generate_move_wav();
        assert!(w.len() > 44);
        assert_eq!(&w[0..4], b"RIFF");
    }

    #[test]
    fn test_capture_wav() {
        let w = generate_capture_wav();
        assert!(w.len() > 44);
    }

    #[test]
    fn moves_and_captures_sound_different_in_every_theme() {
        for kind in [SfxKind::Move, SfxKind::Capture] {
            let heard: std::collections::HashSet<_> = SoundTheme::ALL
                .map(|theme| effect(kind, theme))
                .into_iter()
                .collect();
            assert_eq!(heard.len(), SoundTheme::ALL.len(), "{kind:?}");
        }
        let [wood, glass] =
            [SoundTheme::Wood, SoundTheme::Glass].map(|t| effect(SfxKind::Crown, t));
        assert_eq!(wood, glass);
    }

    #[test]
    fn samples_are_read_back() {
        assert_eq!(
            samples(&encode_wav(&[1, -2, 3], 8_000)),
            (vec![1, -2, 3], 8_000)
        );
        assert_eq!(samples(b"RIFF"), (Vec::new(), 0));
    }

    #[test]
    fn a_silent_engine_holds_no_sound_card() {
        let mut sound = SoundEngine::new();
        assert_eq!(sound.rest(), None);
        sound.stop();
        sound.set_volume(4.0);
        assert!((sound.music_volume() - 0.8).abs() < 1e-6);
        assert!(sound.output.is_none());
        sound.set_volume(0.0);
        sound.play_sfx(SfxKind::Move);
        sound.play(Music::Tune(Tune::ALL[0]), |_| {});
        assert!(sound.output.is_none() && sound.playing.is_none());
        sound.close();
    }

    #[test]
    fn sfx_kind_prefers_check_then_specials() {
        let castle = types::Move::king_castle(types::Square::E1, types::Square::G1);
        assert_eq!(SfxKind::from_move(castle, false, false), SfxKind::Castle);
        assert_eq!(SfxKind::from_move(castle, false, true), SfxKind::Check);
        let capture = types::Move::capture(types::Square::E4, types::Square::D5);
        assert_eq!(SfxKind::from_move(capture, true, false), SfxKind::Capture);
        let quiet = types::Move::quiet(types::Square::E2, types::Square::E4);
        assert_eq!(SfxKind::from_move(quiet, false, false), SfxKind::Move);
    }

    #[test]
    fn the_ends_of_games_sound_different() {
        let heard: std::collections::HashSet<_> = [
            SfxKind::Check,
            SfxKind::Checkmate,
            SfxKind::Resign,
            SfxKind::Forfeit,
            SfxKind::TournamentOver,
            SfxKind::Refused,
        ]
        .map(|kind| effect(kind, SoundTheme::Wood))
        .into_iter()
        .collect();
        assert_eq!(heard.len(), 6);
    }

    #[test]
    fn game_end_sfx_classifies_mate_and_forfeit() {
        types::init();
        let mut mate = types::Board::from_fen(
            "r1bqkb1r/pppp1Qpp/2n2n2/4p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 4",
        )
        .expect("fen");
        assert!(mate.is_checkmate());
        assert_eq!(game_end_sfx(&mate, 1.0), Some(SfxKind::Checkmate));
        let start = types::Board::new();
        assert_eq!(game_end_sfx(&start, 1.0), Some(SfxKind::Forfeit));
        assert_eq!(game_end_sfx(&start, 0.5), None);
    }

    #[test]
    fn generated_wavs_decode_to_every_sample() {
        for (name, wav) in [
            ("move", generate_move_wav()),
            ("check", effect(SfxKind::Check, SoundTheme::Wood).to_vec()),
        ] {
            let samples = (wav.len() - WAV_HEADER) / 2;
            let source = decode(&wav).expect(name);
            assert_eq!(source.sample_rate().get(), 44_100, "{name}");
            assert_eq!(source.channels().get(), 1, "{name}");
            assert_eq!(source.count(), samples, "{name}");
        }
    }

    #[test]
    fn damaged_audio_is_skipped() {
        assert!(decode(b"RIFF").is_none());
    }
}
