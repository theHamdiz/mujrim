//! Hands a finished file on: to the clipboard or to a place of its own.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
#[cfg(not(test))]
use std::sync::{LazyLock, Mutex};

use super::{Film, Format};
use crate::app_core::storage;

/// How many files are kept. What is on the clipboard has to stay for as long as it may be pasted.
const KEPT: usize = 8;

/// The folder with what was made to be shared.
fn folder() -> PathBuf {
    storage::data_dir().join("shared")
}

/// A name for the file that says whose game it is.
pub fn file_name(film: &Film, format: Format) -> String {
    let part = |name: &str| {
        let words: Vec<String> = name
            .split(|letter: char| !letter.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        words.join("-").chars().take(40).collect::<String>()
    };
    let (white, black) = (part(&film.white), part(&film.black));
    let names = if white.is_empty() || black.is_empty() {
        "mujrim-game".to_owned()
    } else {
        format!("{white}-vs-{black}")
    };
    format!("{names}.{}", format.extension())
}

/// A free place for a new file. The oldest files make room for it.
pub fn place(film: &Film, format: Format) -> Result<PathBuf, String> {
    let folder = folder();
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("{} could not be made: {error}", folder.display()))?;
    let mut old: Vec<_> = std::fs::read_dir(&folder)
        .map_err(|error| format!("{} could not be read: {error}", folder.display()))?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
        })
        .collect();
    old.sort();
    let spare = (old.len() + 1).saturating_sub(KEPT);
    for (_, path) in old.iter().take(spare) {
        // Each game has a folder of its own, so that two games of the same players can wait.
        let _ = std::fs::remove_dir_all(path);
    }
    // What was copied once must not become another game, so no number comes back.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let own = std::iter::repeat_with(|| NEXT.fetch_add(1, Ordering::Relaxed))
        .map(|number| folder.join(format!("{}-{number}", std::process::id())))
        .find(|path| !path.exists())
        .ok_or("there is no room for a file")?;
    std::fs::create_dir(&own)
        .map_err(|error| format!("{} could not be made: {error}", own.display()))?;
    Ok(own.join(file_name(film, format)))
}

/// Tests leave the clipboard of the person alone.
#[cfg(test)]
pub fn copy(path: &Path, _: Format) -> Result<(), String> {
    std::fs::metadata(path)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// On some systems what was copied is gone when its owner is.
#[cfg(not(test))]
static CLIPBOARD: LazyLock<Mutex<Option<arboard::Clipboard>>> =
    LazyLock::new(|| Mutex::new(arboard::Clipboard::new().ok()));

/// Puts a file on the clipboard. A picture can be pasted into a text or a drawing, other files
/// wherever files can be dropped.
#[cfg(not(test))]
pub fn copy(path: &Path, format: Format) -> Result<(), String> {
    let mut clipboard = CLIPBOARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let clipboard = clipboard
        .as_mut()
        .ok_or("This system gives no clipboard. Save the file instead.")?;
    let copied = if format == Format::Picture {
        let picture = image::open(path)
            .map_err(|error| format!("The picture could not be read: {error}"))?
            .to_rgba8();
        clipboard.set_image(arboard::ImageData {
            width: picture.width() as usize,
            height: picture.height() as usize,
            bytes: picture.into_raw().into(),
        })
    } else {
        clipboard.set().file_list(&[path])
    };
    copied.map_err(|error| format!("It could not be copied: {error}"))
}

/// Copies the file to where a person wants it.
pub fn save(path: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(path, to)
        .map(|_| ())
        .map_err(|error| format!("{} could not be written: {error}", to.display()))
}

#[cfg(test)]
mod tests {
    use super::super::tests::fools_mate;
    use super::*;

    #[test]
    fn a_file_is_named_after_the_players() {
        let mut film = Film::new(fools_mate()).expect("a game");
        assert_eq!(file_name(&film, Format::Gif), "Ada-vs-Bo-Cy.gif");
        film.white = "../..".to_owned();
        assert_eq!(file_name(&film, Format::Video), "mujrim-game.mp4");
    }

    #[test]
    fn every_file_has_its_place_and_old_ones_go() {
        let film = Film::new(fools_mate()).expect("a game");
        let mut places = Vec::new();
        for _ in 0..KEPT + 3 {
            let place = place(&film, Format::Picture).expect("a place");
            std::fs::write(&place, b"picture").expect("a file");
            places.push(place);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let left: Vec<_> = places.iter().filter(|place| place.is_file()).collect();
        assert_eq!(left.len(), KEPT);
        assert!(places.last().is_some_and(|last| last.is_file()));
        assert!(!places[0].exists());
    }
}
