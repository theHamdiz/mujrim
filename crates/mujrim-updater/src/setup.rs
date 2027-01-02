//! Installing for one person: the package in its folder, commands for the terminal, and the app in
//! the menu of the system. `install.sh`, or `install.ps1` on Windows, downloads and unpacks a
//! release and leaves the rest to this.

use std::path::{Path, PathBuf};
use std::{fs, io};

#[cfg(not(any(windows, target_os = "macos")))]
use crate::desktop;
use crate::packages::{self, DOWNLOADS};
#[cfg(windows)]
use crate::windows;

/// Lies in the folder that the scripts download to, which has the name of the package with
/// `.download` behind it. A folder without it belongs to somebody else.
const DOWNLOADED_BY_US: &str = ".mujrim-download";

/// Stands in every command that is written here, so that others are never replaced.
#[cfg(unix)]
const MARK: &str = "# Starts Mujrim. Written by mujrim-updater.";

#[cfg(unix)]
const COMMANDS: [&str; 5] = [
    "mujrim",
    "mujrim-ateed",
    "mujrim-tooling",
    "mujrim-hub",
    "mujrim-updater",
];

/// Where things go outside the folder of the package.
pub struct Places {
    /// The folder with the commands of the person.
    #[cfg(unix)]
    commands: PathBuf,
    /// What lists the app in the menu. macOS finds it in the folder `Applications` by itself.
    #[cfg(not(target_os = "macos"))]
    menu: PathBuf,
    /// Where Windows keeps its list of installed apps.
    #[cfg(windows)]
    registry: String,
    /// What the system and the programs wrote for themselves and make anew.
    traces: Vec<PathBuf>,
    /// The games, the settings and the downloads of the person.
    belongings: Vec<PathBuf>,
}

impl Places {
    /// Those of the person who runs this program.
    pub fn of_this_person() -> Result<Self, String> {
        let folder = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        #[cfg(windows)]
        return {
            let roaming = folder("APPDATA").ok_or("APPDATA is not set")?;
            let local = folder("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
            Ok(Self {
                menu: roaming.join(r"Microsoft\Windows\Start Menu\Programs"),
                registry: windows::REGISTRY.to_owned(),
                traces: Vec::new(),
                belongings: vec![local.join("Mujrim"), roaming.join("mujrim")],
            })
        };
        #[cfg(unix)]
        {
            let home = folder("HOME").ok_or("HOME is not set")?;
            let or = |name, place: &str| folder(name).unwrap_or_else(|| home.join(place));
            let cache = or("XDG_CACHE_HOME", ".cache").join("mujrim");
            #[cfg(target_os = "macos")]
            return {
                let library = home.join("Library");
                let id = "com.mujrim.app";
                Ok(Self {
                    commands: home.join(".local/bin"),
                    traces: vec![
                        cache,
                        library.join("Caches").join(id),
                        library.join("HTTPStorages").join(id),
                        library.join(format!("Preferences/{id}.plist")),
                        library.join(format!("Saved Application State/{id}.savedState")),
                    ],
                    belongings: vec![
                        library.join("Application Support/Mujrim"),
                        library.join("Application Support/mujrim"),
                    ],
                })
            };
            #[cfg(not(target_os = "macos"))]
            {
                let data = or("XDG_DATA_HOME", ".local/share");
                Ok(Self {
                    commands: home.join(".local/bin"),
                    traces: vec![cache],
                    belongings: vec![
                        data.join("Mujrim"),
                        or("XDG_CONFIG_HOME", ".config").join("mujrim"),
                    ],
                    menu: data,
                })
            }
        }
    }

    /// Where the app keeps the games of the person and what was downloaded for it.
    pub fn data(&self) -> &Path {
        &self.belongings[0]
    }

    /// Where the app keeps the engines that were downloaded for it.
    pub fn engines(&self) -> PathBuf {
        self.data().join("engines")
    }

    /// Moves the unpacked package `new` to `home` and makes it known to the system.
    pub fn install(&self, new: &Path, home: &Path, version: &str) -> Result<Installed, String> {
        if !new.join("License.md").is_file() {
            return Err(format!("{} is not a package of Mujrim", new.display()));
        }
        packages::check_place(home)?;
        let files = packages::put(new, home, self.data())
            .map_err(|error| format!("{}: {error}", home.display()))?;
        let mut done = self.make_known(home, version)?;
        done.files = files;
        Ok(done)
    }

    /// Adds the commands and the entry in the menu, or renews them after an update. What cannot be
    /// done is told and stops nothing.
    pub fn make_known(&self, home: &Path, version: &str) -> Result<Installed, String> {
        let home = home
            .canonicalize()
            .map_err(|error| format!("{}: {error}", home.display()))?;
        let mut done = Installed::default();
        #[cfg(unix)]
        {
            done.folder = self.commands.clone();
            done.commands = self.add_commands(&home, &mut done.remarks);
        }
        if let Err(error) = self.enter_menu(&home, version) {
            let remark = format!("The app is not in the menu: {error}");
            done.remarks.push(remark);
        }
        Ok(done)
    }

    /// Takes the package in `home` off this computer, with everything that it wrote for itself.
    /// With `everything` the games, the settings and the downloads of the person go as well.
    /// Returns what stays.
    pub fn remove(&self, home: &Path, everything: bool) -> Result<Vec<PathBuf>, String> {
        if !packages::is_installed(home) {
            return Err(format!("Mujrim is not installed in {}", home.display()));
        }
        let home = home.canonicalize().unwrap_or_else(|_| home.to_owned());
        // An app that runs would write its settings again when it is closed.
        let app = program(&home, "mujrim-hub");
        if app.is_some_and(|app| packages::runs(&app)) {
            return Err("Mujrim is open. Close it first.".to_owned());
        }
        self.leave(&home)
            .map_err(|error| format!("The menu or the commands: {error}"))?;
        let mut gone = self.traces.clone();
        // The scripts download beside the package.
        let arriving = home.with_added_extension("download");
        if arriving.join(DOWNLOADED_BY_US).is_file() {
            gone.push(arriving);
        }
        if everything {
            gone.extend(DOWNLOADS.map(|name| home.join(name)));
            gone.extend_from_slice(&self.belongings);
        } else {
            packages::keep_downloads(&home, self.data())
                .map_err(|error| format!("Your downloads could not be kept: {error}"))?;
        }
        packages::clear(&home);
        for path in &gone {
            delete(path).map_err(|error| format!("{}: {error}", path.display()))?;
        }
        let _ = fs::remove_dir(&home);
        #[cfg(windows)]
        windows::delete_what_was_set_aside();
        let mut left = self.belongings.clone();
        left.push(home);
        left.retain(|path| path.exists());
        Ok(left)
    }

    #[cfg(unix)]
    fn add_commands(&self, home: &Path, remarks: &mut Vec<String>) -> Vec<&'static str> {
        let mut added = Vec::new();
        for name in COMMANDS {
            let Some(program) = program(home, name) else {
                continue;
            };
            match self.add_command(name, &program) {
                Ok(()) => added.push(name),
                Err(error) => remarks.push(format!("The command {name}: {error}")),
            }
        }
        added
    }

    /// A script and not a link: programs look for their networks beside themselves, and macOS
    /// tells them the place of the link.
    #[cfg(unix)]
    fn add_command(&self, name: &str, program: &Path) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let path = self.commands.join(name);
        if path.symlink_metadata().is_ok() && !is_ours(&path) {
            return Err(io::Error::other(format!(
                "{} is something else and was left alone",
                path.display()
            )));
        }
        fs::create_dir_all(&self.commands)?;
        let program = program.display().to_string().replace('\'', r"'\''");
        let new = path.with_extension("new");
        fs::write(
            &new,
            format!("#!/bin/sh\n{MARK}\nexec '{program}' \"$@\"\n"),
        )?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
        fs::rename(new, path)
    }

    #[cfg(unix)]
    fn leave(&self, home: &Path) -> io::Result<()> {
        for name in COMMANDS {
            let path = self.commands.join(name);
            let Some(program) = program(home, name) else {
                continue;
            };
            let here = program.display().to_string().replace('\'', r"'\''");
            if is_ours(&path) && fs::read_to_string(&path)?.contains(&here) {
                fs::remove_file(path)?;
            }
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(app) = program(home, "mujrim-hub")
            && desktop::starts(&self.menu, &app)
        {
            desktop::remove_app(&self.menu)?;
        }
        #[cfg(target_os = "macos")]
        tell_launch_services("-u", home);
        Ok(())
    }

    #[cfg(windows)]
    fn leave(&self, home: &Path) -> io::Result<()> {
        // The entries may be those of another copy, which was installed later.
        if !windows::is_registered(&self.registry, home) {
            return Ok(());
        }
        delete(&windows::shortcut(&self.menu))?;
        windows::unregister(&self.registry)
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn enter_menu(&self, home: &Path, _: &str) -> io::Result<()> {
        let Some(app) = program(home, "mujrim-hub") else {
            return Ok(());
        };
        let (id, name) = (desktop::APP_ID, desktop::APP_NAME);
        desktop::add(&self.menu, id, name, desktop::APP_COMMENT, &app)
    }

    #[cfg(target_os = "macos")]
    #[expect(clippy::unnecessary_wraps, reason = "it can fail on the other systems")]
    fn enter_menu(&self, home: &Path, _: &str) -> io::Result<()> {
        tell_launch_services("-f", home);
        Ok(())
    }

    #[cfg(windows)]
    fn enter_menu(&self, home: &Path, version: &str) -> io::Result<()> {
        let Some(app) = program(home, "mujrim-hub") else {
            return Ok(());
        };
        windows::register(&self.registry, home, version, size_of(home) / 1024)?;
        fs::create_dir_all(&self.menu)?;
        windows::add_shortcut(&windows::shortcut(&self.menu), &app)
    }
}

/// Spotlight and Launchpad find an app after a while. This tells them at once.
#[cfg(target_os = "macos")]
fn tell_launch_services(what: &str, home: &Path) {
    const TOOL: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/\
                        LaunchServices.framework/Support/lsregister";
    let app = home.join("Mujrim Hub.app");
    if app.is_dir() {
        let _ = std::process::Command::new(TOOL).arg(what).arg(app).output();
    }
}

/// Deletes a file or a folder, which may be gone already.
fn delete(path: &Path) -> io::Result<()> {
    let gone = match path.symlink_metadata() {
        Ok(what) if what.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match gone {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The bytes of all files in a folder.
#[cfg(windows)]
fn size_of(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(what) if what.is_dir() => size_of(&entry.path()),
            Ok(what) => what.len(),
            Err(_) => 0,
        })
        .sum()
}

/// What an installation did.
#[derive(Debug, Default)]
pub struct Installed {
    pub files: usize,
    pub commands: Vec<&'static str>,
    /// Where the commands are. Windows has none: a script there opens a window of its own.
    pub folder: PathBuf,
    /// What did not work.
    pub remarks: Vec<String>,
}

#[cfg(unix)]
fn is_ours(command: &Path) -> bool {
    fs::read_to_string(command).is_ok_and(|text| text.contains(MARK))
}

/// A program of the package, wherever this kind of package has it.
#[cfg(windows)]
fn program(home: &Path, name: &str) -> Option<PathBuf> {
    Some(home.join(format!("{name}.exe"))).filter(|program| program.is_file())
}

/// A program of the package, wherever this kind of package has it.
#[cfg(unix)]
fn program(home: &Path, name: &str) -> Option<PathBuf> {
    let bundle = home.join("Mujrim Hub.app/Contents");
    let tools = bundle.join("Resources");
    let root = if tools.is_dir() { &tools } else { home };
    let mut places = vec![root.join(name), bundle.join("MacOS").join(name)];
    let engines = root.join("engines/mujrim/bin");
    let folders = fs::read_dir(engines).into_iter().flatten().flatten();
    // An app for both kinds of Macs has the engines of both.
    let (own, other): (Vec<_>, Vec<_>) = folders.map(|folder| folder.path()).partition(|folder| {
        folder.ends_with(format!(
            "{}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    });
    places.extend(own.into_iter().chain(other).map(|folder| folder.join(name)));
    places.into_iter().find(|place| place.is_file())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A package whose programs say their name and what they were asked.
    fn package(root: &Path, files: &[&str]) -> PathBuf {
        let new = root.join("new");
        for name in files {
            let path = new.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "#!/bin/sh\necho \"${0##*/} $1\"\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(new.join("License.md"), "MIT").unwrap();
        new
    }

    fn start(name: &str) -> (PathBuf, Places) {
        let root = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let places = Places {
            commands: root.join("bin"),
            #[cfg(not(target_os = "macos"))]
            menu: root.join("share"),
            traces: vec![root.join("cache/mujrim")],
            belongings: vec![root.join("share/Mujrim"), root.join("config/mujrim")],
        };
        for folder in places.traces.iter().chain(&places.belongings) {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("file"), "").unwrap();
        }
        (root, places)
    }

    fn said(command: &Path) -> String {
        let out = std::process::Command::new(command).arg("hello").output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    }

    #[test]
    fn a_package_is_installed_and_removed_again() {
        let (root, places) = start("setup");
        // A name that a shell would take apart.
        let home = root.join("it's a $HOME");
        let engine = "engines/mujrim/bin/linux-x86_64/mujrim-ateed";
        let new = package(&root, &["mujrim-hub", "mujrim-updater", engine]);
        let done = places.install(&new, &home, "1.0.0").unwrap();
        assert_eq!(done.files, 4);
        assert_eq!(
            done.commands,
            ["mujrim-ateed", "mujrim-hub", "mujrim-updater"]
        );
        assert!(done.remarks.is_empty(), "{:?}", done.remarks);
        let command = root.join("bin/mujrim-ateed");
        assert_eq!(said(&command), "mujrim-ateed hello\n");

        fs::write(home.join("own.nnue"), "mine").unwrap();
        let home = home.canonicalize().unwrap();
        let [games, settings] = [0, 1].map(|at| places.belongings[at].clone());
        let left = places.remove(&home, false).unwrap();
        assert_eq!(left, [games, settings, home.clone()]);
        let count = |folder: &Path| fs::read_dir(folder).unwrap().count();
        assert_eq!((count(&home), count(&root.join("bin"))), (1, 0));
        assert!(!root.join("cache/mujrim").exists());
        assert!(places.remove(&home, false).is_err(), "it is gone already");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_is_left_when_everything_should_go() {
        let (root, places) = start("setup-all");
        let home = root.join("home");
        let new = package(&root, &["mujrim-hub", "nnue/ateed.nnue"]);
        places.install(&new, &home, "1.0.0").unwrap();
        fs::write(home.join("nnue/own.nnue"), "mine").unwrap();
        fs::create_dir_all(home.join("syzygy/part")).unwrap();
        fs::create_dir_all(root.join("home.download")).unwrap();
        fs::write(root.join("home.download").join(DOWNLOADED_BY_US), "").unwrap();
        assert_eq!(places.remove(&home, true), Ok(Vec::new()));
        fs::remove_dir_all(root.join("new")).unwrap();
        // Empty folders that every person has: bin, cache, config, and perhaps share.
        fn files(folder: &Path) -> Vec<PathBuf> {
            let entries = fs::read_dir(folder).unwrap().flatten();
            entries
                .flat_map(|entry| {
                    let is_folder = entry.file_type().unwrap().is_dir();
                    if is_folder {
                        files(&entry.path())
                    } else {
                        vec![entry.path()]
                    }
                })
                .collect()
        }
        let mut left = files(&root);
        // The index that the desktop keeps of all apps.
        left.retain(|file| file.extension().is_none_or(|ending| ending != "cache"));
        assert_eq!(left, Vec::<PathBuf>::new());
        assert!(!home.exists() && !root.join("home.download").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_app_that_is_open_is_not_removed() {
        let (root, places) = start("setup-open");
        let new = package(&root, &["mujrim-hub"]);
        fs::copy("/bin/sleep", new.join("mujrim-hub")).unwrap();
        let home = root.join("home");
        places.install(&new, &home, "1.0.0").unwrap();
        let app = home.join("mujrim-hub");
        let mut open = std::process::Command::new(&app).arg("60").spawn().unwrap();
        let refused = places.remove(&home, true);
        open.kill().unwrap();
        open.wait().unwrap();
        // macOS lets others write into a program that runs.
        if !cfg!(target_os = "macos") {
            assert!(refused.unwrap_err().contains("Close it first"));
            assert!(app.is_file() && places.belongings[0].is_dir());
            assert_eq!(places.remove(&home, false).map(|left| left.len()), Ok(2));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commands_of_others_are_left_alone() {
        let (root, places) = start("setup-others");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/mujrim"), "my own").unwrap();
        let new = package(&root, &["mujrim"]);
        let home = root.join("home");
        let done = places.install(&new, &home, "1.0.0").unwrap();
        assert!(done.commands.is_empty());
        assert!(done.remarks[0].contains("left alone"), "{:?}", done.remarks);
        places.remove(&home, false).unwrap();
        assert!(!home.exists());
        assert_eq!(fs::read(root.join("bin/mujrim")).unwrap(), b"my own");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn programs_of_an_app_of_macos_are_found_inside_it() {
        let (root, places) = start("setup-bundle");
        let app = "Mujrim Hub.app/Contents";
        let new = package(
            &root,
            &[
                &format!("{app}/MacOS/mujrim-hub"),
                &format!("{app}/Resources/mujrim-tooling"),
            ],
        );
        let home = root.join("home");
        let done = places.install(&new, &home, "1.0.0").unwrap();
        assert_eq!(done.commands, ["mujrim-tooling", "mujrim-hub"]);
        assert_eq!(said(&root.join("bin/mujrim-hub")), "mujrim-hub hello\n");

        // Tables that lie in the app stay when it goes, and so does a folder of somebody else.
        let tables = home.join(app).join("Resources/syzygy");
        fs::create_dir_all(&tables).unwrap();
        fs::write(tables.join("KQvK.rtbw"), "table").unwrap();
        let other = root.join("home.download");
        fs::create_dir_all(&other).unwrap();
        places.remove(&home, false).unwrap();
        assert!(!home.exists() && other.exists());
        let kept = places.data().join("syzygy/KQvK.rtbw");
        assert_eq!(fs::read(kept).unwrap(), b"table");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_with_other_files_is_left_as_it_is() {
        let (root, places) = start("setup-taken");
        let new = package(&root, &["mujrim-hub"]);
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("License.md"), "mine").unwrap();
        let error = places.install(&new, &home, "1.0.0").unwrap_err();
        assert!(error.contains("License.md"), "{error}");
        assert_eq!(fs::read(home.join("License.md")).unwrap(), b"mine");
        assert!(!home.join("mujrim-hub").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_that_is_no_package_is_refused() {
        let (root, places) = start("setup-doubt");
        let error = places
            .install(&root, &root.join("home"), "1.0.0")
            .unwrap_err();
        assert!(error.contains("not a package"), "{error}");
        assert!(!root.join("home").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
