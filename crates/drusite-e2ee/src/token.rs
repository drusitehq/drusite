// SPDX-License-Identifier: AGPL-3.0-or-later

//! Agent tokens that carry their own key (docs/security/e2ee.md §6.9).
//!
//! A token an agent sends to the server's `/mcp` is 32 random bytes. For an end-to-end encrypted
//! workspace, the person's app derives two key pairs from those bytes when it makes the token:
//!
//! - an encryption key pair (X-Wing), to which the app wraps the workspace's key
//!   ([`crate::wrap::WrapPurpose::ContainerToToken`]);
//! - a signing key pair (Ed25519), which the app certifies with the account's key like an agent
//!   device's, so what the token writes is signed like any device's edits.
//!
//! The server keeps only the public halves, the wraps, and the BLAKE3 hash of the token's text it
//! looks tokens up by. Each derivation is HKDF-SHA256 over the raw secret with a label of its own,
//! so neither the stored hash nor either key gives the other or the secret: on each request the
//! server derives the private keys from the token presented, opens the wrap, and drops them.
//!
//! What an agent changed is listed for the workspace's members with a sentence about it. In an
//! encrypted workspace the sentence names pages, so it's sealed with a key derived from the
//! workspace's key ([`seal_summary`]), which the server holds only while serving a request.

use zeroize::Zeroizing;

use crate::codec::{Reader, Writer};
use crate::identity::{EncryptionKeyPair, SigningKeyPair};
use crate::key::{SymKey, derive};
use crate::rng::Random;
use crate::seal::{aad, open, seal};
use crate::{Error, FORMAT_V1, Id, Result, SUITE_V1, check_version};

/// The raw secret's length: 256 bits.
pub const SECRET_LEN: usize = 32;

/// The keys a token's secret derives. Wiped from memory when dropped.
pub struct TokenKeys {
    pub signing: SigningKeyPair,
    pub encryption: EncryptionKeyPair,
}

impl std::fmt::Debug for TokenKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenKeys(…)")
    }
}

impl TokenKeys {
    /// The key pairs of a token's raw secret. Refuses a secret shorter than 256 bits.
    pub fn derive(secret: &[u8]) -> Result<Self> {
        if secret.len() < SECRET_LEN {
            return Err(Error::Format("agent token secret"));
        }
        let signing = derive(secret, "drusite agent token signing v1", b"");
        let encryption = derive(secret, "drusite agent token encryption v1", b"");
        Ok(Self {
            signing: SigningKeyPair::from_seed(signing.as_bytes()),
            encryption: EncryptionKeyPair::from_seed(encryption.as_bytes()),
        })
    }
}

/// The key an activity's summary is sealed with: derived from the container's key at `epoch`,
/// bound to the activity.
fn summary_key(container_key: &SymKey, container: &Id, epoch: u32, activity: &Id) -> SymKey {
    let mut info = Vec::with_capacity(36);
    info.extend_from_slice(container);
    info.extend_from_slice(&epoch.to_be_bytes());
    info.extend_from_slice(activity);
    derive(
        container_key.as_bytes(),
        "drusite agent activity key v1",
        &info,
    )
}

fn summary_aad(container: &Id, epoch: u32, activity: &Id) -> Vec<u8> {
    let mut c = container.to_vec();
    c.extend_from_slice(&epoch.to_be_bytes());
    c.extend_from_slice(activity);
    aad("drusite agent activity v1", &c)
}

/// Seals an agent call's summary under `container`'s key at `epoch`:
/// `format ‖ suite ‖ container [16] ‖ epoch u32 ‖ nonce ‖ ciphertext ‖ tag`.
pub fn seal_summary(
    container_key: &SymKey,
    container: &Id,
    epoch: u32,
    activity: &Id,
    summary: &str,
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    let key = summary_key(container_key, container, epoch, activity);
    let mut w = Writer::new();
    w.u8(FORMAT_V1).u8(SUITE_V1).bytes(container).u32(epoch);
    let mut out = w.0;
    out.extend(seal(
        &key,
        &summary_aad(container, epoch, activity),
        summary.as_bytes(),
        rng,
    )?);
    Ok(out)
}

/// Which container and epoch a sealed summary needs.
pub fn summary_key_of(sealed: &[u8]) -> Result<(Id, u32)> {
    let mut r = Reader::new(check_version(sealed, "sealed summary")?, "sealed summary");
    Ok((r.array()?, r.u32()?))
}

/// Opens what [`seal_summary`] sealed, with the container's key at the epoch it names.
pub fn open_summary(container_key: &SymKey, activity: &Id, sealed: &[u8]) -> Result<String> {
    let (container, epoch) = summary_key_of(sealed)?;
    let body = sealed
        .get(2 + 16 + 4..)
        .ok_or(Error::Format("sealed summary"))?;
    let key = summary_key(container_key, &container, epoch, activity);
    let plain = Zeroizing::new(open(&key, &summary_aad(&container, epoch, activity), body)?);
    String::from_utf8(plain.to_vec()).map_err(|_| Error::Format("sealed summary"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsRandom;
    use crate::wrap::{WrapPurpose, container_context, unwrap_key, wrap_key};

    #[test]
    fn a_secret_derives_the_same_keys_and_others_differ() {
        let a = TokenKeys::derive(&[1; 32]).unwrap();
        let again = TokenKeys::derive(&[1; 32]).unwrap();
        let b = TokenKeys::derive(&[2; 32]).unwrap();
        assert_eq!(a.signing.public(), again.signing.public());
        assert_eq!(a.encryption.public(), again.encryption.public());
        assert_ne!(a.signing.public(), b.signing.public());
        assert_ne!(a.encryption.public(), b.encryption.public());
        // The two key pairs aren't one seed used twice.
        assert_ne!(a.signing.seed().as_ref(), a.encryption.seed());
        assert!(TokenKeys::derive(&[1; 31]).is_err());
    }

    #[test]
    fn the_lookup_hash_opens_nothing() {
        // The server stores BLAKE3 of the token's text. Taken as a secret, it derives other
        // keys entirely, and the wrap doesn't open with them.
        let secret = [7u8; 32];
        let text = format!("dra_{}", "x".repeat(43));
        let hash = *blake3::hash(text.as_bytes()).as_bytes();
        let real = TokenKeys::derive(&secret).unwrap();
        let from_hash = TokenKeys::derive(&hash).unwrap();
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let ctx = container_context(&[3; 16], 1, &[4; 16], 0);
        let w = wrap_key(
            real.encryption.public(),
            WrapPurpose::ContainerToToken,
            &ctx,
            &key,
            &mut OsRandom,
        )
        .unwrap();
        assert_eq!(
            unwrap_key(&real.encryption, WrapPurpose::ContainerToToken, &ctx, &w).unwrap(),
            key
        );
        assert!(
            unwrap_key(
                &from_hash.encryption,
                WrapPurpose::ContainerToToken,
                &ctx,
                &w
            )
            .is_err()
        );
        // Nor is the wrap good for an agent device's purpose.
        assert!(
            unwrap_key(
                &real.encryption,
                WrapPurpose::ContainerToAgentDevice,
                &ctx,
                &w
            )
            .is_err()
        );
    }

    #[test]
    fn summaries_open_only_with_their_key_and_activity() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let other = SymKey::generate(&mut OsRandom).unwrap();
        let sealed =
            seal_summary(&key, &[5; 16], 3, &[6; 16], "Edited “Plans”", &mut OsRandom).unwrap();
        assert_eq!(summary_key_of(&sealed).unwrap(), ([5; 16], 3));
        assert_eq!(
            open_summary(&key, &[6; 16], &sealed).unwrap(),
            "Edited “Plans”"
        );
        assert!(open_summary(&other, &[6; 16], &sealed).is_err());
        assert!(open_summary(&key, &[7; 16], &sealed).is_err());
        let mut moved = sealed.clone();
        moved[2 + 16 + 3] ^= 1;
        assert!(open_summary(&key, &[6; 16], &moved).is_err());
        assert!(!sealed.windows(5).any(|w| w == b"Plans"));
    }
}
