//! Entries in the menu of a Linux desktop. A desktop also takes the icon of a window from the
//! entry that is named like the window.

use std::path::{Path, PathBuf};
use std::{fs, io};

/// The name of the app's windows and of its entry.
pub const APP_ID: &str = "mujrim";
/// What people call the app.
pub const APP_NAME: &str = "Mujrim Hub";
pub const APP_COMMENT: &str = "Play, learn and analyse chess";

/// The icon of the app, 256 pixels wide.
pub const ICON: &[u8] = include_bytes!("../../../assets/branding/mujrim-256.png");

fn entry_file(data: &Path, id: &str) -> PathBuf {
    data.join("applications").join(format!("{id}.desktop"))
}

fn icon_file(data: &Path) -> PathBuf {
    data.join("icons/hicolor/256x256/apps")
        .join(format!("{APP_ID}.png"))
}

/// Writes the entry `id` for `program` and the icon below `data`, the folder for the data of
/// applications.
pub fn add(data: &Path, id: &str, name: &str, comment: &str, program: &Path) -> io::Result<()> {
    write_if_other(&icon_file(data), ICON)?;
    let entry = entry(id, name, comment, program);
    write_if_other(&entry_file(data, id), entry.as_bytes())?;
    tell_desktops(data);
    Ok(())
}

/// Takes the app out of the menu, with the folders that are empty without it.
pub fn remove_app(data: &Path) -> io::Result<()> {
    for file in app_files(data) {
        match fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        for folder in file.ancestors().skip(1).take_while(|at| *at != data) {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }
    tell_desktops(data);
    Ok(())
}

/// Menus and searches look at these folders by themselves. Two kinds of lists beside them do not:
/// one of the entries, which a program of the desktop makes, and one of the icons, which counts as
/// old once its folder is newer. Where there is none of them, nothing is lost.
fn tell_desktops(data: &Path) {
    let quiet = std::process::Stdio::null;
    let entries = data.join("applications");
    if entries.is_dir() {
        let _ = std::process::Command::new("update-desktop-database")
            .arg(entries)
            .stdout(quiet())
            .stderr(quiet())
            .status();
    }
    if let Ok(icons) = fs::File::open(data.join("icons/hicolor")) {
        let _ = icons.set_modified(std::time::SystemTime::now());
    }
}

/// Adds the app unless a copy that is still there has an entry already.
pub fn add_app_once(data: &Path, program: &Path) -> io::Result<()> {
    write_if_other(&icon_file(data), ICON)?;
    let known = fs::read_to_string(entry_file(data, APP_ID))
        .is_ok_and(|entry| program_of(&entry).is_some_and(|program| program.is_file()));
    if known {
        return Ok(());
    }
    add(data, APP_ID, APP_NAME, APP_COMMENT, program)
}

/// Whether the entry of the app starts `program`.
pub fn starts(data: &Path, program: &Path) -> bool {
    fs::read_to_string(entry_file(data, APP_ID))
        .is_ok_and(|entry| program_of(&entry).as_deref() == Some(program))
}

/// The files that belong to the app below `data`.
pub fn app_files(data: &Path) -> [PathBuf; 2] {
    [entry_file(data, APP_ID), icon_file(data)]
}

fn entry(id: &str, name: &str, comment: &str, program: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         GenericName=Chess\n\
         Comment={comment}\n\
         Exec={}\n\
         Icon={APP_ID}\n\
         StartupWMClass={id}\n\
         Categories=Game;BoardGame;\n\
         Keywords=chess;analysis;review;puzzles;openings;endgame;engine;pgn;uci;lichess;\n\
         Terminal=false\n",
        quoted(&program.display().to_string())
    )
}

/// `path` as the value of `Exec`, which has two layers of escapes.
fn quoted(path: &str) -> String {
    let mut text = String::from("\"");
    for letter in path.chars() {
        match letter {
            '\\' => text.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                text.push_str(r"\\");
                text.push(letter);
            }
            '%' => text.push_str("%%"),
            _ => text.push(letter),
        }
    }
    text.push('"');
    text
}

/// The program that an entry made here starts.
fn program_of(entry: &str) -> Option<PathBuf> {
    let value = entry.lines().find_map(|line| line.strip_prefix("Exec="))?;
    let Some(value) = value.strip_prefix('"') else {
        return Some(value.into());
    };
    let plain = value
        .strip_suffix('"')?
        .replace(r"\\\\", "\0")
        .replace(r"\\", "")
        .replace('\0', r"\")
        .replace("%%", "%");
    Some(plain.into())
}

/// Replaces the file by renaming, so that a desktop never reads half of it.
fn write_if_other(path: &Path, contents: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|before| before == contents) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let staged = path.with_extension(format!("{}.new", std::process::id()));
    fs::write(&staged, contents)?;
    fs::rename(&staged, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn the_entry_is_named_like_the_window_and_has_the_icon() {
        let data = folder("desktop-entry");
        add(&data, APP_ID, APP_NAME, APP_COMMENT, Path::new("/opt/m/ui")).expect("written");
        let text = fs::read_to_string(data.join("applications/mujrim.desktop")).expect("entry");
        for line in [
            "Name=Mujrim Hub",
            "Exec=\"/opt/m/ui\"",
            "Icon=mujrim",
            "StartupWMClass=mujrim",
        ] {
            assert!(text.lines().any(|have| have == line), "{line} in {text}");
        }
        let [entry, icon] = app_files(&data);
        assert!(entry.is_file());
        assert!(fs::read(icon).expect("icon").starts_with(b"\x89PNG"));

        // The entry of another program stays, and so does its folder.
        fs::write(data.join("applications/other.desktop"), "").expect("another entry");
        remove_app(&data).expect("removed");
        assert!(!data.join("icons").exists());
        let left = fs::read_dir(data.join("applications")).expect("the folder");
        assert!(
            left.flatten()
                .all(|file| file.file_name() != "mujrim.desktop")
        );
        assert!(data.join("applications/other.desktop").is_file());
        remove_app(&data).expect("nothing to do");
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn an_entry_stays_while_its_program_is_there() {
        let data = folder("desktop-once");
        fs::create_dir_all(&data).expect("folder");
        let (first, second) = (data.join("a 100% $x"), data.join("b"));
        fs::write(&first, "").expect("program");
        let started = || {
            let text = fs::read_to_string(entry_file(&data, APP_ID)).expect("entry");
            program_of(&text).expect("program")
        };
        add_app_once(&data, &first).expect("added");
        assert_eq!(started(), first);
        add_app_once(&data, &second).expect("kept");
        assert_eq!(started(), first);
        fs::remove_file(&first).expect("removed");
        add_app_once(&data, &second).expect("replaced");
        assert_eq!(started(), second);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn strange_paths_survive_the_escapes() {
        for path in ["/a b/c", "/a%20b", r"/back\slash", "/say \"hi\"", "/`x`$y"] {
            let text = entry("x", "X", "", Path::new(path));
            assert_eq!(program_of(&text).as_deref(), Some(Path::new(path)));
        }
        assert_eq!(quoted("/$"), r#""/\\$""#);
    }
}
