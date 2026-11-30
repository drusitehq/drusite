// SPDX-License-Identifier: AGPL-3.0-or-later

//! XChaCha20-Poly1305 with a random 192-bit nonce: `nonce ‖ ciphertext ‖ tag`. Random nonces
//! need no counter, which matters when many devices seal under one key.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

use crate::key::SymKey;
use crate::rng::{self, Random};
use crate::{Error, Result};

pub(crate) const NONCE_LEN: usize = 24;
pub(crate) const TAG_LEN: usize = 16;

pub(crate) fn seal(
    key: &SymKey,
    aad: &[u8],
    plaintext: &[u8],
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    let nonce = rng::bytes::<NONCE_LEN>(rng)?;
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let ct = cipher
        .encrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| Error::TooLarge)?;
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(nonce.as_ref());
    out.extend_from_slice(&ct);
    Ok(out)
}

pub(crate) fn open(key: &SymKey, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < NONCE_LEN + TAG_LEN {
        return Err(Error::Open);
    }
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    let mut n = [0u8; NONCE_LEN];
    n.copy_from_slice(nonce);
    XChaCha20Poly1305::new(key.as_bytes().into())
        .decrypt(&XNonce::from(n), Payload { msg: ct, aad })
        .map_err(|_| Error::Open)
}

/// Associated data: a label, then the context, so no two uses can be confused.
pub(crate) fn aad(label: &str, context: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(label.len() + 1 + context.len());
    out.extend_from_slice(label.as_bytes());
    out.push(0);
    out.extend_from_slice(context);
    out
}
