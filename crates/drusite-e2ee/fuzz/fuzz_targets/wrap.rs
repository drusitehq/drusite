// SPDX-License-Identifier: AGPL-3.0-or-later

//! Any bytes as a wrap, an epoch chain link or sealed account keys.

#![no_main]

use drusite_e2ee::SymKey;
use drusite_e2ee::identity::{AccountKeys, EncryptionKeyPair};
use drusite_e2ee::wrap::{WrapPurpose, chain_open, open_from};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let me = EncryptionKeyPair::from_seed(&[3; 32]);
    let key = SymKey::from_bytes([7; 32]);
    let _ = open_from(&me, WrapPurpose::ContainerToMember, b"ctx", data);
    let _ = chain_open(&key, &[1; 16], 2, data);
    let _ = AccountKeys::open(&key, &[1; 16], 1, data);
});
