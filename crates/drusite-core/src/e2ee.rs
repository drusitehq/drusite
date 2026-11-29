// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end encryption on this device, the account half (docs/phase11.md §3): the account's
//! keys, this device's own keys, the recovery key, and approving a new device.
//!
//! Every key stays in the encrypted store. What leaves the core is public keys, sealed and
//! wrapped bytes, a six-digit code, and (once, at setup or when it's replaced) the recovery
//! key's words. The UI carries the server's answers in and the bodies to send out through
//! [`crate::api::Command::Api`], so the same flow runs in the apps, the browser and tests.
//!
//! What's kept, under the store's `e2ee` table:
//! - `held`: the account's root key, its private keys at the current version (and earlier ones),
//!   and this device's key pairs: what a device that holds the keys has.
//! - `waiting`: this device's key pairs and the nonce it committed to, while it waits to be
//!   approved.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_e2ee::identity::{
    AccountKeys, DeviceCertificate, EncryptionKeyPair, EncryptionPublic, KeyChange, SigningKeyPair,
    SigningPublic,
};
use drusite_e2ee::recovery::RecoveryKey;
use drusite_e2ee::sas::{self, Side};
use drusite_e2ee::wrap::{WrapPurpose, unwrap_key, wrap_key};
use drusite_e2ee::{OsRandom, SymKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::api::{ApiError, E2eeStatus, ErrorCode};
use crate::store::Store;

const HELD: &str = "held";
const WAITING: &str = "waiting";

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Result<Vec<u8>, ApiError> {
    URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(|_| invalid("the server sent bytes that aren't base64"))
}

fn invalid(m: &str) -> ApiError {
    ApiError::new(ErrorCode::Invalid, m)
}

fn crypto(e: drusite_e2ee::Error) -> ApiError {
    ApiError::new(ErrorCode::Invalid, format!("encryption: {e}"))
}

fn array32(v: &[u8], what: &str) -> Result<[u8; 32], ApiError> {
    v.try_into()
        .map_err(|_| invalid(&format!("{what} isn't 32 bytes")))
}

fn uuid_bytes(s: &str) -> Result<[u8; 16], ApiError> {
    Uuid::parse_str(s)
        .map(|u| *u.as_bytes())
        .map_err(|_| invalid("not an ID"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// An account version's private keys, as seeds.
#[derive(Clone, Serialize, Deserialize)]
struct Seeds {
    version: u32,
    signing: [u8; 32],
    encryption: [u8; 32],
    container: [u8; 32],
}

impl Seeds {
    fn of(version: u32, keys: &AccountKeys) -> Self {
        Self {
            version,
            signing: *keys.signing.seed(),
            encryption: *keys.encryption.seed(),
            container: *keys.container.as_bytes(),
        }
    }

    fn keys(&self) -> AccountKeys {
        AccountKeys {
            signing: SigningKeyPair::from_seed(&self.signing),
            encryption: EncryptionKeyPair::from_seed(&self.encryption),
            container: SymKey::from_bytes(self.container),
        }
    }
}

impl Drop for Seeds {
    fn drop(&mut self) {
        self.signing.zeroize();
        self.encryption.zeroize();
        self.container.zeroize();
    }
}

/// What a device that holds the account's keys keeps.
#[derive(Clone, Serialize, Deserialize)]
struct Held {
    user: [u8; 16],
    device: [u8; 16],
    root: [u8; 32],
    current: Seeds,
    /// Earlier versions, newest first, for what was sealed before a rotation.
    earlier: Vec<Seeds>,
    device_signing: [u8; 32],
    device_encryption: [u8; 32],
}

impl Drop for Held {
    fn drop(&mut self) {
        self.root.zeroize();
        self.device_signing.zeroize();
        self.device_encryption.zeroize();
    }
}

/// A device waiting to be approved: its key pairs, and the nonce it committed to.
#[derive(Clone, Serialize, Deserialize)]
struct Waiting {
    device_signing: [u8; 32],
    device_encryption: [u8; 32],
    nonce: [u8; 32],
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.device_signing.zeroize();
        self.device_encryption.zeroize();
        self.nonce.zeroize();
    }
}

fn load<T: serde::de::DeserializeOwned>(store: &Store, name: &str) -> Result<Option<T>, ApiError> {
    let Some(bytes) = store.e2ee(name)? else {
        return Ok(None);
    };
    let bytes = Zeroizing::new(bytes);
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| ApiError::new(ErrorCode::Internal, format!("stored keys don't read: {e}")))
}

fn save<T: Serialize>(store: &mut Store, name: &str, value: Option<&T>) -> Result<(), ApiError> {
    match value {
        Some(v) => {
            let bytes = Zeroizing::new(
                serde_json::to_vec(v)
                    .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?,
            );
            store.set_e2ee(name, Some(&bytes))?;
        }
        None => store.set_e2ee(name, None)?,
    }
    Ok(())
}

// ---- The server's account record, as `GET /api/v1/account/keys` gives it ---------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerKeys {
    keys: Option<ServerAccount>,
    user: String,
    this_device: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerAccount {
    version: u32,
    signing_public: String,
    encryption_public: String,
    sealed_private: String,
    recovery_public: String,
    root_wrapped_recovery: String,
    #[serde(default)]
    key_changes: Vec<ServerKeyChange>,
    device: Option<ServerWrap>,
    #[serde(default)]
    devices: Vec<ServerDevice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerKeyChange {
    version: u32,
    key_change: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerWrap {
    certificate: String,
    root_wrapped: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerDevice {
    device: String,
    certificate: String,
}

fn parse_keys(json: &str) -> Result<ServerKeys, ApiError> {
    serde_json::from_str(json).map_err(|e| invalid(&format!("the server's keys don't read: {e}")))
}

impl ServerAccount {
    fn signing(&self) -> Result<SigningPublic, ApiError> {
        Ok(SigningPublic(array32(
            &unb64(&self.signing_public)?,
            "a signing key",
        )?))
    }
}

// ---- The core's side ---------------------------------------------------------------------------

/// Nonces this device sent as an approver, by request, until it approves or gives up. Kept in
/// memory only: an approval that outlives the app starts again.
#[derive(Default)]
pub(crate) struct Answers(HashMap<String, [u8; 32]>);

impl std::fmt::Debug for Answers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Answers({} open)", self.0.len())
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        for n in self.0.values_mut() {
            n.zeroize();
        }
    }
}

/// What this device holds, without asking the server.
pub(crate) fn local_status(store: &Store) -> Result<E2eeStatus, ApiError> {
    if let Some(held) = load::<Held>(store, HELD)? {
        return Ok(E2eeStatus::Ready {
            version: held.current.version,
        });
    }
    if load::<Waiting>(store, WAITING)?.is_some() {
        return Ok(E2eeStatus::Waiting);
    }
    Ok(E2eeStatus::Unknown)
}

/// The body that registers `device` as holding `held`'s keys: a certificate signed by the
/// account key, and the root key wrapped to the device's own key.
fn registration(
    held: &Held,
    device_encryption: &EncryptionKeyPair,
    device_signing: &SigningKeyPair,
) -> Result<Value, ApiError> {
    let account = held.current.keys();
    let cert = DeviceCertificate {
        user: held.user,
        account_version: held.current.version,
        device: held.device,
        signing: device_signing.public(),
        encryption: device_encryption.public().clone(),
        created_ms: now_ms(),
        agent: false,
    };
    let certificate = cert.issue(&account.signing).map_err(crypto)?;
    let root = SymKey::from_bytes(held.root);
    let wrapped = wrap_key(
        device_encryption.public(),
        WrapPurpose::RootToDevice,
        &root_context(&held.user, held.current.version, &held.device),
        &root,
        &mut OsRandom,
    )
    .map_err(crypto)?;
    Ok(json!({
        "device": Uuid::from_bytes(held.device).to_string(),
        "certificate": b64(&certificate),
        "rootWrapped": b64(&wrapped),
    }))
}

fn root_context(user: &[u8; 16], version: u32, device: &[u8; 16]) -> Vec<u8> {
    let mut c = user.to_vec();
    c.extend_from_slice(&version.to_be_bytes());
    c.extend_from_slice(device);
    c
}

fn recovery_context(user: &[u8; 16], version: u32) -> Vec<u8> {
    let mut c = user.to_vec();
    c.extend_from_slice(&version.to_be_bytes());
    c
}

/// Makes the account's first keys, held by this device. Returns the body for
/// `POST /api/v1/account/keys` and the recovery key's words, which are never shown again.
pub(crate) fn set_up(
    store: &mut Store,
    user: &str,
    device: &str,
) -> Result<(Value, Zeroizing<String>), ApiError> {
    if load::<Held>(store, HELD)?.is_some() {
        return Err(invalid("this device already has encryption keys"));
    }
    let user = uuid_bytes(user)?;
    let device = uuid_bytes(device)?;
    let r = &mut OsRandom;
    let root = SymKey::generate(r).map_err(crypto)?;
    let account = AccountKeys::generate(r).map_err(crypto)?;
    let recovery = RecoveryKey::generate(r).map_err(crypto)?;
    let dev_sign = SigningKeyPair::generate(r).map_err(crypto)?;
    let dev_enc = EncryptionKeyPair::generate(r).map_err(crypto)?;
    let held = Held {
        user,
        device,
        root: *root.as_bytes(),
        current: Seeds::of(1, &account),
        earlier: Vec::new(),
        device_signing: *dev_sign.seed(),
        device_encryption: *dev_enc.seed(),
    };
    let body = account_body(
        &held,
        &account,
        &recovery,
        "setup",
        None,
        vec![registration(&held, &dev_enc, &dev_sign)?],
    )?;
    save(store, HELD, Some(&held))?;
    save::<Waiting>(store, WAITING, None)?;
    Ok((body, recovery.words()))
}

/// The body of `POST /api/v1/account/keys` for `held`'s current version.
fn account_body(
    held: &Held,
    account: &AccountKeys,
    recovery: &RecoveryKey,
    kind: &str,
    key_change: Option<Vec<u8>>,
    devices: Vec<Value>,
) -> Result<Value, ApiError> {
    let root = SymKey::from_bytes(held.root);
    let version = held.current.version;
    let sealed = account
        .seal(&root, &held.user, version, &mut OsRandom)
        .map_err(crypto)?;
    let rk = recovery.key_pair();
    let wrapped = wrap_key(
        rk.public(),
        WrapPurpose::RootToRecovery,
        &recovery_context(&held.user, version),
        &root,
        &mut OsRandom,
    )
    .map_err(crypto)?;
    Ok(json!({
        "kind": kind,
        "version": version,
        "signingPublic": b64(&account.signing.public().0),
        "encryptionPublic": b64(account.encryption.public().as_bytes()),
        "sealedPrivate": b64(&sealed),
        "recoveryPublic": b64(rk.public().as_bytes()),
        "rootWrappedRecovery": b64(&wrapped),
        "keyChange": key_change.map(|k| b64(&k)),
        "devices": devices,
    }))
}

/// Brings this device up to date with the server's record of the account's keys: adopts a newer
/// version this device was given, finishes an approval, or says why it can't.
pub(crate) fn sync(store: &mut Store, server_json: &str) -> Result<E2eeStatus, ApiError> {
    let server = parse_keys(server_json)?;
    let held = load::<Held>(store, HELD)?;
    let waiting = load::<Waiting>(store, WAITING)?;
    let Some(account) = server.keys else {
        return Ok(match held {
            // Keys this device made that the server never took: nothing was sealed with them.
            Some(_) => E2eeStatus::Mismatch,
            None => E2eeStatus::NotSetUp,
        });
    };
    let this_device = uuid_bytes(&server.this_device)?;
    let signing = account.signing()?;
    let Some(wrap) = &account.device else {
        return Ok(match (held, waiting) {
            (Some(_), _) => E2eeStatus::Removed,
            (None, Some(_)) => E2eeStatus::Waiting,
            (None, None) => E2eeStatus::NeedsDevice,
        });
    };
    let cert_bytes = unb64(&wrap.certificate)?;
    let cert = DeviceCertificate::verify(&cert_bytes, &signing).map_err(crypto)?;
    if cert.device != this_device
        || cert.account_version != account.version
        || cert.user != uuid_bytes(&server.user)?
    {
        return Err(invalid("the server sent another device's certificate"));
    }

    // Which device key pair the root key was wrapped to: the one this device holds, or the one it
    // made while waiting for approval.
    let (dev_sign_seed, dev_enc_seed, user) = match (&held, &waiting) {
        (Some(h), _) => (h.device_signing, h.device_encryption, h.user),
        (None, Some(w)) => (
            w.device_signing,
            w.device_encryption,
            uuid_bytes(&server.user)?,
        ),
        (None, None) => return Ok(E2eeStatus::NeedsDevice),
    };
    let dev_sign = SigningKeyPair::from_seed(&dev_sign_seed);
    let dev_enc = EncryptionKeyPair::from_seed(&dev_enc_seed);
    if cert.signing != dev_sign.public() || &cert.encryption != dev_enc.public() {
        return Ok(match held {
            Some(_) => E2eeStatus::Removed,
            None => E2eeStatus::Waiting,
        });
    }

    if let Some(h) = &held {
        if h.current.version == account.version {
            if h.current.keys().signing.public() != signing {
                return Ok(E2eeStatus::Mismatch);
            }
            return Ok(E2eeStatus::Ready {
                version: account.version,
            });
        }
        if account.version < h.current.version {
            return Ok(E2eeStatus::Mismatch);
        }
        // A newer version: each step must be signed by the one before it, from what this device
        // trusts. An unsigned step is a reset, which this device doesn't follow silently.
        let mut trusted = h.current.keys().signing.public();
        let mut from = h.current.version;
        for step in account
            .key_changes
            .iter()
            .filter(|k| k.version > h.current.version)
        {
            let Some(kc) = &step.key_change else {
                return Ok(E2eeStatus::Mismatch);
            };
            let change = KeyChange::verify(&unb64(kc)?, &trusted, &h.user, from).map_err(crypto)?;
            trusted = change.new.signing;
            from = change.new.version;
        }
        if from != account.version || trusted != signing {
            return Ok(E2eeStatus::Mismatch);
        }
    }

    // Open the root key wrapped to this device, and the account's private keys with it.
    let root = unwrap_key(
        &dev_enc,
        WrapPurpose::RootToDevice,
        &root_context(&user, account.version, &this_device),
        &unb64(&wrap.root_wrapped)?,
    )
    .map_err(crypto)?;
    let keys = AccountKeys::open(
        &root,
        &user,
        account.version,
        &unb64(&account.sealed_private)?,
    )
    .map_err(crypto)?;
    if keys.signing.public() != signing
        || keys.encryption.public().as_bytes() != unb64(&account.encryption_public)?.as_slice()
    {
        return Err(invalid("the server's keys don't match what they open to"));
    }
    let mut earlier = Vec::new();
    if let Some(h) = &held {
        earlier.push(h.current.clone());
        earlier.extend(h.earlier.iter().cloned());
    }
    let new = Held {
        user,
        device: this_device,
        root: *root.as_bytes(),
        current: Seeds::of(account.version, &keys),
        earlier,
        device_signing: dev_sign_seed,
        device_encryption: dev_enc_seed,
    };
    save(store, HELD, Some(&new))?;
    save::<Waiting>(store, WAITING, None)?;
    Ok(E2eeStatus::Ready {
        version: account.version,
    })
}

/// This device asks to be approved: new key pairs and a commitment, for
/// `POST /api/v1/account/approvals`.
pub(crate) fn request_approval(store: &mut Store) -> Result<Value, ApiError> {
    if load::<Held>(store, HELD)?.is_some() {
        return Err(invalid("this device already has your keys"));
    }
    let r = &mut OsRandom;
    let sign = SigningKeyPair::generate(r).map_err(crypto)?;
    let enc = EncryptionKeyPair::generate(r).map_err(crypto)?;
    let nonce = sas::nonce(r).map_err(crypto)?;
    let pub_sign = sign.public();
    let commitment = sas::commit(
        Side {
            signing: &pub_sign,
            encryption: enc.public(),
        },
        &nonce,
    );
    let waiting = Waiting {
        device_signing: *sign.seed(),
        device_encryption: *enc.seed(),
        nonce,
    };
    save(store, WAITING, Some(&waiting))?;
    Ok(json!({
        "signingPublic": b64(&pub_sign.0),
        "encryptionPublic": b64(enc.public().as_bytes()),
        "commitment": b64(&commitment),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerApproval {
    id: String,
    signing_public: String,
    encryption_public: String,
    commitment: String,
    approver_nonce: Option<String>,
    new_nonce: Option<String>,
    approver_certificate: Option<String>,
    device: String,
}

fn parse_approval(json: &str) -> Result<ServerApproval, ApiError> {
    serde_json::from_str(json).map_err(|e| invalid(&format!("the approval doesn't read: {e}")))
}

/// The new device's side, once a device has answered: the nonce to reveal and the code to show.
/// `account_signing` is the account's signing key from `GET /api/v1/account/keys`, which the
/// approver's certificate must be signed by.
pub(crate) fn reveal(
    store: &Store,
    approval_json: &str,
    account_signing: &str,
) -> Result<(Value, String), ApiError> {
    let waiting = load::<Waiting>(store, WAITING)?
        .ok_or_else(|| invalid("this device isn't waiting to be approved"))?;
    let a = parse_approval(approval_json)?;
    let account = SigningPublic(array32(&unb64(account_signing)?, "a signing key")?);
    let approver = DeviceCertificate::verify(
        &unb64(
            a.approver_certificate
                .as_deref()
                .ok_or_else(|| invalid("no device has answered yet"))?,
        )?,
        &account,
    )
    .map_err(crypto)?;
    let approver_nonce = array32(
        &unb64(
            a.approver_nonce
                .as_deref()
                .ok_or_else(|| invalid("no device has answered yet"))?,
        )?,
        "a nonce",
    )?;
    let sign = SigningKeyPair::from_seed(&waiting.device_signing);
    let enc = EncryptionKeyPair::from_seed(&waiting.device_encryption);
    let mine = sign.public();
    let code = sas::code(
        Side {
            signing: &mine,
            encryption: enc.public(),
        },
        Side {
            signing: &approver.signing,
            encryption: &approver.encryption,
        },
        &waiting.nonce,
        &approver_nonce,
    );
    let _ = a.id;
    Ok((json!({ "nonce": b64(&waiting.nonce) }), code))
}

/// The approving device's answer: a nonce, kept until it approves.
pub(crate) fn answer(
    store: &Store,
    answers: &mut Answers,
    approval_json: &str,
) -> Result<Value, ApiError> {
    if load::<Held>(store, HELD)?.is_none() {
        return Err(invalid(
            "only a device that holds your keys can approve another",
        ));
    }
    let a = parse_approval(approval_json)?;
    let nonce = sas::nonce(&mut OsRandom).map_err(crypto)?;
    answers.0.insert(a.id, nonce);
    Ok(json!({ "nonce": b64(&nonce) }))
}

fn new_side(a: &ServerApproval) -> Result<(SigningPublic, EncryptionPublic), ApiError> {
    Ok((
        SigningPublic(array32(&unb64(&a.signing_public)?, "a signing key")?),
        EncryptionPublic::from_bytes(&unb64(&a.encryption_public)?).map_err(crypto)?,
    ))
}

/// The approving device's code, once the new device has revealed its nonce (which must match
/// what it committed to).
pub(crate) fn approver_code(
    store: &Store,
    answers: &Answers,
    approval_json: &str,
) -> Result<String, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let a = parse_approval(approval_json)?;
    let mine = answers
        .0
        .get(&a.id)
        .ok_or_else(|| invalid("this device didn't answer that request"))?;
    if a.approver_nonce
        .as_deref()
        .map(unb64)
        .transpose()?
        .as_deref()
        != Some(mine.as_slice())
    {
        return Err(invalid("another device answered that request"));
    }
    let (sign, enc) = new_side(&a)?;
    let side = Side {
        signing: &sign,
        encryption: &enc,
    };
    let revealed = array32(
        &unb64(
            a.new_nonce
                .as_deref()
                .ok_or_else(|| invalid("the new device hasn't shown its code yet"))?,
        )?,
        "a nonce",
    )?;
    let commitment = array32(&unb64(&a.commitment)?, "a commitment")?;
    sas::check(side, &revealed, &commitment)
        .map_err(|_| invalid("the new device's code doesn't match what it sent first"))?;
    let my_sign = SigningKeyPair::from_seed(&held.device_signing).public();
    let my_enc = EncryptionKeyPair::from_seed(&held.device_encryption);
    Ok(sas::code(
        side,
        Side {
            signing: &my_sign,
            encryption: my_enc.public(),
        },
        &revealed,
        mine,
    ))
}

/// The approving device's yes: a certificate for the new device, and the root key wrapped to
/// it, for `POST /api/v1/account/approvals/{id}/approve`. Call only after the person compared the
/// codes ([`approver_code`]).
pub(crate) fn approve(
    store: &Store,
    answers: &mut Answers,
    approval_json: &str,
) -> Result<Value, ApiError> {
    approver_code(store, answers, approval_json)?;
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let a = parse_approval(approval_json)?;
    let (sign, enc) = new_side(&a)?;
    let device = uuid_bytes(&a.device)?;
    let account = held.current.keys();
    let cert = DeviceCertificate {
        user: held.user,
        account_version: held.current.version,
        device,
        signing: sign,
        encryption: enc.clone(),
        created_ms: now_ms(),
        agent: false,
    }
    .issue(&account.signing)
    .map_err(crypto)?;
    let wrapped = wrap_key(
        &enc,
        WrapPurpose::RootToDevice,
        &root_context(&held.user, held.current.version, &device),
        &SymKey::from_bytes(held.root),
        &mut OsRandom,
    )
    .map_err(crypto)?;
    if let Some(mut n) = answers.0.remove(&a.id) {
        n.zeroize();
    }
    Ok(json!({ "certificate": b64(&cert), "rootWrapped": b64(&wrapped) }))
}

/// Opens the account's keys with the recovery key's words, and makes this device hold them.
/// Returns the body for `POST /api/v1/account/devices/keys`.
pub(crate) fn recover(
    store: &mut Store,
    words: &str,
    server_json: &str,
) -> Result<Value, ApiError> {
    let server = parse_keys(server_json)?;
    let account = server
        .keys
        .ok_or_else(|| invalid("this account has no encryption keys to recover"))?;
    let device = uuid_bytes(&server.this_device)?;
    let recovery = RecoveryKey::from_words(words).map_err(|_| {
        ApiError::new(
            ErrorCode::Invalid,
            "Those aren't the words of your recovery key. Check each word and try again.",
        )
    })?;
    let rk = recovery.key_pair();
    if rk.public().as_bytes() != unb64(&account.recovery_public)?.as_slice() {
        return Err(ApiError::new(
            ErrorCode::Invalid,
            "That's a recovery key, but not this account's current one.",
        ));
    }
    let signing = account.signing()?;
    let user = uuid_bytes(&server.user)?;
    let root = unwrap_key(
        &rk,
        WrapPurpose::RootToRecovery,
        &recovery_context(&user, account.version),
        &unb64(&account.root_wrapped_recovery)?,
    )
    .map_err(crypto)?;
    let keys = AccountKeys::open(
        &root,
        &user,
        account.version,
        &unb64(&account.sealed_private)?,
    )
    .map_err(crypto)?;
    if keys.signing.public() != signing {
        return Err(invalid(
            "the server's keys don't match what the recovery key opens",
        ));
    }
    let r = &mut OsRandom;
    let dev_sign = SigningKeyPair::generate(r).map_err(crypto)?;
    let dev_enc = EncryptionKeyPair::generate(r).map_err(crypto)?;
    let held = Held {
        user,
        device,
        root: *root.as_bytes(),
        current: Seeds::of(account.version, &keys),
        earlier: Vec::new(),
        device_signing: *dev_sign.seed(),
        device_encryption: *dev_enc.seed(),
    };
    let body = registration(&held, &dev_enc, &dev_sign)?;
    save(store, HELD, Some(&held))?;
    save::<Waiting>(store, WAITING, None)?;
    Ok(body)
}

/// The body that registers this device again (after a recovery whose upload failed).
pub(crate) fn register(store: &Store) -> Result<Value, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let sign = SigningKeyPair::from_seed(&held.device_signing);
    let enc = EncryptionKeyPair::from_seed(&held.device_encryption);
    registration(&held, &enc, &sign)
}

/// A new recovery key for the current version: the body for `POST /api/v1/account/keys/recovery`
/// and the new words. The old words stop working once the server takes it.
pub(crate) fn new_recovery_key(store: &Store) -> Result<(Value, Zeroizing<String>), ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let recovery = RecoveryKey::generate(&mut OsRandom).map_err(crypto)?;
    let rk = recovery.key_pair();
    let wrapped = wrap_key(
        rk.public(),
        WrapPurpose::RootToRecovery,
        &recovery_context(&held.user, held.current.version),
        &SymKey::from_bytes(held.root),
        &mut OsRandom,
    )
    .map_err(crypto)?;
    Ok((
        json!({
            "version": held.current.version,
            "recoveryPublic": b64(rk.public().as_bytes()),
            "rootWrappedRecovery": b64(&wrapped),
        }),
        recovery.words(),
    ))
}

/// New keys, signed by the current ones, held by every device in the server's list except
/// `remove`: the body for `POST /api/v1/account/keys` (`rotate`). The recovery key keeps working,
/// because the new root key is wrapped to its public half. This device adopts the new version
/// when [`sync`] next sees it on the server.
pub(crate) fn rotate(
    store: &Store,
    server_json: &str,
    remove: &[String],
) -> Result<Value, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let server = parse_keys(server_json)?;
    let account = server
        .keys
        .ok_or_else(|| invalid("this account has no encryption keys"))?;
    if account.version != held.current.version {
        return Err(invalid("your keys changed on another device; try again"));
    }
    let current = held.current.keys();
    let r = &mut OsRandom;
    let next_version = held.current.version + 1;
    let next = AccountKeys::generate(r).map_err(crypto)?;
    let root = SymKey::generate(r).map_err(crypto)?;
    let key_change =
        KeyChange::sign(next.public(held.user, next_version), &current.signing).map_err(crypto)?;
    let mut devices = Vec::new();
    for d in &account.devices {
        if remove.contains(&d.device) {
            continue;
        }
        let old = DeviceCertificate::verify(&unb64(&d.certificate)?, &current.signing.public())
            .map_err(crypto)?;
        let cert = DeviceCertificate {
            account_version: next_version,
            created_ms: now_ms(),
            ..old.clone()
        }
        .issue(&next.signing)
        .map_err(crypto)?;
        let wrapped = wrap_key(
            &old.encryption,
            WrapPurpose::RootToDevice,
            &root_context(&held.user, next_version, &old.device),
            &root,
            r,
        )
        .map_err(crypto)?;
        devices.push(json!({
            "device": d.device,
            "certificate": b64(&cert),
            "rootWrapped": b64(&wrapped),
        }));
    }
    let recovery_public =
        EncryptionPublic::from_bytes(&unb64(&account.recovery_public)?).map_err(crypto)?;
    let sealed = next
        .seal(&root, &held.user, next_version, r)
        .map_err(crypto)?;
    let recovery_wrapped = wrap_key(
        &recovery_public,
        WrapPurpose::RootToRecovery,
        &recovery_context(&held.user, next_version),
        &root,
        r,
    )
    .map_err(crypto)?;
    Ok(json!({
        "kind": "rotate",
        "version": next_version,
        "signingPublic": b64(&next.signing.public().0),
        "encryptionPublic": b64(next.encryption.public().as_bytes()),
        "sealedPrivate": b64(&sealed),
        "recoveryPublic": b64(recovery_public.as_bytes()),
        "rootWrappedRecovery": b64(&recovery_wrapped),
        "keyChange": b64(&key_change),
        "devices": devices,
    }))
}

/// Forgets every key this device holds (signing out, or giving up a wait).
pub(crate) fn forget(store: &mut Store) -> Result<(), ApiError> {
    save::<Held>(store, HELD, None)?;
    save::<Waiting>(store, WAITING, None)?;
    Ok(())
}

/// Whether `word` is a recovery-key word, so a mistyped one is caught as it's typed.
pub(crate) fn is_word(word: &str) -> bool {
    RecoveryKey::is_word(word)
}

/// This person's safety code, from the server's record of their account.
pub(crate) fn safety_code(store: &Store) -> Result<Option<String>, ApiError> {
    Ok(load::<Held>(store, HELD)?.map(|h| h.current.keys().signing.public().safety_code(&h.user)))
}

// ---- Encrypted workspaces and their documents (docs/phase11.md §4) ------------------------------

/// The keys of the containers this device can open, by container and epoch, and which
/// workspaces are end-to-end encrypted.
#[derive(Default, Serialize, Deserialize)]
struct Containers {
    /// Container ID → epoch → key.
    keys: HashMap<String, HashMap<u32, [u8; 32]>>,
    /// Workspaces known to be end-to-end encrypted (even before their key is here).
    encrypted: Vec<String>,
    /// Devices whose certificates checked out: device ID → (user ID, signing key).
    devices: HashMap<String, ([u8; 16], [u8; 32])>,
}

impl Drop for Containers {
    fn drop(&mut self) {
        for epochs in self.keys.values_mut() {
            for k in epochs.values_mut() {
                k.zeroize();
            }
        }
    }
}

const CONTAINERS: &str = "containers";

fn containers(store: &Store) -> Result<Containers, ApiError> {
    Ok(load::<Containers>(store, CONTAINERS)?.unwrap_or_default())
}

/// Whether workspace `ws` is end-to-end encrypted, as far as this device knows.
pub(crate) fn is_encrypted(store: &Store, ws: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.encrypted.contains(&ws.to_string()))
}

/// Notes that workspace `ws` is end-to-end encrypted.
pub(crate) fn mark_encrypted(store: &mut Store, ws: &Uuid) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    if !c.encrypted.contains(&id) {
        c.encrypted.push(id);
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(())
}

/// Whether this device holds the account's keys (it can seal and open).
pub(crate) fn ready(store: &Store) -> Result<bool, ApiError> {
    Ok(load::<Held>(store, HELD)?.is_some())
}

/// A new encrypted workspace's first key, kept here. Needs the account's keys.
pub(crate) fn new_workspace(store: &mut Store, ws: &Uuid) -> Result<(), ApiError> {
    if load::<Held>(store, HELD)?.is_none() {
        return Err(ApiError::new(
            ErrorCode::Invalid,
            "Set up encryption first, in Settings → Security.",
        ));
    }
    let key = SymKey::generate(&mut OsRandom).map_err(crypto)?;
    let mut c = containers(store)?;
    c.keys
        .entry(ws.to_string())
        .or_default()
        .insert(1, *key.as_bytes());
    c.encrypted.push(ws.to_string());
    save(store, CONTAINERS, Some(&c))?;
    Ok(())
}

/// A workspace's first key wrapped to this account's own key, for the subscription that makes
/// it on the server.
pub(crate) fn create_keys(
    store: &Store,
    ws: &Uuid,
) -> Result<Vec<drusite_proto::ContainerKey>, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let c = containers(store)?;
    let key = c
        .keys
        .get(&ws.to_string())
        .and_then(|e| e.get(&1))
        .ok_or_else(|| invalid("this workspace's key isn't on this device"))?;
    let account = held.current.keys();
    let wrapped = wrap_key(
        account.encryption.public(),
        WrapPurpose::ContainerToMember,
        &drusite_e2ee::wrap::container_context(ws.as_bytes(), 1, &held.user, held.current.version),
        &SymKey::from_bytes(*key),
        &mut OsRandom,
    )
    .map_err(crypto)?;
    Ok(vec![drusite_proto::ContainerKey {
        container: ws.as_bytes().to_vec(),
        epoch: 1,
        account_version: held.current.version,
        wrapped,
        chain: Vec::new(),
    }])
}

/// Takes container keys the server sent (wrapped to this account's keys) and the certificates
/// of devices that sealed entries, checking each. A key or certificate that doesn't check out
/// is left out; the entries that need it are then quarantined.
pub(crate) fn accept(
    store: &mut Store,
    keys: &[drusite_proto::ContainerKey],
    certificates: &[drusite_proto::DeviceCertificate],
) -> Result<(), ApiError> {
    if keys.is_empty() && certificates.is_empty() {
        return Ok(());
    }
    let Some(held) = load::<Held>(store, HELD)? else {
        return Ok(());
    };
    let mut c = containers(store)?;
    let versions: Vec<&Seeds> = std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .collect();
    let mut sorted: Vec<&drusite_proto::ContainerKey> = keys.iter().collect();
    // Newest epoch first, so the chain can open older ones a wrap doesn't reach.
    sorted.sort_by_key(|k| std::cmp::Reverse(k.epoch));
    for k in sorted {
        let Ok(container) = Uuid::from_slice(&k.container) else {
            continue;
        };
        let Some(seeds) = versions.iter().find(|s| s.version == k.account_version) else {
            continue;
        };
        let account = seeds.keys();
        let context = drusite_e2ee::wrap::container_context(
            container.as_bytes(),
            k.epoch,
            &held.user,
            k.account_version,
        );
        let Ok(key) = unwrap_key(
            &account.encryption,
            WrapPurpose::ContainerToMember,
            &context,
            &k.wrapped,
        ) else {
            continue;
        };
        let epochs = c.keys.entry(container.to_string()).or_default();
        if !k.chain.is_empty()
            && k.epoch > 1
            && let Ok(previous) =
                drusite_e2ee::wrap::chain_open(&key, container.as_bytes(), k.epoch, &k.chain)
        {
            epochs.entry(k.epoch - 1).or_insert(*previous.as_bytes());
        }
        epochs.insert(k.epoch, *key.as_bytes());
    }
    for cert in certificates {
        let (Ok(device), Ok(user)) = (
            Uuid::from_slice(&cert.device),
            <[u8; 16]>::try_from(cert.user.as_slice()),
        ) else {
            continue;
        };
        // Other people's devices are checked against their account keys, which come with sharing
        // (step 4 of the plan); until then only this account's own devices are known.
        if user != held.user {
            continue;
        }
        let Some(seeds) = versions.iter().find(|s| s.version == cert.account_version) else {
            continue;
        };
        if let Ok(checked) =
            DeviceCertificate::verify(&cert.certificate, &seeds.keys().signing.public())
            && checked.device == *device.as_bytes()
            && checked.user == user
        {
            c.devices
                .insert(device.to_string(), (user, checked.signing.0));
        }
    }
    save(store, CONTAINERS, Some(&c))?;
    Ok(())
}

/// What sealing a document's entry needs, read once.
pub(crate) struct Sealer {
    held: Held,
    containers: Containers,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealer(…)")
    }
}

/// Why a sealed entry wasn't opened.
#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenError {
    #[error("this device doesn't have the key for it yet")]
    NoKey,
    #[error("the device that sealed it isn't known yet")]
    UnknownDevice,
    #[error("{0}")]
    Bad(String),
}

impl Sealer {
    pub(crate) fn load(store: &Store) -> Result<Option<Self>, ApiError> {
        let Some(held) = load::<Held>(store, HELD)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            held,
            containers: containers(store)?,
        }))
    }

    fn current(&self, container: &Uuid) -> Option<(u32, SymKey)> {
        self.containers
            .keys
            .get(&container.to_string())?
            .iter()
            .max_by_key(|(e, _)| **e)
            .map(|(e, k)| (*e, SymKey::from_bytes(*k)))
    }

    /// Seals Loro bytes for document `doc` of workspace `ws`: an update, or a snapshot replacing
    /// the log through `through_seq` with its version vector.
    pub(crate) fn seal(
        &self,
        ws: &Uuid,
        doc: &Uuid,
        kind: drusite_proto::DocKind,
        loro: &[u8],
        snapshot: Option<(u64, &[u8])>,
    ) -> Result<Vec<u8>, ApiError> {
        use drusite_e2ee::entry::{EntryHeader, EntryKind, seal_entry};
        let (epoch, container_key) = self
            .current(ws)
            .ok_or_else(|| invalid("this workspace's key isn't on this device yet"))?;
        let doc_key =
            drusite_e2ee::key::document_key(&container_key, ws.as_bytes(), epoch, doc.as_bytes());
        // A snapshot carries everyone's changes, already registered through their updates, so it
        // declares none; an update declares the peers whose changes it brings.
        let peers = match snapshot {
            Some(_) => Vec::new(),
            None => drusite_crdt::blob_peers(loro)
                .map_err(|e| invalid(&format!("not a Loro update: {e}")))?,
        };
        let header = EntryHeader {
            kind: if snapshot.is_some() {
                EntryKind::Snapshot
            } else {
                EntryKind::Update
            },
            workspace: *ws.as_bytes(),
            document: *doc.as_bytes(),
            document_kind: kind as u8,
            container: *ws.as_bytes(),
            epoch,
            device: self.held.device,
            through_seq: snapshot.map_or(0, |(t, _)| t),
            peers,
        };
        let signer = SigningKeyPair::from_seed(&self.held.device_signing);
        seal_entry(
            &header,
            &doc_key,
            &signer,
            loro,
            snapshot.map(|(_, v)| v),
            &mut OsRandom,
        )
        .map_err(crypto)
    }

    /// Opens a sealed entry of document `doc` of workspace `ws`, after checking it as §4.2 says:
    /// its header is this document's, the device that signed it is known and its signature
    /// verifies, it opens under the container's key at its epoch, and an update carries only
    /// the peers it declares.
    pub(crate) fn open(
        &self,
        ws: &Uuid,
        doc: &Uuid,
        kind: drusite_proto::DocKind,
        bytes: &[u8],
    ) -> Result<Vec<u8>, OpenError> {
        use drusite_e2ee::entry::{EntryKind, ParsedEntry};
        let entry = ParsedEntry::parse(bytes).map_err(|e| OpenError::Bad(e.to_string()))?;
        let h = &entry.header;
        if h.workspace != *ws.as_bytes()
            || h.document != *doc.as_bytes()
            || h.container != *ws.as_bytes()
            || h.document_kind != kind as u8
        {
            return Err(OpenError::Bad("sealed for another document".to_owned()));
        }
        let device = Uuid::from_bytes(h.device).to_string();
        let (_, signing) = self
            .containers
            .devices
            .get(&device)
            .ok_or(OpenError::UnknownDevice)?;
        entry
            .verify(&SigningPublic(*signing))
            .map_err(|_| OpenError::Bad("its signature doesn't verify".to_owned()))?;
        let key = self
            .containers
            .keys
            .get(&ws.to_string())
            .and_then(|e| e.get(&h.epoch))
            .ok_or(OpenError::NoKey)?;
        let doc_key = drusite_e2ee::key::document_key(
            &SymKey::from_bytes(*key),
            ws.as_bytes(),
            h.epoch,
            doc.as_bytes(),
        );
        let loro = entry
            .open(&doc_key)
            .map_err(|_| OpenError::Bad("it doesn't open".to_owned()))?;
        if h.kind == EntryKind::Update {
            let carried = drusite_crdt::blob_peers(&loro)
                .map_err(|e| OpenError::Bad(format!("not a Loro update: {e}")))?;
            if !carried.iter().all(|p| h.peers.binary_search(p).is_ok()) {
                return Err(OpenError::Bad(
                    "it carries changes it doesn't declare".to_owned(),
                ));
            }
        }
        Ok(loro)
    }

    /// A compacted snapshot's version vector, from its header and sealed version.
    pub(crate) fn snapshot_version(
        &self,
        ws: &Uuid,
        doc: &Uuid,
        header: &[u8],
        sealed: &[u8],
    ) -> Option<Vec<u8>> {
        // The header names the epoch; try the key of each epoch this device has, newest first.
        let epochs = self.containers.keys.get(&ws.to_string())?;
        let mut sorted: Vec<(&u32, &[u8; 32])> = epochs.iter().collect();
        sorted.sort_by(|a, b| b.0.cmp(a.0));
        for (epoch, key) in sorted {
            let doc_key = drusite_e2ee::key::document_key(
                &SymKey::from_bytes(*key),
                ws.as_bytes(),
                *epoch,
                doc.as_bytes(),
            );
            if let Ok((h, v)) = drusite_e2ee::entry::open_detached_version(&doc_key, header, sealed)
                && h.document == *doc.as_bytes()
                && h.epoch == *epoch
            {
                return Some(v);
            }
        }
        None
    }
}
