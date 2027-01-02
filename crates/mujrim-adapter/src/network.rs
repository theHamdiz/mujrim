//! Finds an official network on disk by its content, whatever the file is called.

use std::ops::Deref;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::memory::{Mapped, Plain, ZeroedBox};

/// Overrides the search: a network file, or a directory holding networks.
pub const ENVIRONMENT: &str = "MUJRIM_NNUE";
const MAX_DEPTH: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkFile {
    pub name: &'static str,
    pub bytes: u64,
    /// Lowercase hexadecimal.
    pub sha256: &'static str,
}

/// Where networks may lie, the most specific place first.
fn places() -> Vec<PathBuf> {
    let mut places = Vec::new();
    places.extend(std::env::var_os(ENVIRONMENT).map(PathBuf::from));
    if let Ok(executable) = std::env::current_exe() {
        let ancestors = executable.ancestors().skip(1).take(7);
        places.extend(ancestors.map(|directory| directory.join("nnue")));
        places.extend(downloads(&executable));
    }
    if let Ok(current) = std::env::current_dir() {
        places.extend(["nnue", "dist/nnue"].map(|name| current.join(name)));
    }
    places
}

/// Where the app of macOS that this engine belongs to puts networks. What is inside the app goes
/// with every update.
fn downloads(engine: &Path) -> Option<PathBuf> {
    downloads_in(&PathBuf::from(std::env::var_os("HOME")?), engine)
}

// The app has the same rule in `mujrim_protocols::catalog::app_data_folder`.
fn downloads_in(home: &Path, engine: &Path) -> Option<PathBuf> {
    let inside = |folder: &Path| {
        folder.ends_with("Contents")
            && folder
                .parent()
                .is_some_and(|app| app.extension().is_some_and(|ending| ending == "app"))
    };
    engine
        .ancestors()
        .any(inside)
        .then(|| home.join("Library/Application Support/Mujrim/nnue"))
}

/// Opens a network by its name, for one whose content changes with training.
/// `MUJRIM_NNUE` may also name the file itself.
pub fn open_named<T: Plain>(name: &str) -> Result<Mapped<T>, String> {
    open_named_from(name, &places())
}

/// A network that somebody chose over the one in the program: the one that `MUJRIM_NNUE` names, or
/// one in the `nnue` folder right beside the engine. An app of macOS has that one among its
/// downloads.
pub fn open_chosen<T: Plain>(name: &str) -> Result<Option<Mapped<T>>, String> {
    let mut places: Vec<_> = std::env::var_os(ENVIRONMENT)
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Ok(engine) = std::env::current_exe() {
        places.push(engine.with_file_name("nnue"));
        places.extend(downloads(&engine));
    }
    first_of(name, &places)
}

fn open_named_from<T: Plain>(name: &str, places: &[PathBuf]) -> Result<Mapped<T>, String> {
    first_of(name, places)?.ok_or_else(|| {
        format!(
            "network {name} was not found; put it in an nnue directory beside the engine or set {ENVIRONMENT}"
        )
    })
}

fn first_of<T: Plain>(name: &str, places: &[PathBuf]) -> Result<Option<Mapped<T>>, String> {
    for place in places {
        let path = if place.is_file() {
            place.clone()
        } else {
            place.join(name)
        };
        match Mapped::open(&path) {
            Ok(network) => return Ok(Some(network)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
        }
    }
    Ok(None)
}

impl NetworkFile {
    /// Reads the network from `MUJRIM_NNUE`, or from an `nnue` directory beside
    /// or above the executable or in the working directory.
    pub fn read(&self) -> Result<Vec<u8>, String> {
        self.read_from(&places())
    }

    /// Finds the network as [`Self::read`] does and uses the file as it is.
    pub fn open<T: Plain>(&self) -> Result<Mapped<T>, String> {
        let path = self.find(&places())?.0;
        Mapped::open(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))
    }

    fn read_from(&self, places: &[PathBuf]) -> Result<Vec<u8>, String> {
        self.find(places).map(|(_, content)| content)
    }

    fn find(&self, places: &[PathBuf]) -> Result<(PathBuf, Vec<u8>), String> {
        let mut candidates = Vec::new();
        for place in places {
            self.collect(place, 0, &mut candidates);
        }
        let mut damaged = None;
        for path in candidates {
            match std::fs::read(&path) {
                Ok(content) if hex(&Sha256::digest(&content)) == self.sha256 => {
                    return Ok((path, content));
                }
                Ok(_) => damaged = Some(path),
                Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
            }
        }
        let hint = damaged.map_or_else(String::new, |path| {
            format!("; {} has the right size but other content", path.display())
        });
        Err(format!(
            "network {} was not found; put it in an nnue directory beside the engine or set {ENVIRONMENT}{hint}",
            self.name
        ))
    }

    /// Adds the files of the right size at `place`.
    fn collect(&self, place: &Path, depth: usize, output: &mut Vec<PathBuf>) {
        let Ok(metadata) = place.metadata() else {
            return;
        };
        if metadata.is_file() {
            if metadata.len() == self.bytes {
                output.push(place.to_owned());
            }
            return;
        }
        if depth > MAX_DEPTH {
            return;
        }
        let Ok(entries) = place.read_dir() else {
            return;
        };
        let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            self.collect(&path, depth + 1, output);
        }
    }
}

/// Weights in the order an engine reads them, which differs from the published file.
pub enum Arranged<T> {
    /// Kept in the user's cache directory and shared by all running engines.
    Shared(Mapped<T>),
    Own(ZeroedBox<T>),
}

impl<T> Deref for Arranged<T> {
    type Target = T;

    fn deref(&self) -> &T {
        match self {
            Self::Shared(weights) => weights,
            Self::Own(weights) => weights,
        }
    }
}

/// Arranges the weights once and lets every later start use the result.
///
/// `digest` is the SHA-256 of the arranged weights. A stored file with other
/// content is never used, and weights with another digest are never stored.
pub fn arranged<T: Plain>(
    name: &str,
    digest: &str,
    arrange: impl FnOnce() -> Result<ZeroedBox<T>, String>,
) -> Result<Arranged<T>, String> {
    arranged_in(cache_directory().as_deref(), name, digest, arrange)
}

fn arranged_in<T: Plain>(
    directory: Option<&Path>,
    name: &str,
    digest: &str,
    arrange: impl FnOnce() -> Result<ZeroedBox<T>, String>,
) -> Result<Arranged<T>, String> {
    let short = digest.get(..16).unwrap_or(digest);
    let path = directory.map(|directory| directory.join(format!("{name}-{short}")));
    let stored = |path: &Path| {
        let weights = Mapped::<T>::open(path).ok()?;
        (digest_of(&*weights) == digest).then_some(weights)
    };
    if let Some(weights) = path.as_deref().and_then(stored) {
        return Ok(Arranged::Shared(weights));
    }
    let weights = arrange()?;
    if let Some(path) = path
        && digest_of(&*weights) == digest
        && store(&path, name, bytes_of(&*weights)).is_ok()
        && let Some(weights) = stored(&path)
    {
        return Ok(Arranged::Shared(weights));
    }
    // It works as well, only without sharing.
    Ok(Arranged::Own(weights))
}

/// Puts the file in place in one step and removes those of earlier versions.
fn store(path: &Path, name: &str, content: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)?;
    let unfinished = directory.join(format!(".{name}-{}", std::process::id()));
    let result =
        std::fs::write(&unfinished, content).and_then(|()| std::fs::rename(&unfinished, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&unfinished);
        return result;
    }
    for entry in directory.read_dir()?.flatten() {
        let file = entry.file_name();
        let is_ours = file
            .to_str()
            .and_then(|file| file.strip_prefix(name))
            .is_some_and(|rest| rest.starts_with('-'));
        if is_ours && entry.path() != path {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Only where files can be mapped, as a stored copy is of no use otherwise.
fn cache_directory() -> Option<PathBuf> {
    if !cfg!(unix) {
        return None;
    }
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let cache = absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")))?;
    Some(cache.join("mujrim"))
}

fn bytes_of<T: Plain>(value: &T) -> &[u8] {
    // SAFETY: weights are plain numbers in memory that started as zeros, which
    // includes any padding between them.
    unsafe { std::slice::from_raw_parts((&raw const *value).cast(), size_of::<T>()) }
}

/// SHA-256 of the bytes of a value, in lowercase hexadecimal.
pub fn digest_of<T: Plain>(value: &T) -> String {
    hex(&Sha256::digest(bytes_of(value)))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Zeroable;

    // SAFETY: bytes may have any value.
    unsafe impl Zeroable for [u8; 6] {}
    // SAFETY: as above.
    unsafe impl Plain for [u8; 6] {}

    #[test]
    fn a_network_is_read_by_name_or_from_the_file_itself() {
        let root = std::env::temp_dir().join(format!("mujrim-named-{}", std::process::id()));
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let open = |places: &[PathBuf]| open_named_from::<[u8; 6]>("own.nnue", places);
        let error = open(std::slice::from_ref(&empty)).err().unwrap();
        let chosen = first_of::<[u8; 6]>("own.nnue", std::slice::from_ref(&empty));
        assert!(chosen.unwrap().is_none(), "the program uses its own");
        assert!(error.contains("own.nnue"), "{error}");
        std::fs::write(root.join("own.nnue"), "first!").unwrap();
        std::fs::write(root.join("other.bin"), "second").unwrap();
        let places = [empty, root.clone()];
        assert_eq!(*open(&places).unwrap(), *b"first!");
        assert_eq!(*open(&[root.join("other.bin")]).unwrap(), *b"second");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn engines_in_an_app_of_macos_look_among_its_downloads() {
        let of = |engine| downloads_in(Path::new("/Users/ada"), Path::new(engine));
        assert_eq!(
            of(
                "/Applications/Mujrim Hub.app/Contents/Resources/engines/mujrim/bin/macos-x86_64/mujrim-ak"
            ),
            Some("/Users/ada/Library/Application Support/Mujrim/nnue".into())
        );
        assert_eq!(of("/opt/mujrim/engines/mujrim-ak"), None);
    }

    #[test]
    fn arranged_weights_are_stored_once_and_checked() {
        let root = std::env::temp_dir().join(format!("mujrim-arranged-{}", std::process::id()));
        let value = |bytes: &[u8; 6]| {
            let mut value = ZeroedBox::<[u8; 6]>::new();
            *value = *bytes;
            value
        };
        let digest = digest_of(b"weight");
        let open = |arrange: &dyn Fn() -> Result<ZeroedBox<[u8; 6]>, String>| {
            arranged_in(Some(root.as_path()), "net", &digest, arrange)
        };
        let count = || root.read_dir().map_or(0, Iterator::count);

        // Weights that are not the expected ones are used but not stored.
        assert!(matches!(
            open(&|| Ok(value(b"others"))),
            Ok(Arranged::Own(_))
        ));
        assert_eq!(count(), 0);

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("net-earlier"), "old").unwrap();
        std::fs::write(root.join("network-x"), "another").unwrap();
        let first = open(&|| Ok(value(b"weight"))).unwrap();
        assert_eq!(*first, *b"weight");
        assert_eq!(count(), 2);
        let again = open(&|| Err("arranged twice".to_owned())).unwrap();
        assert!(matches!(again, Arranged::Shared(_)));

        // A damaged file is replaced.
        let path = root.join(format!("net-{}", &digest[..16]));
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "broken").unwrap();
        assert_eq!(*open(&|| Ok(value(b"weight"))).unwrap(), *b"weight");
        assert_eq!(std::fs::read(&path).unwrap(), b"weight");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finds_the_content_under_another_name_and_skips_a_damaged_copy() {
        let root = std::env::temp_dir().join(format!("mujrim-network-{}", std::process::id()));
        let nested = root.join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("0.bin"), "damaged").unwrap();
        let digest = hex(&Sha256::digest("network"));
        let network = NetworkFile {
            name: "official.nnue",
            bytes: 7,
            sha256: Box::leak(digest.into_boxed_str()),
        };

        let error = network.read_from(std::slice::from_ref(&root)).unwrap_err();
        assert!(
            error.contains("official.nnue") && error.contains("0.bin"),
            "{error}"
        );

        std::fs::write(nested.join("renamed.bin"), "network").unwrap();
        let found = network.read_from(std::slice::from_ref(&root)).unwrap();
        assert_eq!(found, b"network");
        std::fs::remove_dir_all(root).unwrap();
    }
}
