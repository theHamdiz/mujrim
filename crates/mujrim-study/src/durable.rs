//! Crash-safe file commits: stage, fsync, then rename over the destination.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;

static STAGE_TICK: AtomicU64 = AtomicU64::new(0);

pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
    }
    let temporary = staging_path(path);
    let written = stage(&temporary, contents).and_then(|()| {
        replace(&temporary, path)
            .map_err(|error| format!("failed to commit {}: {error}", path.display()))
    });
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn stage(temporary: &Path, contents: &[u8]) -> Result<(), String> {
    let failed = |what, error| format!("failed to {what} {}: {error}", temporary.display());
    let mut file = File::create(temporary).map_err(|error| failed("stage", error))?;
    file.write_all(contents)
        .map_err(|error| failed("write", error))?;
    file.sync_all().map_err(|error| failed("sync", error))
}

/// Puts `new` in the place of `path` in one step, so that there is always a whole file. Windows
/// refuses while somebody else has the old one open, which a virus scanner does for a moment.
fn replace(new: &Path, path: &Path) -> io::Result<()> {
    let mut patience = if cfg!(windows) { 50 } else { 0 };
    loop {
        match fs::rename(new, path) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && patience > 0 => {
                patience -= 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

pub fn atomic_write_text(path: &Path, contents: &str) -> Result<(), String> {
    atomic_write(path, contents.as_bytes())
}

pub fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// Reads a JSON file of our own to show what is in it. Whatever cannot be read counts as empty, so
/// nothing may be saved over the file on this ground: see [`read_to_change`].
pub fn read_to_show<T: Default + DeserializeOwned>(path: &Path) -> T {
    let bytes = fs::read(path).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Reads a JSON file of our own that is going to be written again. Only one that is not there is empty.
/// One that makes no sense is put aside first, and one that the system does not let us read is an
/// error.
pub fn read_to_change<T: Default + DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => return Err(format!("{} could not be read: {error}", path.display())),
    };
    serde_json::from_slice(&bytes).or_else(|why| {
        let aside = put_aside(path)?;
        eprintln!(
            "{} could not be understood ({why}) and is kept as {}.",
            path.display(),
            aside.display()
        );
        Ok(T::default())
    })
}

/// Renames a file to `<name>.broken`, or to the first of `<name>.broken.2`, `<name>.broken.3`… that
/// is free.
pub fn put_aside(path: &Path) -> Result<PathBuf, String> {
    let names = std::iter::once(".broken".to_owned())
        .chain((2..1000).map(|number| format!(".broken.{number}")));
    let aside = names
        .map(|ending| sidecar_path(path, &ending))
        .find(|aside| fs::symlink_metadata(aside).is_err())
        .ok_or_else(|| format!("{} is damaged", path.display()))?;
    replace(path, &aside)
        .map(|()| aside)
        .map_err(|error| format!("{} is damaged and stays: {error}", path.display()))
}

pub fn remove_file(path: &Path) {
    let _ = fs::remove_file(path);
    remove_staging_files(path);
}

pub fn sidecar_path(output: &Path, suffix: &str) -> PathBuf {
    let name = output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "job".to_owned());
    output.with_file_name(format!("{name}{suffix}"))
}

fn staging_path(path: &Path) -> PathBuf {
    let tick = STAGE_TICK.fetch_add(1, Ordering::Relaxed);
    // The window and the tools write the same files.
    let process = std::process::id();
    sidecar_path(path, &format!(".tmp.{process}.{tick}"))
}

fn remove_staging_files(path: &Path) {
    let Some(name) = path.file_name() else {
        return;
    };
    let prefix = format!("{}.tmp.", name.to_string_lossy());
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "mujrim-durable-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn atomic_write_replaces_the_destination_and_clears_staging() {
        let path = unique_path("replace");
        atomic_write_text(&path, "first").expect("write first");
        atomic_write_text(&path, "second").expect("write second");
        assert_eq!(read_text(&path).as_deref(), Some("second"));
        assert!(!staging_path(&path).exists());
        remove_file(&path);
    }

    #[test]
    fn sidecar_path_keeps_the_original_file_name() {
        assert_eq!(
            sidecar_path(Path::new("data.txt"), ".job"),
            PathBuf::from("data.txt.job")
        );
    }

    #[test]
    fn atomic_write_survives_parallel_commits() {
        let path = unique_path("parallel");
        std::thread::scope(|scope| {
            for index in 0..32 {
                let path = path.clone();
                scope.spawn(move || {
                    atomic_write_text(&path, &format!("w{index}")).expect("parallel commit");
                });
            }
        });
        let text = read_text(&path).expect("final sidecar");
        assert!(text.starts_with('w'), "{text}");
        remove_file(&path);
    }
    fn beside(path: &Path) -> Vec<String> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let entries = fs::read_dir(path.parent().unwrap()).unwrap().flatten();
        let mut names = entries
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter_map(|other| other.strip_prefix(&name).map(str::to_owned))
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn a_write_that_fails_leaves_nothing_behind() {
        let path = unique_path("refused");
        fs::create_dir_all(path.join("full")).expect("a folder");
        assert!(
            atomic_write_text(&path, "text").is_err(),
            "a folder stands there"
        );
        assert_eq!(beside(&path), [""]);
        fs::remove_dir_all(path).expect("cleaned");
    }

    #[test]
    fn only_a_file_that_is_not_there_is_empty() {
        let path = unique_path("kept");
        assert_eq!(read_to_change::<u32>(&path), Ok(0));
        atomic_write_text(&path, "7").unwrap();
        assert_eq!(read_to_change::<u32>(&path), Ok(7));

        for (broken, kept) in [(&b"seven"[..], ".broken"), (b"\xff7", ".broken.2")] {
            fs::write(&path, broken).unwrap();
            assert_eq!(read_to_show::<u32>(&path), 0);
            assert!(path.exists(), "looking changes nothing");
            assert_eq!(read_to_change::<u32>(&path), Ok(0));
            assert!(!path.exists());
            assert_eq!(fs::read(sidecar_path(&path, kept)).unwrap(), broken);
        }
        assert_eq!(beside(&path), [".broken", ".broken.2"]);
        fs::remove_file(sidecar_path(&path, ".broken")).unwrap();
        fs::remove_file(sidecar_path(&path, ".broken.2")).unwrap();

        // A folder cannot be read as a file.
        fs::create_dir(&path).unwrap();
        assert!(read_to_change::<u32>(&path).is_err());
        assert!(path.is_dir());
        fs::remove_dir(path).unwrap();
    }
}
