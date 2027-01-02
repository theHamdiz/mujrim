//! The accounts of this computer and their tokens, in a file that only its owner can read.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{Error, Scope};

const FILE: &str = "lichess-accounts.json";

/// The key to an account. It is shown nowhere.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(secret: impl Into<String>) -> Self {
        Self(secret.into().trim().to_owned())
    }

    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token(hidden)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub is_bot: bool,
    pub scopes: Vec<Scope>,
    /// When the token ends, in seconds since 1970.
    pub ends: Option<u64>,
    pub token: Token,
}

impl Account {
    pub fn allows(&self, scopes: &[Scope]) -> bool {
        scopes.iter().all(|scope| self.scopes.contains(scope))
    }

    pub fn has_ended(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        self.ends.is_some_and(|end| end <= now)
    }
}

/// An account as the file has it. Only this file writes tokens down.
#[derive(Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    #[serde(default)]
    bot: bool,
    /// Kept as text, so that a scope of a later version does not spoil the file.
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    ends: Option<u64>,
    token: String,
}

impl From<&Account> for Entry {
    fn from(account: &Account) -> Self {
        Self {
            id: account.id.clone(),
            name: account.name.clone(),
            bot: account.is_bot,
            scopes: account
                .scopes
                .iter()
                .map(|scope| scope.name().to_owned())
                .collect(),
            ends: account.ends,
            token: account.token.0.clone(),
        }
    }
}

impl From<Entry> for Account {
    fn from(entry: Entry) -> Self {
        Self {
            scopes: entry
                .scopes
                .iter()
                .filter_map(|name| Scope::from_name(name))
                .collect(),
            id: entry.id,
            name: entry.name,
            is_bot: entry.bot,
            ends: entry.ends,
            token: Token(entry.token),
        }
    }
}

/// The file of accounts in a folder. It is read anew each time.
#[derive(Clone, Debug)]
pub struct Keyring {
    file: PathBuf,
}

impl Keyring {
    pub fn new(folder: &Path) -> Self {
        Self {
            file: folder.join(FILE),
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn accounts(&self) -> Result<Vec<Account>, Error> {
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(self.trouble("read", &error)),
        };
        let entries: Vec<Entry> = serde_json::from_str(&text).map_err(|_| {
            Error::File(format!(
                "The accounts in {} are damaged. Delete the file and sign in again.",
                self.file.display()
            ))
        })?;
        Ok(entries.into_iter().map(Account::from).collect())
    }

    pub fn find(&self, name: &str) -> Result<Option<Account>, Error> {
        let mut accounts = self.accounts()?.into_iter();
        Ok(accounts.find(|account| is(account, name)))
    }

    /// Keeps an account in the place of an older entry for it.
    pub fn put(&self, account: &Account) -> Result<(), Error> {
        let mut accounts = self.accounts()?;
        match accounts.iter_mut().find(|other| other.id == account.id) {
            Some(other) => *other = account.clone(),
            None => accounts.push(account.clone()),
        }
        self.write(&accounts)
    }

    /// Takes an account out and returns it, so that its token can be given back.
    pub fn remove(&self, name: &str) -> Result<Option<Account>, Error> {
        let mut accounts = self.accounts()?;
        let Some(at) = accounts.iter().position(|account| is(account, name)) else {
            return Ok(None);
        };
        let account = accounts.remove(at);
        self.write(&accounts)?;
        Ok(Some(account))
    }

    fn write(&self, accounts: &[Account]) -> Result<(), Error> {
        let entries: Vec<Entry> = accounts.iter().map(Entry::from).collect();
        let text = serde_json::to_string_pretty(&entries).map_err(|_| Error::Unreadable)?;
        let fresh = self
            .file
            .with_extension(format!("{}.new", std::process::id()));
        let commit = || {
            if let Some(folder) = self.file.parent() {
                fs::create_dir_all(folder)?;
            }
            // A leftover may have other rights.
            match fs::remove_file(&fresh) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            let mut file = private(&fresh)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&fresh, &self.file)
        };
        commit().map_err(|error| {
            let _ = fs::remove_file(&fresh);
            self.trouble("written", &error)
        })
    }

    fn trouble(&self, what: &str, error: &io::Error) -> Error {
        Error::File(format!(
            "{} could not be {what}: {error}",
            self.file.display()
        ))
    }
}

fn is(account: &Account, name: &str) -> bool {
    account.id.eq_ignore_ascii_case(name) || account.name.eq_ignore_ascii_case(name)
}

/// A new file for its owner only. On Windows the folders of a person are closed to others.
fn private(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A folder that is gone after the test.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("mujrim-lichess-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn account(name: &str, secret: &str) -> Account {
        Account {
            id: name.to_lowercase(),
            name: name.to_owned(),
            is_bot: true,
            scopes: Scope::BOT.to_vec(),
            ends: Some(4_000_000_000),
            token: Token::new(secret),
        }
    }

    #[test]
    fn accounts_come_back_and_each_has_one_entry() {
        let folder = Folder::new();
        let keyring = Keyring::new(&folder.0.join("new"));
        assert!(keyring.accounts().unwrap().is_empty());
        keyring.put(&account("Ada", "one")).unwrap();
        keyring.put(&account("Bob", "two")).unwrap();
        keyring.put(&account("Ada", "three")).unwrap();
        let again = Keyring::new(&folder.0.join("new"));
        assert_eq!(
            again.accounts().unwrap(),
            [account("Ada", "three"), account("Bob", "two")]
        );
        assert_eq!(again.find("aDA").unwrap().unwrap().token.secret(), "three");
        assert_eq!(again.remove("bob").unwrap().unwrap().name, "Bob");
        assert_eq!(again.accounts().unwrap().len(), 1);
        assert!(again.find("ada").unwrap().unwrap().allows(&Scope::BOT));
        assert!(!again.find("ada").unwrap().unwrap().has_ended());
        // Nothing else is left in the folder.
        assert_eq!(fs::read_dir(folder.0.join("new")).unwrap().count(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn only_the_owner_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new();
        let keyring = Keyring::new(&folder.0);
        keyring.put(&account("Ada", "one")).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(keyring.file()), 0o600);
        fs::set_permissions(keyring.file(), fs::Permissions::from_mode(0o644)).unwrap();
        keyring.put(&account("Bob", "two")).unwrap();
        assert_eq!(mode(keyring.file()), 0o600);
    }

    #[test]
    fn a_damaged_file_is_named_and_kept() {
        let folder = Folder::new();
        let keyring = Keyring::new(&folder.0);
        fs::write(keyring.file(), "[{\"token\":\"lip_secret").unwrap();
        let error = keyring.put(&account("Ada", "one")).unwrap_err();
        assert!(error.to_string().contains("damaged"));
        assert!(!error.to_string().contains("secret"));
        assert!(keyring.file().exists());
    }

    #[test]
    fn a_token_is_not_shown() {
        let shown = format!("{:?}", account("Ada", "lip_secret"));
        assert!(shown.contains("Ada") && !shown.contains("secret"));
    }
}
