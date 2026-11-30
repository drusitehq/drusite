// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sealing a key (or a small message) to someone's public key, with HPKE (RFC 9180) in base
//! mode: X-Wing, HKDF-SHA256 and ChaCha20-Poly1305. And the epoch chain: each epoch of a
//! container's key seals the one before it, so whoever has the current key can read history.
//!
//! A wrap is `format ‖ suite ‖ encapsulated key (1,120 bytes) ‖ ciphertext`. What it's for and
//! where it belongs (the [`WrapPurpose`] and a context such as the container, epoch and
//! recipient) go into HPKE's `info`, so a wrap can't be replayed for another purpose or place.

use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::XWing;
use hpke::{Deserializable as _, OpModeR, OpModeS, Serializable as _};
use zeroize::Zeroizing;

use crate::identity::{EncryptionKeyPair, EncryptionPublic};
use crate::key::{KEY_LEN, SymKey};
use crate::rng::{HpkeRng, Random};
use crate::seal::{aad, open, seal};
use crate::{Error, FORMAT_V1, Id, Result, SUITE_V1, check_version};

/// An X-Wing ciphertext (encapsulated key).
pub const ENCAPPED_LEN: usize = 1120;
/// The largest message [`seal_to`] takes: wraps are for keys and small results.
pub const MAX_MESSAGE: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WrapPurpose {
    /// An account's root key, to one of its devices (approval).
    RootToDevice = 1,
    /// An account's root key, to its recovery key.
    RootToRecovery = 2,
    /// A container's key at an epoch, to a person's account key.
    ContainerToMember = 3,
    /// A container's key at an epoch, to an agent device's own key.
    ContainerToAgentDevice = 4,
    /// A result the server made for someone (a transcript, with the opt-in), to their account key.
    ResultToAccount = 5,
    /// A container's key at an epoch, to an agent token's own key, derived from its secret
    /// ([`crate::token`]).
    ContainerToToken = 6,
}

fn info(purpose: WrapPurpose, context: &[u8]) -> Vec<u8> {
    let mut i = Vec::with_capacity(20 + context.len());
    i.extend_from_slice(b"drusite wrap v1\0");
    i.push(purpose as u8);
    i.extend_from_slice(context);
    i
}

/// Seals `message` so that only the holder of `to`'s private key can open it.
pub fn seal_to(
    to: &EncryptionPublic,
    purpose: WrapPurpose,
    context: &[u8],
    message: &[u8],
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    if message.len() > MAX_MESSAGE {
        return Err(Error::TooLarge);
    }
    let pk = to.hpke()?;
    let (encapped, ct) = hpke::single_shot_seal_with_rng::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeS::Base,
        &pk,
        &info(purpose, context),
        message,
        b"",
        &mut HpkeRng(rng),
    )
    .map_err(|_| Error::Format("HPKE seal"))?;
    let mut out = Vec::with_capacity(2 + ENCAPPED_LEN + ct.len());
    out.push(FORMAT_V1);
    out.push(SUITE_V1);
    out.extend_from_slice(&encapped.to_bytes());
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Opens what [`seal_to`] sealed to `with`'s public key, for the same purpose and context.
pub fn open_from(
    with: &EncryptionKeyPair,
    purpose: WrapPurpose,
    context: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let body = check_version(sealed, "wrap")?;
    if body.len() < ENCAPPED_LEN {
        return Err(Error::Format("wrap"));
    }
    let (enc, ct) = body.split_at(ENCAPPED_LEN);
    let encapped =
        <XWing as hpke::Kem>::EncappedKey::from_bytes(enc).map_err(|_| Error::Format("wrap"))?;
    hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeR::Base,
        with.private(),
        &encapped,
        &info(purpose, context),
        ct,
        b"",
    )
    .map(Zeroizing::new)
    .map_err(|_| Error::Open)
}

/// Wraps a key to someone's public key.
pub fn wrap_key(
    to: &EncryptionPublic,
    purpose: WrapPurpose,
    context: &[u8],
    key: &SymKey,
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    seal_to(to, purpose, context, key.as_bytes(), rng)
}

pub fn unwrap_key(
    with: &EncryptionKeyPair,
    purpose: WrapPurpose,
    context: &[u8],
    wrapped: &[u8],
) -> Result<SymKey> {
    let bytes = open_from(with, purpose, context, wrapped)?;
    let arr: [u8; KEY_LEN] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Format("wrapped key"))?;
    Ok(SymKey::from_bytes(arr))
}

/// The context of a container key's wrap: which container, which epoch, for whom (a person and
/// their key version, or a device).
pub fn container_context(
    container: &Id,
    epoch: u32,
    recipient: &Id,
    recipient_version: u32,
) -> Vec<u8> {
    let mut c = Vec::with_capacity(40);
    c.extend_from_slice(container);
    c.extend_from_slice(&epoch.to_be_bytes());
    c.extend_from_slice(recipient);
    c.extend_from_slice(&recipient_version.to_be_bytes());
    c
}

/// The context of a result's wrap ([`WrapPurpose::ResultToAccount`]): which job, for whom, and
/// their key version.
pub fn result_context(job: &Id, user: &Id, version: u32) -> Vec<u8> {
    let mut c = Vec::with_capacity(36);
    c.extend_from_slice(job);
    c.extend_from_slice(user);
    c.extend_from_slice(&version.to_be_bytes());
    c
}

fn chain_aad(container: &Id, epoch: u32) -> Vec<u8> {
    let mut c = container.to_vec();
    c.extend_from_slice(&epoch.to_be_bytes());
    aad("drusite epoch chain v1", &c)
}

/// The previous epoch's key, sealed by the key of `epoch` (its successor).
pub fn chain_seal(
    current: &SymKey,
    container: &Id,
    epoch: u32,
    previous: &SymKey,
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    if epoch < 2 {
        return Err(Error::Format("epoch chain"));
    }
    let mut out = vec![FORMAT_V1, SUITE_V1];
    out.extend(seal(
        current,
        &chain_aad(container, epoch),
        previous.as_bytes(),
        rng,
    )?);
    Ok(out)
}

/// The key of `epoch - 1`, from the link [`chain_seal`] made with the key of `epoch`.
pub fn chain_open(current: &SymKey, container: &Id, epoch: u32, link: &[u8]) -> Result<SymKey> {
    let body = check_version(link, "epoch chain")?;
    let bytes = Zeroizing::new(open(current, &chain_aad(container, epoch), body)?);
    let arr: [u8; KEY_LEN] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Format("epoch chain"))?;
    Ok(SymKey::from_bytes(arr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsRandom;

    #[test]
    fn wraps_open_only_for_their_key_purpose_and_context() {
        let alex = EncryptionKeyPair::generate(&mut OsRandom).unwrap();
        let sam = EncryptionKeyPair::generate(&mut OsRandom).unwrap();
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let ctx = container_context(&[1; 16], 3, &[2; 16], 1);
        let w = wrap_key(
            alex.public(),
            WrapPurpose::ContainerToMember,
            &ctx,
            &key,
            &mut OsRandom,
        )
        .unwrap();
        assert_eq!(w.len(), 2 + ENCAPPED_LEN + 32 + 16);
        assert_eq!(
            unwrap_key(&alex, WrapPurpose::ContainerToMember, &ctx, &w).unwrap(),
            key
        );
        assert!(unwrap_key(&sam, WrapPurpose::ContainerToMember, &ctx, &w).is_err());
        assert!(unwrap_key(&alex, WrapPurpose::ContainerToAgentDevice, &ctx, &w).is_err());
        let other = container_context(&[1; 16], 4, &[2; 16], 1);
        assert!(unwrap_key(&alex, WrapPurpose::ContainerToMember, &other, &w).is_err());
    }

    #[test]
    fn the_chain_walks_back() {
        let e1 = SymKey::generate(&mut OsRandom).unwrap();
        let e2 = SymKey::generate(&mut OsRandom).unwrap();
        let link = chain_seal(&e2, &[5; 16], 2, &e1, &mut OsRandom).unwrap();
        assert_eq!(chain_open(&e2, &[5; 16], 2, &link).unwrap(), e1);
        assert!(chain_open(&e2, &[5; 16], 3, &link).is_err());
        assert!(chain_open(&e1, &[5; 16], 2, &link).is_err());
        assert!(chain_seal(&e2, &[5; 16], 1, &e1, &mut OsRandom).is_err());
    }
}
