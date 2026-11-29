// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sealed attachments (§7.1 of the plan): STREAM over XChaCha20-Poly1305 in 64 KiB chunks, each
//! authenticated, the last marked as last, so a file can't be cut short, reordered or spliced.
//! Each file has its own random key, kept in the block that shows it. Its ID is the BLAKE3 hash
//! of the sealed bytes, so the server can still check a file is stored under its own name.
//!
//! ```text
//! format u8 ‖ suite u8 ‖ nonce prefix [19]
//!   ‖ chunk 0: the length and padded length, u64 each (16 bytes + tag)
//!   ‖ chunks 1…n: the padded content, CHUNK bytes each (+ tag), the last one marked last
//! ```
//!
//! Chunk 0 comes first so a reader can learn the length and then fetch only the chunks it needs
//! ([`SealedFile::chunk_range`]), which is how audio and video seek.

use std::ops::Range;

use aead_stream::{NewStream as _, StreamBE32, StreamPrimitive as _};
use chacha20poly1305::KeyInit as _;
use chacha20poly1305::XChaCha20Poly1305;
use chacha20poly1305::aead::Payload;

use crate::key::SymKey;
use crate::pad::{MIN_PADDED, padme};
use crate::rng::{self, Random};
use crate::seal::{TAG_LEN, aad};
use crate::{Error, FORMAT_V1, Id, Result, SUITE_V1, check_version};

/// Plaintext bytes per chunk.
pub const CHUNK: usize = 64 * 1024;
const NONCE_PREFIX: usize = 19;
const META: usize = 16;
const HEAD: usize = 2 + NONCE_PREFIX + META + TAG_LEN;

type Stream = StreamBE32<XChaCha20Poly1305>;

fn stream(key: &SymKey, prefix: &[u8; NONCE_PREFIX]) -> Stream {
    Stream::from_aead(XChaCha20Poly1305::new(key.as_bytes().into()), prefix.into())
}

fn file_aad(workspace: &Id) -> Vec<u8> {
    aad("drusite file v1", workspace)
}

/// The length a file's content is padded to.
pub fn padded_file_len(len: usize) -> usize {
    padme(len.max(MIN_PADDED))
}

fn chunks_for(padded: usize) -> usize {
    padded.div_ceil(CHUNK).max(1)
}

fn position(index: usize) -> Result<u32> {
    u32::try_from(index).map_err(|_| Error::TooLarge)
}

/// Seals a file with its own key, for a workspace.
pub fn seal_file(
    key: &SymKey,
    workspace: &Id,
    content: &[u8],
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    let prefix = *rng::bytes::<NONCE_PREFIX>(rng)?;
    let s = stream(key, &prefix);
    let ad = file_aad(workspace);
    let padded = padded_file_len(content.len());
    let n = chunks_for(padded);
    let mut out = Vec::with_capacity(HEAD + padded + n * TAG_LEN);
    out.extend_from_slice(&[FORMAT_V1, SUITE_V1]);
    out.extend_from_slice(&prefix);
    let mut meta = [0u8; META];
    meta[..8].copy_from_slice(&(content.len() as u64).to_be_bytes());
    meta[8..].copy_from_slice(&(padded as u64).to_be_bytes());
    out.extend(
        s.encrypt(
            0,
            false,
            Payload {
                msg: &meta,
                aad: &ad,
            },
        )
        .map_err(|_| Error::TooLarge)?,
    );
    let mut buf = Vec::with_capacity(CHUNK);
    for i in 0..n {
        let start = i * CHUNK;
        let end = (start + CHUNK).min(padded);
        buf.clear();
        if start < content.len() {
            buf.extend_from_slice(&content[start..end.min(content.len())]);
        }
        buf.resize(end - start, 0);
        out.extend(
            s.encrypt(
                position(i + 1)?,
                i + 1 == n,
                Payload {
                    msg: &buf,
                    aad: &ad,
                },
            )
            .map_err(|_| Error::TooLarge)?,
        );
    }
    zeroize::Zeroize::zeroize(&mut buf);
    Ok(out)
}

/// [`seal_file`] with the nonce derived from the file's own key, so sealing the same file with
/// the same key always gives the same bytes, and the same ID. Safe because each file has a key of
/// its own, made for it and used for nothing else: a device can seal again from the plaintext it
/// keeps, rather than keeping a second, sealed copy.
pub fn seal_file_keyed(key: &SymKey, workspace: &Id, content: &[u8]) -> Result<Vec<u8>> {
    let prefix = crate::key::derive(key.as_bytes(), "drusite file nonce v1", workspace);
    seal_file(key, workspace, content, &mut Fixed(*prefix.as_bytes()))
}

/// A random source that gives the same bytes, for [`seal_file_keyed`]'s nonce.
struct Fixed([u8; 32]);

impl Random for Fixed {
    fn fill(&mut self, buf: &mut [u8]) -> Result<()> {
        if buf.len() > self.0.len() {
            return Err(Error::Random);
        }
        buf.copy_from_slice(&self.0[..buf.len()]);
        Ok(())
    }
}

/// The attachment ID of a sealed file: 64 hex digits of its BLAKE3 hash.
pub fn file_id(sealed: &[u8]) -> String {
    blake3::hash(sealed).to_hex().to_string()
}

/// A sealed file whose first chunk has been opened: its lengths, and where each chunk is.
#[derive(Debug, Clone)]
pub struct SealedFile {
    stream_prefix: [u8; NONCE_PREFIX],
    len: u64,
    padded: u64,
}

impl SealedFile {
    /// How many bytes of a sealed file [`Self::open_head`] needs.
    pub const HEAD_LEN: usize = HEAD;

    /// Opens the head of a sealed file (its first [`Self::HEAD_LEN`] bytes, or all of it).
    pub fn open_head(key: &SymKey, workspace: &Id, sealed: &[u8]) -> Result<Self> {
        let body = check_version(sealed, "sealed file")?;
        if body.len() < NONCE_PREFIX + META + TAG_LEN {
            return Err(Error::Format("sealed file"));
        }
        let mut prefix = [0u8; NONCE_PREFIX];
        prefix.copy_from_slice(&body[..NONCE_PREFIX]);
        let meta = stream(key, &prefix)
            .decrypt(
                0,
                false,
                Payload {
                    msg: &body[NONCE_PREFIX..NONCE_PREFIX + META + TAG_LEN],
                    aad: &file_aad(workspace),
                },
            )
            .map_err(|_| Error::Open)?;
        let len = u64::from_be_bytes(meta[..8].try_into().map_err(|_| Error::Open)?);
        let padded = u64::from_be_bytes(meta[8..].try_into().map_err(|_| Error::Open)?);
        let as_usize = |v: u64| usize::try_from(v).map_err(|_| Error::TooLarge);
        if len > padded || as_usize(padded)? != padded_file_len(as_usize(len)?) {
            return Err(Error::Format("sealed file"));
        }
        Ok(Self {
            stream_prefix: prefix,
            len,
            padded,
        })
    }

    /// The file's length.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn chunk_count(&self) -> usize {
        chunks_for(self.padded as usize)
    }

    /// The total length of the sealed file.
    pub fn sealed_len(&self) -> usize {
        HEAD + self.padded as usize + self.chunk_count() * TAG_LEN
    }

    /// Where content chunk `index` (from 0) is in the sealed file, for a ranged download.
    pub fn chunk_range(&self, index: usize) -> Range<usize> {
        let start = HEAD + index * (CHUNK + TAG_LEN);
        let plain = (self.padded as usize)
            .saturating_sub(index * CHUNK)
            .min(CHUNK);
        start..start + plain + TAG_LEN
    }

    /// Opens content chunk `index`, returning only real content (no padding).
    pub fn open_chunk(
        &self,
        key: &SymKey,
        workspace: &Id,
        index: usize,
        sealed_chunk: &[u8],
    ) -> Result<Vec<u8>> {
        let n = self.chunk_count();
        if index >= n {
            return Err(Error::Format("sealed file"));
        }
        let mut plain = stream(key, &self.stream_prefix)
            .decrypt(
                position(index + 1)?,
                index + 1 == n,
                Payload {
                    msg: sealed_chunk,
                    aad: &file_aad(workspace),
                },
            )
            .map_err(|_| Error::Open)?;
        let start = (index * CHUNK) as u64;
        let real = usize::try_from(self.len.saturating_sub(start))
            .unwrap_or(usize::MAX)
            .min(plain.len());
        if plain[real..].iter().any(|&b| b != 0) {
            return Err(Error::Format("sealed file"));
        }
        plain.truncate(real);
        Ok(plain)
    }
}

/// Opens a whole sealed file.
pub fn open_file(key: &SymKey, workspace: &Id, sealed: &[u8]) -> Result<Vec<u8>> {
    let head = SealedFile::open_head(key, workspace, sealed)?;
    if sealed.len() != head.sealed_len() {
        return Err(Error::Format("sealed file"));
    }
    let mut out = Vec::with_capacity(usize::try_from(head.len).map_err(|_| Error::TooLarge)?);
    for i in 0..head.chunk_count() {
        out.extend(head.open_chunk(key, workspace, i, &sealed[head.chunk_range(i)])?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsRandom;

    #[test]
    fn round_trips_at_every_awkward_size() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        for len in [
            0,
            1,
            511,
            512,
            513,
            CHUNK - 1,
            CHUNK,
            CHUNK + 1,
            3 * CHUNK + 17,
        ] {
            let content: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let sealed = seal_file(&key, &[1; 16], &content, &mut OsRandom).unwrap();
            assert_eq!(
                open_file(&key, &[1; 16], &sealed).unwrap(),
                content,
                "{len}"
            );
        }
    }

    #[test]
    fn refuses_truncation_reordering_and_the_wrong_workspace() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let content = vec![9u8; 3 * CHUNK];
        let sealed = seal_file(&key, &[1; 16], &content, &mut OsRandom).unwrap();
        assert!(open_file(&key, &[2; 16], &sealed).is_err());
        let head = SealedFile::open_head(&key, &[1; 16], &sealed).unwrap();
        // Drop the last chunk: the one before it isn't marked last.
        let cut = head.chunk_range(head.chunk_count() - 1).start;
        assert!(open_file(&key, &[1; 16], &sealed[..cut]).is_err());
        let r0 = head.chunk_range(0);
        let r1 = head.chunk_range(1);
        assert!(
            head.open_chunk(&key, &[1; 16], 0, &sealed[r1.clone()])
                .is_err()
        );
        assert_eq!(
            head.open_chunk(&key, &[1; 16], 1, &sealed[r1]).unwrap(),
            vec![9u8; CHUNK]
        );
        assert_eq!(
            head.open_chunk(&key, &[1; 16], 0, &sealed[r0]).unwrap(),
            vec![9u8; CHUNK]
        );
    }

    #[test]
    fn keyed_sealing_is_the_same_every_time_and_opens() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let a = seal_file_keyed(&key, &[1; 16], b"photo").unwrap();
        let b = seal_file_keyed(&key, &[1; 16], b"photo").unwrap();
        assert_eq!(a, b);
        assert_eq!(open_file(&key, &[1; 16], &a).unwrap(), b"photo");
        let other = seal_file_keyed(
            &SymKey::generate(&mut OsRandom).unwrap(),
            &[1; 16],
            b"photo",
        )
        .unwrap();
        assert_ne!(file_id(&a), file_id(&other));
    }

    #[test]
    fn the_same_file_twice_is_two_objects() {
        let content = b"photo".to_vec();
        let a = seal_file(
            &SymKey::generate(&mut OsRandom).unwrap(),
            &[1; 16],
            &content,
            &mut OsRandom,
        )
        .unwrap();
        let b = seal_file(
            &SymKey::generate(&mut OsRandom).unwrap(),
            &[1; 16],
            &content,
            &mut OsRandom,
        )
        .unwrap();
        assert_ne!(file_id(&a), file_id(&b));
    }
}
