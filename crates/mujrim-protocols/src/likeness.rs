//! Players that are a file instead of a program: what Ateed has learned about how somebody plays.
//! Started as an engine, such a file is given to Ateed.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::catalog;

/// How these files end.
pub const EXTENSION: &str = "likeness";
/// The engine that plays them, and has made them.
pub const ENGINE: &str = "mujrim-ateed";

/// The first line of a file that this version of the engine can play.
pub const TITLE: &str = "Mujrim likeness 2";
/// The option for the speed of a game, when more is known about it than the clock says.
pub const SPEED_OPTION: &str = "LikenessSpeed";

/// Whether `path` was made by a version that wrote these files as this one does.
pub fn is_current(path: &Path) -> bool {
    let mut title = [0; TITLE.len()];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut title));
    read.is_ok() && title == TITLE.as_bytes()
}

pub fn is_likeness(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
}

/// The program to start for the player at `path`, and its arguments.
pub fn launch(path: &Path, args: &[String]) -> Result<(PathBuf, Vec<String>), String> {
    launch_with(path, args, || catalog::find_engine(ENGINE))
}

fn launch_with(
    path: &Path,
    args: &[String],
    engine: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<(PathBuf, Vec<String>), String> {
    if !is_likeness(path) {
        return Ok((path.to_path_buf(), args.to_vec()));
    }
    if !path.is_file() {
        return Err(format!("{} is not there any more", path.display()));
    }
    let engine = engine().map_err(|error| format!("Ateed has to play this one: {error}"))?;
    let mut all = vec![
        "--option".to_owned(),
        format!("Likeness={}", path.display()),
    ];
    all.extend_from_slice(args);
    Ok((engine, all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_likeness_is_played_by_ateed_and_an_engine_by_itself() {
        let engine = || Ok(PathBuf::from("/engines/mujrim-ateed"));
        let args = ["--quiet".to_owned()];
        let program = Path::new("/engines/stockfish");
        let started = launch_with(program, &args, || Err("nobody asks".to_owned()));
        assert_eq!(started, Ok((program.to_path_buf(), args.to_vec())));

        let folder = std::env::temp_dir().join(format!("mujrim-likeness-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let ada = folder.join("Like Ada.likeness");
        assert!(launch_with(&ada, &args, engine).is_err(), "not there yet");
        std::fs::write(&ada, "").expect("a file");
        let (program, all) = launch_with(&ada, &args, engine).expect("Ateed");
        assert_eq!(program, Path::new("/engines/mujrim-ateed"));
        let option = format!("Likeness={}", ada.display());
        assert_eq!(all, ["--option", &option, "--quiet"]);
        let missing = launch_with(&ada, &args, || Err("it is missing".to_owned()));
        assert!(missing.is_err_and(|error| error.contains("it is missing")));
        std::fs::remove_dir_all(folder).expect("cleaned");
    }
}
