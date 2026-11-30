// SPDX-License-Identifier: AGPL-3.0-or-later

//! Properties: whatever is sealed opens again, and changing any byte, field, key or context
//! makes it fail.

#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_e2ee::entry::{EntryHeader, EntryKind, ParsedEntry, seal_entry};
use drusite_e2ee::file::{open_file, seal_file};
use drusite_e2ee::identity::SigningKeyPair;
use drusite_e2ee::rng::Deterministic;
use drusite_e2ee::{SymKey, pad};
use proptest::prelude::*;

fn header(epoch: u32, peers: Vec<u64>) -> EntryHeader {
    EntryHeader {
        kind: EntryKind::Update,
        workspace: [1; 16],
        document: [2; 16],
        document_kind: 2,
        container: [1; 16],
        epoch,
        device: [3; 16],
        through_seq: 0,
        peers,
    }
}

fn sorted_peers() -> impl Strategy<Value = Vec<u64>> {
    prop::collection::btree_set(any::<u64>(), 0..8).prop_map(|s| s.into_iter().collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn padding_round_trips(data in prop::collection::vec(any::<u8>(), 0..5000)) {
        let p = pad::pad(&data).unwrap();
        prop_assert_eq!(p.len(), pad::padded_len(data.len()));
        prop_assert_eq!(pad::unpad(&p).unwrap(), &data[..]);
    }

    #[test]
    fn entries_round_trip(
        loro in prop::collection::vec(any::<u8>(), 0..3000),
        epoch in 1u32..1000,
        peers in sorted_peers(),
    ) {
        let r = &mut Deterministic::new("props entries");
        let key = SymKey::generate(r).unwrap();
        let dev = SigningKeyPair::generate(r).unwrap();
        let h = header(epoch, peers);
        let bytes = seal_entry(&h, &key, &dev, &loro, None, r).unwrap();
        let e = ParsedEntry::parse(&bytes).unwrap();
        e.verify(&dev.public()).unwrap();
        prop_assert_eq!(&e.header, &h);
        prop_assert_eq!(e.open(&key).unwrap(), loro);
    }

    /// Flipping any one byte of an entry is caught: it no longer parses, its signature fails, or
    /// it doesn't open.
    #[test]
    fn any_changed_byte_is_caught(at in any::<prop::sample::Index>(), bit in 0u8..8) {
        let r = &mut Deterministic::new("props tamper");
        let key = SymKey::generate(r).unwrap();
        let dev = SigningKeyPair::generate(r).unwrap();
        let mut bytes = seal_entry(&header(1, vec![1, 2]), &key, &dev, b"text", None, r).unwrap();
        let i = at.index(bytes.len());
        bytes[i] ^= 1 << bit;
        let caught = match ParsedEntry::parse(&bytes) {
            Err(_) => true,
            Ok(e) => e.verify(&dev.public()).is_err(),
        };
        prop_assert!(caught);
    }

    /// Even the key holder (another member) can't make an entry's header claim another place:
    /// the sealed part opens only under the header it was sealed with.
    #[test]
    fn a_resigned_header_does_not_open(epoch in 2u32..100) {
        let r = &mut Deterministic::new("props resign");
        let key = SymKey::generate(r).unwrap();
        let dev = SigningKeyPair::generate(r).unwrap();
        let original = seal_entry(&header(1, vec![]), &key, &dev, b"text", None, r).unwrap();
        let moved = seal_entry(&header(epoch, vec![]), &key, &dev, b"x", None, r).unwrap();
        // Splice the first entry's sealed data under the second's header (same lengths, since
        // both are padded to the minimum).
        prop_assert_eq!(original.len(), moved.len());
        let mut spliced = moved.clone();
        // format, suite, kind, workspace, document, document kind, container, epoch, device,
        // through_seq, peer count (no peers).
        let data_start = 2 + 1 + 16 + 16 + 1 + 16 + 4 + 16 + 8 + 2;
        let sig_start = spliced.len() - 64;
        spliced[data_start..sig_start].copy_from_slice(&original[data_start..sig_start]);
        // Re-sign it as the device would: the signature passes, the seal doesn't.
        let body = spliced[..sig_start].to_vec();
        let sig = dev.sign(drusite_e2ee::identity::Purpose::Entry, &body);
        spliced[sig_start..].copy_from_slice(&sig);
        let e = ParsedEntry::parse(&spliced).unwrap();
        e.verify(&dev.public()).unwrap();
        prop_assert!(e.open(&key).is_err());
    }

    #[test]
    fn files_round_trip(len in 0usize..200_000) {
        let r = &mut Deterministic::new("props files");
        let key = SymKey::generate(r).unwrap();
        let content: Vec<u8> = (0..len).map(|i| (i * 31 % 256) as u8).collect();
        let sealed = seal_file(&key, &[1; 16], &content, r).unwrap();
        prop_assert_eq!(open_file(&key, &[1; 16], &sealed).unwrap(), content);
    }
}
