//! Files that only one computer can open, or only Mujrim.
//!
//! A computer has a [`Secret`], made once from random numbers. From it follow its [`Address`],
//! which others need to lock a file for it, and its [`Author`], by which others know who made a
//! file. [`lock`] and [`unlock`] are all that is done with them, and [`Keys`] keeps the secret.
//!
//! Every file has a key of its own. It is agreed on by X-Wing, which joins X25519 with
//! ML-KEM-768 (FIPS 203): both have to be broken for the key, also by a quantum computer. The
//! content is sealed with ChaCha20-Poly1305. Inside is the signature of the author, by Ed25519
//! and ML-DSA-65 (FIPS 204) together, over the content and the computer it is for. So a file
//! can neither be changed, nor passed on under another name, nor locked anew for somebody else
//! in the name of its author.
//!
//! A file for [`Address::everyone`] is the same with a key that every Mujrim has. As our code is
//! public, so is that key: such a file is closed for other programs and signed, not secret.
//!
//! What this cannot do: whoever may open a file can also copy what it says.

mod code;
mod file;
mod keys;
mod store;

use std::fmt;

pub use file::{Opened, is_locked, lock, unlock};
pub use keys::{Address, Author, Fingerprint, Secret};
pub use store::Keys;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a file of this kind.
    Foreign,
    /// Made by a newer version.
    TooNew,
    /// Locked for the computer with this fingerprint.
    ForAnother(Fingerprint),
    /// Changed or cut off on the way.
    Damaged,
    /// A key or a code with a mistake in it.
    Misspelt,
    /// No random numbers from the system.
    NoRandomness,
    /// The file with the key of this computer could not be used.
    File(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Foreign => formatter.write_str("This is no locked file of Mujrim."),
            Self::TooNew => formatter.write_str("A newer Mujrim made this file. Update the app."),
            Self::ForAnother(whose) => write!(
                formatter,
                "This file was made for the computer {whose}, and only that one can open it."
            ),
            Self::Damaged => formatter.write_str("The file is damaged. Ask for it again."),
            Self::Misspelt => formatter.write_str("There is a mistake in it. Copy it once more."),
            Self::NoRandomness => formatter.write_str("The system gives no random numbers."),
            Self::File(why) => formatter.write_str(why),
        }
    }
}

impl std::error::Error for Error {}
