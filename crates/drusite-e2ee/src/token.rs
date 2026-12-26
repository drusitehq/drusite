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
//! The app also signs which workspaces the token is for ([`Scope`]), so a device that gives it a
//! workspace's next key doesn't go by the server's word.
//!
//! What an agent changed is listed for the workspace's members with a sentence about it. In an
//! encrypted workspace the sentence names pages, so it's sealed with a key derived from the
//! workspace's key ([`seal_summary`]), which the server holds only while serving a request. So is
//! what the call changed ([`seal_effects`]): it's what a member's device undoes.

use zeroize::Zeroizing;

use crate::codec::{Reader, Writer};
use crate::identity::{EncryptionKeyPair, Purpose, SigningKeyPair, SigningPublic, split_signature};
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

/// The workspaces an agent token was made for, signed by its person's account key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub user: Id,
    /// The account key version that signed it, the certificate's.
    pub account_version: u32,
    pub token: Id,
    pub workspaces: Vec<Id>,
}

impl Scope {
    pub fn sign(&self, account: &SigningKeyPair) -> Result<Vec<u8>> {
        let mut workspaces = self.workspaces.clone();
        workspaces.sort_unstable();
        workspaces.dedup();
        let mut w = Writer::new();
        w.u8(FORMAT_V1)
            .u8(SUITE_V1)
            .bytes(&self.user)
            .u32(self.account_version)
            .bytes(&self.token)
            .u32(u32::try_from(workspaces.len()).map_err(|_| Error::TooLarge)?);
        for id in &workspaces {
            w.bytes(id);
        }
        let sig = account.sign(Purpose::TokenScope, &w.0);
        w.bytes(&sig);
        Ok(w.0)
    }

    pub fn verify(bytes: &[u8], account: &SigningPublic) -> Result<Self> {
        let (body, sig) = split_signature(bytes, "token scope")?;
        account.verify(Purpose::TokenScope, body, &sig)?;
        let mut r = Reader::new(check_version(body, "token scope")?, "token scope");
        let (user, account_version, token) = (r.array()?, r.u32()?, r.array()?);
        let count = r.u32()?;
        // Signed, but still no more than there are bytes for.
        let workspaces = (0..count).map(|_| r.array()).collect::<Result<_>>()?;
        r.finish()?;
        Ok(Self {
            user,
            account_version,
            token,
            workspaces,
        })
    }
}

/// What's sealed about an agent's call, each under a key of its own.
#[derive(Clone, Copy)]
struct About {
    key: &'static str,
    aad: &'static str,
    what: &'static str,
}

const SUMMARY: About = About {
    key: "drusite agent activity key v1",
    aad: "drusite agent activity v1",
    what: "sealed summary",
};
const EFFECTS: About = About {
    key: "drusite agent effects key v1",
    aad: "drusite agent effects v1",
    what: "sealed effects",
};

impl About {
    /// The key it's sealed with: derived from the container's key at `epoch`, bound to the
    /// activity.
    fn key(self, container_key: &SymKey, container: &Id, epoch: u32, activity: &Id) -> SymKey {
        let mut info = Vec::with_capacity(36);
        info.extend_from_slice(container);
        info.extend_from_slice(&epoch.to_be_bytes());
        info.extend_from_slice(activity);
        derive(container_key.as_bytes(), self.key, &info)
    }

    fn aad(self, container: &Id, epoch: u32, activity: &Id) -> Vec<u8> {
        let mut c = container.to_vec();
        c.extend_from_slice(&epoch.to_be_bytes());
        c.extend_from_slice(activity);
        aad(self.aad, &c)
    }

    fn seal(
        self,
        container_key: &SymKey,
        container: &Id,
        epoch: u32,
        activity: &Id,
        plain: &str,
        rng: &mut impl Random,
    ) -> Result<Vec<u8>> {
        let key = self.key(container_key, container, epoch, activity);
        let mut w = Writer::new();
        w.u8(FORMAT_V1).u8(SUITE_V1).bytes(container).u32(epoch);
        let mut out = w.0;
        out.extend(seal(
            &key,
            &self.aad(container, epoch, activity),
            plain.as_bytes(),
            rng,
        )?);
        Ok(out)
    }

    fn open(self, container_key: &SymKey, activity: &Id, sealed: &[u8]) -> Result<String> {
        let (container, epoch) = key_of(sealed, self.what)?;
        let body = sealed.get(2 + 16 + 4..).ok_or(Error::Format(self.what))?;
        let key = self.key(container_key, &container, epoch, activity);
        let plain = Zeroizing::new(open(&key, &self.aad(&container, epoch, activity), body)?);
        String::from_utf8(plain.to_vec()).map_err(|_| Error::Format(self.what))
    }
}

fn key_of(sealed: &[u8], what: &'static str) -> Result<(Id, u32)> {
    let mut r = Reader::new(check_version(sealed, what)?, what);
    Ok((r.array()?, r.u32()?))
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
    SUMMARY.seal(container_key, container, epoch, activity, summary, rng)
}

/// Which container and epoch a sealed summary, or sealed effects, need.
pub fn summary_key_of(sealed: &[u8]) -> Result<(Id, u32)> {
    key_of(sealed, SUMMARY.what)
}

/// Opens what [`seal_summary`] sealed, with the container's key at the epoch it names.
pub fn open_summary(container_key: &SymKey, activity: &Id, sealed: &[u8]) -> Result<String> {
    SUMMARY.open(container_key, activity, sealed)
}

/// Seals what an agent's call changed (JSON), laid out as its summary is.
pub fn seal_effects(
    container_key: &SymKey,
    container: &Id,
    epoch: u32,
    activity: &Id,
    effects: &str,
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    EFFECTS.seal(container_key, container, epoch, activity, effects, rng)
}

/// Opens what [`seal_effects`] sealed, with the container's key at the epoch it names.
pub fn open_effects(container_key: &SymKey, activity: &Id, sealed: &[u8]) -> Result<String> {
    EFFECTS.open(container_key, activity, sealed)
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
        // Nor is the wrap good for another purpose.
        assert!(unwrap_key(&real.encryption, WrapPurpose::ContainerToMember, &ctx, &w).is_err());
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

    #[test]
    fn effects_open_only_as_effects_of_their_call() {
        let key = SymKey::generate(&mut OsRandom).unwrap();
        let effects = r#"[{"type":"created"}]"#;
        let sealed = seal_effects(&key, &[5; 16], 3, &[6; 16], effects, &mut OsRandom).unwrap();
        assert_eq!(open_effects(&key, &[6; 16], &sealed).unwrap(), effects);
        assert!(open_effects(&key, &[7; 16], &sealed).is_err());
        // Neither can be passed off as the other.
        assert!(open_summary(&key, &[6; 16], &sealed).is_err());
        let summary = seal_summary(&key, &[5; 16], 3, &[6; 16], effects, &mut OsRandom).unwrap();
        assert!(open_effects(&key, &[6; 16], &summary).is_err());
    }

    #[test]
    fn a_scope_is_its_accounts_and_names_its_workspaces() {
        let account = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let other = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let scope = |workspaces: &[Id]| Scope {
            user: [1; 16],
            account_version: 2,
            token: [3; 16],
            workspaces: workspaces.to_vec(),
        };
        let bytes = scope(&[[9; 16], [4; 16], [9; 16]]).sign(&account).unwrap();
        let read = Scope::verify(&bytes, &account.public()).unwrap();
        assert_eq!(read, scope(&[[4; 16], [9; 16]]));
        assert!(Scope::verify(&bytes, &other.public()).is_err());
        for at in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[at] ^= 1;
            assert!(Scope::verify(&changed, &account.public()).is_err());
        }
        let none = scope(&[]).sign(&account).unwrap();
        assert_eq!(Scope::verify(&none, &account.public()).unwrap(), scope(&[]));
    }
}
