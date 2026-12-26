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

use std::collections::{BTreeMap, BTreeSet, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_e2ee::identity::{
    AccountKeys, AccountPublic, DeviceCertificate, EncryptionKeyPair, EncryptionPublic, KeyChange,
    SigningKeyPair, SigningPublic, open_earlier, safety_code_v2, seal_earlier,
};
use drusite_e2ee::proof;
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
    /// The recovery key's public half, as this device made it, used it or first saw it: a new root
    /// key is wrapped to no other.
    #[serde(default)]
    recovery: Option<Vec<u8>>,
    /// Signed steps lead to these keys from an earlier version this device doesn't hold, so it
    /// can't make the safety code others see.
    #[serde(default)]
    incomplete: bool,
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
    /// The device whose code this one showed. From then on, only its word on the account counts.
    #[serde(default)]
    approver: Option<Approver>,
    /// The person said that device shows the same code.
    #[serde(default)]
    confirmed: bool,
}

/// The approving device as it was when this one revealed its nonce and showed a code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Approver {
    signing: [u8; 32],
    encryption: Vec<u8>,
    nonce: [u8; 32],
}

impl Waiting {
    /// `f` with both devices as this one sees them: this one, then the approver.
    fn with_sides<T>(
        &self,
        approver: &Approver,
        f: impl FnOnce(Side<'_>, Side<'_>) -> T,
    ) -> Result<T, ApiError> {
        let mine = SigningKeyPair::from_seed(&self.device_signing).public();
        let my_encryption = EncryptionKeyPair::from_seed(&self.device_encryption);
        let theirs = EncryptionPublic::from_bytes(&approver.encryption).map_err(crypto)?;
        Ok(f(
            Side {
                signing: &mine,
                encryption: my_encryption.public(),
            },
            Side {
                signing: &SigningPublic(approver.signing),
                encryption: &theirs,
            },
        ))
    }

    fn code(&self, approver: &Approver) -> Result<String, ApiError> {
        self.with_sides(approver, |mine, theirs| {
            sas::code(mine, theirs, &self.nonce, &approver.nonce)
        })
    }

    /// What the approving device says of the account, if it's the one whose code the person
    /// compared, and it says it of this exchange. `None` leaves the server's word alone, which
    /// isn't enough: it could be an account the server made.
    fn told(
        &self,
        bytes: Option<&str>,
        user: &[u8; 16],
        device: &[u8; 16],
    ) -> Result<Option<sas::Statement>, ApiError> {
        let (Some(approver), Some(bytes)) = (&self.approver, bytes) else {
            return Ok(None);
        };
        let transcript = self.with_sides(approver, |mine, theirs| {
            sas::transcript(mine, theirs, &self.nonce, &approver.nonce)
        })?;
        Ok(unb64(bytes)
            .ok()
            .and_then(|b| sas::Statement::verify(&b, &SigningPublic(approver.signing)).ok())
            .filter(|s| s.user == *user && s.device == *device && s.transcript == transcript))
    }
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
    /// What the device that approved this one says of the account ([`sas::Statement`]).
    #[serde(default)]
    statement: Option<String>,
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

/// What this device answered as an approver, by request, until it approves or gives up. Kept in
/// memory only: an approval that outlives the app starts again.
#[derive(Default)]
pub(crate) struct Answers(HashMap<String, Answer>);

/// A request as it was when this device sent its nonce: from then on only that device, with those
/// keys and the nonce it had committed to, can be approved. (A server that could still change them
/// could look for others that make the same code.)
struct Answer {
    /// This device's nonce.
    nonce: [u8; 32],
    device: [u8; 16],
    signing: SigningPublic,
    encryption: EncryptionPublic,
    commitment: [u8; 32],
    /// The new device's nonce, once the code made with it was shown here.
    shown: Option<[u8; 32]>,
}

impl Answer {
    fn is_for(&self, a: &ServerApproval) -> Result<bool, ApiError> {
        let (signing, encryption) = new_side(a)?;
        Ok(self.device == uuid_bytes(&a.device)?
            && self.signing == signing
            && self.encryption == encryption
            && self.commitment.as_slice() == unb64(&a.commitment)?)
    }
}

impl std::fmt::Debug for Answers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Answers({} open)", self.0.len())
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        for a in self.0.values_mut() {
            a.nonce.zeroize();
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
        recovery: Some(recovery.key_pair().public().as_bytes().to_vec()),
        incomplete: false,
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
    let first = held
        .earlier
        .iter()
        .map(|s| s.version)
        .min()
        .unwrap_or(held.current.version);
    let incomplete = account
        .key_changes
        .iter()
        .any(|k| k.version == first && k.key_change.is_some());
    // The recovery key as it was when this device first saw it. One the server names later isn't
    // it, unless this device made it.
    let recovery = match &held.recovery {
        Some(r) => Some(r.clone()),
        None => Some(unb64(&account.recovery_public)?).filter(|r| !r.is_empty()),
    };
    if learned_earlier || incomplete != held.incomplete || recovery != held.recovery {
        held.incomplete = incomplete;
        held.recovery = recovery;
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
    // The account key this device goes by, and its version: the one it holds, or the one the device
    // that approved it told it.
    let mut told_recovery = None;
    let (mut trusted, mut from) = if let Some(h) = &held {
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
        (h.current.keys().signing.public(), h.current.version)
    } else {
        let Some(w) = waiting.as_ref().filter(|w| w.confirmed) else {
            // Approved, but nobody has said here that the codes are the same.
            return Ok(E2eeStatus::Waiting);
        };
        let Some(told) = w.told(wrap.statement.as_deref(), &user, &this_device)? else {
            save::<Waiting>(store, WAITING, None)?;
            return Ok(E2eeStatus::Unproven);
        };
        told_recovery = told.recovery.map(|r| r.as_bytes().to_vec());
        (told.account_signing, told.account_version)
    };
    // A newer version: each step must be signed by the one before it, from what this device
    // trusts. An unsigned step is a reset, which this device doesn't follow silently.
    let mut followed = Some(());
    let since = from;
    for step in account.key_changes.iter().filter(|k| k.version > since) {
        let Some(kc) = &step.key_change else {
            followed = None;
            break;
        };
        let change = KeyChange::verify(&unb64(kc)?, &trusted, &user, from).map_err(crypto)?;
        trusted = change.new.signing;
        from = change.new.version;
    }
    if followed.is_none() || from != account.version || trusted != signing {
        if held.is_some() {
            return Ok(E2eeStatus::Mismatch);
        }
        save::<Waiting>(store, WAITING, None)?;
        return Ok(E2eeStatus::Unproven);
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
        recovery: held
            .as_ref()
            .and_then(|h| h.recovery.clone())
            .or(told_recovery),
        incomplete: held.as_ref().is_some_and(|h| h.incomplete),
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
        approver: None,
        confirmed: false,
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
/// approver's certificate must be signed by. The nonce is revealed for one approver only: with it
/// out, a server could look for another whose code is the same.
pub(crate) fn reveal(
    store: &mut Store,
    approval_json: &str,
    account_signing: &str,
) -> Result<(Value, String), ApiError> {
    let mut waiting = load::<Waiting>(store, WAITING)?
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
    let approver = Approver {
        signing: approver.signing.0,
        encryption: approver.encryption.as_bytes().to_vec(),
        nonce: array32(
            &unb64(
                a.approver_nonce
                    .as_deref()
                    .ok_or_else(|| invalid("no device has answered yet"))?,
            )?,
            "a nonce",
        )?,
    };
    match &waiting.approver {
        Some(first) if *first != approver => {
            return Err(ApiError::new(
                ErrorCode::OtherApprover,
                "Another device took this request up after this one showed its code. Ask again.",
            ));
        }
        Some(_) => {}
        None => {
            waiting.approver = Some(approver.clone());
            save(store, WAITING, Some(&waiting))?;
        }
    }
    let code = waiting.code(&approver)?;
    Ok((json!({ "nonce": b64(&waiting.nonce) }), code))
}

/// The person says the approving device shows `code` too, the one this device showed. Until then
/// this device takes no keys: the approving device alone can't tell it that the codes differed,
/// since that word would come through the server.
pub(crate) fn confirm_code(store: &mut Store, code: &str) -> Result<(), ApiError> {
    let mut waiting = load::<Waiting>(store, WAITING)?
        .ok_or_else(|| invalid("this device isn't waiting to be approved"))?;
    let shown = match &waiting.approver {
        Some(approver) => waiting.code(approver)?,
        None => return Err(invalid("no device has answered yet")),
    };
    if shown != code {
        return Err(invalid("that isn't the code this device shows"));
    }
    waiting.confirmed = true;
    save(store, WAITING, Some(&waiting))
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
    let (signing, encryption) = new_side(&a)?;
    let answer = Answer {
        nonce,
        device: uuid_bytes(&a.device)?,
        signing,
        encryption,
        commitment: array32(&unb64(&a.commitment)?, "a commitment")?,
        shown: None,
    };
    answers.0.insert(a.id, answer);
    Ok(json!({ "nonce": b64(&nonce) }))
}

fn new_side(a: &ServerApproval) -> Result<(SigningPublic, EncryptionPublic), ApiError> {
    Ok((
        SigningPublic(array32(&unb64(&a.signing_public)?, "a signing key")?),
        EncryptionPublic::from_bytes(&unb64(&a.encryption_public)?).map_err(crypto)?,
    ))
}

/// The approving device's code, once the new device has revealed its nonce (which must match
/// what it committed to when this device answered).
pub(crate) fn approver_code(
    store: &Store,
    answers: &mut Answers,
    approval_json: &str,
) -> Result<String, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let a = parse_approval(approval_json)?;
    let mine = answers
        .0
        .get_mut(&a.id)
        .ok_or_else(|| invalid("this device didn't answer that request"))?;
    if a.approver_nonce
        .as_deref()
        .map(unb64)
        .transpose()?
        .as_deref()
        != Some(mine.nonce.as_slice())
    {
        return Err(invalid("another device answered that request"));
    }
    if !mine.is_for(&a)? {
        return Err(changed_request());
    }
    let side = Side {
        signing: &mine.signing,
        encryption: &mine.encryption,
    };
    let revealed = array32(
        &unb64(
            a.new_nonce
                .as_deref()
                .ok_or_else(|| invalid("the new device hasn't shown its code yet"))?,
        )?,
        "a nonce",
    )?;
    sas::check(side, &revealed, &mine.commitment)
        .map_err(|_| invalid("the new device's code doesn't match what it sent first"))?;
    let my_sign = SigningKeyPair::from_seed(&held.device_signing).public();
    let my_enc = EncryptionKeyPair::from_seed(&held.device_encryption);
    let code = sas::code(
        side,
        Side {
            signing: &my_sign,
            encryption: my_enc.public(),
        },
        &revealed,
        &mine.nonce,
    );
    mine.shown = Some(revealed);
    Ok(code)
}

fn changed_request() -> ApiError {
    invalid(
        "The request changed since this device took it up, so it can't be approved. Reject it, and ask again on the new device.",
    )
}

/// The approving device's yes: a certificate for the new device, and the root key wrapped to
/// it, for `POST /api/v1/account/approvals/{id}/approve`. Call only after the person compared the
/// codes ([`approver_code`]): it approves the device that code was made with, and no other.
pub(crate) fn approve(
    store: &Store,
    answers: &mut Answers,
    approval_json: &str,
) -> Result<Value, ApiError> {
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let a = parse_approval(approval_json)?;
    let answer = answers
        .0
        .get(&a.id)
        .ok_or_else(|| invalid("this device didn't answer that request"))?;
    let shown = answer
        .shown
        .ok_or_else(|| invalid("compare the codes first"))?;
    let revealed = a.new_nonce.as_deref().map(unb64).transpose()?;
    if !answer.is_for(&a)? || revealed.as_deref() != Some(shown.as_slice()) {
        return Err(changed_request());
    }
    current_for(&held, &a)?;
    let (sign, enc) = (answer.signing, answer.encryption.clone());
    let device = answer.device;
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
    // What the new device goes by, rather than the server, for whose account this is.
    let my_sign = SigningKeyPair::from_seed(&held.device_signing);
    let my_enc = EncryptionKeyPair::from_seed(&held.device_encryption);
    let statement = sas::Statement {
        user: held.user,
        account_version: held.current.version,
        account_signing: account.signing.public(),
        recovery: held
            .recovery
            .as_deref()
            .map(EncryptionPublic::from_bytes)
            .transpose()
            .map_err(crypto)?,
        device,
        transcript: sas::transcript(
            Side {
                signing: &sign,
                encryption: &enc,
            },
            Side {
                signing: &my_sign.public(),
                encryption: my_enc.public(),
            },
            &shown,
            &answer.nonce,
        ),
    }
    .sign(&my_sign)
    .map_err(crypto)?;
    if let Some(mut a) = answers.0.remove(&a.id) {
        a.nonce.zeroize();
    }
    Ok(json!({
        "certificate": b64(&cert),
        "rootWrapped": b64(&wrapped),
        "statement": b64(&statement),
    }))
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
    // Which workspaces it's for, for the devices that will give it their next keys.
    let scope = drusite_e2ee::token::Scope {
        user: held.user,
        account_version: held.current.version,
        token: *id.as_bytes(),
        workspaces: encrypted.iter().map(|w| *w.as_bytes()).collect(),
    }
    .sign(&held.current.keys().signing)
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
    body["scope"] = json!(b64(&scope));
    body["accountVersion"] = json!(held.current.version);
    body["keys"] = json!(wraps);
    Ok((token, body))
}

/// Opens an agent call's summary in an encrypted workspace (§6.9), sealed under the
/// workspace's key at an epoch this device may hold. `None` if it doesn't (yet).
pub(crate) fn open_agent_summary(store: &Store, activity: &Uuid, sealed: &[u8]) -> Option<String> {
    let key = activity_key(store, sealed)?;
    drusite_e2ee::token::open_summary(&key, activity.as_bytes(), sealed).ok()
}

/// The same for what the call changed.
pub(crate) fn open_agent_effects(store: &Store, activity: &Uuid, sealed: &[u8]) -> Option<String> {
    let key = activity_key(store, sealed)?;
    drusite_e2ee::token::open_effects(&key, activity.as_bytes(), sealed).ok()
}

fn activity_key(store: &Store, sealed: &[u8]) -> Option<SymKey> {
    let (container, epoch) = drusite_e2ee::token::summary_key_of(sealed).ok()?;
    let c = containers(store).ok()?;
    let id = Uuid::from_bytes(container).to_string();
    c.keys
        .get(&id)?
        .get(&epoch)
        .copied()
        .map(SymKey::from_bytes)
}

/// The encryption key of an agent token, from its certificate, if its person's account key as
/// this device trusts it signed it for that token, and signed that the token is for workspace
/// `ws`. One made before 0.14.1 has no such word: whose it is to say, not the server's.
fn token_key(
    c: &Containers,
    held: &Held,
    ws: &Uuid,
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
    let scope = drusite_e2ee::token::Scope::verify(&cert.scope, &signer).ok()?;
    if scope.user != user
        || scope.account_version != checked.account_version
        || scope.token != checked.device
        || !scope.workspaces.contains(ws.as_bytes())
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
        recovery: Some(rk.public().as_bytes().to_vec()),
        incomplete: false,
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
pub(crate) fn new_recovery_key(store: &mut Store) -> Result<(Value, Zeroizing<String>), ApiError> {
    let mut held =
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
    // Should the server not take it, replacing the keys asks for another first.
    held.recovery = Some(rk.public().as_bytes().to_vec());
    save(store, HELD, Some(&held))?;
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
    // Whoever has the private half of this gets the new root key, and so every key of the account.
    let recovery_public = unb64(&account.recovery_public)?;
    if held
        .recovery
        .as_ref()
        .is_some_and(|known| *known != recovery_public)
    {
        return Err(invalid(
            "Your recovery key was replaced since this device last saw it, and it can't tell \
             whether you did that. Make a new recovery key on this device first (Settings → \
             Security), then remove the device again.",
        ));
    }
    let r = &mut OsRandom;
    let next_version = held.current.version + 1;
    let next = AccountKeys::generate(r).map_err(crypto)?;
    let root = SymKey::generate(r).map_err(crypto)?;
    let key_change =
        KeyChange::sign(next.public(held.user, next_version), &current.signing).map_err(crypto)?;
    let mut devices = Vec::new();
    let remove: Vec<[u8; 16]> = remove
        .iter()
        .map(|d| uuid_bytes(d))
        .collect::<Result<_, _>>()?;
    for d in &account.devices {
        let old = DeviceCertificate::verify(&unb64(&d.certificate)?, &current.signing.public())
            .map_err(crypto)?;
        let listed = uuid_bytes(&d.device)?;
        // Which device it is, its certificate says, not the list. An agent token never gets the root
        // key, whatever it's listed as.
        if old.agent || remove.contains(&old.device) || remove.contains(&listed) {
            continue;
        }
        if old.device != listed
            || old.user != held.user
            || old.account_version != held.current.version
        {
            return Err(invalid(
                "the server listed a device under another one's certificate",
            ));
        }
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
    let recovery_public = EncryptionPublic::from_bytes(&recovery_public).map_err(crypto)?;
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

/// This person's safety code, from the keys this device holds: the current ones, and the earlier
/// signing keys signed steps lead from. None while it lacks one of those.
pub(crate) fn safety_code(store: &Store) -> Result<Option<String>, ApiError> {
    Ok(load::<Held>(store, HELD)?
        .filter(|h| !h.incomplete)
        .map(|h| {
            let earlier: Vec<(u32, SigningPublic)> = h
                .earlier
                .iter()
                .map(|s| (s.version, s.keys().signing.public()))
                .collect();
            safety_code_v2(
                &h.current.keys().public(h.user, h.current.version),
                &earlier,
            )
        }))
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
    /// Only [`Readable`] says whether one may still be.
    #[serde(default)]
    standard: std::collections::BTreeSet<String>,
    /// Workspaces being converted, and which way (`encrypting` or `decrypting`).
    #[serde(default)]
    converting: HashMap<String, String>,
    /// Which of the facts below this device has kept ([`FACTS`]): 0 in a store from before 0.14.
    #[serde(default)]
    facts: u32,
    /// Workspaces this device had as standard ones when encryption was turned on, until every
    /// document is sealed: which of its documents are. Any other encrypted workspace's documents all
    /// are.
    #[serde(default)]
    turning: HashMap<String, BTreeSet<String>>,
    /// Containers whose encryption someone with their key turned off, and that proof's ID.
    #[serde(default)]
    turned_off: HashMap<String, String>,
    /// Proofs that no longer count: encryption was turned on again after them.
    #[serde(default)]
    spent: BTreeSet<String>,
    /// For containers whose keys were dropped (signed out): what checks a proof made with the newest
    /// one, by epoch. It opens nothing.
    #[serde(default)]
    proof_keys: HashMap<String, (u32, [u8; 32])>,
    /// Containers the server sent another key for than this device's, with nothing to show it comes
    /// from someone who had this one: nothing is sealed under them.
    #[serde(default)]
    disputed: BTreeSet<String>,
    /// Containers whose first key this device made without knowing whether another of the account's
    /// devices had brought them to the server already ([`first_key`]): the server's is as good.
    #[serde(default)]
    provisional: BTreeSet<String>,
    /// The workspace each restricted tree's key came for, known before the tree itself is here.
    #[serde(default)]
    trees: HashMap<String, String>,
}

/// The facts [`Containers`] keeps, as of this version.
const FACTS: u32 = 1;

impl Containers {
    /// The newest key of `container`, and its epoch.
    fn newest(&self, container: &str) -> Option<(u32, [u8; 32])> {
        self.keys
            .get(container)?
            .iter()
            .max_by_key(|(e, _)| **e)
            .map(|(e, k)| (*e, *k))
    }

    /// Checks a proof that encryption was turned off, with the newest key of its container this
    /// device holds (or held). Answers the container and the proof's ID.
    fn check_proof(&self, bytes: &[u8]) -> Option<(String, String)> {
        let id = proof::container_of(bytes).ok()?;
        let container = Uuid::from_bytes(id).to_string();
        let (epoch, key) = match self.newest(&container) {
            Some((e, k)) => (e, proof::proof_key(&SymKey::from_bytes(k), &id, e)),
            None => self
                .proof_keys
                .get(&container)
                .map(|(e, k)| (*e, SymKey::from_bytes(*k)))?,
        };
        let made = Uuid::from_bytes(proof::check(bytes, &id, epoch, &key)?).to_string();
        (!self.spent.contains(&made)).then_some((container, made))
    }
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
    /// Marked as verified by comparing safety codes, before 0.14: those said nothing of the
    /// encryption key, nor of earlier signing keys. Kept as it was, and not read.
    #[serde(default)]
    verified: bool,
    /// The safety code that was compared, if one was: it covers every key trusted then.
    #[serde(default)]
    verified_code: Option<String>,
    /// The first version signed steps lead from to the current one: their safety code covers the
    /// signing keys from there on, as their own devices' does. `None` until the server's next word of
    /// them (pinned before 0.14).
    #[serde(default)]
    since: Option<u32>,
    /// With `offered`: the signing keys signed steps lead from to it, by version.
    #[serde(default)]
    offered_signing: BTreeMap<u32, [u8; 32]>,
}

impl Pinned {
    /// The safety code of what's trusted.
    fn code(&self, user: &[u8; 16]) -> Option<String> {
        let since = self.since.unwrap_or(1);
        let earlier: Vec<(u32, SigningPublic)> = self
            .signing
            .iter()
            .filter(|(v, _)| **v >= since)
            .map(|(v, k)| (*v, SigningPublic(*k)))
            .collect();
        code_of(
            user,
            self.version,
            self.signing.get(&self.version)?,
            &self.encryption,
            &earlier,
        )
    }

    /// The safety code of the keys waiting to be accepted.
    fn offered_code(&self, user: &[u8; 16]) -> Option<String> {
        let (version, signing, encryption) = self.offered.as_ref()?;
        let earlier: Vec<(u32, SigningPublic)> = self
            .offered_signing
            .iter()
            .map(|(v, k)| (*v, SigningPublic(*k)))
            .collect();
        code_of(user, *version, signing, encryption, &earlier)
    }

    /// Whether the code it has now was compared.
    fn is_verified(&self, user: &[u8; 16]) -> bool {
        !self.changed && self.verified_code.is_some() && self.verified_code == self.code(user)
    }
}

fn code_of(
    user: &[u8; 16],
    version: u32,
    signing: &[u8; 32],
    encryption: &[u8],
    earlier: &[(u32, SigningPublic)],
) -> Option<String> {
    let current = AccountPublic {
        user: *user,
        version,
        signing: SigningPublic(*signing),
        encryption: EncryptionPublic::from_bytes(encryption).ok()?,
    };
    Some(safety_code_v2(&current, earlier))
}

impl Drop for Containers {
    fn drop(&mut self) {
        for epochs in self.keys.values_mut() {
            for k in epochs.values_mut() {
                k.zeroize();
            }
        }
        for (_, k) in self.proof_keys.values_mut() {
            k.zeroize();
        }
    }
}

pub(crate) const CONTAINERS: &str = "containers";

/// What stays of [`Containers`] when a device signs out: which workspaces are encrypted and which of
/// their documents are sealed, what checks that encryption was turned off, and no keys. Without it a
/// workspace still on this device would go up readable to the next server.
pub(crate) fn without_keys(stored: &[u8]) -> Option<Vec<u8>> {
    let all = upgraded(serde_json::from_slice(stored).ok()?);
    if all.encrypted.is_empty() {
        return None;
    }
    let mut kept = Containers::default();
    kept.facts = FACTS;
    kept.encrypted.clone_from(&all.encrypted);
    kept.server_ai.clone_from(&all.server_ai);
    kept.turning.clone_from(&all.turning);
    kept.standard.clone_from(&all.standard);
    kept.turned_off.clone_from(&all.turned_off);
    kept.spent.clone_from(&all.spent);
    kept.proof_keys.clone_from(&all.proof_keys);
    for container in all.keys.keys() {
        if let (Some((epoch, key)), Ok(id)) = (all.newest(container), Uuid::parse_str(container)) {
            let key = proof::proof_key(&SymKey::from_bytes(key), id.as_bytes(), epoch);
            kept.proof_keys
                .insert(container.clone(), (epoch, *key.as_bytes()));
        }
    }
    serde_json::to_vec(&kept).ok()
}

/// The server doesn't have `containers` (any more): they start again at their first epoch, with the
/// newest key held here. Not with a new one: then whoever brought them back first couldn't show the
/// others that the key is theirs, and a server that only says it lost them could hand out its own.
pub(crate) fn start_epochs_again(store: &mut Store, containers_: &[Uuid]) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let mut changed = false;
    for id in containers_ {
        let id = id.to_string();
        if let Some((epoch, key)) = c.newest(&id)
            && epoch != 1
        {
            c.keys.insert(id, HashMap::from([(1, key)]));
            changed = true;
        }
    }
    if changed {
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
    c.provisional.insert(container.to_string());
    save(store, CONTAINERS, Some(&c))?;
    Ok(true)
}

/// The server made `container` from this device's copy: the key it's sealed under is the one here.
pub(crate) fn key_taken(store: &mut Store, container: &Uuid) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    if c.provisional.remove(&container.to_string()) {
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(())
}

fn containers(store: &Store) -> Result<Containers, ApiError> {
    Ok(upgraded(
        load::<Containers>(store, CONTAINERS)?.unwrap_or_default(),
    ))
}

/// A store from before 0.14 followed the server's word on what isn't sealed. Only a workspace whose
/// encryption was being turned on may still have such documents.
fn upgraded(mut c: Containers) -> Containers {
    if c.facts < FACTS {
        c.facts = FACTS;
        c.converting.retain(|_, to| to == "encrypting");
        c.turning = c
            .converting
            .keys()
            .map(|ws| (ws.clone(), BTreeSet::new()))
            .collect();
        if c.turning.is_empty() {
            c.standard.clear();
        }
    }
    c
}

/// Whether workspace `ws` is end-to-end encrypted, as far as this device knows.
pub(crate) fn is_encrypted(store: &Store, ws: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.encrypted.contains(&ws.to_string()))
}

/// Notes that workspace `ws` is end-to-end encrypted. If this device has it, as a standard one, its
/// documents are sealed one by one from now; if it doesn't, they all are.
pub(crate) fn mark_encrypted(store: &mut Store, ws: &Uuid) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    if !c.encrypted.contains(&id) {
        if store.workspaces()?.iter().any(|w| w.as_uuid() == ws) {
            c.turning.insert(id.clone(), BTreeSet::new());
        }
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

/// Which documents of a workspace may go to the server, or come from it, readable. The server's
/// word is never enough for one this device knows as sealed: every path that sends or takes a
/// document asks [`Readable::may_be`] or [`Readable::is`].
#[derive(Default)]
pub(crate) struct Readable {
    /// `None` for a standard workspace: all of them may.
    encrypted: Option<Encrypted>,
}

struct Encrypted {
    ws: String,
    /// This account's own document there.
    account: Option<Uuid>,
    turning: Option<BTreeSet<String>>,
    turned_off: BTreeSet<String>,
    standard: BTreeSet<String>,
}

impl Readable {
    pub(crate) fn load(store: &Store, ws: &Uuid) -> Result<Self, ApiError> {
        let c = containers(store)?;
        let id = ws.to_string();
        if !c.encrypted.contains(&id) {
            return Ok(Self { encrypted: None });
        }
        Ok(Self {
            encrypted: Some(Encrypted {
                account: account_document(store, ws)?,
                turning: c.turning.get(&id).cloned(),
                turned_off: c.turned_off.keys().cloned().collect(),
                standard: c.standard.clone(),
                ws: id,
            }),
        })
    }

    /// Whether `doc`, sealed under `container`, may be readable on the server, if the server says it
    /// is: someone with the key turned encryption off, or it was turned on and this device hasn't
    /// seen `doc` sealed. `only_here`: the server never had it, so it never was readable there.
    pub(crate) fn may_be(&self, doc: &Uuid, container: &Uuid, only_here: bool) -> bool {
        let Some(e) = &self.encrypted else {
            return true;
        };
        if e.account.as_ref() == Some(doc) {
            return false;
        }
        e.turned_off.contains(&e.ws)
            || e.turned_off.contains(&container.to_string())
            || (!only_here
                && e.turning
                    .as_ref()
                    .is_some_and(|sealed| !sealed.contains(&doc.to_string())))
    }

    /// Whether `doc` syncs readable now: the server said so, and it may be.
    pub(crate) fn is(&self, doc: &Uuid, container: impl FnOnce() -> Uuid) -> bool {
        self.encrypted.as_ref().is_none_or(|e| {
            e.standard.contains(&doc.to_string()) && self.may_be(doc, &container(), false)
        })
    }
}

/// Notes that `doc` is standard (`true`) or not.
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

/// Notes that `docs` of workspace `ws` are sealed on the server: they're never readable there again,
/// unless encryption is turned off.
pub(crate) fn now_sealed(store: &mut Store, ws: &Uuid, docs: &[Uuid]) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let mut changed = false;
    for d in docs {
        let d = d.to_string();
        changed |= c.standard.remove(&d);
        if let Some(sealed) = c.turning.get_mut(&ws.to_string()) {
            changed |= sealed.insert(d);
        }
    }
    if changed {
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(())
}

/// Whether this device had `ws` as a standard workspace and hasn't seen all of it sealed.
#[cfg(feature = "net")]
pub(crate) fn turning_on(store: &Store, ws: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.turning.contains_key(&ws.to_string()))
}

/// Every document of `ws` is sealed: none is ever readable again, unless encryption is turned off.
pub(crate) fn all_sealed(store: &mut Store, ws: &Uuid, docs: &[Uuid]) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    c.converting.remove(&id);
    c.turning.remove(&id);
    for d in std::iter::once(ws).chain(docs) {
        let d = d.to_string();
        c.standard.remove(&d);
        if let Some(made) = c.turned_off.remove(&d) {
            c.spent.insert(made);
        }
    }
    save(store, CONTAINERS, Some(&c))
}

/// Encryption is being turned on (again): a proof that it was turned off no longer counts. `docs`
/// are the workspace's here; those already readable again stay so until their turn.
pub(crate) fn turned_on_again(store: &mut Store, ws: &Uuid, docs: &[Uuid]) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    if !c.turned_off.contains_key(&id) {
        return Ok(());
    }
    for d in std::iter::once(ws).chain(docs) {
        if let Some(made) = c.turned_off.remove(&d.to_string()) {
            c.spent.insert(made);
        }
    }
    let sealed = docs
        .iter()
        .map(Uuid::to_string)
        .filter(|d| !c.standard.contains(d))
        .collect();
    c.turning.insert(id, sealed);
    save(store, CONTAINERS, Some(&c))
}

/// Whether someone with workspace `ws`'s key turned its encryption off, as far as this device has
/// been shown.
pub(crate) fn is_turned_off(store: &Store, ws: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.turned_off.contains_key(&ws.to_string()))
}

/// Takes the proofs among `proofs` that check out with keys this device holds (or held before it
/// signed out). Answers whether any was new.
pub(crate) fn take_proofs(store: &mut Store, proofs: &[Vec<u8>]) -> Result<bool, ApiError> {
    if proofs.is_empty() {
        return Ok(false);
    }
    let mut c = containers(store)?;
    let mut new = false;
    for p in proofs {
        if let Some((container, made)) = c.check_proof(p) {
            new |= c.turned_off.insert(container, made.clone()) != Some(made);
        }
    }
    if new {
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(new)
}

/// Turns encryption off for workspace `ws`, on this person's word: the proof that shows it to the
/// other devices.
pub(crate) fn turn_off(store: &mut Store, ws: &Uuid) -> Result<Vec<u8>, ApiError> {
    let mut made = [0u8; 16];
    getrandom::fill(&mut made).map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?;
    let mut c = containers(store)?;
    if c.newest(&ws.to_string()).is_none() {
        return Err(invalid(
            "This device doesn't have this workspace's key yet, so it can't turn its encryption off.",
        ));
    }
    c.turned_off
        .insert(ws.to_string(), Uuid::from_bytes(made).to_string());
    save(store, CONTAINERS, Some(&c))?;
    Ok(proofs_for(store, ws, &[*ws])?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// The server didn't take it: encryption stays on.
pub(crate) fn not_turned_off(store: &mut Store, ws: &Uuid) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    if let Some(made) = c.turned_off.remove(&ws.to_string()) {
        c.spent.insert(made);
        save(store, CONTAINERS, Some(&c))?;
    }
    Ok(())
}

/// The proof that `ws`'s encryption was turned off, made again with each key of `containers_` this
/// device holds: a page's people check it with the key they have, which may be only its tree's.
pub(crate) fn proofs_for(
    store: &Store,
    ws: &Uuid,
    containers_: &[Uuid],
) -> Result<Vec<Vec<u8>>, ApiError> {
    let c = containers(store)?;
    let Some(made) = c
        .turned_off
        .get(&ws.to_string())
        .and_then(|m| Uuid::parse_str(m).ok())
    else {
        return Ok(Vec::new());
    };
    Ok(containers_
        .iter()
        .filter_map(|id| {
            let keys: Vec<(u32, SymKey)> = c
                .keys
                .get(&id.to_string())?
                .iter()
                .map(|(e, k)| (*e, SymKey::from_bytes(*k)))
                .collect();
            Some(proof::prove(id.as_bytes(), made.as_bytes(), &keys))
        })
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
    c.turning.remove(&id);
    for d in std::iter::once(ws).chain(docs) {
        let d = d.to_string();
        c.standard.remove(&d);
        c.keys.remove(&d);
        c.proof_keys.remove(&d);
        c.turned_off.remove(&d);
        c.disputed.remove(&d);
        c.provisional.remove(&d);
        c.trees.remove(&d);
    }
    save(store, CONTAINERS, Some(&c))
}

/// This device's copy of workspace `ws` (with its restricted `trees`) was removed on purpose: it
/// takes the workspace's keys from the server again if it's opened again, as a new device does.
/// It stays marked encrypted.
pub(crate) fn forget_copy(store: &mut Store, ws: &Uuid, trees: &[String]) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    if !c.encrypted.contains(&id) {
        return Ok(());
    }
    c.turning.remove(&id);
    c.converting.remove(&id);
    for d in std::iter::once(&id).chain(trees) {
        c.standard.remove(d);
        c.keys.remove(d);
        c.proof_keys.remove(d);
        c.turned_off.remove(d);
        c.disputed.remove(d);
        c.provisional.remove(d);
        c.trees.remove(d);
    }
    save(store, CONTAINERS, Some(&c))
}

/// Workspace `ws` as the server lists it now: a standard one. A device that has nothing of it (it
/// only saw it listed, or removed its copy) goes by that; one that does, only by a proof.
pub(crate) fn listed_standard(store: &mut Store, ws: &Uuid) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let id = ws.to_string();
    if !c.encrypted.contains(&id)
        || c.keys.contains_key(&id)
        || c.proof_keys.contains_key(&id)
        || store.workspaces()?.iter().any(|w| w.as_uuid() == ws)
    {
        return Ok(());
    }
    c.encrypted.retain(|w| *w != id);
    c.server_ai.retain(|w| *w != id);
    c.turning.remove(&id);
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
    c.disputed.remove(&container.to_string());
    save(store, CONTAINERS, Some(&c))
}

/// Whether the server gave another key for `container` than the one held here.
pub(crate) fn is_disputed(store: &Store, container: &Uuid) -> Result<bool, ApiError> {
    Ok(containers(store)?.disputed.contains(&container.to_string()))
}

/// This device signed in as someone else, or to another server: what it had there says nothing of
/// what's here.
pub(crate) fn forget_proof_keys(store: &mut Store) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    if !c.proof_keys.is_empty() || !c.turned_off.is_empty() {
        c.proof_keys.clear();
        c.turned_off.clear();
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
    let seeds = account_document_seeds(&held, ws, doc);
    let mut c = containers(store)?;
    if let Some(key) = seeds.first() {
        c.keys
            .entry(doc.to_string())
            .or_default()
            .entry(1)
            .or_insert(*key);
    }
    save(store, CONTAINERS, Some(&c))?;
    create_keys(store, doc)
}

/// What this device can compare a container's key with.
enum Known {
    /// The newest key it holds, and its epoch.
    Key(u32, [u8; 32]),
    /// What checks a proof made with it, kept when the keys were dropped.
    ProofKey(u32, [u8; 32]),
    /// The first key of this account's own document, made from the account's seeds.
    Derived(Vec<[u8; 32]>),
    /// Nothing: the first key the server gives is the one (docs/security/e2ee.md §8).
    Nothing,
}

impl Known {
    fn is(&self, container: &Uuid, key: &[u8; 32]) -> bool {
        match self {
            Self::Key(_, k) => k == key,
            Self::ProofKey(epoch, k) => {
                proof::proof_key(&SymKey::from_bytes(*key), container.as_bytes(), *epoch).as_bytes()
                    == k
            }
            Self::Derived(keys) => keys.contains(key),
            Self::Nothing => true,
        }
    }
}

/// Takes a container's keys the server sent: `wraps` opened with the account's keys, and each
/// epoch's `chains`, which seal the epoch before.
///
/// Anyone can wrap a key to an account, the server too, so a wrap alone proves nothing. A chain
/// does: only someone who had the older key could seal it under the newer one. So a newer key is
/// taken only if its chain leads to the newest key this device has. Then so are those between, and
/// one never replaces another. The same key under other numbers is a container that started again on
/// a server that had lost it ([`start_epochs_again`]). Any other key is refused, and nothing is sealed under
/// the container until that's settled, unless `replaced`: encryption was turned off, on the word of
/// someone with the key held here, and on again since.
fn take_container(
    c: &mut Containers,
    container: &Uuid,
    wraps: &BTreeMap<u32, [u8; 32]>,
    chains: &HashMap<u32, &[u8]>,
    known: &Known,
    replaced: bool,
) {
    let id = container.to_string();
    let Some((top, key)) = wraps.last_key_value().map(|(e, k)| (*e, *k)) else {
        return;
    };
    // What the newest wrap's chain opens to, down to the first epoch if it can.
    let mut chain = BTreeMap::from([(top, key)]);
    let (mut epoch, mut at) = (top, key);
    while epoch > 1
        && let Some(sealed) = chains.get(&epoch)
        && let Ok(previous) = drusite_e2ee::wrap::chain_open(
            &SymKey::from_bytes(at),
            container.as_bytes(),
            epoch,
            sealed,
        )
    {
        epoch -= 1;
        at = *previous.as_bytes();
        chain.insert(epoch, at);
    }
    let held = c.keys.get(&id).filter(|k| !k.is_empty());
    let same = match known {
        // Numbered as here: only what's missing is added.
        Known::Key(newest, k) if chain.get(newest) == Some(k) => true,
        // The server is behind this device (restored from a backup): nothing new.
        Known::Key(newest, _)
            if top < *newest && held.is_some_and(|h| h.get(&top) == Some(&key)) =>
        {
            c.disputed.remove(&id);
            return;
        }
        _ => false,
    };
    if !same && !replaced && !chain.values().any(|k| known.is(container, k)) {
        c.disputed.insert(id);
        return;
    }
    let mut keys = if same {
        c.keys.remove(&id).unwrap_or_default()
    } else {
        HashMap::new()
    };
    for (e, k) in chain {
        keys.entry(e).or_insert(k);
    }
    // An older epoch the chain didn't reach: only for reading, never for sealing.
    for (e, k) in wraps {
        keys.entry(*e).or_insert(*k);
    }
    c.keys.insert(id.clone(), keys);
    c.provisional.remove(&id);
    c.proof_keys.remove(&id);
    c.disputed.remove(&id);
}

/// The key this account's own document `doc` in `ws` starts with, for each version of the
/// account's keys held: from its container seed, which the server doesn't have.
fn account_document_seeds(held: &Held, ws: &Uuid, doc: &Uuid) -> Vec<[u8; 32]> {
    let mut context = ws.as_bytes().to_vec();
    context.extend_from_slice(doc.as_bytes());
    std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .map(|s| *blake3::keyed_hash(&s.container, &context).as_bytes())
        .collect()
}

/// Whether this device may lack earlier versions of its account's keys.
fn lacks_earlier(held: &Held) -> bool {
    let first = held
        .earlier
        .iter()
        .map(|s| s.version)
        .min()
        .unwrap_or(held.current.version);
    first > 1
}

/// Takes container keys of workspace `ws` the server sent (wrapped to this account's keys) and the
/// certificates of devices that sealed entries, checking each. A key that doesn't open, or that
/// nothing ties to the one held here ([`take_container`]), is left out; a
/// certificate that doesn't check out yet is kept to check again ([`recheck_certificates`]).
/// Entries that need either are held back until they do. `proofs` are those the server showed that
/// encryption was turned off. Answers whether this device learned a
/// key or a device it didn't have, so held-back entries may open now.
pub(crate) fn accept(
    store: &mut Store,
    ws: &Uuid,
    proofs: &[Vec<u8>],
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
    let had_keys = c.keys.clone();
    for a in accounts {
        pin(&mut c, &held, a);
    }
    let versions: Vec<&Seeds> = std::iter::once(&held.current)
        .chain(held.earlier.iter())
        .collect();
    let mut wraps: BTreeMap<Uuid, BTreeMap<u32, [u8; 32]>> = BTreeMap::new();
    let mut chains: HashMap<Uuid, HashMap<u32, &[u8]>> = HashMap::new();
    for k in keys {
        let Ok(container) = Uuid::from_slice(&k.container) else {
            continue;
        };
        if !k.chain.is_empty() && k.epoch > 1 {
            chains
                .entry(container)
                .or_default()
                .insert(k.epoch, &k.chain);
        }
        // This person's wraps.
        let Some(seeds) = versions
            .iter()
            .find(|s| s.version == k.account_version)
            .filter(|_| !k.wrapped.is_empty())
        else {
            continue;
        };
        let context = drusite_e2ee::wrap::container_context(
            container.as_bytes(),
            k.epoch,
            &held.user,
            k.account_version,
        );
        if let Ok(key) = unwrap_key(
            &seeds.keys().encryption,
            WrapPurpose::ContainerToMember,
            &context,
            &k.wrapped,
        ) {
            wraps
                .entry(container)
                .or_default()
                .insert(k.epoch, *key.as_bytes());
        }
    }
    let mine = Uuid::from_bytes(held.user);
    let own = drusite_model::ask::account_document(*ws, mine);
    // Other workspaces' keys, and those of this account's own documents there, don't come here.
    let elsewhere: BTreeSet<Uuid> = store
        .workspaces()?
        .iter()
        .map(|w| *w.as_uuid())
        .chain(c.encrypted.iter().filter_map(|w| Uuid::parse_str(w).ok()))
        .filter(|w| w != ws)
        .flat_map(|w| [w, drusite_model::ask::account_document(w, mine)])
        .collect();
    let given_up: BTreeSet<String> = proofs
        .iter()
        .filter_map(|p| c.check_proof(p))
        .map(|(container, _)| container)
        .chain(c.turned_off.keys().cloned())
        .collect();
    for (container, wraps) in &wraps {
        if elsewhere.contains(container) {
            continue;
        }
        let id = container.to_string();
        let known = if let Some((e, k)) = c.newest(&id).filter(|_| !c.provisional.contains(&id)) {
            Known::Key(e, k)
        } else if let Some((e, k)) = c.proof_keys.get(&id) {
            Known::ProofKey(*e, *k)
        } else if *container == own && !lacks_earlier(&held) {
            Known::Derived(account_document_seeds(&held, ws, &own))
        } else {
            Known::Nothing
        };
        let none = HashMap::new();
        let chains = chains.get(container).unwrap_or(&none);
        take_container(&mut c, container, wraps, chains, &known, false);
        if c.disputed.contains(&id) && *container == own {
            // Made here before this device had the account's earlier keys, or the server's copy: the
            // real one is made from one of the account's seeds.
            let derived = Known::Derived(account_document_seeds(&held, ws, &own));
            take_container(&mut c, container, wraps, chains, &derived, false);
        }
        if container != ws && *container != own {
            c.trees.entry(id.clone()).or_insert_with(|| ws.to_string());
        }
        if c.disputed.contains(&id) && given_up.contains(&id) {
            // Turned off and on again while this device was away, or since: a new key, and the
            // documents are sealed under it one by one.
            take_container(&mut c, container, wraps, chains, &known, true);
            if let Some(made) = c.turned_off.remove(&id) {
                c.spent.insert(made);
                c.turning.entry(ws.to_string()).or_default();
            }
        }
    }
    let mut learned = c.keys != had_keys;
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

    /// The key `container` is sealed under now: none while the server says it's another one
    /// ([`take_container`]).
    fn current(&self, container: &Uuid) -> Option<(u32, SymKey)> {
        let id = container.to_string();
        if self.containers.disputed.contains(&id) {
            return None;
        }
        self.containers
            .newest(&id)
            .map(|(e, k)| (e, SymKey::from_bytes(k)))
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

/// The signing keys signed steps lead from to `a`'s current key, by version, that one included, and
/// the first of them. An unsigned step (a reset) ends it, as it does on the person's own devices.
fn led_to(a: &drusite_proto::AccountKeys, user: &[u8; 16]) -> Option<BTreeMap<u32, [u8; 32]>> {
    let current = <[u8; 32]>::try_from(a.signing_public.as_slice()).ok()?;
    let mut keys = BTreeMap::from([(a.version, current)]);
    let mut at = a.version;
    while at > 1 {
        let i = usize::try_from(at - 2).ok()?;
        let (Some(before), Some(step)) = (
            a.signing_history
                .get(i)
                .and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok()),
            a.steps.get(i),
        ) else {
            break;
        };
        match KeyChange::verify(step, &SigningPublic(before), user, at - 1) {
            Ok(change)
                if Some(&change.new.signing.0) == keys.get(&at)
                    && (at < a.version
                        || change.new.encryption.as_bytes() == a.encryption_public) =>
            {
                at -= 1;
                keys.insert(at, before);
            }
            _ => break,
        }
    }
    Some(keys)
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
    let Some(led) = led_to(a, &user) else {
        return;
    };
    let since = led.keys().next().copied();
    let id = Uuid::from_bytes(user).to_string();
    match c.people.get_mut(&id) {
        None => {
            // First use: trust what's offered, and every earlier version's signing key with it. The
            // safety code covers all but those from before a reset.
            let mut p = Pinned {
                version: a.version,
                encryption: a.encryption_public.clone(),
                since,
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
                p.offered_signing = led;
            } else if p.since.is_none() && led.iter().all(|(v, k)| p.signing.get(v) == Some(k)) {
                // Pinned before 0.14, which didn't note where their signed steps start.
                p.since = since;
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
                // Signed by the keys whose code was compared: theirs counts as compared too.
                let verified = p.is_verified(&user);
                for (v, k, e) in learned {
                    p.signing.insert(v, k);
                    p.version = v;
                    p.encryption = e;
                }
                if p.since.is_none() && led.iter().all(|(v, k)| p.signing.get(v) == Some(k)) {
                    p.since = since;
                }
                if verified {
                    p.verified_code = p.code(&user);
                }
            } else {
                p.changed = true;
                p.offered = Some((a.version, signing, a.encryption_public.clone()));
                p.offered_signing = led;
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
/// until it can trust everyone. `trees` are the restricted trees of the workspace `ws` as this device
/// knows them: a key of anything else is given to nobody, and the key of this account's own
/// document only to the account itself.
pub(crate) fn key_work(
    store: &mut Store,
    ws: &Uuid,
    trees: &[Uuid],
    work: &drusite_proto::KeyWork,
) -> Result<Vec<drusite_proto::client_message::Body>, ApiError> {
    use drusite_proto::client_message::Body;
    let Some(held) = load::<Held>(store, HELD)? else {
        return Ok(Vec::new());
    };
    let Ok(container) = Uuid::from_slice(&work.container) else {
        return Ok(Vec::new());
    };
    let mine = |a: &drusite_proto::AccountKeys| a.user == held.user;
    let own = drusite_model::ask::account_document(*ws, Uuid::from_bytes(held.user));
    let mut c = containers(store)?;
    let allowed = work.workspace == ws.as_bytes()
        && if container == own {
            work.waiting.iter().chain(&work.keep).all(mine) && work.tokens.is_empty()
        } else {
            container == *ws
                || trees.contains(&container)
                || c.trees.get(&container.to_string()) == Some(&ws.to_string())
        };
    if !allowed {
        return Ok(Vec::new());
    }
    for a in work.waiting.iter().chain(work.keep.iter()) {
        pin(&mut c, &held, a);
    }
    save(store, CONTAINERS, Some(&c))?;
    // The current key only: an older one isn't given again, and one the server disputes isn't given.
    let Some(current) = c
        .newest(&container.to_string())
        .filter(|(e, _)| *e == work.epoch && !c.disputed.contains(&container.to_string()))
        .map(|(_, k)| k)
    else {
        return Ok(Vec::new());
    };
    // An agent token reads what everyone in the workspace can, never a private or shared tree.
    let tokens: &[drusite_proto::DeviceCertificate] =
        if container == *ws { &work.tokens } else { &[] };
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
        let token_keys = token_wraps(&c, &held, &container, next, &key, tokens);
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
        let token_keys = token_wraps(&c, &held, &container, work.epoch, &current, tokens);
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

/// `key` (of workspace `container` at `epoch`) wrapped to each agent token in `tokens` whose
/// certificate checks out and that was made for it.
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
            let (device, public) = token_key(c, held, container, cert)?;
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
            Some(crate::api::KeyedPerson {
                user: id.clone(),
                safety_code: if p.changed {
                    p.offered_code(&user)?
                } else {
                    p.code(&user)?
                },
                changed: p.changed,
                verified: p.is_verified(&user),
            })
        })
        .collect();
    out.sort_by(|a, b| a.user.cmp(&b.user));
    Ok(out)
}

/// Accepts someone's changed keys (after their new safety code was checked), and marks their
/// code verified or not. `code` is the one the person was shown: keys that came since aren't
/// what they compared, so nothing is taken then.
pub(crate) fn trust(
    store: &mut Store,
    user: &str,
    verified: bool,
    code: &str,
) -> Result<(), ApiError> {
    let id = uuid_bytes(user)?;
    let mut c = containers(store)?;
    let p = c
        .people
        .get_mut(user)
        .ok_or_else(|| invalid("this device doesn't know that person's keys"))?;
    let now = if p.changed {
        p.offered_code(&id)
    } else {
        p.code(&id)
    };
    if now.as_deref() != Some(code) {
        return Err(invalid(
            "Their safety code changed while you were looking at it. Compare the new one.",
        ));
    }
    if p.changed {
        let (version, signing, encryption) = p
            .offered
            .take()
            .ok_or_else(|| invalid("nothing to accept"))?;
        let led = std::mem::take(&mut p.offered_signing);
        p.since = led.keys().next().copied();
        p.version = version;
        p.signing.extend(led);
        p.signing.insert(version, signing);
        p.encryption = encryption;
        p.changed = false;
    }
    p.verified_code = if verified { p.code(&id) } else { None };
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

/// The newest key of `container` held, and its epoch.
#[cfg(test)]
pub(crate) fn newest_key(store: &Store, container: &Uuid) -> Option<(u32, SymKey)> {
    containers(store)
        .ok()?
        .newest(&container.to_string())
        .map(|(e, k)| (e, SymKey::from_bytes(k)))
}

/// `user` as an app before 0.14 marked them verified.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) fn verified_before_0_14(store: &mut Store, user: &str) {
    let mut c = containers(store).unwrap();
    let p = c.people.get_mut(user).unwrap();
    p.verified = true;
    p.since = None;
    save(store, CONTAINERS, Some(&c)).unwrap();
}

/// The store as an app before 0.14 left it once the server had said `ws` was being decrypted.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) fn as_before_0_14(store: &mut Store, ws: &Uuid, doc: &Uuid) {
    let mut c = containers(store).unwrap();
    c.facts = 0;
    c.converting.insert(ws.to_string(), "decrypting".into());
    c.standard.insert(ws.to_string());
    c.standard.insert(doc.to_string());
    save(store, CONTAINERS, Some(&c)).unwrap();
}

/// The account's signing key, for tests that sign as the person's other devices do.
#[cfg(test)]
pub(crate) fn account_signing(store: &Store) -> SigningKeyPair {
    let held = load::<Held>(store, HELD).ok().flatten();
    held.map(|h| h.current.keys().signing)
        .unwrap_or_else(|| SigningKeyPair::from_seed(&[0; 32]))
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
            recovery: None,
            incomplete: false,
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
            recovery: None,
            incomplete: false,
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
