// SPDX-License-Identifier: AGPL-3.0-or-later

//! The six-digit code that approves a new device (§3.3 of the plan): numeric comparison with a
//! commitment, the pattern of Bluetooth pairing and ZRTP.
//!
//! 1. The new device makes its keys and a random nonce, and sends its public keys with a
//!    **commitment** to the nonce ([`commit`]).
//! 2. The approving device sends a random nonce of its own.
//! 3. The new device reveals its nonce; the approving device checks it against the commitment
//!    ([`check`]).
//! 4. Both show [`code`]. The person compares them.
//!
//! The new device is bound to its nonce before it sees the approver's, and the approver's nonce
//! is fixed before the reveal, so a server in the middle gets one try at matching a six-digit
//! code (one in a million), not a search.
//!
//! The code proves the two devices to each other, not what the server says of the account. So the
//! approving device signs that too, with the key the code covers ([`Statement`]).

use hkdf::Hkdf;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::codec::{Reader, Writer};
use crate::identity::{EncryptionPublic, Purpose, SigningKeyPair, SigningPublic, split_signature};
use crate::rng::{self, Random};
use crate::{Error, FORMAT_V1, Id, Result, SUITE_V1, check_version};

pub const NONCE_LEN: usize = 32;

/// One side's public keys, as the other side sees them.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    pub signing: &'a SigningPublic,
    pub encryption: &'a EncryptionPublic,
}

impl Side<'_> {
    fn feed(&self, h: &mut Sha256) {
        h.update(self.signing.0);
        h.update((self.encryption.as_bytes().len() as u32).to_be_bytes());
        h.update(self.encryption.as_bytes());
    }
}

pub fn nonce(rng: &mut impl Random) -> Result<[u8; NONCE_LEN]> {
    Ok(*rng::bytes::<NONCE_LEN>(rng)?)
}

/// The new device's commitment to its nonce and keys.
pub fn commit(new_device: Side<'_>, nonce: &[u8; NONCE_LEN]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"drusite approval commitment v1\0");
    new_device.feed(&mut h);
    h.update(nonce);
    h.finalize().into()
}

/// The approving device's check of the revealed nonce.
pub fn check(new_device: Side<'_>, nonce: &[u8; NONCE_LEN], commitment: &[u8; 32]) -> Result<()> {
    if bool::from(commit(new_device, nonce).ct_eq(commitment)) {
        Ok(())
    } else {
        Err(Error::Signature)
    }
}

/// The code both screens show: six digits.
pub fn code(
    new_device: Side<'_>,
    approver: Side<'_>,
    new_nonce: &[u8; NONCE_LEN],
    approver_nonce: &[u8; NONCE_LEN],
) -> String {
    let mut h = Sha256::new();
    new_device.feed(&mut h);
    approver.feed(&mut h);
    let transcript = h.finalize();
    let mut ikm = [0u8; 2 * NONCE_LEN];
    ikm[..NONCE_LEN].copy_from_slice(new_nonce);
    ikm[NONCE_LEN..].copy_from_slice(approver_nonce);
    let hk = Hkdf::<Sha256>::new(Some(b"drusite approval code v1"), &ikm);
    let mut out = [0u8; 8];
    // 8 bytes is always a valid HKDF-SHA256 output length.
    #[allow(clippy::expect_used)]
    hk.expand(&transcript, &mut out).expect("8 bytes is valid");
    format!("{:06}", u64::from_be_bytes(out) % 1_000_000)
}

/// Both sides' keys and nonces, as one hash: which exchange a [`Statement`] ends.
pub fn transcript(
    new_device: Side<'_>,
    approver: Side<'_>,
    new_nonce: &[u8; NONCE_LEN],
    approver_nonce: &[u8; NONCE_LEN],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"drusite approval transcript v1\0");
    new_device.feed(&mut h);
    approver.feed(&mut h);
    h.update(new_nonce);
    h.update(approver_nonce);
    h.finalize().into()
}

/// What the approving device tells the new one about the account it joins, signed with the device
/// key the compared code covers: a server can't put an account of its own in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub user: Id,
    pub account_version: u32,
    /// The account's signing key at that version. Later ones follow from it by signed steps.
    pub account_signing: SigningPublic,
    /// The recovery key's public half, if the approving device knows it.
    pub recovery: Option<EncryptionPublic>,
    /// The new device.
    pub device: Id,
    /// The exchange it ends ([`transcript`]).
    pub transcript: [u8; 32],
}

impl Statement {
    pub fn sign(&self, approver: &SigningKeyPair) -> Result<Vec<u8>> {
        let mut w = Writer::new();
        w.u8(FORMAT_V1)
            .u8(SUITE_V1)
            .bytes(&self.user)
            .u32(self.account_version)
            .bytes(&self.account_signing.0)
            .var(self.recovery.as_ref().map_or(&[], |r| r.as_bytes()))?
            .bytes(&self.device)
            .bytes(&self.transcript);
        let sig = approver.sign(Purpose::DeviceApproval, &w.0);
        w.bytes(&sig);
        Ok(w.0)
    }

    pub fn verify(bytes: &[u8], approver: &SigningPublic) -> Result<Self> {
        let (body, sig) = split_signature(bytes, "device approval")?;
        approver.verify(Purpose::DeviceApproval, body, &sig)?;
        let mut r = Reader::new(check_version(body, "device approval")?, "device approval");
        let statement = Self {
            user: r.array()?,
            account_version: r.u32()?,
            account_signing: SigningPublic(r.array()?),
            recovery: match r.var()? {
                [] => None,
                key => Some(EncryptionPublic::from_bytes(key)?),
            },
            device: r.array()?,
            transcript: r.array()?,
        };
        r.finish()?;
        Ok(statement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::AccountKeys;
    use crate::rng::Deterministic;

    #[test]
    fn both_sides_agree_and_a_swapped_key_changes_the_code() {
        let new = AccountKeys::generate(&mut Deterministic::new("sas new")).unwrap();
        let old = AccountKeys::generate(&mut Deterministic::new("sas old")).unwrap();
        let evil = AccountKeys::generate(&mut Deterministic::new("sas evil")).unwrap();
        let (ns, np) = (new.signing.public(), new.encryption.public());
        let (os, op) = (old.signing.public(), old.encryption.public());
        let new_side = Side {
            signing: &ns,
            encryption: np,
        };
        let old_side = Side {
            signing: &os,
            encryption: op,
        };
        let n1 = nonce(&mut Deterministic::new("sas n1")).unwrap();
        let n2 = nonce(&mut Deterministic::new("sas n2")).unwrap();
        let c = commit(new_side, &n1);
        check(new_side, &n1, &c).unwrap();
        assert!(check(new_side, &n2, &c).is_err());
        let a = code(new_side, old_side, &n1, &n2);
        assert_eq!(a.len(), 6);
        assert_eq!(a, code(new_side, old_side, &n1, &n2));
        let es = evil.signing.public();
        let evil_side = Side {
            signing: &es,
            encryption: evil.encryption.public(),
        };
        assert!(check(evil_side, &n1, &c).is_err());
        assert_ne!(a, code(evil_side, old_side, &n1, &n2));
    }

    #[test]
    fn a_statement_is_the_approvers_and_says_what_it_said() {
        let r = &mut Deterministic::new("sas statement");
        let (new, old) = (
            AccountKeys::generate(r).unwrap(),
            AccountKeys::generate(r).unwrap(),
        );
        let (ns, os) = (new.signing.public(), old.signing.public());
        let new_side = Side {
            signing: &ns,
            encryption: new.encryption.public(),
        };
        let old_side = Side {
            signing: &os,
            encryption: old.encryption.public(),
        };
        let t = transcript(new_side, old_side, &[1; 32], &[2; 32]);
        assert_ne!(t, transcript(new_side, old_side, &[2; 32], &[1; 32]));
        assert_ne!(t, transcript(old_side, new_side, &[1; 32], &[2; 32]));
        for recovery in [None, Some(new.encryption.public().clone())] {
            let said = Statement {
                user: [3; 16],
                account_version: 4,
                account_signing: os,
                recovery,
                device: [5; 16],
                transcript: t,
            };
            let bytes = said.sign(&old.signing).unwrap();
            assert_eq!(Statement::verify(&bytes, &os).unwrap(), said);
            // Not another's, nor changed, nor a signature made for something else.
            assert!(Statement::verify(&bytes, &ns).is_err());
            for at in [2, 18, 22, 60, bytes.len() - 70, bytes.len() - 1] {
                let mut changed = bytes.clone();
                changed[at] ^= 1;
                assert!(Statement::verify(&changed, &os).is_err(), "byte {at}");
            }
            let body = &bytes[..bytes.len() - 64];
            let mut other = body.to_vec();
            other.extend(old.signing.sign(Purpose::DeviceCertificate, body));
            assert!(Statement::verify(&other, &os).is_err());
        }
    }
}
