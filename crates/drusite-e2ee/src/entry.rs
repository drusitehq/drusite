// SPDX-License-Identifier: AGPL-3.0-or-later

//! A sealed entry: one Loro update or snapshot of an encrypted document, as a device pushes it
//! and the server stores it (§4.1 of the plan).
//!
//! ```text
//! format u8 ‖ suite u8 ‖ kind u8 ‖ workspace [16] ‖ document [16] ‖ document kind u8
//!   ‖ container [16] ‖ epoch u32 ‖ device [16] ‖ through_seq u64 ‖ peers: u16 count, u64 each
//!   ‖ sealed Loro bytes: u32 length, nonce ‖ ciphertext ‖ tag
//!   ‖ sealed version vector (snapshots only): u32 length, nonce ‖ ciphertext ‖ tag
//!   ‖ signature [64]
//! ```
//!
//! Everything before the sealed parts is the **header**, in clear: the server checks it
//! ([`ParsedEntry::verify`]) without any key. The header is the associated data of both sealed
//! parts, so an entry moved to another document, container, epoch, device or peer set doesn't
//! open. The device's Ed25519 signature covers every byte before it.
//!
//! The Loro bytes are padded ([`crate::pad`]) before sealing.

use crate::codec::{Reader, Writer};
use crate::identity::{Purpose, SIGNATURE_LEN, SigningKeyPair, SigningPublic, split_signature};
use crate::key::SymKey;
use crate::pad;
use crate::rng::Random;
use crate::seal::{aad, open, seal};
use crate::{Error, FORMAT_V1, Id, Result, SUITE_V1, check_version};

/// The most peers one entry may carry. A device's push carries its own few; a snapshot carries
/// every peer of the document.
pub const MAX_PEERS: usize = 65_535;
/// The biggest sealed entry, matching the server's `MAX_UPDATE_BYTES` plus room for padding.
pub const MAX_ENTRY_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Update,
    /// A full snapshot (state and oplog) replacing the log through `through_seq`.
    Snapshot,
}

impl EntryKind {
    fn byte(self) -> u8 {
        match self {
            Self::Update => 1,
            Self::Snapshot => 2,
        }
    }

    fn from_byte(b: u8) -> Result<Self> {
        match b {
            1 => Ok(Self::Update),
            2 => Ok(Self::Snapshot),
            _ => Err(Error::Format("entry")),
        }
    }
}

/// An entry's clear fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryHeader {
    pub kind: EntryKind,
    pub workspace: Id,
    pub document: Id,
    /// The sync protocol's `DocKind`.
    pub document_kind: u8,
    pub container: Id,
    pub epoch: u32,
    /// The certified device that sealed and signed it.
    pub device: Id,
    /// For a snapshot, the last server sequence number it replaces; 0 for an update.
    pub through_seq: u64,
    /// The Loro peers whose changes it carries, ascending and without repeats.
    pub peers: Vec<u64>,
}

impl EntryHeader {
    fn encode(&self) -> Result<Vec<u8>> {
        if self.peers.len() > MAX_PEERS || !self.peers.windows(2).all(|w| w[0] < w[1]) {
            return Err(Error::Format("entry peers"));
        }
        if (self.kind == EntryKind::Update) != (self.through_seq == 0) {
            return Err(Error::Format("entry"));
        }
        let mut w = Writer::new();
        w.u8(FORMAT_V1)
            .u8(SUITE_V1)
            .u8(self.kind.byte())
            .bytes(&self.workspace)
            .bytes(&self.document)
            .u8(self.document_kind)
            .bytes(&self.container)
            .u32(self.epoch)
            .bytes(&self.device)
            .u64(self.through_seq);
        // Checked above.
        #[allow(clippy::cast_possible_truncation)]
        w.u16(self.peers.len() as u16);
        for p in &self.peers {
            w.u64(*p);
        }
        Ok(w.0)
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let kind = EntryKind::from_byte(r.u8()?)?;
        let header = Self {
            kind,
            workspace: r.array()?,
            document: r.array()?,
            document_kind: r.u8()?,
            container: r.array()?,
            epoch: r.u32()?,
            device: r.array()?,
            through_seq: r.u64()?,
            peers: {
                let n = usize::from(r.u16()?);
                let mut peers = Vec::with_capacity(n.min(r.remaining() / 8));
                for _ in 0..n {
                    peers.push(r.u64()?);
                }
                peers
            },
        };
        if !header.peers.windows(2).all(|w| w[0] < w[1])
            || (header.kind == EntryKind::Update) != (header.through_seq == 0)
        {
            return Err(Error::Format("entry"));
        }
        Ok(header)
    }
}

fn data_aad(header: &[u8]) -> Vec<u8> {
    aad("drusite entry data v1", header)
}

fn version_aad(header: &[u8]) -> Vec<u8> {
    aad("drusite entry version v1", header)
}

/// Seals and signs a Loro update or snapshot. `version` (the snapshot's encoded Loro version
/// vector) must be given for a snapshot and only for one.
pub fn seal_entry(
    header: &EntryHeader,
    document_key: &SymKey,
    device: &SigningKeyPair,
    loro: &[u8],
    version: Option<&[u8]>,
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    if version.is_some() != (header.kind == EntryKind::Snapshot) {
        return Err(Error::Format("entry"));
    }
    let head = header.encode()?;
    let mut w = Writer(head.clone());
    let padded = zeroize::Zeroizing::new(pad::pad(loro)?);
    w.var(&seal(document_key, &data_aad(&head), &padded, rng)?)?;
    if let Some(v) = version {
        w.var(&seal(document_key, &version_aad(&head), v, rng)?)?;
    }
    if w.0.len() + SIGNATURE_LEN > MAX_ENTRY_BYTES {
        return Err(Error::TooLarge);
    }
    let sig = device.sign(Purpose::Entry, &w.0);
    w.bytes(&sig);
    Ok(w.0)
}

/// An entry read without a key: what the server and every device can check.
#[derive(Debug, Clone)]
pub struct ParsedEntry<'a> {
    pub header: EntryHeader,
    header_bytes: &'a [u8],
    signed: &'a [u8],
    data: &'a [u8],
    version: Option<&'a [u8]>,
    signature: [u8; SIGNATURE_LEN],
}

impl<'a> ParsedEntry<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(Error::TooLarge);
        }
        let (signed, signature) = split_signature(bytes, "entry")?;
        let body = check_version(signed, "entry")?;
        let mut r = Reader::new(body, "entry");
        let header = EntryHeader::decode(&mut r)?;
        let header_len = signed.len() - r.remaining();
        let data = r.var()?;
        let version = match header.kind {
            EntryKind::Update => None,
            EntryKind::Snapshot => Some(r.var()?),
        };
        r.finish()?;
        Ok(Self {
            header,
            header_bytes: &signed[..header_len],
            signed,
            data,
            version,
            signature,
        })
    }

    /// Checks the device's signature. The server does this on every push; devices on every
    /// entry, against the device's certificate.
    pub fn verify(&self, device: &SigningPublic) -> Result<()> {
        device.verify(Purpose::Entry, self.signed, &self.signature)
    }

    /// The Loro bytes. Fails unless the entry was sealed with this key for exactly this header.
    /// Check [`Self::verify`] first.
    pub fn open(&self, document_key: &SymKey) -> Result<Vec<u8>> {
        let padded =
            zeroize::Zeroizing::new(open(document_key, &data_aad(self.header_bytes), self.data)?);
        Ok(pad::unpad(&padded)?.to_vec())
    }

    /// A snapshot's encoded version vector, without opening the snapshot itself.
    pub fn open_version(&self, document_key: &SymKey) -> Result<Vec<u8>> {
        let sealed = self.version.ok_or(Error::Format("entry"))?;
        open(document_key, &version_aad(self.header_bytes), sealed)
    }

    /// The header's bytes and the sealed version vector, which the server keeps beside the
    /// snapshot and hands out on their own (a few hundred bytes, where the snapshot may be
    /// megabytes). [`open_detached_version`] opens them.
    pub fn detached_version(&self) -> Option<(&'a [u8], &'a [u8])> {
        Some((self.header_bytes, self.version?))
    }
}

/// Reads a header on its own (as [`ParsedEntry::detached_version`] gives it), without any key:
/// which container and epoch the snapshot is sealed under.
pub fn read_header(header_bytes: &[u8]) -> Result<EntryHeader> {
    let body = check_version(header_bytes, "entry header")?;
    let mut r = Reader::new(body, "entry header");
    let header = EntryHeader::decode(&mut r)?;
    r.finish()?;
    Ok(header)
}

/// Opens a snapshot's version vector from what [`ParsedEntry::detached_version`] gave the
/// server. It opens only with the document's key and only with that snapshot's header, so the
/// server can't pass off another snapshot's vector. (A member holding the key could forge one;
/// the worst that does is make devices push changes again, which merging ignores.)
pub fn open_detached_version(
    document_key: &SymKey,
    header_bytes: &[u8],
    sealed_version: &[u8],
) -> Result<(EntryHeader, Vec<u8>)> {
    let body = check_version(header_bytes, "entry header")?;
    let mut r = Reader::new(body, "entry header");
    let header = EntryHeader::decode(&mut r)?;
    r.finish()?;
    if header.kind != EntryKind::Snapshot {
        return Err(Error::Format("entry header"));
    }
    let v = open(document_key, &version_aad(header_bytes), sealed_version)?;
    Ok((header, v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsRandom;

    fn header() -> EntryHeader {
        EntryHeader {
            kind: EntryKind::Update,
            workspace: [1; 16],
            document: [2; 16],
            document_kind: 2,
            container: [1; 16],
            epoch: 1,
            device: [3; 16],
            through_seq: 0,
            peers: vec![10, 20],
        }
    }

    #[test]
    fn seals_parses_verifies_and_opens() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let dev = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let bytes = seal_entry(&header(), &key, &dev, b"loro", None, &mut OsRandom).unwrap();
        let e = ParsedEntry::parse(&bytes).unwrap();
        assert_eq!(e.header, header());
        e.verify(&dev.public()).unwrap();
        assert_eq!(e.open(&key).unwrap(), b"loro");
        let other = SigningKeyPair::generate(&mut OsRandom).unwrap();
        assert_eq!(e.verify(&other.public()), Err(Error::Signature));
        let wrong = SymKey::generate(&mut OsRandom).unwrap();
        assert_eq!(e.open(&wrong), Err(Error::Open));
    }

    #[test]
    fn snapshots_carry_a_version_that_opens_on_its_own() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let dev = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let mut h = header();
        h.kind = EntryKind::Snapshot;
        h.through_seq = 500;
        let bytes = seal_entry(&h, &key, &dev, b"snap", Some(b"vv"), &mut OsRandom).unwrap();
        let e = ParsedEntry::parse(&bytes).unwrap();
        assert_eq!(e.open(&key).unwrap(), b"snap");
        assert_eq!(e.open_version(&key).unwrap(), b"vv");
        let (hb, sv) = e.detached_version().unwrap();
        let (dh, dv) = open_detached_version(&key, hb, sv).unwrap();
        assert_eq!((dh, dv.as_slice()), (h.clone(), &b"vv"[..]));
        assert!(seal_entry(&h, &key, &dev, b"snap", None, &mut OsRandom).is_err());
        assert!(seal_entry(&header(), &key, &dev, b"u", Some(b"vv"), &mut OsRandom).is_err());
    }

    #[test]
    fn refuses_unsorted_peers_and_bad_kinds() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let dev = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let mut h = header();
        h.peers = vec![20, 10];
        assert!(seal_entry(&h, &key, &dev, b"x", None, &mut OsRandom).is_err());
        let mut h = header();
        h.through_seq = 5;
        assert!(seal_entry(&h, &key, &dev, b"x", None, &mut OsRandom).is_err());
    }

    #[test]
    fn small_updates_are_padded() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let dev = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let a = seal_entry(&header(), &key, &dev, b"a", None, &mut OsRandom).unwrap();
        let b = seal_entry(&header(), &key, &dev, &[7; 40], None, &mut OsRandom).unwrap();
        assert_eq!(a.len(), b.len());
    }
}
