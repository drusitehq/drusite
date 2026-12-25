// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end encryption for Drusite: the keys, and every format sealed with them. No I/O.
//!
//! `docs/phase11.md` is the design; this crate is its formats. Everything here is built from
//! reviewed crates and nothing else: XChaCha20-Poly1305 (`chacha20poly1305`), STREAM
//! (`aead-stream`), HPKE with the X-Wing hybrid KEM (`hpke`), Ed25519 (`ed25519-dalek`),
//! HKDF-SHA256 (`hkdf`), BLAKE3 and the BIP-39 wordlist (`bip39`). This crate only lays out bytes,
//! chooses labels and checks lengths.
//!
//! The pieces, from the top of the key hierarchy down:
//! - [`recovery`]: the 24-word recovery key, which is an encryption key pair.
//! - [`identity`]: signing and encryption key pairs, an account's private keys sealed by its
//!   root key, device certificates, signed key changes and safety codes.
//! - [`wrap`]: sealing a key (or a small message) to someone's public key, and the epoch chain.
//! - [`key`]: symmetric keys, and document keys derived from container keys.
//! - [`entry`]: a sealed, signed Loro update or snapshot, as the server stores it.
//! - [`file`]: a sealed attachment.
//! - [`sas`]: the six-digit code that approves a new device.
//! - [`proof`]: proof that someone with a container's key turned its encryption off.
//! - [`token`]: the keys an agent token's secret derives, and agent calls' sealed summaries.
//!
//! Every format starts with a format byte and a suite byte, so either can change later, and every
//! ciphertext is bound by its associated data to where it belongs. Lengths are padded
//! ([`pad`]) so sizes say little.

pub mod entry;
pub mod file;
pub mod identity;
pub mod key;
pub mod pad;
pub mod proof;
pub mod recovery;
pub mod rng;
pub mod sas;
pub mod token;
pub mod wrap;

mod codec;
mod seal;

pub use key::SymKey;
pub use rng::{OsRandom, Random};

/// The first byte of every format in this crate's first version.
pub const FORMAT_V1: u8 = 1;
/// XChaCha20-Poly1305, Ed25519, HKDF-SHA256, and for wraps HPKE with X-Wing, HKDF-SHA256 and
/// ChaCha20-Poly1305.
pub const SUITE_V1: u8 = 1;

/// A 16-byte ID (a UUID's bytes): a workspace, document, container, user or device.
pub type Id = [u8; 16];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The bytes aren't in this format, or are cut short.
    #[error("not a valid {0}")]
    Format(&'static str),
    /// A format or suite this version doesn't know.
    #[error("unsupported format {format} or suite {suite}")]
    Unsupported { format: u8, suite: u8 },
    /// The ciphertext doesn't open with this key and context: damaged, moved or not ours.
    #[error("doesn't open: damaged, or sealed for another key or place")]
    Open,
    /// A signature doesn't verify.
    #[error("signature doesn't verify")]
    Signature,
    /// The system's random number generator failed.
    #[error("the system's random number generator failed")]
    Random,
    /// A recovery key's words aren't 24 words from the list with a matching checksum.
    #[error("those aren't the 24 words of a recovery key")]
    Words,
    /// Something is bigger than the format allows.
    #[error("too large")]
    TooLarge,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Checks the format and suite bytes at the start of `bytes`, and returns the rest.
fn check_version<'a>(bytes: &'a [u8], what: &'static str) -> Result<&'a [u8]> {
    match bytes {
        [FORMAT_V1, SUITE_V1, rest @ ..] => Ok(rest),
        [format, suite, ..] => Err(Error::Unsupported {
            format: *format,
            suite: *suite,
        }),
        _ => Err(Error::Format(what)),
    }
}
