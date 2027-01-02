//! Releases of Mujrim itself: finding the package for this computer, checking it against the
//! published checksums, and putting it in the place of the installed one.

use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Component, Path, PathBuf};

use mujrim_protocols::catalog::program_folder;

use crate::download::{client, download_url_with_progress, sha256_file};

/// The system this program was built for, as it stands in the names of the packages.
pub const TARGET: &str = env!("MUJRIM_TARGET");

/// The list of all packages of a release with their checksums.
const CHECKSUMS: &str = "SHA256SUMS.txt";

/// The files that came with the installed package, one in a line. Everything else in its folder
/// belongs to the person.
const LIST: &str = ".installed";

/// Where a package waits until all of it is there.
const ARRIVING: &str = ".arriving";

/// Folders beside the programs that hold what a person downloaded.
pub(crate) const DOWNLOADS: [&str; 3] = ["engines", "nnue", "syzygy"];

/// How names begin that running programs get on Windows when they have to move out of the way.
pub(crate) const ASIDE: &str = "mujrim-aside-";

/// Where the newest release is. `MUJRIM_RELEASES` names another place.
fn releases() -> String {
    std::env::var("MUJRIM_RELEASES").unwrap_or_else(|_| {
        "https://github.com/theHamdiz/mujrim/releases/latest/download".to_owned()
    })
}

/// A package of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    /// As in "1.2.0".
    pub version: String,
    pub file: String,
    pub sha256: String,
}

impl Package {
    /// The package for `target` in a list of checksums. Its name is
    /// `mujrim-v<version>-<target>` with the ending of an archive.
    fn listed(checksums: &str, target: &str) -> Option<Self> {
        checksums.lines().find_map(|line| {
            let (sha256, file) = line.split_once(char::is_whitespace)?;
            let file = file.trim_start_matches([' ', '*']);
            let name = file
                .strip_suffix(".tar.gz")
                .or_else(|| file.strip_suffix(".zip"))?;
            let version = name.strip_prefix("mujrim-v")?.strip_suffix(target)?;
            let sound = sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
            sound.then(|| Self {
                version: version.trim_end_matches('-').to_owned(),
                file: file.to_owned(),
                sha256: sha256.to_ascii_lowercase(),
            })
        })
    }

    /// Whether it is newer than the version `installed`.
    pub fn is_newer_than(&self, installed: &str) -> bool {
        let numbers = |version: &str| {
            version
                .split(['.', '-', '+'])
                .map_while(|part| part.parse::<u64>().ok())
                .collect::<Vec<_>>()
        };
        numbers(&self.version) > numbers(installed)
    }
}

/// The newest package for this computer.
pub fn newest() -> Result<Package, String> {
    newest_at(&releases(), TARGET)
}

fn newest_at(releases: &str, target: &str) -> Result<Package, String> {
    let list = client()?
        .get(format!("{releases}/{CHECKSUMS}"))
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(reqwest::blocking::Response::text)
        .map_err(|error| format!("The list of releases could not be read: {error}"))?;
    Package::listed(&list, target)
        .ok_or_else(|| format!("The newest release has no package for {target}"))
}

/// The folder of the package that this program came in. A program built from the sources has none.
pub fn home() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    let program = program.canonicalize().unwrap_or(program);
    home_of(&program)
}

fn home_of(program: &Path) -> Option<PathBuf> {
    let folder = program_folder(program)?;
    if !folder.join(crate::nnue::DEFAULT_NNUE_DIR).is_dir() {
        return None;
    }
    // An app of macOS lies in the package as a whole.
    let bundle = folder
        .ancestors()
        .find(|folder| folder.extension().is_some_and(|ending| ending == "app"));
    match bundle {
        Some(bundle) => bundle.parent().map(Path::to_owned),
        None => Some(folder),
    }
}

/// Whether a package may go to `home`: into a new or an empty folder, in the place of another
/// package, or to the downloads that one left behind. Files of anything else could have the names
/// of ours, and would be replaced now and deleted later.
pub fn check_place(home: &Path) -> Result<(), String> {
    let entries = match fs::read_dir(home) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries.map_err(|error| format!("{}: {error}", home.display()))?,
    };
    if is_installed(home) || is_unpacked(home) {
        return Ok(());
    }
    // macOS and Windows add files of their own to every folder that is looked at.
    let harmless = [ARRIVING, ".DS_Store", "desktop.ini"];
    let other = entries
        .flatten()
        .map(|entry| entry.file_name())
        .find(|name| !DOWNLOADS.iter().chain(&harmless).any(|known| name == known));
    other.map_or(Ok(()), |name| {
        Err(format!(
            "{} is not a folder of Mujrim and has other files in it, such as {}. Choose a new or \
             an empty folder.",
            home.display(),
            name.display()
        ))
    })
}

/// Whether the programs and networks of a package lie here, also of one that nobody installed.
fn is_unpacked(home: &Path) -> bool {
    let updater = format!("mujrim-updater{}", std::env::consts::EXE_SUFFIX);
    [
        home.to_owned(),
        home.join("Mujrim Hub.app/Contents/Resources"),
    ]
    .iter()
    .any(|folder| folder.join(&updater).is_file() && folder.join("nnue").is_dir())
}

/// Downloads `package` and puts it in the place of the one in `home`. What a person added to the
/// folder stays, and goes to `data` if it lies in an app of macOS. Returns how many files or apps
/// were replaced.
pub fn install(
    package: &Package,
    home: &Path,
    data: &Path,
    on_progress: impl FnMut(u64, Option<u64>),
) -> Result<usize, String> {
    install_from(&releases(), package, home, data, on_progress)
}

fn install_from(
    releases: &str,
    package: &Package,
    home: &Path,
    data: &Path,
    on_progress: impl FnMut(u64, Option<u64>),
) -> Result<usize, String> {
    check_place(home)?;
    // Beside the files that it replaces, so that renaming is enough at the end.
    let arriving = home.join(ARRIVING);
    fs::create_dir_all(&arriving).map_err(|error| told("Create a folder", &error))?;
    let archive = arriving.join(&package.file);
    let address = format!("{releases}/{}", package.file);
    download_url_with_progress(&address, &archive, None, on_progress)?;
    let actual = sha256_file(&archive).map_err(|error| told("Checksum", &error))?;
    if actual != package.sha256 {
        let _ = fs::remove_file(&archive);
        return Err(format!(
            "{} does not match its published checksum, so it was not installed",
            package.file
        ));
    }
    let unpacked = arriving.join("unpacked");
    let replaced = unpack(&archive, &unpacked)
        .and_then(|()| top_folder(&unpacked))
        .and_then(|new| put(&new, home, data))
        .map_err(|error| told("Install", &error))?;
    let _ = fs::remove_dir_all(&arriving);
    Ok(replaced)
}

fn told(action: &str, error: &io::Error) -> String {
    format!("{action}: {error}")
}

/// Unpacks an archive into an empty folder. Names that would lead out of it are errors.
fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    let _ = fs::remove_dir_all(into);
    fs::create_dir_all(into)?;
    let file = BufReader::new(File::open(archive)?);
    if archive.extension().is_some_and(|ending| ending == "zip") {
        return zip::ZipArchive::new(file)?
            .extract(into)
            .map_err(io::Error::other);
    }
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in tar.entries()? {
        let mut entry = entry?;
        if !entry.unpack_in(into)? {
            return Err(io::Error::other("the archive has an unsafe name in it"));
        }
    }
    Ok(())
}

/// A package is one folder with everything in it.
fn top_folder(unpacked: &Path) -> io::Result<PathBuf> {
    let mut entries = fs::read_dir(unpacked)?;
    match (entries.next(), entries.next()) {
        (Some(only), None) => Ok(only?.path()),
        _ => Err(io::Error::other("the archive is not a package of Mujrim")),
    }
}

/// Moves the package `new` to `home`, and takes away what only the one before it had. Returns how
/// many files or apps it put there. Downloads that lie in an app of macOS go to `data`.
pub(crate) fn put(new: &Path, home: &Path, data: &Path) -> io::Result<usize> {
    fs::create_dir_all(home)?;
    let before = listed_in(home);
    if !is_installed(home) {
        // If this is cut short, the folder is still known as one of Mujrim.
        fs::write(home.join(LIST), "")?;
    }
    let now = replace(new, home, Path::new(""), data)?;
    let lines: String = now.iter().fold(String::new(), |mut lines, file| {
        // One kind of slash, so that the list reads the same everywhere.
        lines.push_str(&file.to_string_lossy().replace('\\', "/"));
        lines.push('\n');
        lines
    });
    let list = home.join(format!("{LIST}.new"));
    fs::write(&list, lines)?;
    fs::rename(list, home.join(LIST))?;
    for file in before.iter().filter(|file| !now.contains(file)) {
        take(home, file);
    }
    Ok(now.len())
}

/// Moves what a person downloaded out of the app of macOS in `home`, if there is one.
pub(crate) fn keep_downloads(home: &Path, data: &Path) -> io::Result<()> {
    let is_app = |file: &PathBuf| file.extension().is_some_and(|ending| ending == "app");
    listed_in(home)
        .iter()
        .filter(|file| is_app(file))
        .try_for_each(|app| move_downloads(&home.join(app), None, data))
}

/// Moves what was downloaded into the app `old` to the folder `data`: everything in the folders
/// for downloads that neither the app `new` has nor any package brings.
fn move_downloads(old: &Path, new: Option<&Path>, data: &Path) -> io::Result<()> {
    const INSIDE: &str = "Contents/Resources";
    let old = old.join(INSIDE);
    let new = new.map(|new| new.join(INSIDE));
    // Develop put networks right beside our engines.
    let ours = old.join("engines/mujrim");
    for folder in folders_in(&ours.join("bin"))? {
        move_new(&folder.join("nnue"), None, &data.join("nnue"))?;
    }
    for folder in folders_in(&old.join("engines"))? {
        if let Some(name) = folder.file_name().filter(|_| folder != ours) {
            let there = new.as_ref().map(|new| new.join("engines").join(name));
            move_new(&folder, there.as_deref(), &data.join("engines").join(name))?;
        }
    }
    for name in ["nnue", "syzygy"] {
        let there = new.as_ref().map(|new| new.join(name));
        move_new(&old.join(name), there.as_deref(), &data.join(name))?;
    }
    Ok(())
}

/// The entries of a folder, or none if there is no such folder.
fn entries_in(folder: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?.collect(),
    }
}

fn folders_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in entries_in(folder)? {
        if entry.file_type()?.is_dir() {
            folders.push(entry.path());
        }
    }
    Ok(folders)
}

/// Moves the files in `from` to `to`, without those that `new` has as well or that came with the
/// package. What is at `to` already is newer and stays.
fn move_new(from: &Path, new: Option<&Path>, to: &Path) -> io::Result<()> {
    for entry in entries_in(from)? {
        let name = entry.file_name();
        let (file, place) = (entry.path(), to.join(&name));
        let there = new.map(|new| new.join(&name));
        if entry.file_type()?.is_dir() {
            move_new(&file, there.as_deref(), &place)?;
            continue;
        }
        let is_ours = name.to_str().is_some_and(crate::nnue::is_packaged)
            || there.is_some_and(|there| there.exists());
        if is_ours || place.symlink_metadata().is_ok() {
            continue;
        }
        fs::create_dir_all(to)?;
        match fs::rename(&file, &place) {
            // The app may lie on another disk.
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                let unfinished = to.join(format!("{}.new", name.display()));
                let copied =
                    fs::copy(&file, &unfinished).and_then(|_| fs::rename(&unfinished, &place));
                if copied.is_err() {
                    let _ = fs::remove_file(&unfinished);
                }
                copied?;
            }
            moved => moved?,
        }
    }
    Ok(())
}

/// Removes the package in `home` and what a download left there, but nothing that a person added.
/// Returns whether all is gone.
pub(crate) fn clear(home: &Path) -> bool {
    for file in listed_in(home) {
        take(home, &file);
    }
    for left in [LIST, ARRIVING] {
        discard(&home.join(left));
    }
    fs::remove_dir(home).is_ok()
}

/// Whether the program in this file runs. Systems refuse to let anybody write into one that does.
pub(crate) fn runs(program: &Path) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    match File::options().write(true).open(program) {
        Ok(_) => false,
        Err(error) if cfg!(windows) => error.raw_os_error() == Some(SHARING_VIOLATION),
        Err(error) => error.kind() == io::ErrorKind::ExecutableFileBusy,
    }
}

/// Whether a package was put in `home` and not only unpacked there.
pub fn is_installed(home: &Path) -> bool {
    home.join(LIST).is_file()
}

/// The list may have been changed by hand, so names that lead out of the folder are left alone.
fn listed_in(home: &Path) -> Vec<PathBuf> {
    fs::read_to_string(home.join(LIST))
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .filter(|file| {
            let inside = |part| matches!(part, Component::Normal(_));
            file.components().next().is_some() && file.components().all(inside)
        })
        .collect()
}

/// Removes a file of the package, and the folders that are empty without it.
fn take(home: &Path, file: &Path) {
    let path = home.join(file);
    discard(&path);
    for folder in path
        .ancestors()
        .skip(1)
        .take_while(|folder| *folder != home)
    {
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
}

/// Moves everything in `new` to `home` and names it from `at`. Programs that run keep their old
/// files.
fn replace(new: &Path, home: &Path, at: &Path, data: &Path) -> io::Result<Vec<PathBuf>> {
    let mut replaced = Vec::new();
    for entry in fs::read_dir(new)? {
        let entry = entry?;
        let name = at.join(entry.file_name());
        let place = home.join(&name);
        // The signature of an app of macOS covers all of it, so it is never mixed with an old one.
        let whole = place.extension().is_some_and(|ending| ending == "app");
        if entry.file_type()?.is_dir() && !whole {
            fs::create_dir_all(&place)?;
            replaced.extend(replace(&entry.path(), home, &name, data)?);
            continue;
        }
        if whole {
            // Before anything is replaced: if it fails, nothing is lost.
            move_downloads(&place, Some(&entry.path()), data)?;
        }
        let old = place.with_file_name(format!(".{}.old", entry.file_name().display()));
        discard(&old);
        // A program that runs can be renamed on Windows, but not be replaced.
        let moved = place.exists() && (whole || cfg!(windows));
        if moved {
            fs::rename(&place, &old)?;
        }
        if let Err(error) = fs::rename(entry.path(), &place) {
            if moved {
                fs::rename(&old, &place)?;
            }
            return Err(error);
        }
        discard(&old);
        replaced.push(name);
    }
    Ok(replaced)
}

/// Removes a file or an app. Windows keeps programs that run, so those go to its folder for
/// temporary files.
fn discard(old: &Path) {
    let gone = if old.is_dir() {
        fs::remove_dir_all(old)
    } else {
        fs::remove_file(old)
    };
    if cfg!(windows) && gone.is_err() && old.exists() {
        let name = old.file_name().unwrap_or_default().display();
        let aside = format!("{ASIDE}{}-{name}", std::process::id());
        let _ = fs::rename(old, std::env::temp_dir().join(aside));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::net::TcpListener;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, body) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            tar.append_data(&mut header, name, *body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// A page that has a list of checksums and one archive.
    fn page(list: String, body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let answer = if first.contains(CHECKSUMS) {
                    list.as_bytes()
                } else {
                    &body
                };
                let length = answer.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(answer);
            }
        });
        root
    }

    #[test]
    fn the_package_of_a_system_is_found_by_its_name() {
        let sum = "a".repeat(64);
        let list = format!(
            "{sum}  mujrim-ateed-v1.2.0-riscv64gc-unknown-linux-musl.tar.gz\n\
             {sum}  mujrim-v1.2.0-aarch64-pc-windows-msvc.zip\n\
             {sum} *mujrim-v1.2.0-x86_64-unknown-linux-gnu.tar.gz\n\
             short  mujrim-v1.2.0-x86_64-unknown-linux-musl.tar.gz\n"
        );
        let found = Package::listed(&list, "x86_64-unknown-linux-gnu").unwrap();
        assert_eq!(found.version, "1.2.0");
        assert_eq!(found.file, "mujrim-v1.2.0-x86_64-unknown-linux-gnu.tar.gz");
        assert!(Package::listed(&list, "aarch64-pc-windows-msvc").is_some());
        for missing in ["riscv64gc-unknown-linux-musl", "x86_64-unknown-linux-musl"] {
            assert_eq!(Package::listed(&list, missing), None);
        }
        assert!(found.is_newer_than("1.1.9") && found.is_newer_than("1.2"));
        assert!(!found.is_newer_than("1.2.0") && !found.is_newer_than("1.10.0"));
    }

    #[test]
    fn an_update_replaces_the_package_and_keeps_what_was_added() {
        let home = folder("package-update");
        fs::create_dir_all(home.join("nnue")).unwrap();
        fs::write(home.join("nnue/own.nnue"), "mine").unwrap();
        fs::write(home.join("mujrim-hub"), "old").unwrap();
        let updater = home.join(format!("mujrim-updater{}", std::env::consts::EXE_SUFFIX));
        fs::write(&updater, "old").unwrap();
        assert_eq!(home_of(&updater).as_deref(), Some(&*home));
        let body = archive(&[
            ("mujrim-v9.0.0-here/mujrim-hub", b"new"),
            ("mujrim-v9.0.0-here/nnue/ateed.nnue", b"network"),
        ]);
        let file = home.join("sum");
        fs::write(&file, &body).unwrap();
        let sum = sha256_file(&file).unwrap();
        let root = page(format!("{sum}  mujrim-v9.0.0-here.tar.gz\n"), body);
        let package = newest_at(&root, "here").unwrap();
        let data = home.join("unused");
        let install = |package: &Package| install_from(&root, package, &home, &data, |_, _| {});
        assert_eq!(install(&package), Ok(2));
        let read = |name: &str| fs::read_to_string(home.join(name)).unwrap();
        assert_eq!(read("mujrim-hub"), "new");
        assert_eq!(read("nnue/ateed.nnue"), "network");
        assert_eq!(read("nnue/own.nnue"), "mine");
        assert_eq!(read(LIST).lines().count(), 2);
        assert!(!home.join(ARRIVING).exists());

        let wrong = Package {
            sha256: "0".repeat(64),
            ..package
        };
        let error = install(&wrong).unwrap_err();
        assert!(error.contains("checksum"), "{error}");
        assert!(!data.exists(), "only an app of macOS has downloads inside");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn nothing_is_unpacked_outside_the_folder() {
        let root = folder("package-escape");
        let mut zip = zip::ZipWriter::new(File::create(root.join("bad.zip")).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("../../escaped", options).unwrap();
        zip.write_all(b"out").unwrap();
        zip.finish().unwrap();
        assert!(unpack(&root.join("bad.zip"), &root.join("a/b")).is_err());
        assert!(!root.join("escaped").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_app_of_macos_is_replaced_as_a_whole() {
        let root = folder("package-bundle");
        let (new, home) = (root.join("new"), root.join("home"));
        let inside = "Mujrim Hub.app/Contents/Resources";
        fs::create_dir_all(new.join(inside).join("nnue")).unwrap();
        fs::create_dir_all(home.join(inside).join("gone")).unwrap();
        assert_eq!(put(&new, &home, &root.join("data")).unwrap(), 1);
        assert!(!home.join(inside).join("gone").exists() && !root.join("data").exists());
        let program = home.join(inside).join("mujrim-updater");
        assert_eq!(home_of(&program), Some(home));
        fs::remove_dir_all(root).unwrap();
    }

    /// The files below a folder with what is in them, in order.
    fn all_in(folder: &Path) -> Vec<(String, String)> {
        fn walk(folder: &Path, at: &str, found: &mut Vec<(String, String)>) {
            for entry in entries_in(folder).unwrap() {
                let name = format!("{at}{}", entry.file_name().display());
                if entry.path().is_dir() {
                    walk(&entry.path(), &format!("{name}/"), found);
                } else {
                    found.push((name, fs::read_to_string(entry.path()).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        walk(folder, "", &mut found);
        found.sort();
        found
    }

    #[test]
    fn downloads_in_an_app_of_macos_outlive_it() {
        let root = folder("package-rescue");
        let (new, home, data) = (root.join("new"), root.join("home"), root.join("data"));
        let write = |folder: &Path, name: &str, text: &str| {
            let path = folder.join("Mujrim Hub.app/Contents/Resources").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let beside = "engines/mujrim/bin/macos-aarch64";
        for (name, text) in [
            ("nnue/0178r.bin", "came with it"),
            ("nnue/next.nnue", "came with it"),
            ("nnue/lc0_bt4.pb.gz", "downloaded"),
            ("nnue/own.nnue", "older"),
            ("syzygy/KQvK.rtbw", "downloaded"),
            ("syzygy/more/KRvK.rtbw", "downloaded"),
            ("engines/own/engine", "own"),
            ("mujrim-tooling", "came with it"),
        ] {
            write(&home, name, text);
        }
        write(&home, &format!("{beside}/mujrim-ateed"), "came with it");
        write(&home, &format!("{beside}/nnue/ateed.nnue"), "trained");
        write(&new, "nnue/next.nnue", "new");
        fs::create_dir_all(data.join("nnue")).unwrap();
        fs::write(data.join("nnue/own.nnue"), "newer").unwrap();
        fs::write(home.join(LIST), "Mujrim Hub.app\n").unwrap();

        put(&new, &home, &data).unwrap();
        let wanted = [
            ("engines/own/engine", "own"),
            ("nnue/ateed.nnue", "trained"),
            ("nnue/lc0_bt4.pb.gz", "downloaded"),
            ("nnue/own.nnue", "newer"),
            ("syzygy/KQvK.rtbw", "downloaded"),
            ("syzygy/more/KRvK.rtbw", "downloaded"),
        ]
        .map(|(name, text)| (name.to_owned(), text.to_owned()));
        assert_eq!(all_in(&data), wanted);
        let app = all_in(&home.join("Mujrim Hub.app/Contents/Resources"));
        assert_eq!(app, [("nnue/next.nnue".to_owned(), "new".to_owned())]);

        // Somebody put one there by hand, and then takes Mujrim off.
        write(&home, "syzygy/KBvK.rtbw", "late");
        write(&home, "nnue/0178r.bin", "came with it");
        keep_downloads(&home, &data).unwrap();
        assert!(clear(&home));
        assert!(all_in(&data).contains(&("syzygy/KBvK.rtbw".to_owned(), "late".to_owned())));
        assert!(!data.join("nnue/0178r.bin").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_with_other_files_is_not_taken() {
        let root = folder("package-place");
        let place = root.join("chess");
        assert_eq!(check_place(&place), Ok(()), "a new one");
        fs::create_dir_all(place.join("nnue")).unwrap();
        fs::write(place.join(".DS_Store"), "").unwrap();
        assert_eq!(check_place(&place), Ok(()), "what an earlier one left");
        fs::write(place.join("README.md"), "mine").unwrap();
        let refused = check_place(&place).unwrap_err();
        assert!(refused.contains("README.md"), "{refused}");
        let package = Package {
            version: "1.0.0".to_owned(),
            file: "x.zip".to_owned(),
            sha256: "0".repeat(64),
        };
        let nowhere = "http://127.0.0.1:1";
        let error = install_from(nowhere, &package, &place, &root, |_, _| {});
        assert_eq!(error, Err(refused));
        assert_eq!(fs::read_dir(&place).unwrap().count(), 3, "nothing is new");

        // One that was unpacked by hand, and one whose installation was cut short.
        let updater = format!("mujrim-updater{}", std::env::consts::EXE_SUFFIX);
        fs::write(place.join(&updater), "").unwrap();
        assert_eq!(check_place(&place), Ok(()));
        fs::remove_file(place.join(updater)).unwrap();
        fs::write(place.join(LIST), "").unwrap();
        assert_eq!(check_place(&place), Ok(()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_what_came_with_the_package_is_taken_away() {
        let root = folder("package-clear");
        let (new, home) = (root.join("new"), root.join("home"));
        let write = |folder: &Path, name: &str| {
            let path = folder.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
        };
        write(&new, "mujrim-hub");
        write(&new, "engines/old/engine");
        let data = root.join("data");
        assert_eq!(put(&new, &home, &data).unwrap(), 2);
        write(&new, "mujrim-hub");
        put(&new, &home, &data).unwrap();
        assert!(!home.join("engines").exists(), "the release before had it");

        write(&home, "nnue/own.nnue");
        write(&root, "outside");
        fs::write(home.join(LIST), "mujrim-hub\n../outside\n\n").unwrap();
        assert!(is_installed(&home) && !clear(&home));
        assert!(home.join("nnue/own.nnue").exists() && root.join("outside").exists());
        assert!(!home.join("mujrim-hub").exists() && !is_installed(&home));
        fs::remove_dir_all(root).unwrap();
    }
}
