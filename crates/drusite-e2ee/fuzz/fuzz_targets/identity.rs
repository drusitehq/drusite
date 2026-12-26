// SPDX-License-Identifier: AGPL-3.0-or-later

//! Any bytes as a device certificate, a key change, an approval's statement, an agent token's scope
//! or a public key.

#![no_main]

use drusite_e2ee::identity::{DeviceCertificate, EncryptionPublic, KeyChange, SigningKeyPair};
use drusite_e2ee::sas::Statement;
use drusite_e2ee::token::Scope;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let account = SigningKeyPair::from_seed(&[5; 32]).public();
    let _ = DeviceCertificate::verify(data, &account);
    let _ = KeyChange::verify(data, &account, &[1; 16], 1);
    let _ = Statement::verify(data, &account);
    let _ = Scope::verify(data, &account);
    let _ = EncryptionPublic::from_bytes(data);
});
