//! Screen recording — cross-platform screen capture and video export.
//!
//! Uses `xcap` for frame capture on macOS and Windows.
//! Frames are collected in memory and exported via ffmpeg (if available)
//! or as an animated GIF.

use image::RgbaImage;

use super::share::{animation, video};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Recording state shared between the UI and capture thread.
#[derive(Clone)]
pub struct RecordingEngine {
    inner: Arc<Mutex<RecordingInner>>,
}

struct RecordingInner {
    state: RecordState,
    frames: Vec<CapturedFrame>,
    start_time: Option<Instant>,
    capture_fps: u32,
    frame_bytes: usize,
}

struct CapturedFrame {
    image: RgbaImage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordState {
    Idle,
    Recording,
    Saving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureOutcome {
    Captured,
    Inactive,
    MemoryLimitReached,
}

/// What a recording becomes on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Video,
    Animation,
}

impl Format {
    /// Videos need ffmpeg.
    pub fn possible() -> Self {
        if video::is_possible() {
            Self::Video
        } else {
            Self::Animation
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Animation => "Animation",
        }
    }

    pub fn ending(self) -> &'static str {
        match self {
            Self::Video => "mp4",
            Self::Animation => "gif",
        }
    }

    /// The file for a name that was chosen. Not every dialog adds the ending, and then it did not
    /// ask about a file that has this name already.
    pub fn place(self, chosen: PathBuf) -> PathBuf {
        let has_ending = chosen
            .extension()
            .is_some_and(|ending| ending.eq_ignore_ascii_case(self.ending()));
        if has_ending {
            return chosen;
        }
        let whole = chosen.with_added_extension(self.ending());
        let numbered = (2..).map(|number| {
            let mut name = chosen.clone().into_os_string();
            name.push(format!("-{number}.{}", self.ending()));
            PathBuf::from(name)
        });
        std::iter::once(whole)
            .chain(numbered)
            .find(|place| !place.exists())
            .unwrap_or(chosen)
    }
}

const MAX_CAPTURE_WIDTH: u32 = 1280;
const MAX_FRAME_MEMORY_BYTES: usize = 256 * 1024 * 1024;

impl RecordingEngine {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RecordingInner {
                state: RecordState::Idle,
                frames: Vec::new(),
                start_time: None,
                capture_fps: 10,
                frame_bytes: 0,
            })),
        }
    }

    pub fn state(&self) -> RecordState {
        self.lock_inner().state
    }

    /// Start recording — begins capturing frames.
    pub fn start(&self) {
        let mut inner = self.lock_inner();
        inner.state = RecordState::Recording;
        inner.frames.clear();
        inner.frame_bytes = 0;
        inner.start_time = Some(Instant::now());
    }

    /// Discard a recording without encoding it.
    pub fn cancel(&self) {
        let mut inner = self.lock_inner();
        inner.state = RecordState::Idle;
        inner.frames.clear();
        inner.frame_bytes = 0;
        inner.start_time = None;
    }

    /// Ends the recording and keeps its frames for [`Self::save`].
    pub fn stop(&self) {
        self.lock_inner().state = RecordState::Saving;
    }

    /// Takes frames until the recording is stopped. Runs on a thread of its own.
    pub fn run(&self) {
        let (began, every) = {
            let inner = self.lock_inner();
            (inner.start_time, Duration::from_secs(1) / inner.capture_fps)
        };
        loop {
            let from = Instant::now();
            // The screen is captured without the lock, which the window takes as well.
            let Some(frame) = capture_screen().map(downscale_capture) else {
                return;
            };
            if self.keep(began, frame) != CaptureOutcome::Captured {
                return;
            }
            std::thread::sleep(every.saturating_sub(from.elapsed()));
        }
    }

    /// Adds a frame to the recording that began at `began`.
    fn keep(&self, began: Option<Instant>, image: RgbaImage) -> CaptureOutcome {
        let mut inner = self.lock_inner();
        if inner.state != RecordState::Recording || inner.start_time != began {
            return CaptureOutcome::Inactive;
        }
        let bytes = image.as_raw().len();
        if inner.frame_bytes.saturating_add(bytes) > MAX_FRAME_MEMORY_BYTES {
            return CaptureOutcome::MemoryLimitReached;
        }
        inner.frame_bytes += bytes;
        inner.frames.push(CapturedFrame { image });
        CaptureOutcome::Captured
    }

    /// Writes the stopped recording to a file. Returns the number of its frames.
    pub fn save(&self, format: Format, output_path: &Path) -> Result<usize, String> {
        let (frames, fps) = {
            let mut inner = self.lock_inner();
            inner.frame_bytes = 0;
            (std::mem::take(&mut inner.frames), inner.capture_fps)
        };
        let written = if frames.is_empty() {
            Err("No picture of the screen could be taken.".to_owned())
        } else {
            match format {
                Format::Video => save_as_video(&frames, fps, output_path),
                Format::Animation => save_as_gif(&frames, fps, output_path),
            }
        };
        self.lock_inner().state = RecordState::Idle;
        written.map(|()| frames.len())
    }

    fn lock_inner(&self) -> MutexGuard<'_, RecordingInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn downscale_capture(frame: RgbaImage) -> RgbaImage {
    if frame.width() <= MAX_CAPTURE_WIDTH {
        return frame;
    }
    let height = frame
        .height()
        .saturating_mul(MAX_CAPTURE_WIDTH)
        .checked_div(frame.width())
        .unwrap_or(1)
        .max(1);
    image::imageops::resize(
        &frame,
        MAX_CAPTURE_WIDTH,
        height,
        image::imageops::FilterType::Triangle,
    )
}

/// Capture the primary display. Linux stays CLI-based so the GUI does not
/// link GTK/Pipewire through xcap.
pub fn capture_screen() -> Option<RgbaImage> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        use xcap::Monitor;

        let monitors = Monitor::all().ok()?;
        let primary = monitors.into_iter().next()?;
        let screenshot = primary.capture_image().ok()?;
        Some(screenshot)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        capture_screen_cli()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn linux_capture_commands(path: &Path) -> Vec<Vec<String>> {
    let output = path.to_string_lossy().into_owned();
    vec![
        vec!["grim".into(), output.clone()],
        vec!["maim".into(), output.clone()],
        vec!["import".into(), "-window".into(), "root".into(), output],
    ]
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn capture_screen_cli() -> Option<RgbaImage> {
    // Nobody else may read these folders.
    let folder = dirs::runtime_dir().unwrap_or_else(super::storage::data_dir);
    let path = folder.join(format!(
        "mujrim-cap-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_millis())
            .unwrap_or(0)
    ));
    for command in linux_capture_commands(&path) {
        let (program, args) = command.split_first()?;
        let ok = std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()
            .is_some_and(|status| status.success())
            && path.is_file();
        if ok {
            let image = image::open(&path).ok().map(|image| image.to_rgba8());
            let _ = std::fs::remove_file(&path);
            return image;
        }
    }
    let _ = std::fs::remove_file(&path);
    None
}

fn save_as_video(frames: &[CapturedFrame], fps: u32, output_path: &Path) -> Result<(), String> {
    let first = frames.first().ok_or("No frames")?;
    let size = first.image.dimensions();
    let mut writer = video::Writer::new(size, fps, None, output_path)?;
    for frame in frames {
        // A screen that was changed meanwhile has another size.
        if frame.image.dimensions() == size && !writer.add(frame.image.as_raw()) {
            break;
        }
    }
    writer.finish()
}

/// Save frames as an animated GIF (fallback when ffmpeg unavailable).
fn save_as_gif(frames: &[CapturedFrame], fps: u32, output_path: &Path) -> Result<(), String> {
    let first = frames.first().ok_or("No frames")?;
    let width = first.image.width() as u16;
    let height = first.image.height() as u16;

    // Scale down for reasonable GIF size
    let scale = if width > 640 {
        640.0 / width as f32
    } else {
        1.0
    };
    let new_w = (width as f32 * scale) as u32;
    let new_h = (height as f32 * scale) as u32;

    let file =
        std::fs::File::create(output_path).map_err(|e| format!("Failed to create file: {e}"))?;

    let mut encoder = gif::Encoder::new(file, new_w as u16, new_h as u16, &[])
        .map_err(|e| format!("GIF encoder error: {e}"))?;

    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(|e| format!("GIF repeat error: {e}"))?;

    for capture in frames {
        let resized = if scale < 1.0 {
            image::imageops::resize(
                &capture.image,
                new_w,
                new_h,
                image::imageops::FilterType::Nearest,
            )
        } else {
            capture.image.clone()
        };

        let (palette, indices) = animation::with_own_palette(resized.as_raw());

        let frame = gif::Frame {
            width: new_w as u16,
            height: new_h as u16,
            delay: gif_frame_delay(fps),
            palette: Some(palette),
            buffer: std::borrow::Cow::Owned(indices),
            ..gif::Frame::default()
        };

        encoder
            .write_frame(&frame)
            .map_err(|e| format!("Failed to write GIF frame: {e}"))?;
    }

    Ok(())
}

fn gif_frame_delay(fps: u32) -> u16 {
    u16::try_from(
        100_u32
            .saturating_add(fps / 2)
            .checked_div(fps.max(1))
            .unwrap_or(1),
    )
    .unwrap_or(u16::MAX)
    .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_written_where_the_person_said() {
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let gif = folder.join("game.gif");
        std::fs::write(&gif, "older").expect("written");
        let place = |name: &str| Format::Animation.place(folder.join(name));
        assert_eq!(place("game.gif"), gif, "the dialog asked about this one");
        assert_eq!(place("game"), folder.join("game-2.gif"));
        assert_eq!(place("game.v2"), folder.join("game.v2.gif"));
        let film = Format::Video.place(folder.join("game.MP4"));
        assert_eq!(film, folder.join("game.MP4"));

        let engine = RecordingEngine::new();
        engine.start();
        let began = engine.lock_inner().start_time;
        engine.keep(began, RgbaImage::new(4, 4));
        engine.stop();
        let saved = engine.save(Format::Animation, &place("game"));
        assert_eq!(saved, Ok(1));
        assert_eq!(std::fs::read(&gif).expect("the older one"), b"older");
        assert!(folder.join("game-2.gif").is_file());
    }

    #[test]
    fn a_late_frame_stays_out_of_the_next_recording() {
        let engine = RecordingEngine::new();
        let frame = || RgbaImage::new(4, 4);
        engine.start();
        let first = engine.lock_inner().start_time;
        assert_eq!(engine.keep(first, frame()), CaptureOutcome::Captured);
        engine.stop();
        assert_eq!(engine.keep(first, frame()), CaptureOutcome::Inactive);
        engine.cancel();
        std::thread::sleep(Duration::from_millis(1));
        engine.start();
        assert_eq!(engine.keep(first, frame()), CaptureOutcome::Inactive);
        assert!(engine.lock_inner().frames.is_empty());
    }

    #[test]
    fn test_recording_engine_state() {
        let engine = RecordingEngine::new();
        assert_eq!(engine.state(), RecordState::Idle);
        engine.start();
        assert_eq!(engine.state(), RecordState::Recording);
        engine.cancel();
        assert_eq!(engine.state(), RecordState::Idle);
    }

    #[test]
    fn capture_downscaling_preserves_aspect_ratio() {
        let frame = RgbaImage::new(2560, 1440);
        let resized = downscale_capture(frame);
        assert_eq!(resized.dimensions(), (1280, 720));
    }

    #[test]
    fn gif_delay_tracks_capture_rate() {
        assert_eq!(gif_frame_delay(10), 10);
        assert_eq!(gif_frame_delay(25), 4);
        assert_eq!(gif_frame_delay(0), 100);
    }

    #[test]
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn linux_capture_commands_prefer_grim_then_maim() {
        let path = std::path::PathBuf::from("/tmp/mujrim-cap.png");
        let commands = linux_capture_commands(&path);
        assert_eq!(commands[0][0], "grim");
        assert_eq!(commands[1][0], "maim");
        assert_eq!(
            commands[2],
            ["import", "-window", "root", "/tmp/mujrim-cap.png"]
        );
        assert!(
            commands
                .iter()
                .all(|command| command.last() == Some(&"/tmp/mujrim-cap.png".into()))
        );
    }

    #[test]
    fn linux_gui_does_not_link_xcap_from_the_manifest() {
        let manifest = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let production = manifest.split("[target.").next().expect("workspace deps");
        assert!(
            !production.contains("xcap"),
            "xcap must stay off the Linux GUI link line"
        );
        assert!(manifest.contains("target_os = \"macos\""));
        assert!(manifest.contains("target_os = \"windows\""));
        assert!(manifest.contains("xcap"));
    }

    #[test]
    fn a_recording_becomes_a_video_or_an_animation() {
        let frames: Vec<_> = (0..4)
            .map(|shade| CapturedFrame {
                image: RgbaImage::from_pixel(33, 21, image::Rgba([shade * 60, 90, 30, 255])),
            })
            .collect();
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let gif = folder.join("screen.gif");
        save_as_gif(&frames, 10, &gif).expect("a GIF");
        assert!(
            std::fs::read(&gif)
                .expect("the file")
                .starts_with(b"GIF89a")
        );
        if video::is_possible() {
            let film = folder.join("screen.mp4");
            save_as_video(&frames, 10, &film).expect("a video");
            assert_eq!(&std::fs::read(&film).expect("the file")[4..8], b"ftyp");
        }
    }
}
