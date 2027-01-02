//! Checkpoints that are either complete or not there at all.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::stream::Cursor;

const PREFIX: &str = "checkpoint-";
const STATE: &str = "state.json";
const PARTIAL: &str = "checkpoint.partial";
/// Older checkpoints are deleted, except every tenth of those saved.
const KEPT: usize = 3;

/// Where a training run stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Finished superbatches.
    pub superbatch: usize,
    pub positions: u64,
    pub cursor: Cursor,
}

fn numbered(run: &Path) -> io::Result<Vec<(usize, PathBuf)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(run)? {
        let path = entry?.path();
        let number = path
            .file_name()
            .and_then(|name| name.to_str()?.strip_prefix(PREFIX)?.parse().ok());
        if let Some(number) = number.filter(|_| path.join(STATE).is_file()) {
            found.push((number, path));
        }
    }
    found.sort_unstable();
    Ok(found)
}

/// The newest checkpoint of a run.
pub fn latest(run: &Path) -> Result<Option<(PathBuf, State)>, String> {
    let named = |error: io::Error| format!("{}: {error}", run.display());
    let Some((_, path)) = numbered(run).map_err(named)?.pop() else {
        return Ok(None);
    };
    let content = fs::read(path.join(STATE)).map_err(named)?;
    let state =
        serde_json::from_slice(&content).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Some((path, state)))
}

/// Saves a checkpoint. `write` puts its files into the directory it is given,
/// which gets its final name only once everything is on the disk.
pub fn save(
    run: &Path,
    state: &State,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let named = |error: io::Error| format!("cannot save a checkpoint: {error}");
    let partial = run.join(PARTIAL);
    if partial.exists() {
        fs::remove_dir_all(&partial).map_err(named)?;
    }
    fs::create_dir_all(&partial).map_err(named)?;
    write(&partial)?;
    let content = serde_json::to_vec_pretty(state).map_err(|error| error.to_string())?;
    fs::write(partial.join(STATE), content).map_err(named)?;
    for entry in fs::read_dir(&partial).map_err(named)? {
        sync(&entry.map_err(named)?.path()).map_err(named)?;
    }
    sync(&partial).map_err(named)?;

    let path = run.join(format!("{PREFIX}{:06}", state.superbatch));
    if path.exists() {
        fs::remove_dir_all(&path).map_err(named)?;
    }
    fs::rename(&partial, &path).map_err(named)?;
    sync(run).map_err(named)?;
    prune(run).map_err(named)?;
    Ok(path)
}

/// Keeps a checkpoint of another run, which deletes its older ones. Where it can, this takes no
/// room: both names stand for the same files, and nothing ever writes into those.
pub fn adopt(from: &Path, to: &Path) -> Result<(), String> {
    let named = |error: io::Error| format!("{}: {error}", from.display());
    let partial = to.with_extension("partial");
    if partial.exists() {
        fs::remove_dir_all(&partial).map_err(named)?;
    }
    fs::create_dir_all(&partial).map_err(named)?;
    for entry in fs::read_dir(from).map_err(named)? {
        let entry = entry.map_err(named)?;
        let copy = partial.join(entry.file_name());
        if fs::hard_link(entry.path(), &copy).is_err() {
            fs::copy(entry.path(), &copy).map_err(named)?;
            sync(&copy).map_err(named)?;
        }
    }
    sync(&partial).map_err(named)?;
    if to.exists() {
        fs::remove_dir_all(to).map_err(named)?;
    }
    fs::rename(&partial, to).map_err(named)
}

/// Writes a file so that it is either whole or not there.
pub fn write(path: &Path, content: &[u8]) -> Result<(), String> {
    let named = |error: io::Error| format!("{}: {error}", path.display());
    let partial = path.with_extension("partial");
    fs::write(&partial, content).map_err(named)?;
    sync(&partial).map_err(named)?;
    fs::rename(&partial, path).map_err(named)
}

/// What the file says, or `wanted`, which is then written down. So a plan is fixed when something
/// begins, and the same one counts when it goes on.
pub fn keep<T>(path: &Path, wanted: impl FnOnce() -> Result<T, String>) -> Result<T, String>
where
    T: Serialize + DeserializeOwned,
{
    let named = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    match fs::read(path) {
        Ok(content) => serde_json::from_slice(&content).map_err(|error| named(&error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let wanted = wanted()?;
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder).map_err(|error| named(&error))?;
            }
            let content = serde_json::to_vec_pretty(&wanted).map_err(|error| named(&error))?;
            write(path, &content)?;
            Ok(wanted)
        }
        Err(error) => Err(named(&error)),
    }
}

/// Waits until a file or directory is on the disk.
pub fn sync(path: &Path) -> io::Result<()> {
    // Windows cannot open directories, and keeps them safe by itself.
    if cfg!(windows) && path.is_dir() {
        return Ok(());
    }
    updater::download::sync_file(path)
}

fn prune(run: &Path) -> io::Result<()> {
    let mut found = numbered(run)?;
    found.truncate(found.len().saturating_sub(KEPT));
    for (number, path) in found {
        if number % 10 != 0 {
            fs::remove_dir_all(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(superbatch: usize) -> State {
        State {
            superbatch,
            positions: superbatch as u64 * 100,
            cursor: Cursor {
                files: vec!["a.binpack".into()],
                pass: 1,
                block: 2,
                used: 3,
            },
        }
    }

    #[test]
    fn only_complete_checkpoints_count() {
        let run = std::env::temp_dir().join(format!("mujrim-checkpoint-{}", std::process::id()));
        fs::create_dir_all(&run).unwrap();
        assert_eq!(latest(&run).unwrap(), None);

        let write =
            |directory: &Path| fs::write(directory.join("weights"), "x").map_err(|e| e.to_string());
        for superbatch in 8..=15 {
            save(&run, &state(superbatch), write).unwrap();
        }
        let numbers: Vec<_> = numbered(&run)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(numbers, [10, 13, 14, 15]);

        // A failure while writing leaves the last one in place.
        assert!(save(&run, &state(16), |_| Err("no space".to_owned())).is_err());
        fs::create_dir(run.join("checkpoint-000017")).unwrap();
        let (path, found) = latest(&run).unwrap().unwrap();
        assert_eq!(found, state(15));
        assert!(path.join("weights").is_file());
        // And does not stand in the way of the next.
        save(&run, &state(16), write).unwrap();
        assert_eq!(latest(&run).unwrap().unwrap().1, state(16));
        fs::remove_dir_all(&run).unwrap();
    }

    #[test]
    fn an_adopted_checkpoint_outlives_its_run() {
        let run = std::env::temp_dir().join(format!("mujrim-adopt-{}", std::process::id()));
        let path = save(&run, &state(4), |folder| {
            fs::write(folder.join("weights"), "some").map_err(|error| error.to_string())
        })
        .unwrap();
        let copy = run.join("student");
        adopt(&path, &copy).unwrap();
        // Once more after it was interrupted.
        fs::create_dir_all(run.join("student.partial")).unwrap();
        adopt(&path, &copy).unwrap();
        fs::remove_dir_all(&path).unwrap();
        assert_eq!(fs::read(copy.join("weights")).unwrap(), b"some");
        assert!(copy.join(STATE).is_file());
        assert!(adopt(&path, &run.join("other")).is_err());
        fs::remove_dir_all(&run).unwrap();
    }
}
