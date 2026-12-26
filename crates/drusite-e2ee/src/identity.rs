// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who is who: signing key pairs (Ed25519), encryption key pairs (X-Wing, for HPKE), an
//! account's private keys sealed by its root key, device certificates, signed key changes and
//! safety codes.

use std::fmt;

use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};
use hpke::kem::XWing;
use hpke::{Deserializable as _, Kem as _, Serializable as _};
use sha2::{Digest as _, Sha512};
use zeroize::Zeroizing;

use crate::codec::{Reader, Writer};
use crate::key::SymKey;
use crate::rng::{self, Random};
use crate::seal::{aad, open, seal};
use crate::{Error, FORMAT_V1, Id, Result, SUITE_V1, check_version};

pub const SIGNATURE_LEN: usize = 64;
pub const SIGNING_PUBLIC_LEN: usize = 32;
/// An X-Wing encapsulation key.
pub const ENCRYPTION_PUBLIC_LEN: usize = 1216;

/// What a signature is for, signed in front of the message, so a signature made for one purpose
/// is never valid for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Purpose {
    Entry = 1,
    DeviceCertificate = 2,
    KeyChange = 3,
    /// What an approving device tells a new one ([`crate::sas::Statement`]).
    DeviceApproval = 4,
    /// The workspaces an agent token was made for ([`crate::token::Scope`]).
    TokenScope = 5,
}

fn signed_message(purpose: Purpose, msg: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(24 + msg.len());
    m.extend_from_slice(b"drusite signature v1\0");
    m.push(purpose as u8);
    m.extend_from_slice(msg);
    m
}

/// An Ed25519 key pair: an account's or a device's.
#[derive(Clone)]
pub struct SigningKeyPair(SigningKey);

impl SigningKeyPair {
    pub fn generate(rng: &mut impl Random) -> Result<Self> {
        let seed = rng::bytes::<32>(rng)?;
        Ok(Self::from_seed(&seed))
    }

    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }

    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    pub fn public(&self) -> SigningPublic {
        SigningPublic(self.0.verifying_key().to_bytes())
    }

    pub fn sign(&self, purpose: Purpose, msg: &[u8]) -> [u8; SIGNATURE_LEN] {
        self.0.sign(&signed_message(purpose, msg)).to_bytes()
    }
}

impl fmt::Debug for SigningKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SigningKeyPair")
            .field(&self.public())
            .finish()
    }
}

/// An Ed25519 public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SigningPublic(pub [u8; SIGNING_PUBLIC_LEN]);

impl SigningPublic {
    /// Checks `signature` strictly (no malleable or small-order keys or signatures).
    pub fn verify(
        &self,
        purpose: Purpose,
        msg: &[u8],
        signature: &[u8; SIGNATURE_LEN],
    ) -> Result<()> {
        let key = VerifyingKey::from_bytes(&self.0).map_err(|_| Error::Signature)?;
        key.verify_strict(
            &signed_message(purpose, msg),
            &ed25519_dalek::Signature::from_bytes(signature),
        )
        .map_err(|_| Error::Signature)
    }

    /// The safety code apps before 0.14 show: 30 digits in six groups of five, made as Signal makes
    /// its own half of a safety number (5,200 rounds of SHA-512 over the key and the person's ID), so
    /// finding another key with the same code costs about 2^100 work. It says nothing of the
    /// person's other keys: [`safety_code_v2`] does.
    pub fn safety_code(&self, user: &Id) -> String {
        let digest = Sha512::new()
            .chain_update(b"drusite safety code v1\0")
            .chain_update(self.0)
            .chain_update(user)
            .finalize();
        digits(digest, &self.0)
    }
}

/// 5,199 more rounds of SHA-512 over `digest` and `key`, as 30 digits.
fn digits(mut digest: sha2::digest::Output<Sha512>, key: &[u8]) -> String {
    for _ in 1..5200 {
        digest = Sha512::new()
            .chain_update(digest)
            .chain_update(key)
            .finalize();
    }
    let groups: Vec<String> = digest
        .as_chunks::<5>()
        .0
        .iter()
        .take(6)
        .map(|c| {
            let n = c.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
            format!("{:05}", n % 100_000)
        })
        .collect();
    groups.join(" ")
}

/// The safety code people compare to know someone's keys are really theirs: 30 digits, made as
/// [`SigningPublic::safety_code`]'s, over everything a device trusts of them. That's their current
/// keys (what container keys are wrapped to, too) and each earlier signing key their devices'
/// certificates are checked with (`earlier`, by version: those that signed steps lead from to the
/// current one).
pub fn safety_code_v2(current: &AccountPublic, earlier: &[(u32, SigningPublic)]) -> String {
    let mut earlier: Vec<&(u32, SigningPublic)> = earlier
        .iter()
        .filter(|(v, _)| *v < current.version)
        .collect();
    earlier.sort_by_key(|(v, _)| *v);
    earlier.dedup_by_key(|(v, _)| *v);
    let mut keys = Sha512::new()
        .chain_update(b"drusite safety code v2\0")
        .chain_update(current.user)
        .chain_update(current.version.to_be_bytes())
        .chain_update(current.signing.0)
        .chain_update((current.encryption.as_bytes().len() as u64).to_be_bytes())
        .chain_update(current.encryption.as_bytes())
        .chain_update((earlier.len() as u64).to_be_bytes());
    for (version, key) in earlier {
        keys.update(version.to_be_bytes());
        keys.update(key.0);
    }
    digits(keys.finalize(), &current.signing.0)
}

/// An X-Wing key pair (X25519 and ML-KEM-768), which receives wrapped keys through HPKE.
#[derive(Clone)]
pub struct EncryptionKeyPair {
    seed: Zeroizing<[u8; 32]>,
    private: <XWing as hpke::Kem>::PrivateKey,
    public: EncryptionPublic,
}

impl EncryptionKeyPair {
    pub fn generate(rng: &mut impl Random) -> Result<Self> {
        let seed = rng::bytes::<32>(rng)?;
        Ok(Self::from_seed(&seed))
    }

    /// The key pair HPKE's `DeriveKeyPair` makes from `seed`.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        let (private, public) = XWing::derive_keypair(seed);
        Self {
            seed: Zeroizing::new(*seed),
            private,
            public: EncryptionPublic(public.to_bytes().to_vec()),
        }
    }

    pub fn seed(&self) -> &[u8; 32] {
        &self.seed
    }

    pub fn public(&self) -> &EncryptionPublic {
        &self.public
    }

    pub(crate) fn private(&self) -> &<XWing as hpke::Kem>::PrivateKey {
        &self.private
    }
}

impl fmt::Debug for EncryptionKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EncryptionKeyPair(…)")
    }
}

/// An X-Wing public key.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct EncryptionPublic(Vec<u8>);

impl EncryptionPublic {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        <XWing as hpke::Kem>::PublicKey::from_bytes(bytes)
            .map_err(|_| Error::Format("X-Wing public key"))?;
        Ok(Self(bytes.to_vec()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub(crate) fn hpke(&self) -> Result<<XWing as hpke::Kem>::PublicKey> {
        <XWing as hpke::Kem>::PublicKey::from_bytes(&self.0)
            .map_err(|_| Error::Format("X-Wing public key"))
    }
}

impl fmt::Debug for EncryptionPublic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let h = blake3::hash(&self.0);
        write!(f, "EncryptionPublic({})", &h.to_hex()[..16])
    }
}

/// An account's private keys, which its root key seals and the server stores: the signing key,
/// the encryption key, and the account container key (for the person's own documents).
#[derive(Debug, Clone)]
pub struct AccountKeys {
    pub signing: SigningKeyPair,
    pub encryption: EncryptionKeyPair,
    pub container: SymKey,
}

impl AccountKeys {
    pub fn generate(rng: &mut impl Random) -> Result<Self> {
        Ok(Self {
            signing: SigningKeyPair::generate(rng)?,
            encryption: EncryptionKeyPair::generate(rng)?,
            container: SymKey::generate(rng)?,
        })
    }

    /// Sealed by the root key, bound to the account and the key version.
    pub fn seal(
        &self,
        root: &SymKey,
        user: &Id,
        version: u32,
        rng: &mut impl Random,
    ) -> Result<Vec<u8>> {
        let mut secrets = Zeroizing::new(Vec::with_capacity(96));
        secrets.extend_from_slice(self.signing.seed().as_ref());
        secrets.extend_from_slice(self.encryption.seed());
        secrets.extend_from_slice(self.container.as_bytes());
        let mut out = vec![FORMAT_V1, SUITE_V1];
        out.extend(seal(root, &account_aad(user, version), &secrets, rng)?);
        Ok(out)
    }

    pub fn open(root: &SymKey, user: &Id, version: u32, sealed: &[u8]) -> Result<Self> {
        let body = check_version(sealed, "sealed account keys")?;
        let secrets = Zeroizing::new(open(root, &account_aad(user, version), body)?);
        if secrets.len() != 96 {
            return Err(Error::Format("sealed account keys"));
        }
        let mut s = [0u8; 32];
        let mut e = [0u8; 32];
        let mut c = [0u8; 32];
        s.copy_from_slice(&secrets[..32]);
        e.copy_from_slice(&secrets[32..64]);
        c.copy_from_slice(&secrets[64..]);
        let keys = Self {
            signing: SigningKeyPair::from_seed(&s),
            encryption: EncryptionKeyPair::from_seed(&e),
            container: SymKey::from_bytes(c),
        };
        zeroize::Zeroize::zeroize(&mut s);
        zeroize::Zeroize::zeroize(&mut e);
        zeroize::Zeroize::zeroize(&mut c);
        Ok(keys)
    }

    /// The account's public keys at `version`.
    pub fn public(&self, user: Id, version: u32) -> AccountPublic {
        AccountPublic {
            user,
            version,
            signing: self.signing.public(),
            encryption: self.encryption.public().clone(),
        }
    }
}

fn account_aad(user: &Id, version: u32) -> Vec<u8> {
    let mut c = user.to_vec();
    c.extend_from_slice(&version.to_be_bytes());
    aad("drusite account keys v1", &c)
}

fn earlier_aad(user: &Id, version: u32) -> Vec<u8> {
    let mut c = user.to_vec();
    c.extend_from_slice(&version.to_be_bytes());
    aad("drusite earlier account keys v1", &c)
}

/// Each version's private keys take this many bytes in [`seal_earlier`]: the version, then the
/// signing seed, the encryption seed and the container key.
const EARLIER_LEN: usize = 4 + 96;

/// The private keys of an account's earlier versions, sealed by `version`'s root key: what a
/// device that only ever held `version` (one approved or recovered after a rotation) needs to
/// check certificates signed by the earlier keys, and to open what was wrapped to them. Only a
/// holder of the root key can make or open it, so the server can't slip in keys of its own.
pub fn seal_earlier(
    root: &SymKey,
    user: &Id,
    version: u32,
    earlier: &[(u32, &AccountKeys)],
    rng: &mut impl Random,
) -> Result<Vec<u8>> {
    let mut secrets = Zeroizing::new(Vec::with_capacity(earlier.len() * EARLIER_LEN));
    for (v, keys) in earlier {
        if *v >= version {
            return Err(Error::Format("earlier account keys"));
        }
        secrets.extend_from_slice(&v.to_be_bytes());
        secrets.extend_from_slice(keys.signing.seed().as_ref());
        secrets.extend_from_slice(keys.encryption.seed());
        secrets.extend_from_slice(keys.container.as_bytes());
    }
    let mut out = vec![FORMAT_V1, SUITE_V1];
    out.extend(seal(root, &earlier_aad(user, version), &secrets, rng)?);
    Ok(out)
}

/// Opens what [`seal_earlier`] made: each earlier version with its private keys.
pub fn open_earlier(
    root: &SymKey,
    user: &Id,
    version: u32,
    sealed: &[u8],
) -> Result<Vec<(u32, AccountKeys)>> {
    let body = check_version(sealed, "earlier account keys")?;
    let secrets = Zeroizing::new(open(root, &earlier_aad(user, version), body)?);
    if secrets.len() % EARLIER_LEN != 0 {
        return Err(Error::Format("earlier account keys"));
    }
    let mut out = Vec::with_capacity(secrets.len() / EARLIER_LEN);
    for chunk in secrets.as_chunks::<EARLIER_LEN>().0 {
        let mut v = [0u8; 4];
        v.copy_from_slice(&chunk[..4]);
        let v = u32::from_be_bytes(v);
        if v >= version {
            return Err(Error::Format("earlier account keys"));
        }
        let mut s = Zeroizing::new([0u8; 32]);
        let mut e = Zeroizing::new([0u8; 32]);
        let mut c = [0u8; 32];
        s.copy_from_slice(&chunk[4..36]);
        e.copy_from_slice(&chunk[36..68]);
        c.copy_from_slice(&chunk[68..100]);
        out.push((
            v,
            AccountKeys {
                signing: SigningKeyPair::from_seed(&s),
                encryption: EncryptionKeyPair::from_seed(&e),
                container: SymKey::from_bytes(c),
            },
        ));
        zeroize::Zeroize::zeroize(&mut c);
    }
    Ok(out)
}

/// An account's public keys at one version, as everyone sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPublic {
    pub user: Id,
    pub version: u32,
    pub signing: SigningPublic,
    pub encryption: EncryptionPublic,
}

impl AccountPublic {
    fn encode(&self, w: &mut Writer) -> Result<()> {
        w.bytes(&self.user)
            .u32(self.version)
            .bytes(&self.signing.0)
            .var(self.encryption.as_bytes())?;
        Ok(())
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            user: r.array()?,
            version: r.u32()?,
            signing: SigningPublic(r.array()?),
            encryption: EncryptionPublic::from_bytes(r.var()?)?,
        })
    }
}

/// A new version of an account's keys, signed by the version before it, so everyone who knew the
/// old key accepts the new one without a warning. A new version that isn't signed this way (the
/// person started over) is what makes a device say "safety code changed".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChange {
    pub new: AccountPublic,
}

impl KeyChange {
    pub fn sign(new: AccountPublic, previous: &SigningKeyPair) -> Result<Vec<u8>> {
        let mut w = Writer::new();
        w.u8(FORMAT_V1).u8(SUITE_V1);
        new.encode(&mut w)?;
        let sig = previous.sign(Purpose::KeyChange, &w.0);
        w.bytes(&sig);
        Ok(w.0)
    }

    /// Checks `bytes` is a key change signed by `previous`, from `previous_version` to the next.
    pub fn verify(
        bytes: &[u8],
        previous: &SigningPublic,
        user: &Id,
        previous_version: u32,
    ) -> Result<Self> {
        let (body, sig) = split_signature(bytes, "key change")?;
        previous.verify(Purpose::KeyChange, body, &sig)?;
        let mut r = Reader::new(check_version(body, "key change")?, "key change");
        let new = AccountPublic::decode(&mut r)?;
        r.finish()?;
        if &new.user != user || Some(new.version) != previous_version.checked_add(1) {
            return Err(Error::Format("key change"));
        }
        Ok(Self { new })
    }
}

/// A device's public keys, certified by its account's signing key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCertificate {
    pub user: Id,
    /// The account key version that signed it.
    pub account_version: u32,
    pub device: Id,
    pub signing: SigningPublic,
    pub encryption: EncryptionPublic,
    /// Unix milliseconds.
    pub created_ms: u64,
    /// An agent token's certificate (docs/security/e2ee.md §6.9), not a device's: it holds keys
    /// only for what it was given, never the account's root key.
    pub agent: bool,
}

impl DeviceCertificate {
    pub fn issue(&self, account: &SigningKeyPair) -> Result<Vec<u8>> {
        let mut w = Writer::new();
        w.u8(FORMAT_V1)
            .u8(SUITE_V1)
            .bytes(&self.user)
            .u32(self.account_version)
            .bytes(&self.device)
            .bytes(&self.signing.0)
            .var(self.encryption.as_bytes())?
            .u64(self.created_ms)
            .u8(u8::from(self.agent));
        let sig = account.sign(Purpose::DeviceCertificate, &w.0);
        w.bytes(&sig);
        Ok(w.0)
    }

    pub fn verify(bytes: &[u8], account: &SigningPublic) -> Result<Self> {
        let (body, sig) = split_signature(bytes, "device certificate")?;
        account.verify(Purpose::DeviceCertificate, body, &sig)?;
        let mut r = Reader::new(
            check_version(body, "device certificate")?,
            "device certificate",
        );
        let cert = Self {
            user: r.array()?,
            account_version: r.u32()?,
            device: r.array()?,
            signing: SigningPublic(r.array()?),
            encryption: EncryptionPublic::from_bytes(r.var()?)?,
            created_ms: r.u64()?,
            agent: match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err(Error::Format("device certificate")),
            },
        };
        r.finish()?;
        Ok(cert)
    }
}

pub(crate) fn split_signature<'a>(
    bytes: &'a [u8],
    what: &'static str,
) -> Result<(&'a [u8], [u8; SIGNATURE_LEN])> {
    let at = bytes
        .len()
        .checked_sub(SIGNATURE_LEN)
        .ok_or(Error::Format(what))?;
    let (body, sig) = bytes.split_at(at);
    let mut s = [0u8; SIGNATURE_LEN];
    s.copy_from_slice(sig);
    Ok((body, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsRandom;

    #[test]
    fn signatures_are_bound_to_their_purpose() {
        let k = SigningKeyPair::generate(&mut OsRandom).unwrap();
        let sig = k.sign(Purpose::Entry, b"m");
        k.public().verify(Purpose::Entry, b"m", &sig).unwrap();
        assert_eq!(
            k.public().verify(Purpose::KeyChange, b"m", &sig),
            Err(Error::Signature)
        );
        assert_eq!(
            k.public().verify(Purpose::Entry, b"n", &sig),
            Err(Error::Signature)
        );
    }

    #[test]
    fn account_keys_round_trip_and_are_bound() {
        let root = SymKey::generate(&mut OsRandom).unwrap();
        let keys = AccountKeys::generate(&mut OsRandom).unwrap();
        let sealed = keys.seal(&root, &[1; 16], 1, &mut OsRandom).unwrap();
        let opened = AccountKeys::open(&root, &[1; 16], 1, &sealed).unwrap();
        assert_eq!(opened.signing.public(), keys.signing.public());
        assert_eq!(opened.encryption.public(), keys.encryption.public());
        assert_eq!(opened.container, keys.container);
        assert!(AccountKeys::open(&root, &[2; 16], 1, &sealed).is_err());
        assert!(AccountKeys::open(&root, &[1; 16], 2, &sealed).is_err());
    }

    #[test]
    fn earlier_keys_round_trip_and_are_bound() {
        let root = SymKey::generate(&mut OsRandom).unwrap();
        let v1 = AccountKeys::generate(&mut OsRandom).unwrap();
        let v2 = AccountKeys::generate(&mut OsRandom).unwrap();
        let sealed =
            seal_earlier(&root, &[1; 16], 3, &[(2, &v2), (1, &v1)], &mut OsRandom).unwrap();
        let opened = open_earlier(&root, &[1; 16], 3, &sealed).unwrap();
        assert_eq!(opened.len(), 2);
        assert_eq!(opened[0].0, 2);
        assert_eq!(opened[0].1.signing.public(), v2.signing.public());
        assert_eq!(opened[1].0, 1);
        assert_eq!(opened[1].1.encryption.public(), v1.encryption.public());
        assert_eq!(opened[1].1.container, v1.container);
        // Bound to the account, the version, and the root key; never a version at or after its own.
        assert!(open_earlier(&root, &[2; 16], 3, &sealed).is_err());
        assert!(open_earlier(&root, &[1; 16], 4, &sealed).is_err());
        let other = SymKey::generate(&mut OsRandom).unwrap();
        assert!(open_earlier(&other, &[1; 16], 3, &sealed).is_err());
        assert!(seal_earlier(&root, &[1; 16], 2, &[(2, &v2)], &mut OsRandom).is_err());
        // Nor is it mistaken for a version's own sealed keys.
        assert!(AccountKeys::open(&root, &[1; 16], 3, &sealed).is_err());
        let empty = seal_earlier(&root, &[1; 16], 3, &[], &mut OsRandom).unwrap();
        assert!(open_earlier(&root, &[1; 16], 3, &empty).unwrap().is_empty());
    }

    #[test]
    fn certificates_and_key_changes_verify() {
        let account = AccountKeys::generate(&mut OsRandom).unwrap();
        let device = AccountKeys::generate(&mut OsRandom).unwrap();
        let cert = DeviceCertificate {
            user: [1; 16],
            account_version: 1,
            device: [2; 16],
            signing: device.signing.public(),
            encryption: device.encryption.public().clone(),
            created_ms: 1,
            agent: true,
        };
        let bytes = cert.issue(&account.signing).unwrap();
        assert_eq!(
            DeviceCertificate::verify(&bytes, &account.signing.public()).unwrap(),
            cert
        );
        assert!(DeviceCertificate::verify(&bytes, &device.signing.public()).is_err());

        let next = AccountKeys::generate(&mut OsRandom).unwrap();
        let change = KeyChange::sign(next.public([1; 16], 2), &account.signing).unwrap();
        let ok = KeyChange::verify(&change, &account.signing.public(), &[1; 16], 1).unwrap();
        assert_eq!(ok.new.signing, next.signing.public());
        assert!(KeyChange::verify(&change, &account.signing.public(), &[1; 16], 2).is_err());
        assert!(KeyChange::verify(&change, &next.signing.public(), &[1; 16], 1).is_err());
    }

    #[test]
    fn safety_codes_are_thirty_digits_and_per_person() {
        let k = SigningKeyPair::from_seed(&[3; 32]).public();
        let code = k.safety_code(&[1; 16]);
        assert_eq!(code.len(), 35);
        assert_eq!(code.split(' ').count(), 6);
        assert_ne!(code, k.safety_code(&[2; 16]));
    }
}
