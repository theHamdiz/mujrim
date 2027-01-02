//! Bytes as text that people copy and type: the letters of Crockford, without I, L, O and U, in
//! groups of four and with four letters at the end that show a mistake.

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Five bytes make eight letters.
const BYTES: usize = 5;
const WORD: usize = 8;
/// Bytes that are added to find mistakes.
const CHECK: usize = 3;

/// Five bytes as eight numbers below 32.
const fn split(bytes: [u8; BYTES]) -> [u8; WORD] {
    let [a, b, c, d, e] = bytes;
    let whole = u64::from_be_bytes([0, 0, 0, a, b, c, d, e]);
    let mut parts = [0; WORD];
    let mut at = 0;
    while at < WORD {
        parts[at] = (whole >> (35 - 5 * at) & 31) as u8;
        at += 1;
    }
    parts
}

const fn join(parts: [u8; WORD]) -> [u8; BYTES] {
    let mut whole = 0_u64;
    let mut at = 0;
    while at < WORD {
        whole = whole << 5 | (parts[at] & 31) as u64;
        at += 1;
    }
    let [_, _, _, a, b, c, d, e] = whole.to_be_bytes();
    [a, b, c, d, e]
}

/// What a letter stands for. People take O for 0, and I and L for 1.
fn worth(letter: u8) -> Option<u8> {
    let letter = match letter.to_ascii_uppercase() {
        b'O' => b'0',
        b'I' | b'L' => b'1',
        other => other,
    };
    let at = LETTERS.iter().position(|known| *known == letter)?;
    u8::try_from(at).ok()
}

fn check(kind: &str, bytes: &[u8]) -> [u8; CHECK] {
    let sum = Sha256::new()
        .chain_update(kind)
        .chain_update([0])
        .chain_update(bytes)
        .finalize();
    [sum[0], sum[1], sum[2]]
}

/// Letters without groups. What is missing to five bytes is filled with zeros.
fn letters(bytes: &[u8]) -> Zeroizing<String> {
    let mut text = Zeroizing::new(String::with_capacity(bytes.len().div_ceil(BYTES) * WORD));
    for chunk in bytes.chunks(BYTES) {
        let mut group = [0; BYTES];
        group[..chunk.len()].copy_from_slice(chunk);
        for part in split(group) {
            text.push(char::from(LETTERS[usize::from(part)]));
        }
    }
    text
}

fn grouped(letters: &str) -> Zeroizing<String> {
    let mut text = Zeroizing::new(String::with_capacity(letters.len() * 5 / 4));
    for (at, letter) in letters.chars().enumerate() {
        if at > 0 && at % 4 == 0 {
            text.push('-');
        }
        text.push(letter);
    }
    text
}

/// A short name for long bytes. It is compared by people, so it needs no check.
pub fn short(bytes: &[u8]) -> String {
    grouped(&letters(bytes)).to_string()
}

/// `bytes` and the check, in groups for typing or in one piece for copying.
pub fn write(kind: &str, bytes: &[u8], groups: bool) -> Zeroizing<String> {
    let mut whole = Zeroizing::new(Vec::with_capacity(bytes.len() + CHECK));
    whole.extend_from_slice(bytes);
    whole.extend_from_slice(&check(kind, bytes));
    let text = letters(&whole);
    if groups { grouped(&text) } else { text }
}

/// The `length` bytes of a code. Spaces, line breaks and dashes do not count. `None` when
/// anything is wrong with it.
pub fn read(kind: &str, text: &str, length: usize) -> Option<Zeroizing<Vec<u8>>> {
    let size = length + CHECK;
    let wanted = size.div_ceil(BYTES) * WORD;
    let mut parts = Zeroizing::new(Vec::with_capacity(wanted));
    for letter in text.chars().filter(|it| !it.is_whitespace() && *it != '-') {
        if parts.len() == wanted {
            return None;
        }
        parts.push(worth(u8::try_from(letter).ok()?)?);
    }
    if parts.len() != wanted {
        return None;
    }
    let (words, _) = parts.as_chunks::<WORD>();
    let mut whole = Zeroizing::new(Vec::with_capacity(wanted));
    for word in words {
        whole.extend_from_slice(&join(*word));
    }
    let (bytes, rest) = whole.split_at(length);
    let (sum, filling) = rest.split_at(CHECK);
    let right = sum == check(kind, bytes) && filling.iter().all(|byte| *byte == 0);
    right.then(|| Zeroizing::new(bytes.to_vec()))
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(9)]
    fn five_bytes_come_back() {
        let bytes: [u8; BYTES] = kani::any();
        let parts = split(bytes);
        let at: usize = kani::any_where(|at| *at < WORD);
        assert!(parts[at] < 32);
        assert!(join(parts) == bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read() {
        for length in [1, 2, 5, 16, 32, 100] {
            let bytes: Vec<u8> = (0..length).map(|at| (at * 37 + 200) as u8).collect();
            for groups in [false, true] {
                let text = write("test", &bytes, groups);
                assert_eq!(read("test", &text, length).as_deref(), Some(&bytes));
            }
        }
    }

    #[test]
    fn people_may_type_it_as_they_like() {
        let bytes = [0x00, 0x42, 0x10, 0x08, 0x21, 0x07, 0x00];
        let text = write("test", &bytes, true);
        let loose = format!(" {} \n", text.to_lowercase().replace('-', "  "))
            .replace('0', "o")
            .replace('1', "l");
        assert_eq!(
            read("test", &loose, 7).as_deref().map(Vec::as_slice),
            Some(&bytes[..])
        );
    }

    #[test]
    fn a_mistake_is_found() {
        let text = write("test", &[7; 32], true).to_string();
        assert!(read("test", &text, 32).is_some());
        assert!(read("other", &text, 32).is_none());
        assert!(read("test", &text[1..], 32).is_none());
        assert!(read("test", &format!("{text}0"), 32).is_none());
        assert!(read("test", "", 32).is_none() && read("test", "ü", 1).is_none());
        for at in (0..text.len()).filter(|at| text.as_bytes()[*at] != b'-') {
            let mut wrong = text.clone().into_bytes();
            wrong[at] = if wrong[at] == b'7' { b'8' } else { b'7' };
            let wrong = String::from_utf8(wrong).expect("letters");
            assert!(read("test", &wrong, 32).is_none(), "{wrong}");
        }
    }
}
