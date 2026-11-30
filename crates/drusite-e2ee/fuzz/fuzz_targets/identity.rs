// SPDX-License-Identifier: AGPL-3.0-or-later

//! Any bytes as a device certificate, a key change or a public key.

#![no_main]

use drusite_e2ee::identity::{DeviceCertificate, EncryptionPublic, KeyChange, SigningKeyPair};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let account = SigningKeyPair::from_seed(&[5; 32]).public();
    let _ = DeviceCertificate::verify(data, &account);
    let _ = KeyChange::verify(data, &account, &[1; 16], 1);
    let _ = EncryptionPublic::from_bytes(data);
});
