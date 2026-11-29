// SPDX-License-Identifier: AGPL-3.0-or-later

//! Symmetric keys: an account's root key, container keys (a workspace's or a tree's, one per
//! epoch), document keys derived from them, and attachment keys.

use std::fmt;

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::rng::{self, Random};
use crate::{Id, Result};

pub const KEY_LEN: usize = 32;

/// A 32-byte symmetric key. Wiped from memory when dropped; never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct SymKey(Zeroizing<[u8; KEY_LEN]>);

impl SymKey {
    pub fn generate(rng: &mut impl Random) -> Result<Self> {
        Ok(Self(rng::bytes::<KEY_LEN>(rng)?))
    }

    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl fmt::Debug for SymKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SymKey(…)")
    }
}

/// HKDF-SHA256 with a label as salt, so every use of a key gets keys of its own.
pub(crate) fn derive(ikm: &[u8], label: &str, info: &[u8]) -> SymKey {
    let hk = Hkdf::<Sha256>::new(Some(label.as_bytes()), ikm);
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    // 32 bytes is always a valid HKDF-SHA256 output length.
    #[allow(clippy::expect_used)]
    hk.expand(info, out.as_mut())
        .expect("32 bytes is a valid HKDF-SHA256 length");
    SymKey(out)
}

/// A document's key: derived from its container's key at an epoch, never stored. Rotating the
/// container's key changes every document key in it at once.
pub fn document_key(container_key: &SymKey, container: &Id, epoch: u32, doc: &Id) -> SymKey {
    let mut info = Vec::with_capacity(36);
    info.extend_from_slice(container);
    info.extend_from_slice(&epoch.to_be_bytes());
    info.extend_from_slice(doc);
    derive(container_key.as_bytes(), "drusite document key v1", &info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_keys_differ_by_document_epoch_and_container() {
        let k = SymKey::from_bytes([7; 32]);
        let a = document_key(&k, &[1; 16], 1, &[2; 16]);
        assert_ne!(a, document_key(&k, &[1; 16], 2, &[2; 16]));
        assert_ne!(a, document_key(&k, &[1; 16], 1, &[3; 16]));
        assert_ne!(a, document_key(&k, &[9; 16], 1, &[2; 16]));
        assert_eq!(a, document_key(&k, &[1; 16], 1, &[2; 16]));
    }

    #[test]
    fn debug_hides_the_key() {
        assert_eq!(format!("{:?}", SymKey::from_bytes([1; 32])), "SymKey(…)");
    }
}
