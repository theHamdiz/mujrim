//! The secret of a computer and what follows from it.

use std::fmt;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use ml_dsa::signature::Keypair;
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65};
use sha2::{Digest, Sha256, Sha512};
use x_wing::kem::Decapsulator;
use x_wing::{DecapsulationKey, EncapsulationKey, KeyExport};
use zeroize::{Zeroize, Zeroizing};

use crate::{Error, code};

const SECRET: usize = 32;
const ADDRESS: usize = x_wing::ENCAPSULATION_KEY_SIZE;
const ED_KEY: usize = 32;
const ED_SIGNATURE: usize = 64;
const DSA_KEY: usize = 1952;
const DSA_SIGNATURE: usize = 3309;
pub(crate) const AUTHOR: usize = ED_KEY + DSA_KEY;
pub(crate) const SIGNATURE: usize = ED_SIGNATURE + DSA_SIGNATURE;
pub(crate) const PRINT: usize = 15;

/// Before the text of an address, so that people see what it is.
const MARK: &str = "mujrim:";
/// The use of the signature, so that it is worth nothing anywhere else.
const SIGNED: &[u8] = b"mujrim locked file 1";

/// A short name for a computer or an author, for people to compare.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub(crate) [u8; PRINT]);

impl Fingerprint {
    fn of(kind: &str, bytes: &[u8]) -> Self {
        let sum = Sha256::new()
            .chain_update(kind)
            .chain_update([0])
            .chain_update(bytes)
            .finalize();
        let mut print = [0; PRINT];
        print.copy_from_slice(&sum[..PRINT]);
        Self(print)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&code::short(&self.0))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self}")
    }
}

/// What everything else of a computer follows from. Never shown, except as the recovery code to
/// its owner.
#[derive(Clone)]
pub struct Secret(Zeroizing<[u8; SECRET]>);

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret")
    }
}

impl Secret {
    pub fn new() -> Result<Self, Error> {
        let mut bytes = Zeroizing::new([0; SECRET]);
        getrandom::fill(bytes.as_mut_slice()).map_err(|_| Error::NoRandomness)?;
        Ok(Self(bytes))
    }

    /// The secret that every Mujrim has, and so no secret at all: it can be read here. It may
    /// never change, or no file for everyone opens any more.
    pub(crate) fn of_everyone() -> Self {
        Self(Zeroizing::new(*b"every Mujrim opens what is here "))
    }

    #[cfg(test)]
    pub(crate) fn of(byte: u8) -> Self {
        Self(Zeroizing::new([byte; SECRET]))
    }

    /// The code that brings the secret back on a system that was set up anew.
    pub fn recovery_code(&self) -> Zeroizing<String> {
        code::write("recovery", self.0.as_slice(), true)
    }

    pub fn from_recovery_code(text: &str) -> Result<Self, Error> {
        let bytes = code::read("recovery", text, SECRET).ok_or(Error::Misspelt)?;
        let mut secret = Zeroizing::new([0; SECRET]);
        secret.copy_from_slice(&bytes);
        Ok(Self(secret))
    }

    fn derive(&self, what: &str) -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new([0; 32]);
        Hkdf::<Sha512>::new(Some(b"mujrim device 1"), self.0.as_slice())
            .expand(what.as_bytes(), key.as_mut_slice())
            .expect("32 bytes are not too many");
        key
    }

    pub(crate) fn opener(&self) -> DecapsulationKey {
        DecapsulationKey::from(*self.derive("open"))
    }

    pub fn address(&self) -> Address {
        Address(self.opener().encapsulation_key().clone())
    }

    fn signers(&self) -> (SigningKey, ml_dsa::SigningKey<MlDsa65>) {
        let mut seed = ml_dsa::Seed::from(*self.derive("sign ml-dsa-65"));
        let dsa = ml_dsa::SigningKey::from_seed(&seed);
        seed.zeroize();
        (SigningKey::from_bytes(&self.derive("sign ed25519")), dsa)
    }

    pub fn author(&self) -> Author {
        let (ed, dsa) = self.signers();
        let mut bytes = [0; AUTHOR];
        bytes[..ED_KEY].copy_from_slice(ed.verifying_key().as_bytes());
        bytes[ED_KEY..].copy_from_slice(&dsa.verifying_key().encode());
        Author(Box::new(bytes))
    }

    /// Signs what the parts say one after another.
    pub(crate) fn sign(&self, parts: &[&[u8]]) -> [u8; SIGNATURE] {
        let message = message(parts);
        let (ed, dsa) = self.signers();
        let mut signature = [0; SIGNATURE];
        signature[..ED_SIGNATURE].copy_from_slice(&ed.sign(&message).to_bytes());
        let second = dsa
            .expanded_key()
            .sign_deterministic(&message, SIGNED)
            .expect("the context is short");
        signature[ED_SIGNATURE..].copy_from_slice(&second.encode());
        signature
    }
}

fn message(parts: &[&[u8]]) -> Vec<u8> {
    let mut message =
        Vec::with_capacity(SIGNED.len() + parts.iter().map(|part| part.len() + 8).sum::<usize>());
    message.extend_from_slice(SIGNED);
    for part in parts {
        // With its length, no part can pass for the beginning of the next.
        message.extend_from_slice(&(part.len() as u64).to_le_bytes());
        message.extend_from_slice(part);
    }
    message
}

/// What others need to lock a file for a computer. It is no secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address(pub(crate) EncapsulationKey);

impl Address {
    /// For a file that every Mujrim opens, on any computer. This keeps out other programs and
    /// shows who made the file, but nobody who reads our code.
    pub fn everyone() -> Self {
        Secret::of_everyone().address()
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of("address", &self.0.to_bytes())
    }

    /// About two thousand letters, for copying.
    pub fn to_text(&self) -> String {
        format!(
            "{MARK}{}",
            *code::write("address", &self.0.to_bytes(), false)
        )
    }

    /// Mail programs break long lines, which does not matter here.
    pub fn from_text(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        let text = text.strip_prefix(MARK).unwrap_or(text);
        let bytes = code::read("address", text, ADDRESS).ok_or(Error::Misspelt)?;
        EncapsulationKey::try_from(bytes.as_slice())
            .map(Self)
            .map_err(|_| Error::Misspelt)
    }
}

/// Who made a file, as far as keys can tell.
#[derive(Clone, PartialEq, Eq)]
pub struct Author(pub(crate) Box<[u8; AUTHOR]>);

impl fmt::Debug for Author {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Author({})", self.fingerprint())
    }
}

impl Author {
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Some(Self(Box::new(bytes.try_into().ok()?)))
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of("author", self.0.as_slice())
    }

    /// Both signatures have to be right.
    pub(crate) fn signed(&self, signature: &[u8], parts: &[&[u8]]) -> bool {
        self.check(signature, &message(parts)).is_some()
    }

    fn check(&self, signature: &[u8], message: &[u8]) -> Option<()> {
        let (ed_key, dsa_key) = self.0.split_at(ED_KEY);
        let (ed, dsa) = signature.split_at_checked(ED_SIGNATURE)?;
        VerifyingKey::from_bytes(ed_key.try_into().ok()?)
            .ok()?
            .verify_strict(message, &ed25519_dalek::Signature::from_slice(ed).ok()?)
            .ok()?;
        let key = EncodedVerifyingKey::<MlDsa65>::try_from(dsa_key).ok()?;
        let dsa = EncodedSignature::<MlDsa65>::try_from(dsa).ok()?;
        ml_dsa::VerifyingKey::<MlDsa65>::decode(&key)
            .verify_with_context(message, SIGNED, &ml_dsa::Signature::decode(&dsa)?)
            .then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These must never change: every file that was sold would be lost.
    #[test]
    fn the_same_secret_gives_the_same_keys_for_ever() {
        let secret = Secret::of(7);
        assert_eq!(
            secret.address().fingerprint().to_string(),
            "DASS-11SP-K10X-P7SH-Q4NT-00H8"
        );
        assert_eq!(
            secret.author().fingerprint().to_string(),
            "5R3C-AR8P-41G0-Z92Q-TS6A-S3KS"
        );
        assert_eq!(
            secret.recovery_code().as_str(),
            "0W3G-E1R7-0W3G-E1R7-0W3G-E1R7-0W3G-E1R7-0W3G-E1R7-0W3G-E1R7-0W3T-EN25"
        );
        assert_eq!(
            Address::everyone().fingerprint().to_string(),
            "NJXQ-VAV6-DD7X-SM8P-PR11-PK6A"
        );
    }

    #[test]
    fn a_recovery_code_brings_everything_back() {
        let secret = Secret::new().expect("random numbers");
        let again = Secret::from_recovery_code(&secret.recovery_code()).expect("a code");
        assert_eq!(again.address(), secret.address());
        assert_eq!(again.author(), secret.author());
        let other = Secret::new().expect("random numbers");
        assert_ne!(other.address(), secret.address());
        assert_eq!(format!("{secret:?}"), "Secret");
    }

    #[test]
    fn an_address_survives_a_mail() {
        let address = Secret::of(1).address();
        let text = address.to_text();
        assert!(text.len() < 2_000, "{}", text.len());
        let mut broken = String::new();
        for (at, letter) in text.chars().enumerate() {
            if at > 0 && at % 76 == 0 {
                broken.push_str("\r\n");
            }
            broken.push(letter);
        }
        assert_eq!(Address::from_text(&broken), Ok(address.clone()));
        assert_eq!(Address::from_text(&text[..1_900]), Err(Error::Misspelt));
        // The author and the address of a computer have different names.
        let author = Secret::of(1).author().fingerprint();
        assert_ne!(address.fingerprint(), author);
    }

    #[test]
    fn signatures_hold_for_their_parts_only() {
        let (secret, parts) = (Secret::of(3), [&b"for you"[..], b"the content"]);
        let signature = secret.sign(&parts);
        let author = secret.author();
        assert!(author.signed(&signature, &parts));
        assert!(!author.signed(&signature, &[b"for yo", b"uthe content"]));
        assert!(!Secret::of(4).author().signed(&signature, &parts));
        for at in [0, ED_SIGNATURE - 1, ED_SIGNATURE, SIGNATURE - 1] {
            let mut wrong = signature;
            wrong[at] ^= 1;
            assert!(!author.signed(&wrong, &parts), "{at}");
        }
        assert!(!author.signed(&signature[1..], &parts));
    }
}
