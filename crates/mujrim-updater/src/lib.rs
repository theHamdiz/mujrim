//! Mujrim Updater Library
//!
//! Provides reusable functionality for:
//! - Syzygy tablebase downloading (3-7 piece)
//! - NNUE network downloading (Akimbo, Stockfish, Viridithas, Alexandria)
//! - Engines of other authors
//! - Staged training-data downloads
//! - Published games of a player on Lichess and Chess.com
//! - Releases of Mujrim itself

pub mod corpus;
pub mod datasets;
pub mod dates;
pub mod desktop;
pub mod download;
pub mod engines;
pub mod games;
pub mod nnue;
pub mod packages;
pub mod progress;
pub mod setup;
pub mod syzygy;
#[cfg(windows)]
pub mod windows;

use std::path::{Path, PathBuf};

use mujrim_protocols::catalog::{app_data_folder, program_folder};

/// Where files called `name` belong: in the folder that `variable` gives, beside an app that came
/// with its networks, or under the working directory for a build of the sources. An app of macOS
/// has its data folder for them.
fn packaged_folder(name: &str, variable: &str) -> PathBuf {
    if let Some(path) = std::env::var_os(variable) {
        return PathBuf::from(path);
    }
    let executable = std::env::current_exe().ok();
    beside_package(name, executable.as_deref()).unwrap_or_else(|| PathBuf::from(name))
}

fn beside_package(name: &str, executable: Option<&Path>) -> Option<PathBuf> {
    let executable = executable?;
    let folder = program_folder(executable)?;
    let networks = folder.join(nnue::DEFAULT_NNUE_DIR);
    networks
        .is_dir()
        .then(|| app_data_folder(executable).unwrap_or(folder).join(name))
}

/// The folder `name` in the app of macOS that runs now.
fn inside_app(name: &str) -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    app_data_folder(&executable)?;
    Some(program_folder(&executable)?.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packaged_app_keeps_downloads_beside_itself() {
        let root = std::env::temp_dir().join(format!("mujrim-package-{}", std::process::id()));
        let app = root.join("mujrim-hub");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(beside_package("syzygy", Some(&app)), None);
        std::fs::create_dir_all(root.join("nnue")).unwrap();
        let found = beside_package("syzygy", Some(&app));
        assert_eq!(found, Some(root.join("syzygy")));

        let contents = root.join("Mujrim Hub.app/Contents");
        std::fs::create_dir_all(contents.join("Resources/nnue")).unwrap();
        for app in ["MacOS/mujrim-hub", "Resources/mujrim-updater"] {
            let found = beside_package("syzygy", Some(&contents.join(app)));
            // Without a home there is no better place.
            let outside = found.is_some_and(|found| !found.starts_with(&root));
            assert_eq!(outside, std::env::var_os("HOME").is_some());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
