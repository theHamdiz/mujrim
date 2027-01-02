//! Where a computer keeps its secret: one file for its owner only, with a recovery code on each
//! line. The first line is in use. The others were, and still open what was locked for them.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use zeroize::Zeroizing;

use crate::{Address, Author, Error, Opened, Secret, unlock};

/// A file with more than this is none of ours.
const MOST_BYTES: u64 = 16 * 1024;

/// What is in the file of the secrets.
enum Found {
    Nothing,
    Damaged,
    Keys(Keys),
}

/// The secrets of this computer, the one in use first. There is always one.
#[derive(Clone, Debug)]
pub struct Keys {
    secrets: Vec<Secret>,
}

impl Keys {
    /// Reads the file, or makes a secret at the first call. A file that cannot be read is never
    /// replaced, because what was locked for it would be lost.
    pub fn open(file: &Path) -> Result<Self, Error> {
        match Self::read(file)? {
            Found::Keys(keys) => return Ok(keys),
            Found::Damaged => return Err(damaged(file)),
            Found::Nothing => {}
        }
        let keys = Self {
            secrets: vec![Secret::new()?],
        };
        match keys.put(file, false) {
            // Another window was faster.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => match Self::read(file)? {
                Found::Keys(keys) => Ok(keys),
                Found::Damaged => Err(damaged(file)),
                Found::Nothing => Err(trouble(file, "read", &io::ErrorKind::NotFound.into())),
            },
            Err(error) => Err(trouble(file, "written", &error)),
            Ok(()) => Ok(keys),
        }
    }

    /// An error says that the file could not be read, and nothing about what is in it.
    fn read(file: &Path) -> Result<Found, Error> {
        match fs::metadata(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(error) => return Err(trouble(file, "read", &error)),
            Ok(found) if found.len() > MOST_BYTES => return Ok(Found::Damaged),
            Ok(_) => {}
        }
        let text = match fs::read_to_string(file) {
            Ok(text) => Zeroizing::new(text),
            // Not even text.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return Ok(Found::Damaged),
            Err(error) => return Err(trouble(file, "read", &error)),
        };
        let secrets: Result<Vec<Secret>, _> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(Secret::from_recovery_code)
            .collect();
        Ok(match secrets {
            Ok(secrets) if !secrets.is_empty() => Found::Keys(Self { secrets }),
            _ => Found::Damaged,
        })
    }

    /// Puts the secret of a recovery code first and keeps the others behind it. This also mends
    /// a damaged file, which is kept beside the new one.
    pub fn restore(file: &Path, code: &str) -> Result<Self, Error> {
        let secret = Secret::from_recovery_code(code)?;
        let mut secrets = match Self::read(file)? {
            Found::Keys(keys) => keys.secrets,
            Found::Nothing => Vec::new(),
            Found::Damaged => {
                fs::rename(file, aside(file)).map_err(|error| trouble(file, "moved", &error))?;
                Vec::new()
            }
        };
        secrets.retain(|known| known.address() != secret.address());
        secrets.insert(0, secret);
        let keys = Self { secrets };
        keys.put(file, true)
            .map_err(|error| trouble(file, "written", &error))?;
        Ok(keys)
    }

    /// Writes beside the file first, so that a power cut leaves the old one or the new one.
    fn put(&self, file: &Path, replace: bool) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        static WRITTEN: AtomicU32 = AtomicU32::new(0);
        let count = WRITTEN.fetch_add(1, Ordering::Relaxed);
        let fresh = file.with_extension(format!("{}-{count}.new", std::process::id()));
        let commit = || {
            match fs::remove_file(&fresh) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            let mut out = private(&fresh)?;
            for secret in &self.secrets {
                out.write_all(secret.recovery_code().as_bytes())?;
                out.write_all(b"\n")?;
            }
            out.sync_all()?;
            drop(out);
            if replace {
                fs::rename(&fresh, file)
            } else {
                // Unlike a new name, a link never takes the place of a file.
                let linked = fs::hard_link(&fresh, file);
                match linked {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
                    Err(_) if !file.exists() => fs::rename(&fresh, file),
                    other => other,
                }
            }
        };
        let done = commit();
        let _ = fs::remove_file(&fresh);
        done
    }

    /// The secret in use.
    pub fn secret(&self) -> &Secret {
        &self.secrets[0]
    }

    pub fn address(&self) -> Address {
        self.secret().address()
    }

    pub fn author(&self) -> Author {
        self.secret().author()
    }

    /// Opens a file that was locked for this computer, now or before, or for everyone.
    pub fn unlock(&self, file: &[u8]) -> Result<Opened, Error> {
        let mut first = None;
        let everyone = Secret::of_everyone();
        for secret in self.secrets.iter().chain([&everyone]) {
            match unlock(file, secret) {
                Err(error @ Error::ForAnother(_)) => {
                    first.get_or_insert(error);
                }
                other => return other,
            }
        }
        Err(first.unwrap_or(Error::Damaged))
    }
}

/// A free name for a damaged file. One that was kept earlier may be the one that can be mended.
fn aside(file: &Path) -> PathBuf {
    let numbered = (2..).map(|count| file.with_extension(format!("damaged-{count}")));
    std::iter::once(file.with_extension("damaged"))
        .chain(numbered)
        .find(|path| path.symlink_metadata().is_err())
        .unwrap_or_else(|| file.with_extension("damaged"))
}

fn trouble(file: &Path, what: &str, error: &io::Error) -> Error {
    Error::File(format!("{} could not be {what}: {error}", file.display()))
}

fn damaged(file: &Path) -> Error {
    Error::File(format!(
        "The key of this computer, {}, is damaged. Your recovery code brings it back.",
        file.display()
    ))
}

/// A new file for its owner only. On Windows the folders of a person are closed to others.
fn private(path: &PathBuf) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("mujrim-locker-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            Self(folder)
        }

        fn file(&self) -> PathBuf {
            self.0.join("keys").join("device.key")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_computer_keeps_its_key() {
        let folder = Folder::new("keeps");
        let first = Keys::open(&folder.file()).expect("a new key");
        let again = Keys::open(&folder.file()).expect("the same key");
        assert_eq!(first.address(), again.address());
        let beside = fs::read_dir(folder.0.join("keys"))
            .expect("a folder")
            .count();
        assert_eq!(beside, 1);
    }

    #[test]
    fn many_windows_at_once_agree_on_one_key() {
        let folder = Folder::new("windows");
        let prints: Vec<_> = std::thread::scope(|scope| {
            let all: Vec<_> = (0..16)
                .map(|_| scope.spawn(|| Keys::open(&folder.file()).expect("a key").address()))
                .collect();
            all.into_iter()
                .map(|one| one.join().expect("done"))
                .collect()
        });
        let kept = Keys::open(&folder.file()).expect("a key").address();
        assert!(prints.iter().all(|print| *print == kept));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("owner");
        Keys::open(&folder.file()).expect("a new key");
        let mode = fs::metadata(folder.file())
            .expect("a file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_recovery_code_brings_the_old_computer_back() {
        let (old, new) = (Folder::new("old"), Folder::new("new"));
        let before = Keys::open(&old.file()).expect("a new key");
        let bought = lock(b"a course", &before.address(), &Secret::of(9));
        let fresh = Keys::open(&new.file()).expect("a new key");
        assert!(matches!(fresh.unlock(&bought), Err(Error::ForAnother(_))));
        let code = before.secret().recovery_code();
        let restored = Keys::restore(&new.file(), &code).expect("a code");
        assert_eq!(restored.address(), before.address());
        // What was locked for the key in between still opens, also at the next start.
        let between = lock(b"another", &fresh.address(), &Secret::of(9));
        let next = Keys::open(&new.file()).expect("the key");
        for file in [&bought, &between] {
            assert!(restored.unlock(file).is_ok() && next.unlock(file).is_ok());
        }
        // Once more changes nothing.
        let twice = Keys::restore(&new.file(), &code).expect("a code");
        assert_eq!(twice.secrets.len(), 2);
    }

    #[test]
    fn a_damaged_key_is_kept_until_the_code_is_there() {
        let folder = Folder::new("damaged");
        let code = Keys::open(&folder.file())
            .expect("a new key")
            .secret()
            .recovery_code();
        fs::write(folder.file(), &code.as_bytes()[..20]).expect("written");
        let error = Keys::open(&folder.file()).expect_err("half a key");
        assert!(error.to_string().contains("recovery code"), "{error}");
        assert_eq!(fs::read(folder.file()).expect("still there").len(), 20);
        assert_eq!(
            Keys::restore(&folder.file(), "ABCD").err(),
            Some(Error::Misspelt)
        );
        assert!(Keys::restore(&folder.file(), &code).is_ok());
        assert!(Keys::open(&folder.file()).is_ok());
        assert!(folder.file().with_extension("damaged").exists());

        // The next one does not take its place, and need not be text.
        fs::write(folder.file(), b"\xff\xfe").expect("written");
        assert!(Keys::restore(&folder.file(), &code).is_ok());
        let kept = |ending: &str| fs::read(folder.file().with_extension(ending)).expect("kept");
        assert_eq!(kept("damaged").len(), 20);
        assert_eq!(kept("damaged-2"), b"\xff\xfe");
    }

    #[test]
    fn a_key_that_cannot_be_read_now_is_not_moved() {
        let folder = Folder::new("unreadable");
        let code = Secret::of(3).recovery_code();
        // A folder in its place fails as a disk does, also for an administrator.
        fs::create_dir_all(folder.file()).expect("a folder");
        let error = Keys::restore(&folder.file(), &code).expect_err("no file");
        assert!(error.to_string().contains("could not be read"), "{error}");
        assert!(folder.file().is_dir());
    }
}
