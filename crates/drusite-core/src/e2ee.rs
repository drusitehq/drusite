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
//! - `containers`: container keys, trusted devices and people, and certificates not checked yet.
//! - `held_back`: sealed entries that couldn't be opened yet, kept to open once they can.
//! - `refetch`: documents to fetch again from the start (see [`refetch`]).

use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_e2ee::identity::{
    AccountKeys, DeviceCertificate, EncryptionKeyPair, EncryptionPublic, KeyChange, SigningKeyPair,
    SigningPublic, open_earlier, seal_earlier,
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

/// Now, in Unix milliseconds, from a clock that works in the browser too: `SystemTime::now()`
/// panics on wasm32, which made setting up encryption in the web app fail.
fn now_ms() -> u64 {
    u64::try_from(crate::trash::now_ms()).unwrap_or(0)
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
    /// The earlier versions' keys, sealed by this version's root key (0.7.2).
    #[serde(default)]
    sealed_earlier: Option<String>,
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
///
/// With `reset_from` (the server's current key version), they're new keys at the next version
/// instead, for someone who lost every device and their recovery key (§3.5): not signed by the
/// old ones, so everyone they share with sees their safety code change and accepts it before
/// giving them access again.
pub(crate) fn set_up(
    store: &mut Store,
    user: &str,
    device: &str,
    reset_from: Option<u32>,
) -> Result<(Value, Zeroizing<String>), ApiError> {
    if reset_from.is_none() && load::<Held>(store, HELD)?.is_some() {
        return Err(invalid("this device already has encryption keys"));
    }
    let version = match reset_from {
        Some(v) => v
            .checked_add(1)
            .ok_or_else(|| invalid("that isn't a key version"))?,
        None => 1,
    };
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
        current: Seeds::of(version, &account),
        earlier: Vec::new(),
        device_signing: *dev_sign.seed(),
        device_encryption: *dev_enc.seed(),
    };
    let body = account_body(
        &held,
        &account,
        &recovery,
        if reset_from.is_some() {
            "reset"
        } else {
            "setup"
        },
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

/// What [`sync`] found.
pub(crate) struct Synced {
    pub(crate) status: E2eeStatus,
    /// It learned earlier versions' keys it didn't hold: certificates and wraps made under them
    /// may check out now.
    pub(crate) learned_earlier: bool,
}

impl From<E2eeStatus> for Synced {
    fn from(status: E2eeStatus) -> Self {
        Self {
            status,
            learned_earlier: false,
        }
    }
}

/// Brings this device up to date with the server's record of the account's keys: adopts a newer
/// version this device was given, finishes an approval, or says why it can't. Then takes the
/// earlier versions' keys the server keeps sealed for the current one, each only if signed steps
/// lead from it to the current key ([`take_earlier`]).
pub(crate) fn sync(store: &mut Store, server_json: &str) -> Result<Synced, ApiError> {
    let server = parse_keys(server_json)?;
    let status = adopt(store, &server)?;
    if !matches!(status, E2eeStatus::Ready { .. }) {
        return Ok(status.into());
    }
    let (Some(mut held), Some(account)) = (load::<Held>(store, HELD)?, server.keys.as_ref()) else {
        return Ok(status.into());
    };
    let learned_earlier = take_earlier(&mut held, account)?;
    if learned_earlier {
        save(store, HELD, Some(&held))?;
    }
    Ok(Synced {
        status,
        learned_earlier,
    })
}

/// The signing key this device trusts for each version of its own account: the current one, and
/// each earlier one it holds.
fn own_signing(held: &Held) -> HashMap<u32, SigningPublic> {
    std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .map(|s| (s.version, s.keys().signing.public()))
        .collect()
}

/// Whether signed steps lead from `version` (whose signing key `signing` knows) to the current
/// key: each step from the server's `key_changes`, signed by the version before it, to exactly the
/// key `signing` knows for the next. An unsigned step (a reset) or a missing one breaks it.
fn chained(
    held: &Held,
    account: &ServerAccount,
    signing: &HashMap<u32, SigningPublic>,
    version: u32,
) -> bool {
    let mut from = version;
    while from < held.current.version {
        let (Some(key), Some(next)) = (signing.get(&from), signing.get(&(from + 1))) else {
            return false;
        };
        let Some(step) = account
            .key_changes
            .iter()
            .find(|k| k.version == from + 1)
            .and_then(|k| k.key_change.as_deref())
            .and_then(|k| unb64(k).ok())
        else {
            return false;
        };
        match KeyChange::verify(&step, key, &held.user, from) {
            Ok(change) if change.new.signing == *next => from += 1,
            _ => return false,
        }
    }
    from == held.current.version
}

/// Takes the earlier versions' keys the server keeps for the current version (§3.4, 0.7.2):
/// sealed by the current root key, which the server doesn't have, so it can't slip in keys of its
/// own; and each version only if [`chained`] to the current key, so keys from before a reset are
/// never taken. A version this device already holds stays as it is. Answers whether it learned
/// any.
fn take_earlier(held: &mut Held, account: &ServerAccount) -> Result<bool, ApiError> {
    let Some(sealed) = account.sealed_earlier.as_deref() else {
        return Ok(false);
    };
    if account.version != held.current.version {
        return Ok(false);
    }
    let root = SymKey::from_bytes(held.root);
    let Ok(opened) = open_earlier(&root, &held.user, held.current.version, &unb64(sealed)?) else {
        // Not sealed by this version's root key: nothing in it to trust.
        return Ok(false);
    };
    let mut signing = own_signing(held);
    for (v, keys) in &opened {
        signing.entry(*v).or_insert_with(|| keys.signing.public());
    }
    let mut learned = false;
    for (v, keys) in opened {
        if v == held.current.version || held.earlier.iter().any(|s| s.version == v) {
            continue;
        }
        // The key this device would trust for `v` must be the one in the sealed history.
        if signing.get(&v) == Some(&keys.signing.public()) && chained(held, account, &signing, v) {
            held.earlier.push(Seeds::of(v, &keys));
            learned = true;
        }
    }
    if learned {
        held.earlier.sort_by_key(|s| std::cmp::Reverse(s.version));
    }
    Ok(learned)
}

/// The body for `POST /api/v1/account/keys/earlier`, if this device holds earlier versions the
/// server's sealed history for the current one lacks (an account rotated before 0.7.2, or a
/// history some other device wrote with fewer): every one it holds, sealed by the current root
/// key, so a device approved or recovered later trusts what was certified under them. `None`
/// when there's nothing to add.
pub(crate) fn earlier_upload(store: &Store, server_json: &str) -> Result<Option<Value>, ApiError> {
    let server = parse_keys(server_json)?;
    let (Some(held), Some(account)) = (load::<Held>(store, HELD)?, server.keys.as_ref()) else {
        return Ok(None);
    };
    if account.version != held.current.version
        || held.current.keys().signing.public() != account.signing()?
    {
        return Ok(None);
    }
    // What this device holds came through signed steps (or it made them), and every device that
    // takes them checks those steps again.
    let mine: Vec<&Seeds> = held
        .earlier
        .iter()
        .filter(|s| s.version < held.current.version)
        .collect();
    if mine.is_empty() {
        return Ok(None);
    }
    let root = SymKey::from_bytes(held.root);
    let there: BTreeSet<u32> = account
        .sealed_earlier
        .as_deref()
        .and_then(|s| unb64(s).ok())
        .and_then(|s| open_earlier(&root, &held.user, held.current.version, &s).ok())
        .map(|o| o.into_iter().map(|(v, _)| v).collect())
        .unwrap_or_default();
    if mine.iter().all(|s| there.contains(&s.version)) {
        return Ok(None);
    }
    let keys: Vec<(u32, AccountKeys)> = mine.iter().map(|s| (s.version, s.keys())).collect();
    let refs: Vec<(u32, &AccountKeys)> = keys.iter().map(|(v, k)| (*v, k)).collect();
    let sealed = seal_earlier(
        &root,
        &held.user,
        held.current.version,
        &refs,
        &mut OsRandom,
    )
    .map_err(crypto)?;
    Ok(Some(json!({
        "version": held.current.version,
        "sealedEarlier": b64(&sealed),
    })))
}

/// [`sync`]'s first half: the account's versions, and this device's place in them.
fn adopt(store: &mut Store, server: &ServerKeys) -> Result<E2eeStatus, ApiError> {
    let held = load::<Held>(store, HELD)?;
    let waiting = load::<Waiting>(store, WAITING)?;
    let Some(account) = &server.keys else {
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
    /// The account's key version now (servers from 0.7.2 say).
    #[serde(default)]
    account_version: Option<u32>,
}

fn parse_approval(json: &str) -> Result<ServerApproval, ApiError> {
    serde_json::from_str(json).map_err(|e| invalid(&format!("the approval doesn't read: {e}")))
}

/// An approving device must sign with the account's keys as they are now: one that hasn't caught
/// up with a rotation would certify the new device under a version the server no longer takes.
fn current_for(held: &Held, a: &ServerApproval) -> Result<(), ApiError> {
    match a.account_version {
        Some(v) if v != held.current.version => Err(ApiError::new(
            ErrorCode::Invalid,
            "Your keys were replaced on another device, and this one hasn't caught up yet. Open \
             Settings → Security here, or approve from another device.",
        )),
        _ => Ok(()),
    }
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
    let Some(held) = load::<Held>(store, HELD)? else {
        return Err(invalid(
            "only a device that holds your keys can approve another",
        ));
    };
    let a = parse_approval(approval_json)?;
    // Not taken up by a device that couldn't approve it: another one can.
    current_for(&held, &a)?;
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
    current_for(&held, &a)?;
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

/// The context of a container key's wrap to an agent token (docs/security/e2ee.md §6.9).
fn token_context(container: &Uuid, epoch: u32, token: &[u8; 16]) -> Vec<u8> {
    drusite_e2ee::wrap::container_context(container.as_bytes(), epoch, token, 0)
}

/// Makes an agent token that carries its key (docs/security/e2ee.md §6.9), for the encrypted
/// workspaces among `workspaces`: 32 random bytes, which never leave this device except to the
/// person; the key pairs derived from them; a certificate of the token's keys by the account's
/// signing key; and each encrypted workspace's current key wrapped to the token's encryption
/// key. Returns the token's text, shown once, and the body for `POST api/v1/agent-tokens` (to
/// which the UI adds the name and what it may do): the token's ID, the hash it's looked up by,
/// the certificate and the wraps. Never the token, nor anything that opens a wrap without it.
pub(crate) fn make_agent_token(
    store: &Store,
    workspaces: &[String],
) -> Result<(Zeroizing<String>, Value), ApiError> {
    let c = containers(store)?;
    let encrypted: Vec<Uuid> = workspaces
        .iter()
        .filter_map(|w| Uuid::parse_str(w).ok())
        .filter(|w| c.encrypted.contains(&w.to_string()))
        .collect();
    let mut secret = Zeroizing::new([0u8; drusite_e2ee::token::SECRET_LEN]);
    getrandom::fill(secret.as_mut())
        .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?;
    let token = Zeroizing::new(format!("dra_{}", b64(secret.as_ref())));
    let hash = blake3::hash(token.as_bytes());
    let id = Uuid::now_v7();
    // Its last 4 characters, to tell it apart in lists: 24 of its 256 bits.
    let hint = &token[token.len() - 4..];
    let mut body = json!({ "id": id, "tokenHash": b64(hash.as_bytes()), "tokenHint": hint });
    if encrypted.is_empty() {
        return Ok((token, body));
    }
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let keys = drusite_e2ee::token::TokenKeys::derive(secret.as_ref()).map_err(crypto)?;
    let cert = DeviceCertificate {
        user: held.user,
        account_version: held.current.version,
        device: *id.as_bytes(),
        signing: keys.signing.public(),
        encryption: keys.encryption.public().clone(),
        created_ms: now_ms(),
        agent: true,
    }
    .issue(&held.current.keys().signing)
    .map_err(crypto)?;
    let mut wraps = Vec::new();
    for ws in &encrypted {
        let Some((epoch, key)) = c
            .keys
            .get(&ws.to_string())
            .and_then(|e| e.iter().max_by_key(|(e, _)| **e))
        else {
            return Err(invalid(
                "this device doesn't hold that encrypted workspace's key yet: open it here first",
            ));
        };
        let wrapped = wrap_key(
            keys.encryption.public(),
            WrapPurpose::ContainerToToken,
            &token_context(ws, *epoch, id.as_bytes()),
            &SymKey::from_bytes(*key),
            &mut OsRandom,
        )
        .map_err(crypto)?;
        wraps.push(json!({
            "workspace": ws, "container": ws, "epoch": epoch, "wrapped": b64(&wrapped),
        }));
    }
    body["certificate"] = json!(b64(&cert));
    body["accountVersion"] = json!(held.current.version);
    body["keys"] = json!(wraps);
    Ok((token, body))
}

/// Opens an agent call's summary in an encrypted workspace (§6.9), sealed under the
/// workspace's key at an epoch this device may hold. `None` if it doesn't (yet).
pub(crate) fn open_agent_summary(store: &Store, activity: &Uuid, sealed: &[u8]) -> Option<String> {
    let (container, epoch) = drusite_e2ee::token::summary_key_of(sealed).ok()?;
    let c = containers(store).ok()?;
    let key = c
        .keys
        .get(&Uuid::from_bytes(container).to_string())?
        .get(&epoch)?;
    drusite_e2ee::token::open_summary(&SymKey::from_bytes(*key), activity.as_bytes(), sealed).ok()
}

/// The encryption key of an agent token, from its certificate, if its person's account key as
/// this device trusts it signed it for that token.
fn token_key(
    c: &Containers,
    held: &Held,
    cert: &drusite_proto::DeviceCertificate,
) -> Option<([u8; 16], EncryptionPublic)> {
    let user = <[u8; 16]>::try_from(cert.user.as_slice()).ok()?;
    let signer = if user == held.user {
        std::iter::once(&held.current)
            .chain(held.earlier.iter())
            .find(|s| s.version == cert.account_version)?
            .keys()
            .signing
            .public()
    } else {
        let p = c.people.get(&Uuid::from_bytes(user).to_string())?;
        if p.changed {
            return None;
        }
        SigningPublic(*p.signing.get(&cert.account_version)?)
    };
    let checked = DeviceCertificate::verify(&cert.certificate, &signer).ok()?;
    if !checked.agent || checked.user != user || checked.device.as_slice() != cert.device.as_slice()
    {
        return None;
    }
    Some((checked.device, checked.encryption))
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
        let wrapped = {
            wrap_key(
                &old.encryption,
                WrapPurpose::RootToDevice,
                &root_context(&held.user, next_version, &old.device),
                &root,
                r,
            )
            .map_err(crypto)?
        };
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
    // Every version before the new one, so a device approved after this rotation still trusts
    // what was certified under them (a device signed out since, an agent token).
    let earlier: Vec<(u32, AccountKeys)> = std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .map(|s| (s.version, s.keys()))
        .collect();
    let refs: Vec<(u32, &AccountKeys)> = earlier.iter().map(|(v, k)| (*v, k)).collect();
    let sealed_earlier = seal_earlier(&root, &held.user, next_version, &refs, r).map_err(crypto)?;
    Ok(json!({
        "kind": "rotate",
        "version": next_version,
        "signingPublic": b64(&next.signing.public().0),
        "encryptionPublic": b64(next.encryption.public().as_bytes()),
        "sealedPrivate": b64(&sealed),
        "recoveryPublic": b64(recovery_public.as_bytes()),
        "rootWrappedRecovery": b64(&recovery_wrapped),
        "keyChange": b64(&key_change),
        "sealedEarlier": b64(&sealed_earlier),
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
    /// Every signing key a device's checked certificates name, when there's more than the one in
    /// `devices`: a device that opened the keys again on the same sign-in made a new key pair,
    /// and what it sealed before is signed with the old one.
    #[serde(default)]
    signing_keys: HashMap<String, Vec<[u8; 32]>>,
    /// Certificates that didn't check out when they came, because this device didn't trust the
    /// key that signed them yet (an earlier version of its own account's keys, or someone not
    /// pinned yet). Checked again when it learns more ([`recheck_certificates`]).
    #[serde(default)]
    unchecked: Vec<Unchecked>,
    /// Other people's account keys, trusted on first use (§3.6): user ID → what's pinned.
    #[serde(default)]
    people: HashMap<String, Pinned>,
    /// Encrypted workspaces whose owner lets the server's AI read pages when asked (§6).
    #[serde(default)]
    server_ai: Vec<String>,
    /// Documents of encrypted workspaces still standard while their workspace is converted (§8).
    #[serde(default)]
    standard: std::collections::BTreeSet<String>,
    /// Workspaces being converted, and which way (`encrypting` or `decrypting`).
    #[serde(default)]
    converting: HashMap<String, String>,
}

/// A certificate kept to check again.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Unchecked {
    device: String,
    user: [u8; 16],
    version: u32,
    certificate: String,
}

/// The most certificates kept unchecked: the oldest go first.
const MAX_UNCHECKED: usize = 1000;

/// Someone's account keys as this device trusts them.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Pinned {
    /// The newest version trusted, and its encryption key.
    version: u32,
    encryption: Vec<u8>,
    /// Each trusted version's signing key, to check certificates made under it.
    signing: HashMap<u32, [u8; 32]>,
    /// Their keys changed in a way this device couldn't follow (a reset, or a server lying):
    /// nothing is shared with them, and their devices aren't trusted, until someone accepts it.
    changed: bool,
    /// What the change was to, for accepting it.
    #[serde(default)]
    offered: Option<(u32, [u8; 32], Vec<u8>)>,
    /// Marked as verified by comparing safety codes.
    #[serde(default)]
    verified: bool,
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

pub(crate) const CONTAINERS: &str = "containers";

/// What stays of [`Containers`] when a device signs out: which workspaces are encrypted, and no
/// keys. Without it a workspace still on this device would go up readable to the next server.
pub(crate) fn without_keys(stored: &[u8]) -> Option<Vec<u8>> {
    let all: Containers = serde_json::from_slice(stored).ok()?;
    if all.encrypted.is_empty() {
        return None;
    }
    let mut kept = Containers::default();
    kept.encrypted.clone_from(&all.encrypted);
    kept.server_ai.clone_from(&all.server_ai);
    serde_json::to_vec(&kept).ok()
}

/// Forgets the keys of `containers`: a server that doesn't have them is offered new ones.
pub(crate) fn forget_container_keys(
    store: &mut Store,
    containers_: &[Uuid],
) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let before = c.keys.len();
    for id in containers_ {
        c.keys.remove(&id.to_string());
    }
    if c.keys.len() != before {
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(())
}

/// Makes sure this device holds a key for `container` before offering it to a server that may not
/// have it: its first key, if there's none. Answers whether it made one.
pub(crate) fn first_key(store: &mut Store, container: &Uuid) -> Result<bool, ApiError> {
    let mut c = containers(store)?;
    if c.keys
        .get(&container.to_string())
        .is_some_and(|e| !e.is_empty())
    {
        return Ok(false);
    }
    let key = SymKey::generate(&mut OsRandom).map_err(crypto)?;
    c.keys
        .insert(container.to_string(), HashMap::from([(1, *key.as_bytes())]));
    save(store, CONTAINERS, Some(&c))?;
    Ok(true)
}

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
        // The server's AI reads pages when asked unless an owner turns it off (0.3.1), so Ask
        // works in a workspace made here before the server lists it. The listing then says.
        if !c.server_ai.contains(&id) {
            c.server_ai.push(id.clone());
        }
        c.encrypted.push(id);
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(())
}

/// Notes whether encrypted workspace `ws` lets the server's AI read pages when asked, as the
/// server last listed it.
pub(crate) fn set_server_ai(store: &mut Store, ws: &Uuid, on: bool) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    let had = c.server_ai.contains(&id);
    if had == on {
        return Ok(());
    }
    if on {
        c.server_ai.push(id);
    } else {
        c.server_ai.retain(|w| *w != id);
    }
    save(store, CONTAINERS, Some(&c))
}

/// Whether encrypted workspace `ws` lets the server's AI read pages when asked.
pub(crate) fn server_ai(store: &Store, ws: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.server_ai.contains(&ws.to_string()))
}

// ---- Converting a workspace (docs/phase11.md §8) ---------------------------------------------

/// Whether `doc` of an encrypted workspace is still standard (its workspace is being converted).
pub(crate) fn is_standard(store: &Store, doc: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.standard.contains(&doc.to_string()))
}

/// Notes that `doc` is standard (`true`) or sealed now.
pub(crate) fn set_standard(
    store: &mut Store,
    docs: &[Uuid],
    standard: bool,
) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    for d in docs {
        if standard {
            c.standard.insert(d.to_string());
        } else {
            c.standard.remove(&d.to_string());
        }
    }
    save(store, CONTAINERS, Some(&c))
}

/// The documents still standard, of any encrypted workspace.
pub(crate) fn standard_docs(store: &Store) -> Result<Vec<Uuid>, ApiError> {
    Ok(containers(store)?
        .standard
        .iter()
        .filter_map(|d| Uuid::parse_str(d).ok())
        .collect())
}

/// Which way workspace `ws` is being converted, as the server last said.
pub(crate) fn converting(store: &Store, ws: &Uuid) -> Result<Option<String>, ApiError> {
    Ok(containers(store)?.converting.get(&ws.to_string()).cloned())
}

pub(crate) fn set_converting(
    store: &mut Store,
    ws: &Uuid,
    to: Option<&str>,
) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    match to {
        Some(t) => {
            c.converting.insert(ws.to_string(), t.to_owned());
        }
        None => {
            c.converting.remove(&ws.to_string());
        }
    }
    save(store, CONTAINERS, Some(&c))
}

/// Workspace `ws` is standard again: its keys go, and it's no longer marked encrypted.
pub(crate) fn unmark_encrypted(
    store: &mut Store,
    ws: &Uuid,
    docs: &[Uuid],
) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    c.encrypted.retain(|w| *w != id);
    c.server_ai.retain(|w| *w != id);
    c.converting.remove(&id);
    c.keys.remove(&id);
    for d in docs {
        c.standard.remove(&d.to_string());
        c.keys.remove(&d.to_string());
    }
    save(store, CONTAINERS, Some(&c))
}

/// A standard workspace's first key, to turn encryption on (the owner): kept here, and wrapped to
/// this account for the server to keep.
pub(crate) fn conversion_keys(
    store: &mut Store,
    ws: &Uuid,
) -> Result<Vec<drusite_proto::ContainerKey>, ApiError> {
    if load::<Held>(store, HELD)?.is_none() {
        return Err(invalid("Set up encryption first, in Settings → Security."));
    }
    let key = SymKey::generate(&mut OsRandom).map_err(crypto)?;
    let mut c = containers(store)?;
    c.keys
        .insert(ws.to_string(), HashMap::from([(1, *key.as_bytes())]));
    save(store, CONTAINERS, Some(&c))?;
    create_keys(store, ws)
}

/// Forgets a container key this device made that the server already has another of.
pub(crate) fn forget_container_key(store: &mut Store, container: &Uuid) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    c.keys.remove(&container.to_string());
    save(store, CONTAINERS, Some(&c))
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
    // As the server will list it: its AI reads pages when asked until an owner turns that off.
    if !c.server_ai.contains(&ws.to_string()) {
        c.server_ai.push(ws.to_string());
    }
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
        .ok_or_else(|| invalid("this container's first key isn't on this device"))?;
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
        user: Vec::new(),
    }])
}

/// Opens what the server made for this account in workspace `ws` (meeting notes, with the
/// opt-in; docs/phase11.md §6): its key, wrapped to account key `version` for job `job`, then the
/// sealed result.
pub(crate) fn open_result(
    store: &Store,
    ws: &Uuid,
    job: &Uuid,
    version: u32,
    wrapped: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let seeds = std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .find(|s| s.version == version)
        .ok_or_else(|| invalid("that was sealed to keys this device doesn't have"))?;
    let key = drusite_e2ee::wrap::unwrap_key(
        &seeds.keys().encryption,
        WrapPurpose::ResultToAccount,
        &drusite_e2ee::wrap::result_context(job.as_bytes(), &held.user, version),
        wrapped,
    )
    .map_err(crypto)?;
    drusite_e2ee::file::open_file(&key, ws.as_bytes(), sealed).map_err(crypto)
}

/// The ID of this account's own document in workspace `ws` (docs/phase11.md §6.3), once this
/// device holds the account's keys.
pub(crate) fn account_document(store: &Store, ws: &Uuid) -> Result<Option<Uuid>, ApiError> {
    Ok(load::<Held>(store, HELD)?
        .map(|h| drusite_model::ask::account_document(*ws, Uuid::from_bytes(h.user))))
}

/// The account document's first key, kept here, and wrapped to the account for the server to
/// keep. It comes from the account's container seed, so every device of the account makes the
/// same one: whichever makes the document first, the others' copies of it open.
pub(crate) fn account_document_keys(
    store: &mut Store,
    ws: &Uuid,
    doc: &Uuid,
) -> Result<Vec<drusite_proto::ContainerKey>, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let mut context = ws.as_bytes().to_vec();
    context.extend_from_slice(doc.as_bytes());
    let key = blake3::keyed_hash(&held.current.container, &context);
    let mut c = containers(store)?;
    c.keys
        .entry(doc.to_string())
        .or_default()
        .entry(1)
        .or_insert(*key.as_bytes());
    save(store, CONTAINERS, Some(&c))?;
    create_keys(store, doc)
}

/// Takes container keys the server sent (wrapped to this account's keys) and the certificates
/// of devices that sealed entries, checking each. A key that doesn't open is left out; a
/// certificate that doesn't check out yet is kept to check again ([`recheck_certificates`]).
/// Entries that need either are held back until they do. Answers whether this device learned a
/// key or a device it didn't have, so held-back entries may open now.
pub(crate) fn accept(
    store: &mut Store,
    keys: &[drusite_proto::ContainerKey],
    certificates: &[drusite_proto::DeviceCertificate],
    accounts: &[drusite_proto::AccountKeys],
) -> Result<bool, ApiError> {
    if keys.is_empty() && certificates.is_empty() && accounts.is_empty() {
        return Ok(false);
    }
    let Some(held) = load::<Held>(store, HELD)? else {
        return Ok(false);
    };
    let mut c = containers(store)?;
    let had_keys: usize = c.keys.values().map(HashMap::len).sum();
    for a in accounts {
        pin(&mut c, &held, a);
    }
    let versions: Vec<&Seeds> = std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .collect();
    // This person's wraps.
    for k in keys.iter().filter(|k| !k.wrapped.is_empty()) {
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
        c.keys
            .entry(container.to_string())
            .or_default()
            .insert(k.epoch, *key.as_bytes());
    }
    // Every epoch's chain, newest first: a key of one epoch opens the one before it, so a member
    // who joined later (wrapped only the current key) reads the whole history.
    let mut chains: Vec<&drusite_proto::ContainerKey> = keys
        .iter()
        .filter(|k| !k.chain.is_empty() && k.epoch > 1)
        .collect();
    chains.sort_by_key(|k| std::cmp::Reverse(k.epoch));
    for k in chains {
        let Ok(container) = Uuid::from_slice(&k.container) else {
            continue;
        };
        let epochs = c.keys.entry(container.to_string()).or_default();
        let Some(this) = epochs.get(&k.epoch).copied() else {
            continue;
        };
        if epochs.contains_key(&(k.epoch - 1)) {
            continue;
        }
        if let Ok(previous) = drusite_e2ee::wrap::chain_open(
            &SymKey::from_bytes(this),
            container.as_bytes(),
            k.epoch,
            &k.chain,
        ) {
            epochs.insert(k.epoch - 1, *previous.as_bytes());
        }
    }
    let mut learned = c.keys.values().map(HashMap::len).sum::<usize>() > had_keys;
    // Pinning someone may let certificates kept from before check out.
    learned |= recheck(&mut c, &held);
    for cert in certificates {
        let (Ok(device), Ok(user)) = (
            Uuid::from_slice(&cert.device),
            <[u8; 16]>::try_from(cert.user.as_slice()),
        ) else {
            continue;
        };
        match admit(
            &mut c,
            &held,
            &device.to_string(),
            user,
            cert.account_version,
            &cert.certificate,
        ) {
            Some(new) => learned |= new,
            None => keep_unchecked(
                &mut c,
                Unchecked {
                    device: device.to_string(),
                    user,
                    version: cert.account_version,
                    certificate: b64(&cert.certificate),
                },
            ),
        }
    }
    save(store, CONTAINERS, Some(&c))?;
    Ok(learned)
}

/// Checks one device's certificate (§4.2): signed by its account's key at `version` as this
/// device trusts it (its own account's, at any version it holds; someone else's as pinned,
/// §3.6), for that device and person. `None` if it doesn't check out (yet); otherwise whether
/// the device, or this key of it, is new here.
fn admit(
    c: &mut Containers,
    held: &Held,
    device: &str,
    user: [u8; 16],
    version: u32,
    certificate: &[u8],
) -> Option<bool> {
    let signer = if user == held.user {
        std::iter::once(&held.current)
            .chain(held.earlier.iter())
            .find(|s| s.version == version)
            .map(|s| s.keys().signing.public())
    } else {
        c.people
            .get(&Uuid::from_bytes(user).to_string())
            .filter(|p| !p.changed)
            .and_then(|p| p.signing.get(&version))
            .map(|k| SigningPublic(*k))
    }?;
    let checked = DeviceCertificate::verify(certificate, &signer).ok()?;
    if Uuid::from_bytes(checked.device).to_string() != device || checked.user != user {
        return None;
    }
    let key = checked.signing.0;
    let mut new = false;
    match c.devices.get(device) {
        Some((u, k)) if *u == user && *k == key => {}
        Some((u, k)) if *u == user => {
            // Another key of the same device: both stay trusted.
            let old = *k;
            let more = c.signing_keys.entry(device.to_owned()).or_default();
            for k in [old, key] {
                if !more.contains(&k) {
                    more.push(k);
                    new = true;
                }
            }
            c.devices.insert(device.to_owned(), (user, key));
        }
        Some(_) => return None,
        None => {
            c.devices.insert(device.to_owned(), (user, key));
            new = true;
        }
    }
    c.unchecked
        .retain(|u| u.device != device || u.version != version);
    Some(new)
}

fn keep_unchecked(c: &mut Containers, u: Unchecked) {
    if c.unchecked.contains(&u) {
        return;
    }
    c.unchecked.push(u);
    if c.unchecked.len() > MAX_UNCHECKED {
        let extra = c.unchecked.len() - MAX_UNCHECKED;
        c.unchecked.drain(..extra);
    }
}

/// Checks the kept certificates again: answers whether any device is newly trusted.
fn recheck(c: &mut Containers, held: &Held) -> bool {
    let kept = std::mem::take(&mut c.unchecked);
    let mut learned = false;
    for u in kept {
        let Ok(bytes) = unb64(&u.certificate) else {
            continue;
        };
        match admit(c, held, &u.device, u.user, u.version, &bytes) {
            Some(new) => learned |= new,
            None => keep_unchecked(c, u),
        }
    }
    learned
}

/// Checks the certificates kept from before again, now that this device trusts more keys (it
/// learned its account's earlier keys, or accepted someone's changed ones). Answers whether any
/// device is newly trusted.
pub(crate) fn recheck_certificates(store: &mut Store) -> Result<bool, ApiError> {
    let Some(held) = load::<Held>(store, HELD)? else {
        return Ok(false);
    };
    let mut c = containers(store)?;
    if c.unchecked.is_empty() {
        return Ok(false);
    }
    let learned = recheck(&mut c, &held);
    save(store, CONTAINERS, Some(&c))?;
    Ok(learned)
}

/// What sealing a document's entry needs, read once: this device's ID and signing key, and the
/// container keys it holds.
pub(crate) struct Sealer {
    device: [u8; 16],
    device_signing: [u8; 32],
    containers: Containers,
}

impl Drop for Sealer {
    fn drop(&mut self) {
        self.device_signing.zeroize();
    }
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
        let (device, device_signing) = if let Some(held) = load::<Held>(store, HELD)? {
            (held.device, held.device_signing)
        } else {
            return Ok(None);
        };
        Ok(Some(Self {
            device,
            device_signing,
            containers: containers(store)?,
        }))
    }

    /// Whether it holds a key of `container`.
    pub(crate) fn holds(&self, container: &Uuid) -> bool {
        self.current(container).is_some()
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
        container: &Uuid,
        doc: &Uuid,
        kind: drusite_proto::DocKind,
        loro: &[u8],
        snapshot: Option<(u64, &[u8])>,
    ) -> Result<Vec<u8>, ApiError> {
        use drusite_e2ee::entry::{EntryHeader, EntryKind, seal_entry};
        let (epoch, container_key) = self
            .current(container)
            .ok_or_else(|| invalid("this key isn't on this device yet"))?;
        let doc_key = drusite_e2ee::key::document_key(
            &container_key,
            container.as_bytes(),
            epoch,
            doc.as_bytes(),
        );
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
            container: *container.as_bytes(),
            epoch,
            device: self.device,
            through_seq: snapshot.map_or(0, |(t, _)| t),
            peers,
        };
        let signer = SigningKeyPair::from_seed(&self.device_signing);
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
        // The container is the header's: a page that moved to a tree (or back) is sealed under
        // the key of where it is, which this device may not have caught up with. Opening needs
        // that container's key, and the seal is bound to it.
        let container = Uuid::from_bytes(h.container);
        if h.workspace != *ws.as_bytes()
            || h.document != *doc.as_bytes()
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
        let more = self.containers.signing_keys.get(&device);
        if !std::iter::once(signing)
            .chain(more.into_iter().flatten())
            .any(|k| entry.verify(&SigningPublic(*k)).is_ok())
        {
            return Err(OpenError::Bad("its signature doesn't verify".to_owned()));
        }
        let key = self
            .containers
            .keys
            .get(&container.to_string())
            .and_then(|e| e.get(&h.epoch))
            .ok_or(OpenError::NoKey)?;
        let doc_key = drusite_e2ee::key::document_key(
            &SymKey::from_bytes(*key),
            container.as_bytes(),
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
        let h = drusite_e2ee::entry::read_header(header).ok()?;
        if h.workspace != *ws.as_bytes() || h.document != *doc.as_bytes() {
            return None;
        }
        let key = self
            .containers
            .keys
            .get(&Uuid::from_bytes(h.container).to_string())?
            .get(&h.epoch)?;
        let doc_key = drusite_e2ee::key::document_key(
            &SymKey::from_bytes(*key),
            &h.container,
            h.epoch,
            doc.as_bytes(),
        );
        drusite_e2ee::entry::open_detached_version(&doc_key, header, sealed)
            .ok()
            .map(|(_, v)| v)
    }
}

/// Trusts someone's account keys as §3.6 says: on first use, then each later version only if
/// signed by the one before. A change that isn't (a reset, or a server handing out its own key)
/// marks them `changed` until someone accepts it.
fn pin(c: &mut Containers, held: &Held, a: &drusite_proto::AccountKeys) {
    let Ok(user) = <[u8; 16]>::try_from(a.user.as_slice()) else {
        return;
    };
    if user == held.user {
        // This account's own keys are this device's, not the server's say.
        return;
    }
    let Ok(signing) = <[u8; 32]>::try_from(a.signing_public.as_slice()) else {
        return;
    };
    let id = Uuid::from_bytes(user).to_string();
    match c.people.get_mut(&id) {
        None => {
            // First use: trust what's offered, and every earlier version's signing key with it.
            let mut p = Pinned {
                version: a.version,
                encryption: a.encryption_public.clone(),
                ..Pinned::default()
            };
            for (i, k) in a.signing_history.iter().enumerate() {
                if let (Ok(k), Ok(v)) = (<[u8; 32]>::try_from(k.as_slice()), u32::try_from(i + 1)) {
                    p.signing.insert(v, k);
                }
            }
            p.signing.insert(a.version, signing);
            c.people.insert(id, p);
        }
        Some(p) if p.version == a.version => {
            if p.signing.get(&a.version) != Some(&signing) || p.encryption != a.encryption_public {
                p.changed = true;
                p.offered = Some((a.version, signing, a.encryption_public.clone()));
            }
        }
        Some(p) if a.version > p.version => {
            // Follow each signed step from the version trusted.
            let Some(start) = p.signing.get(&p.version).copied() else {
                return;
            };
            let mut trusted = SigningPublic(start);
            let mut from = p.version;
            let mut learned = Vec::new();
            let mut ok = true;
            while from < a.version {
                let step = usize::try_from(from)
                    .ok()
                    .and_then(|f| f.checked_sub(1))
                    .and_then(|i| a.steps.get(i));
                let Some(step) = step else {
                    ok = false;
                    break;
                };
                match KeyChange::verify(step, &trusted, &user, from) {
                    Ok(change) => {
                        trusted = change.new.signing;
                        from = change.new.version;
                        learned.push((from, trusted.0, change.new.encryption.as_bytes().to_vec()));
                    }
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && trusted.0 == signing {
                for (v, k, e) in learned {
                    p.signing.insert(v, k);
                    p.version = v;
                    p.encryption = e;
                }
            } else {
                p.changed = true;
                p.offered = Some((a.version, signing, a.encryption_public.clone()));
            }
        }
        // An older version than the one trusted: nothing new.
        Some(_) => {}
    }
}

/// The account encryption key this device trusts for someone, and its version, unless their
/// keys changed in a way it couldn't follow.
fn trusted_encryption(
    c: &Containers,
    held: &Held,
    a: &drusite_proto::AccountKeys,
) -> Option<(u32, EncryptionPublic)> {
    let user = <[u8; 16]>::try_from(a.user.as_slice()).ok()?;
    if user == held.user {
        let mine = held.current.keys();
        return (a.version == held.current.version
            && a.encryption_public == mine.encryption.public().as_bytes())
        .then(|| (held.current.version, mine.encryption.public().clone()));
    }
    let p = c.people.get(&Uuid::from_bytes(user).to_string())?;
    if p.changed || p.version != a.version || p.encryption != a.encryption_public {
        return None;
    }
    EncryptionPublic::from_bytes(&p.encryption)
        .ok()
        .map(|e| (p.version, e))
}

/// Does what the server asked of this device for an encrypted workspace's keys (§5.1, §5.5):
/// wraps the current key to people waiting for it, or makes the next epoch for everyone who keeps
/// access. Answers what to send. Leaves out anyone whose keys it can't trust; a rotation waits
/// until it can trust everyone.
pub(crate) fn key_work(
    store: &mut Store,
    work: &drusite_proto::KeyWork,
) -> Result<Vec<drusite_proto::client_message::Body>, ApiError> {
    use drusite_proto::client_message::Body;
    let Some(held) = load::<Held>(store, HELD)? else {
        return Ok(Vec::new());
    };
    let mut c = containers(store)?;
    for a in work.waiting.iter().chain(work.keep.iter()) {
        pin(&mut c, &held, a);
    }
    save(store, CONTAINERS, Some(&c))?;
    let Ok(container) = Uuid::from_slice(&work.container) else {
        return Ok(Vec::new());
    };
    let Some(current) = c
        .keys
        .get(&container.to_string())
        .and_then(|e| e.get(&work.epoch))
        .copied()
    else {
        return Ok(Vec::new());
    };
    let current = SymKey::from_bytes(current);
    let wrap_for = |a: &drusite_proto::AccountKeys, epoch: u32, key: &SymKey| {
        let (version, public) = trusted_encryption(&c, &held, a)?;
        let user = <[u8; 16]>::try_from(a.user.as_slice()).ok()?;
        let context =
            drusite_e2ee::wrap::container_context(container.as_bytes(), epoch, &user, version);
        let wrapped = wrap_key(
            &public,
            WrapPurpose::ContainerToMember,
            &context,
            key,
            &mut OsRandom,
        )
        .ok()?;
        Some(drusite_proto::ContainerKey {
            container: container.as_bytes().to_vec(),
            epoch,
            account_version: version,
            wrapped,
            chain: Vec::new(),
            user: a.user.clone(),
        })
    };
    let mut out = Vec::new();
    if work.rotate {
        let next = work.epoch + 1;
        let key = SymKey::generate(&mut OsRandom).map_err(crypto)?;
        let wraps: Vec<_> = work.keep.iter().map(|a| wrap_for(a, next, &key)).collect();
        if wraps.iter().any(Option::is_none) {
            // Someone keeping access has keys this device can't trust: the rotation waits.
            return Ok(Vec::new());
        }
        let chain = drusite_e2ee::wrap::chain_seal(
            &key,
            container.as_bytes(),
            next,
            &current,
            &mut OsRandom,
        )
        .map_err(crypto)?;
        // Live agent tokens get the new key too, so they keep working (§6.9). One whose
        // certificate this device can't check is left out: a device that can gives it the key
        // later.
        let token_keys = token_wraps(&c, &held, &container, next, &key, &work.tokens);
        out.push(Body::Rotate(drusite_proto::Rotate {
            workspace: work.workspace.clone(),
            container: work.container.clone(),
            epoch: next,
            chain,
            keys: wraps.into_iter().flatten().collect(),
            token_keys,
        }));
    } else {
        let wraps: Vec<_> = work
            .waiting
            .iter()
            .filter_map(|a| wrap_for(a, work.epoch, &current))
            .collect();
        let token_keys = token_wraps(&c, &held, &container, work.epoch, &current, &work.tokens);
        if !wraps.is_empty() || !token_keys.is_empty() {
            out.push(Body::ShareKeys(drusite_proto::ShareKeys {
                workspace: work.workspace.clone(),
                keys: wraps,
                token_keys,
            }));
        }
    }
    Ok(out)
}

/// `key` (of `container` at `epoch`) wrapped to each agent token in `tokens` whose certificate
/// checks out.
fn token_wraps(
    c: &Containers,
    held: &Held,
    container: &Uuid,
    epoch: u32,
    key: &SymKey,
    tokens: &[drusite_proto::DeviceCertificate],
) -> Vec<drusite_proto::ContainerKey> {
    tokens
        .iter()
        .filter_map(|cert| {
            let (device, public) = token_key(c, held, cert)?;
            let wrapped = wrap_key(
                &public,
                WrapPurpose::ContainerToToken,
                &token_context(container, epoch, &device),
                key,
                &mut OsRandom,
            )
            .ok()?;
            Some(drusite_proto::ContainerKey {
                container: container.as_bytes().to_vec(),
                epoch,
                account_version: 0,
                wrapped,
                chain: Vec::new(),
                user: device.to_vec(),
            })
        })
        .collect()
}

/// Everyone whose account keys this device knows, with their safety codes (§3.6).
pub(crate) fn people(store: &Store) -> Result<Vec<crate::api::KeyedPerson>, ApiError> {
    let c = containers(store)?;
    let mut out: Vec<crate::api::KeyedPerson> = c
        .people
        .iter()
        .filter_map(|(id, p)| {
            let user = *Uuid::parse_str(id).ok()?.as_bytes();
            let signing = match (&p.offered, p.changed) {
                (Some((_, k, _)), true) => *k,
                _ => *p.signing.get(&p.version)?,
            };
            Some(crate::api::KeyedPerson {
                user: id.clone(),
                safety_code: SigningPublic(signing).safety_code(&user),
                changed: p.changed,
                verified: p.verified && !p.changed,
            })
        })
        .collect();
    out.sort_by(|a, b| a.user.cmp(&b.user));
    Ok(out)
}

/// Accepts someone's changed keys (after their new safety code was checked), and marks their
/// code verified or not.
pub(crate) fn trust(store: &mut Store, user: &str, verified: bool) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let p = c
        .people
        .get_mut(user)
        .ok_or_else(|| invalid("this device doesn't know that person's keys"))?;
    if p.changed {
        let (version, signing, encryption) = p
            .offered
            .take()
            .ok_or_else(|| invalid("nothing to accept"))?;
        p.version = version;
        p.signing.insert(version, signing);
        p.encryption = encryption;
        p.changed = false;
    }
    p.verified = verified;
    save(store, CONTAINERS, Some(&c))?;
    Ok(())
}

/// A new container's first key (a restricted tree's), kept here; answers it wrapped to this
/// person's own key, as `{accountVersion, wrapped}` for the server.
pub(crate) fn new_container_key(store: &mut Store, container: &Uuid) -> Result<Value, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let key = SymKey::generate(&mut OsRandom).map_err(crypto)?;
    let account = held.current.keys();
    let wrapped = wrap_key(
        account.encryption.public(),
        WrapPurpose::ContainerToMember,
        &drusite_e2ee::wrap::container_context(
            container.as_bytes(),
            1,
            &held.user,
            held.current.version,
        ),
        &key,
        &mut OsRandom,
    )
    .map_err(crypto)?;
    let mut c = containers(store)?;
    c.keys
        .entry(container.to_string())
        .or_default()
        .insert(1, *key.as_bytes());
    save(store, CONTAINERS, Some(&c))?;
    Ok(json!({ "accountVersion": held.current.version, "wrapped": b64(&wrapped) }))
}

// ---- Entries held back, and documents to fetch again ------------------------------------------

/// A sealed entry this device couldn't open when it came (§4.2): the key or the certificate of the
/// device that sealed it wasn't here yet, or it didn't check out. Kept as it came, and opened once
/// this device learns what it lacked; until then nothing that builds on it applies either.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct HeldBack {
    pub(crate) ws: String,
    pub(crate) doc: String,
    pub(crate) kind: i32,
    pub(crate) seq: u64,
    pub(crate) snapshot: bool,
    /// The sealed bytes, base64.
    pub(crate) data: String,
    /// It didn't check out (rather than missing a key or certificate): quarantined.
    pub(crate) bad: bool,
}

impl HeldBack {
    pub(crate) fn new(
        ws: &Uuid,
        doc: &Uuid,
        kind: i32,
        seq: u64,
        snapshot: bool,
        data: &[u8],
        bad: bool,
    ) -> Self {
        Self {
            ws: ws.to_string(),
            doc: doc.to_string(),
            kind,
            seq,
            snapshot,
            data: b64(data),
            bad,
        }
    }

    pub(crate) fn bytes(&self) -> Option<Vec<u8>> {
        unb64(&self.data).ok()
    }
}

const HELD_BACK: &str = "held_back";
/// The most held-back bytes kept; past that the oldest go, and their documents are fetched again
/// from the start once this device learns more.
const MAX_HELD_BACK: usize = 32 * 1024 * 1024;

pub(crate) fn held_back(store: &Store) -> Result<Vec<HeldBack>, ApiError> {
    Ok(load(store, HELD_BACK)?.unwrap_or_default())
}

pub(crate) fn set_held_back(store: &mut Store, list: &[HeldBack]) -> Result<(), ApiError> {
    if list.is_empty() {
        if store.e2ee(HELD_BACK)?.is_some() {
            save::<Vec<HeldBack>>(store, HELD_BACK, None)?;
        }
        return Ok(());
    }
    save(store, HELD_BACK, Some(&list.to_vec()))
}

/// Keeps `more` with the entries already held back (once each).
pub(crate) fn hold_back(store: &mut Store, more: Vec<HeldBack>) -> Result<(), ApiError> {
    if more.is_empty() {
        return Ok(());
    }
    let mut list = held_back(store)?;
    for h in more {
        if !list.iter().any(|x| x.doc == h.doc && x.seq == h.seq) {
            list.push(h);
        }
    }
    let mut dropped = BTreeSet::new();
    let mut total: usize = list.iter().map(|h| h.data.len()).sum();
    while total > MAX_HELD_BACK && !list.is_empty() {
        let h = list.remove(0);
        total -= h.data.len();
        dropped.insert(h.doc);
    }
    set_held_back(store, &list)?;
    mark_refetch(store, dropped)
}

const REFETCH: &str = "refetch";

/// Documents to subscribe to again from the start, once: entries this device skipped before it
/// could hold them back (0.7.1 and earlier dropped what it couldn't open), or held back past
/// [`MAX_HELD_BACK`].
pub(crate) fn refetch(store: &Store) -> Result<BTreeSet<String>, ApiError> {
    Ok(load(store, REFETCH)?.unwrap_or_default())
}

pub(crate) fn mark_refetch(
    store: &mut Store,
    docs: impl IntoIterator<Item = String>,
) -> Result<(), ApiError> {
    let mut set = refetch(store)?;
    let before = set.len();
    set.extend(docs);
    if set.len() != before {
        save(store, REFETCH, Some(&set))?;
    }
    Ok(())
}

/// `doc` was fetched again from the start.
pub(crate) fn refetched(store: &mut Store, doc: &str) -> Result<(), ApiError> {
    let mut set = refetch(store)?;
    if set.remove(doc) {
        if set.is_empty() {
            save::<BTreeSet<String>>(store, REFETCH, None)?;
        } else {
            save(store, REFETCH, Some(&set))?;
        }
    }
    Ok(())
}

// ---- Attachments in encrypted workspaces (docs/phase11.md §7.1) ----------------------------------

const FILES: &str = "files";

/// The sealed form of each file this device knows, by its content ID: what the server stores
/// it under, and the key that opens it.
fn file_refs(store: &Store) -> Result<HashMap<String, drusite_model::SealedFile>, ApiError> {
    Ok(load(store, FILES)?.unwrap_or_default())
}

pub(crate) fn file_ref(
    store: &Store,
    blob: &str,
) -> Result<Option<drusite_model::SealedFile>, ApiError> {
    Ok(file_refs(store)?.remove(blob))
}

pub(crate) fn keep_file_ref(
    store: &mut Store,
    blob: &str,
    r: &drusite_model::SealedFile,
) -> Result<(), ApiError> {
    let mut refs = file_refs(store)?;
    if refs.get(blob) != Some(r) {
        refs.insert(blob.to_owned(), r.clone());
        save(store, FILES, Some(&refs))?;
    }
    Ok(())
}

/// Seals a file of workspace `ws` with a new key of its own: the reference its block carries.
pub(crate) fn seal_new_file(
    store: &mut Store,
    ws: &Uuid,
    blob: &str,
    content: &[u8],
) -> Result<drusite_model::SealedFile, ApiError> {
    let key = SymKey::generate(&mut OsRandom).map_err(crypto)?;
    let sealed =
        drusite_e2ee::file::seal_file_keyed(&key, ws.as_bytes(), content).map_err(crypto)?;
    let r = drusite_model::SealedFile {
        id: drusite_e2ee::file::file_id(&sealed),
        key: b64(key.as_bytes()),
    };
    keep_file_ref(store, blob, &r)?;
    Ok(r)
}

fn file_key(r: &drusite_model::SealedFile) -> Result<SymKey, ApiError> {
    Ok(SymKey::from_bytes(array32(&unb64(&r.key)?, "a file key")?))
}

/// A file sealed again for upload, from the plaintext this device keeps.
pub(crate) fn seal_for_upload(
    ws: &Uuid,
    r: &drusite_model::SealedFile,
    content: &[u8],
) -> Result<Vec<u8>, ApiError> {
    let sealed = drusite_e2ee::file::seal_file_keyed(&file_key(r)?, ws.as_bytes(), content)
        .map_err(crypto)?;
    if drusite_e2ee::file::file_id(&sealed) != r.id {
        return Err(invalid("that file's key doesn't make its sealed ID"));
    }
    Ok(sealed)
}

/// A sealed file from the server, opened.
pub(crate) fn open_download(
    ws: &Uuid,
    r: &drusite_model::SealedFile,
    sealed: &[u8],
) -> Result<Vec<u8>, ApiError> {
    if drusite_e2ee::file::file_id(sealed) != r.id {
        return Err(invalid("the server sent a different file"));
    }
    drusite_e2ee::file::open_file(&file_key(r)?, ws.as_bytes(), sealed).map_err(crypto)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn held() -> Held {
        let a = AccountKeys::generate(&mut OsRandom).unwrap();
        Held {
            user: [1; 16],
            device: [2; 16],
            root: [3; 32],
            current: Seeds::of(1, &a),
            earlier: Vec::new(),
            device_signing: [4; 32],
            device_encryption: [5; 32],
        }
    }

    fn offer(
        user: [u8; 16],
        versions: &[(AccountKeys, Option<Vec<u8>>)],
    ) -> drusite_proto::AccountKeys {
        let (last, _) = versions.last().unwrap();
        drusite_proto::AccountKeys {
            user: user.to_vec(),
            version: u32::try_from(versions.len()).unwrap(),
            signing_public: last.signing.public().0.to_vec(),
            encryption_public: last.encryption.public().as_bytes().to_vec(),
            steps: versions[1..]
                .iter()
                .map(|(_, s)| s.clone().unwrap_or_default())
                .collect(),
            signing_history: versions
                .iter()
                .map(|(k, _)| k.signing.public().0.to_vec())
                .collect(),
        }
    }

    /// The server's record of an account at the last of `versions`, with each step signed by the
    /// version before (`None` for a reset) and the earlier versions sealed by `root`.
    fn record(
        user: [u8; 16],
        versions: &[(&AccountKeys, bool)],
        sealed_earlier: Option<Vec<u8>>,
    ) -> ServerAccount {
        let last = versions.last().unwrap().0;
        let key_changes = versions
            .windows(2)
            .enumerate()
            .map(|(i, w)| {
                let v = u32::try_from(i + 2).unwrap();
                ServerKeyChange {
                    version: v,
                    key_change: w[1].1.then(|| {
                        b64(&KeyChange::sign(w[1].0.public(user, v), &w[0].0.signing).unwrap())
                    }),
                }
            })
            .collect();
        ServerAccount {
            version: u32::try_from(versions.len()).unwrap(),
            signing_public: b64(&last.signing.public().0),
            encryption_public: b64(last.encryption.public().as_bytes()),
            sealed_private: String::new(),
            recovery_public: String::new(),
            root_wrapped_recovery: String::new(),
            key_changes,
            sealed_earlier: sealed_earlier.map(|s| b64(&s)),
            device: None,
            devices: Vec::new(),
        }
    }

    fn holding(version: u32, keys: &AccountKeys, root: &SymKey) -> Held {
        Held {
            user: [1; 16],
            device: [2; 16],
            root: *root.as_bytes(),
            current: Seeds::of(version, keys),
            earlier: Vec::new(),
            device_signing: [4; 32],
            device_encryption: [5; 32],
        }
    }

    fn certificate(account: &AccountKeys, version: u32, device: [u8; 16]) -> Vec<u8> {
        let d = AccountKeys::generate(&mut OsRandom).unwrap();
        DeviceCertificate {
            user: [1; 16],
            account_version: version,
            device,
            signing: d.signing.public(),
            encryption: d.encryption.public().clone(),
            created_ms: 1,
            agent: false,
        }
        .issue(&account.signing)
        .unwrap()
    }

    #[test]
    fn a_new_device_trusts_earlier_keys_sealed_under_its_root_and_chained_to_it() {
        let user = [1; 16];
        let (v1, v2, v3) = (
            AccountKeys::generate(&mut OsRandom).unwrap(),
            AccountKeys::generate(&mut OsRandom).unwrap(),
            AccountKeys::generate(&mut OsRandom).unwrap(),
        );
        let root = SymKey::generate(&mut OsRandom).unwrap();
        let sealed = seal_earlier(&root, &user, 3, &[(2, &v2), (1, &v1)], &mut OsRandom).unwrap();

        // Approved at v3: it holds only v3. A device certified at v1 (signed out since, never
        // certified again) isn't known to it.
        let mut held = holding(3, &v3, &root);
        let mut c = Containers::default();
        let old_phone = [7; 16];
        let cert = certificate(&v1, 1, old_phone);
        let id = Uuid::from_bytes(old_phone).to_string();
        assert!(admit(&mut c, &held, &id, user, 1, &cert).is_none());
        keep_unchecked(
            &mut c,
            Unchecked {
                device: id.clone(),
                user,
                version: 1,
                certificate: b64(&cert),
            },
        );

        // The earlier keys come sealed under v3's root key, each chained to v3 by signed steps.
        let account = record(user, &[(&v1, true), (&v2, true), (&v3, true)], Some(sealed));
        assert!(take_earlier(&mut held, &account).unwrap());
        assert_eq!(
            held.earlier.iter().map(|s| s.version).collect::<Vec<_>>(),
            vec![2, 1]
        );
        // Taking them again learns nothing.
        assert!(!take_earlier(&mut held, &account).unwrap());
        // And the certificate kept from before checks out now.
        assert!(recheck(&mut c, &held));
        assert!(c.devices.contains_key(&id));
        assert!(c.unchecked.is_empty());
    }

    #[test]
    fn a_chain_alone_doesnt_make_earlier_keys_trusted() {
        // The server knows only public keys: it can make keys of its own for v1 and v2 and sign a
        // chain from them that ends at the real v3. Signed steps can't tell those from the real
        // ones, so earlier keys come only sealed under the current root key.
        let user = [1; 16];
        let v3 = AccountKeys::generate(&mut OsRandom).unwrap();
        let (f1, f2) = (
            AccountKeys::generate(&mut OsRandom).unwrap(),
            AccountKeys::generate(&mut OsRandom).unwrap(),
        );
        let root = SymKey::generate(&mut OsRandom).unwrap();
        let mut held = holding(3, &v3, &root);

        // No sealed history: nothing taken, however good the chain.
        let forged = record(user, &[(&f1, true), (&f2, true), (&v3, true)], None);
        assert!(chained(
            &held,
            &forged,
            &HashMap::from([
                (1, f1.signing.public()),
                (2, f2.signing.public()),
                (3, v3.signing.public()),
            ]),
            1
        ));
        assert!(!take_earlier(&mut held, &forged).unwrap());

        // Sealed under a key that isn't this version's root key: refused.
        let other = SymKey::generate(&mut OsRandom).unwrap();
        let sealed = seal_earlier(&other, &user, 3, &[(2, &f2), (1, &f1)], &mut OsRandom).unwrap();
        let forged = record(user, &[(&f1, true), (&f2, true), (&v3, true)], Some(sealed));
        assert!(!take_earlier(&mut held, &forged).unwrap());
        assert!(held.earlier.is_empty());

        // So a certificate under the forged v1 is never trusted.
        let mut c = Containers::default();
        let cert = certificate(&f1, 1, [8; 16]);
        assert!(
            admit(
                &mut c,
                &held,
                &Uuid::from_bytes([8; 16]).to_string(),
                user,
                1,
                &cert
            )
            .is_none()
        );
    }

    #[test]
    fn keys_from_before_a_reset_are_never_trusted() {
        let user = [1; 16];
        let (v1, v2, v3) = (
            AccountKeys::generate(&mut OsRandom).unwrap(),
            AccountKeys::generate(&mut OsRandom).unwrap(),
            AccountKeys::generate(&mut OsRandom).unwrap(),
        );
        let root = SymKey::generate(&mut OsRandom).unwrap();
        // Even sealed under the current root key, v1 is behind an unsigned step (v2 was a reset):
        // only v2, signed into v3, is taken.
        let sealed = seal_earlier(&root, &user, 3, &[(2, &v2), (1, &v1)], &mut OsRandom).unwrap();
        let account = record(
            user,
            &[(&v1, true), (&v2, false), (&v3, true)],
            Some(sealed),
        );
        let mut held = holding(3, &v3, &root);
        assert!(take_earlier(&mut held, &account).unwrap());
        assert_eq!(
            held.earlier.iter().map(|s| s.version).collect::<Vec<_>>(),
            vec![2]
        );
        let mut c = Containers::default();
        let cert = certificate(&v1, 1, [9; 16]);
        assert!(
            admit(
                &mut c,
                &held,
                &Uuid::from_bytes([9; 16]).to_string(),
                user,
                1,
                &cert
            )
            .is_none()
        );

        // Nor one the sealed history says is v1, when the signed step from v1 isn't by it.
        let v1b = AccountKeys::generate(&mut OsRandom).unwrap();
        let sealed = seal_earlier(&root, &user, 3, &[(2, &v2), (1, &v1b)], &mut OsRandom).unwrap();
        let account = record(user, &[(&v1, true), (&v2, true), (&v3, true)], Some(sealed));
        let mut held = holding(3, &v3, &root);
        assert!(take_earlier(&mut held, &account).unwrap());
        assert_eq!(
            held.earlier.iter().map(|s| s.version).collect::<Vec<_>>(),
            vec![2]
        );
    }

    #[test]
    fn a_device_keeps_trusting_each_key_it_was_certified_with() {
        let user = [1; 16];
        let v1 = AccountKeys::generate(&mut OsRandom).unwrap();
        let root = SymKey::generate(&mut OsRandom).unwrap();
        let held = holding(1, &v1, &root);
        let mut c = Containers::default();
        let device = [6; 16];
        let id = Uuid::from_bytes(device).to_string();
        // Recovered on the same sign-in: a second certificate for the same device, another key.
        assert_eq!(
            admit(&mut c, &held, &id, user, 1, &certificate(&v1, 1, device)),
            Some(true)
        );
        assert_eq!(
            admit(&mut c, &held, &id, user, 1, &certificate(&v1, 1, device)),
            Some(true)
        );
        assert_eq!(c.signing_keys[&id].len(), 2);
        // Another person's certificate can't take over this device's ID.
        assert!(admit(&mut c, &held, &id, [3; 16], 1, &certificate(&v1, 1, device)).is_none());
    }

    #[test]
    fn trust_on_first_use_then_only_signed_changes() {
        let me = held();
        let alex = [9; 16];
        let mut c = Containers::default();
        let v1 = AccountKeys::generate(&mut OsRandom).unwrap();
        pin(&mut c, &me, &offer(alex, &[(v1.clone(), None)]));
        let id = Uuid::from_bytes(alex).to_string();
        assert!(!c.people[&id].changed);

        // A signed step (a lost device removed) is followed without a warning.
        let v2 = AccountKeys::generate(&mut OsRandom).unwrap();
        let step = KeyChange::sign(v2.public(alex, 2), &v1.signing).unwrap();
        pin(
            &mut c,
            &me,
            &offer(
                alex,
                &[(v1.clone(), None), (v2.clone(), Some(step.clone()))],
            ),
        );
        assert_eq!(c.people[&id].version, 2);
        assert!(!c.people[&id].changed);
        assert!(
            trusted_encryption(
                &c,
                &me,
                &offer(
                    alex,
                    &[(v1.clone(), None), (v2.clone(), Some(step.clone()))]
                )
            )
            .is_some()
        );

        // An unsigned one (a reset, or a server swapping in its own key) is flagged, and nothing
        // is wrapped to it until it's accepted.
        let v3 = AccountKeys::generate(&mut OsRandom).unwrap();
        let reset = offer(
            alex,
            &[(v1.clone(), None), (v2.clone(), Some(step)), (v3, None)],
        );
        pin(&mut c, &me, &reset);
        assert!(c.people[&id].changed);
        assert!(trusted_encryption(&c, &me, &reset).is_none());

        // The same version with another key is flagged too.
        let mut c2 = Containers::default();
        pin(&mut c2, &me, &offer(alex, &[(v1, None)]));
        let other = AccountKeys::generate(&mut OsRandom).unwrap();
        pin(&mut c2, &me, &offer(alex, &[(other, None)]));
        assert!(c2.people[&id].changed);
    }
}
