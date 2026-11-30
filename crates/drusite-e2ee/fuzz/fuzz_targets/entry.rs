// SPDX-License-Identifier: AGPL-3.0-or-later

//! Any bytes as a sealed entry: parsing, checking and opening must fail cleanly, never panic.

#![no_main]

use drusite_e2ee::SymKey;
use drusite_e2ee::entry::{ParsedEntry, open_detached_version};
use drusite_e2ee::identity::SigningKeyPair;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let key = SymKey::from_bytes([7; 32]);
    let dev = SigningKeyPair::from_seed(&[9; 32]).public();
    if let Ok(e) = ParsedEntry::parse(data) {
        let _ = e.verify(&dev);
        let _ = e.open(&key);
        let _ = e.open_version(&key);
        if let Some((h, v)) = e.detached_version() {
            let _ = open_detached_version(&key, h, v);
        }
    }
    let _ = open_detached_version(&key, data, data);
});
