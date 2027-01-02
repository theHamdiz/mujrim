//! Writes videos with ffmpeg, which gets the pictures one after the other.

use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};

use super::studio::Studio;
use super::{Film, Order, Progress, STOPPED, cut, soundtrack};

/// Pictures a second.
const RATE: u32 = 30;

/// The programs in ffmpeg that write video, the best first. Which ones there are depends on the
/// system.
const ENCODERS: [&str; 5] = [
    "libx264",
    "h264_videotoolbox",
    "h264_mf",
    "libopenh264",
    "mpeg4",
];

pub const MISSING: &str =
    "Videos need ffmpeg, which is not on this computer. A GIF works without it.";

fn ffmpeg() -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "error"])
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// What ffmpeg writes video with here, or `None` without ffmpeg.
fn encoder() -> Option<&'static str> {
    let output = ffmpeg().arg("-encoders").output().ok()?;
    let list = String::from_utf8_lossy(&output.stdout).into_owned();
    first_of(&list)
}

/// The first of [`ENCODERS`] in the list that ffmpeg prints.
fn first_of(list: &str) -> Option<&'static str> {
    let names: Vec<_> = list
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();
    ENCODERS.into_iter().find(|encoder| names.contains(encoder))
}

/// Whether videos can be made on this computer.
pub fn is_possible() -> bool {
    encoder().is_some()
}

/// A video that is being written.
pub struct Writer {
    ffmpeg: Child,
    pictures: Option<ChildStdin>,
}

impl Writer {
    pub fn new(
        (wide, high): (u32, u32),
        rate: u32,
        sound: Option<&Path>,
        path: &Path,
    ) -> Result<Self, String> {
        let encoder = encoder().ok_or(MISSING)?;
        let mut command = ffmpeg();
        command
            .args(["-y", "-f", "rawvideo", "-pix_fmt", "rgba"])
            .args(["-s", &format!("{wide}x{high}"), "-r", &rate.to_string()])
            .args(["-i", "-"]);
        if let Some(sound) = sound {
            command.arg("-i").arg(sound);
            command.args(["-c:a", "aac", "-b:a", "160k"]);
        }
        command
            .args(["-c:v", encoder])
            // Players want even sizes and these colours.
            .args([
                "-vf",
                "crop=trunc(iw/2)*2:trunc(ih/2)*2,\
                 scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
            ])
            .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
            .args(["-color_trc", "bt709"]);
        if encoder == "libx264" {
            command.args(["-preset", "fast", "-crf", "18", "-tune", "animation"]);
        } else {
            command.args(["-b:v", "6M"]);
        }
        let mut ffmpeg = command
            .args(["-movflags", "+faststart", "-f", "mp4"])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| MISSING)?;
        Ok(Self {
            pictures: ffmpeg.stdin.take(),
            ffmpeg,
        })
    }

    /// Adds a picture of four bytes a pixel. False when ffmpeg takes no more, and
    /// [`Self::finish`] knows why.
    pub fn add(&mut self, picture: &[u8]) -> bool {
        self.pictures
            .as_mut()
            .is_some_and(|pipe| pipe.write_all(picture).is_ok())
    }

    pub fn finish(mut self) -> Result<(), String> {
        drop(self.pictures.take());
        let output = self
            .ffmpeg
            .wait_with_output()
            .map_err(|error| format!("ffmpeg could not finish: {error}"))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let why = said.lines().last().unwrap_or("it gave no reason");
        Err(format!("ffmpeg could not write the video: {why}"))
    }

    /// Ends the work. What was written so far is no video.
    pub fn stop(mut self) {
        drop(self.pictures.take());
        let _ = self.ffmpeg.kill();
        let _ = self.ffmpeg.wait();
    }
}

pub fn write(
    film: &Film,
    studio: &mut Studio<'_>,
    order: &Order,
    path: &Path,
    progress: Progress<'_>,
) -> Result<(), String> {
    let shots = cut(film, order.tempo, RATE);
    let sound = path.with_extension("wav");
    let heard = soundtrack::mix(film, &shots, RATE, order.sound);
    if let Some(wav) = &heard {
        std::fs::write(&sound, wav)
            .map_err(|error| format!("{} could not be written: {error}", sound.display()))?;
    }
    let sound = heard.is_some().then_some(sound);
    let made = Writer::new(studio.size(), RATE, sound.as_deref(), path).and_then(|mut writer| {
        for (number, shot) in shots.iter().enumerate() {
            let millis = f64::from(shot.after * 1_000) / f64::from(RATE);
            let picture = studio.show(shot.ply, millis)?;
            if !(0..shot.stays).all(|_| writer.add(picture.data())) {
                break;
            }
            if !progress((number + 1) as f32 / shots.len() as f32) {
                writer.stop();
                return Err(STOPPED.to_owned());
            }
        }
        writer.finish()
    });
    if let Some(sound) = sound {
        let _ = std::fs::remove_file(sound);
    }
    made
}

#[cfg(test)]
mod tests {
    use super::super::studio::tests::look;
    use super::super::tests::fools_mate;
    use super::super::{Format, Sound, Tempo};
    use super::*;
    use crate::app_core::audio::SoundTheme;
    use crate::app_core::music::Tune;
    use crate::app_core::storage;

    #[test]
    fn the_best_encoder_of_the_system_is_taken() {
        let list = " V....D mpeg4       MPEG-4 part 2\n V....D libx264     H.264\n";
        assert_eq!(first_of(list), Some("libx264"));
        assert_eq!(first_of(" V....D libx264rgb  H.264 RGB\n"), None);
        assert_eq!(first_of(""), None);
    }

    #[test]
    fn a_game_becomes_a_video_and_leaves_nothing_else_behind() {
        if !is_possible() {
            return;
        }
        let folder = storage::data_dir().join("video");
        std::fs::create_dir_all(&folder).expect("a folder");
        let film = Film::new(fools_mate()).expect("a game");
        let order = Order {
            format: Format::Video,
            tempo: Tempo::Fast,
            sound: Sound {
                moves: Some(SoundTheme::Wood),
                music: Some(Tune::Arcade),
            },
            look: look(),
        };
        let path = folder.join("game.mp4");
        let mut studio = Studio::new(&film, look(), 20).expect("a studio");
        let mut told = Vec::new();
        write(&film, &mut studio, &order, &path, &mut |part| {
            told.push(part);
            true
        })
        .expect("a video");
        assert_eq!(told.last(), Some(&1.0));
        let bytes = std::fs::read(&path).expect("the video");
        assert_eq!(&bytes[4..8], b"ftyp");
        let stopped = write(&film, &mut studio, &order, &path, &mut |_| false);
        assert_eq!(stopped, Err(STOPPED.to_owned()));
        let names: Vec<_> = std::fs::read_dir(&folder)
            .expect("the folder")
            .filter_map(|entry| Some(entry.ok()?.file_name()))
            .collect();
        assert!(names.iter().all(|name| name == "game.mp4"), "{names:?}");
    }
}
