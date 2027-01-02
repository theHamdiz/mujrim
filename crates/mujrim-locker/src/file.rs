//! The locked file itself.
//!
//! | part | bytes |
//! |---|---|
//! | `MJR`, version | 4 |
//! | fingerprint of the address it is for | 15 |
//! | the key of the file, packed by X-Wing | 1120 |
//! | commitment to that key | 32 |
//! | sealed: author, signature, content | the rest |

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use sha2::Sha512;
use x_wing::{Decapsulate, Encapsulate};
use zeroize::Zeroizing;

use crate::Error;
use crate::keys::{AUTHOR, Address, Author, Fingerprint, PRINT, SIGNATURE, Secret};

const MARK: &[u8; 3] = b"MJR";
const VERSION: u8 = 1;
const START: usize = MARK.len() + 1;
const PACKED: usize = START + PRINT;
const COMMITMENT: usize = PACKED + x_wing::CIPHERTEXT_SIZE;
const SEALED: usize = COMMITMENT + 32;
const TAG: usize = 16;

/// What was in a locked file.
#[derive(Debug, PartialEq, Eq)]
pub struct Opened {
    /// Who locked it. That they signed it is certain; what they call themselves is not.
    pub author: Author,
    /// Whether every Mujrim can open it.
    pub for_everyone: bool,
    pub content: Zeroizing<Vec<u8>>,
}

pub fn is_locked(file: &[u8]) -> bool {
    file.starts_with(MARK)
}

/// The key that seals the content, and the commitment: 32 bytes that only follow from this key.
/// Without them a file could be made that opens with two keys and says two things.
fn keys(shared: &[u8], head: &[u8]) -> (Zeroizing<[u8; 32]>, [u8; 32]) {
    let mut both = Zeroizing::new([0; 64]);
    Hkdf::<Sha512>::new(Some(b"mujrim locked file 1"), shared)
        .expand(head, both.as_mut_slice())
        .expect("64 bytes are not too many");
    let (mut key, mut commitment) = (Zeroizing::new([0; 32]), [0; 32]);
    key.copy_from_slice(&both[..32]);
    commitment.copy_from_slice(&both[32..]);
    (key, commitment)
}

/// Locks `content` for the computer with the address `to`, signed by `by`.
pub fn lock(content: &[u8], to: &Address, by: &Secret) -> Vec<u8> {
    let (packed, shared) = to.0.encapsulate();
    let shared = Zeroizing::new(<[u8; 32]>::from(shared));
    let mut file = Vec::with_capacity(SEALED + AUTHOR + SIGNATURE + content.len() + TAG);
    file.extend_from_slice(MARK);
    file.push(VERSION);
    file.extend_from_slice(&to.fingerprint().0);
    file.extend_from_slice(&packed);
    let (key, commitment) = keys(shared.as_slice(), &file);
    file.extend_from_slice(&commitment);
    let author = by.author();
    let signature = by.sign(&[&file, author.0.as_slice(), content]);
    file.extend_from_slice(author.0.as_slice());
    file.extend_from_slice(&signature);
    file.extend_from_slice(content);
    let (head, sealed) = file.split_at_mut(SEALED);
    // The key belongs to this file alone, so the nonce can stay empty.
    let tag = ChaCha20Poly1305::new(&Key::from(*key))
        .encrypt_inout_detached(&Nonce::default(), head, sealed.into())
        .expect("a file is shorter than 256 GB");
    file.extend_from_slice(&tag);
    file
}

/// Opens a file that was locked for the computer with this secret.
pub fn unlock(file: &[u8], secret: &Secret) -> Result<Opened, Error> {
    if !is_locked(file) {
        return Err(Error::Foreign);
    }
    match file.get(MARK.len()) {
        Some(&VERSION) => {}
        Some(version) if *version > VERSION => return Err(Error::TooNew),
        _ => return Err(Error::Damaged),
    }
    if file.len() < SEALED + AUTHOR + SIGNATURE + TAG {
        return Err(Error::Damaged);
    }
    let (head, sealed) = file.split_at(SEALED);
    let mut whose = [0; PRINT];
    whose.copy_from_slice(&head[START..PACKED]);
    let whose = Fingerprint(whose);
    let opener = secret.opener();
    if whose != secret.address().fingerprint() {
        return Err(Error::ForAnother(whose));
    }
    let packed = head[PACKED..COMMITMENT]
        .try_into()
        .map_err(|_| Error::Damaged)?;
    let shared = Zeroizing::new(<[u8; 32]>::from(opener.decapsulate(&packed)));
    let (key, commitment) = keys(shared.as_slice(), &head[..COMMITMENT]);
    // Neither side of this is a secret of anybody who could measure the time.
    if commitment != head[COMMITMENT..] {
        return Err(Error::Damaged);
    }
    let (sealed, tag) = sealed.split_at(sealed.len() - TAG);
    let mut inside = Zeroizing::new(sealed.to_vec());
    ChaCha20Poly1305::new(&Key::from(*key))
        .decrypt_inout_detached(
            &Nonce::default(),
            head,
            inside.as_mut_slice().into(),
            tag.try_into().map_err(|_| Error::Damaged)?,
        )
        .map_err(|_| Error::Damaged)?;
    let (author, rest) = inside.split_at(AUTHOR);
    let (signature, content) = rest.split_at(SIGNATURE);
    let author = Author::from_bytes(author).ok_or(Error::Damaged)?;
    if !author.signed(signature, &[head, author.0.as_slice(), content]) {
        return Err(Error::Damaged);
    }
    Ok(Opened {
        content: Zeroizing::new(content.to_vec()),
        for_everyone: whose == Address::everyone().fingerprint(),
        author,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &[u8] = b"1. e4 and wins";

    #[test]
    fn only_the_right_computer_opens_a_file() {
        let (coach, student, other) = (Secret::of(1), Secret::of(2), Secret::of(3));
        let file = lock(TEXT, &student.address(), &coach);
        let opened = unlock(&file, &student).expect("for this one");
        assert_eq!(opened.content.as_slice(), TEXT);
        assert_eq!(opened.author, coach.author());
        assert!(!opened.for_everyone);
        let whose = student.address().fingerprint();
        for secret in [&other, &coach] {
            assert_eq!(unlock(&file, secret), Err(Error::ForAnother(whose)));
        }
        // With the name changed it still does not open.
        let mut renamed = file;
        renamed[START..PACKED].copy_from_slice(&other.address().fingerprint().0);
        assert_eq!(unlock(&renamed, &other), Err(Error::Damaged));
    }

    #[test]
    fn the_same_content_never_gives_the_same_file() {
        let (coach, student) = (Secret::of(1), Secret::of(2));
        let files = [0, 1].map(|_| lock(TEXT, &student.address(), &coach));
        assert_ne!(files[0][PACKED..COMMITMENT], files[1][PACKED..COMMITMENT]);
        assert_ne!(files[0][SEALED..], files[1][SEALED..]);
        for file in files {
            let shows = |what: &[u8]| file.windows(what.len()).any(|part| part == what);
            assert!(!shows(TEXT) && !shows(&coach.author().0[..32]));
        }
    }

    #[test]
    fn every_changed_byte_is_noticed() {
        let student = Secret::of(2);
        let file = lock(TEXT, &student.address(), &Secret::of(1));
        for at in (0..SEALED)
            .step_by(13)
            .chain(SEALED - 1..SEALED + 3)
            .chain([file.len() - 1])
        {
            let mut wrong = file.clone();
            wrong[at] ^= 0x40;
            assert!(unlock(&wrong, &student).is_err(), "{at}");
        }
        for length in [0, 3, 4, 100, SEALED, file.len() - 1] {
            assert!(unlock(&file[..length], &student).is_err(), "{length}");
        }
        let mut newer = file;
        newer[3] = VERSION + 1;
        assert_eq!(unlock(&newer, &student), Err(Error::TooNew));
        assert_eq!(unlock(b"[Event \"x\"]", &student), Err(Error::Foreign));
    }

    /// Whoever may open a file can lock its content again, but not in the name of its author.
    #[test]
    fn a_signature_cannot_be_moved_to_another_file() {
        let (coach, student, friend) = (Secret::of(1), Secret::of(2), Secret::of(3));
        let file = lock(TEXT, &student.address(), &coach);
        let (packed, shared) = friend.address().0.encapsulate();
        let mut forged = file[..START].to_vec();
        forged.extend_from_slice(&friend.address().fingerprint().0);
        forged.extend_from_slice(&packed);
        let (key, commitment) = keys(shared.as_slice(), &forged);
        forged.extend_from_slice(&commitment);
        let first = unlock(&file, &student).expect("for this one");
        let old = coach.sign(&[&file[..SEALED], first.author.0.as_slice(), TEXT]);
        let mut inside = [first.author.0.as_slice(), &old, TEXT].concat();
        let tag = ChaCha20Poly1305::new(&Key::from(*key))
            .encrypt_inout_detached(&Nonce::default(), &forged, inside.as_mut_slice().into())
            .expect("sealed");
        forged.extend_from_slice(&inside);
        forged.extend_from_slice(&tag);
        assert_eq!(unlock(&forged, &friend), Err(Error::Damaged));
    }

    #[test]
    fn a_file_for_everyone_still_shows_who_made_it() {
        let coach = Secret::of(1);
        let file = lock(TEXT, &Address::everyone(), &coach);
        let opened = unlock(&file, &Secret::of_everyone()).expect("for everyone");
        assert!(opened.for_everyone);
        assert_eq!(opened.author, coach.author());
        assert!(!file.windows(TEXT.len()).any(|part| part == TEXT));
        let mut wrong = file;
        wrong[SEALED + AUTHOR + SIGNATURE] ^= 1;
        assert_eq!(unlock(&wrong, &Secret::of_everyone()), Err(Error::Damaged));
    }

    /// A file of the first version, which every later one has to open.
    #[test]
    fn the_first_file_still_opens() {
        let file = include_bytes!("../tests/first.mjr");
        let opened = unlock(file, &Secret::of(2)).expect("the first version");
        assert_eq!(opened.content.as_slice(), TEXT);
        assert_eq!(opened.author, Secret::of(1).author());
        let file = include_bytes!("../tests/everyone.mjr");
        let opened = unlock(file, &Secret::of_everyone()).expect("the first version");
        assert_eq!(opened.content.as_slice(), TEXT);
    }

    #[test]
    #[ignore = "writes the files that the test before reads"]
    fn write_the_first_files() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
        for (name, address) in [
            ("first.mjr", Secret::of(2).address()),
            ("everyone.mjr", Address::everyone()),
        ] {
            let file = lock(TEXT, &address, &Secret::of(1));
            std::fs::write(format!("{folder}/{name}"), file).expect("written");
        }
    }
}
