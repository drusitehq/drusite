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

/// What an agent device keeps (docs/phase11.md §6.4): its own key pairs, and the account's
/// signing keys it trusts (to check certificates), but never the root key or the account's
/// private keys. Its container keys come wrapped to its own encryption key.
#[derive(Clone, Serialize, Deserialize)]
struct AgentHeld {
    user: [u8; 16],
    device: [u8; 16],
    device_signing: [u8; 32],
    device_encryption: [u8; 32],
    /// The account key version its certificate is for.
    version: u32,
    /// The account's signing key at each version it has seen.
    account_signing: HashMap<u32, [u8; 32]>,
}

impl Drop for AgentHeld {
    fn drop(&mut self) {
        self.device_signing.zeroize();
        self.device_encryption.zeroize();
    }
}

const AGENT: &str = "agent";

/// This agent device's identity as JSON, for its other stores (one per workspace): its own keys
/// and the account's signing keys it trusts. None on any other device.
pub(crate) fn agent_identity(
    store: &Store,
) -> Result<Option<zeroize::Zeroizing<String>>, ApiError> {
    let Some(agent) = load::<AgentHeld>(store, AGENT)? else {
        return Ok(None);
    };
    let json = serde_json::to_string(&agent).map_err(|e| invalid(&e.to_string()))?;
    Ok(Some(zeroize::Zeroizing::new(json)))
}

/// Takes this agent device's identity from another of its stores.
pub(crate) fn adopt_agent_identity(store: &mut Store, json: &str) -> Result<(), ApiError> {
    if load::<Held>(store, HELD)?.is_some() {
        return Err(invalid("this store holds an account's keys"));
    }
    let agent: AgentHeld =
        serde_json::from_str(json).map_err(|e| invalid(&format!("not an agent identity: {e}")))?;
    save(store, AGENT, Some(&agent))
}

/// Whether this device is an agent device (it holds an agent's keys).
pub(crate) fn is_agent(store: &Store) -> Result<bool, ApiError> {
    Ok(load::<AgentHeld>(store, AGENT)?.is_some())
}

/// The context of a container key wrapped to an agent device: which container and epoch, to
/// which device.
fn agent_context(container: &Uuid, epoch: u32, device: &[u8; 16]) -> Vec<u8> {
    drusite_e2ee::wrap::container_context(container.as_bytes(), epoch, device, 0)
}

/// An agent device follows its account's key versions: each step signed by the one before.
fn agent_sync(
    store: &mut Store,
    mut held: AgentHeld,
    account: &ServerAccount,
    this_device: [u8; 16],
) -> Result<E2eeStatus, ApiError> {
    let signing = account.signing()?;
    if account.version > held.version {
        let mut trusted = held
            .account_signing
            .get(&held.version)
            .map(|k| SigningPublic(*k))
            .ok_or_else(|| invalid("this agent device lost its account's keys"))?;
        let mut from = held.version;
        for step in account
            .key_changes
            .iter()
            .filter(|k| k.version > held.version)
        {
            let Some(kc) = &step.key_change else {
                return Ok(E2eeStatus::Mismatch);
            };
            let change =
                KeyChange::verify(&unb64(kc)?, &trusted, &held.user, from).map_err(crypto)?;
            trusted = change.new.signing;
            from = change.new.version;
            held.account_signing.insert(from, trusted.0);
        }
        if from != account.version || trusted != signing {
            return Ok(E2eeStatus::Mismatch);
        }
    } else if held.account_signing.get(&account.version) != Some(&signing.0) {
        return Ok(E2eeStatus::Mismatch);
    }
    let Some(wrap) = &account.device else {
        return Ok(E2eeStatus::Removed);
    };
    let cert = DeviceCertificate::verify(&unb64(&wrap.certificate)?, &signing).map_err(crypto)?;
    if !cert.agent
        || cert.device != this_device
        || cert.user != held.user
        || cert.signing != SigningKeyPair::from_seed(&held.device_signing).public()
    {
        return Ok(E2eeStatus::Removed);
    }
    held.version = account.version;
    save(store, AGENT, Some(&held))?;
    Ok(E2eeStatus::Ready {
        version: account.version,
    })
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

/// Brings this device up to date with the server's record of the account's keys: adopts a newer
/// version this device was given, finishes an approval, or says why it can't.
pub(crate) fn sync(store: &mut Store, server_json: &str) -> Result<E2eeStatus, ApiError> {
    let server = parse_keys(server_json)?;
    if let Some(agent) = load::<AgentHeld>(store, AGENT)? {
        let Some(account) = &server.keys else {
            return Ok(E2eeStatus::Removed);
        };
        let this_device = uuid_bytes(&server.this_device)?;
        return agent_sync(store, agent, account, this_device);
    }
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
    // Approved as an agent device: it keeps its own keys and the account's signing key, and
    // gets only the container keys it was given.
    if cert.agent && held.is_none() {
        let agent = AgentHeld {
            user,
            device: this_device,
            device_signing: dev_sign_seed,
            device_encryption: dev_enc_seed,
            version: account.version,
            account_signing: HashMap::from([(account.version, signing.0)]),
        };
        save(store, AGENT, Some(&agent))?;
        save::<Waiting>(store, WAITING, None)?;
        return Ok(E2eeStatus::Ready {
            version: account.version,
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
    /// From an agent device: what it may read.
    #[serde(default)]
    agent: Option<AgentScope>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentScope {
    workspaces: Vec<String>,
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
    if parse_approval(approval_json)?.agent.is_some() {
        return approve_agent(store, answers, approval_json);
    }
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

/// Approves an agent device (§6.4), once the codes matched: its certificate says it's an agent
/// device, and it gets the current key of each workspace it may read, wrapped to its own key. It
/// never gets the root key. The trees it may hold come after, through key work.
fn approve_agent(
    store: &Store,
    answers: &mut Answers,
    approval_json: &str,
) -> Result<Value, ApiError> {
    approver_code(store, answers, approval_json)?;
    let held =
        load::<Held>(store, HELD)?.ok_or_else(|| invalid("this device doesn't hold your keys"))?;
    let a = parse_approval(approval_json)?;
    let scope = a
        .agent
        .as_ref()
        .ok_or_else(|| invalid("that isn't an agent device"))?;
    let (sign, enc) = new_side(&a)?;
    let device = uuid_bytes(&a.device)?;
    let cert = DeviceCertificate {
        user: held.user,
        account_version: held.current.version,
        device,
        signing: sign,
        encryption: enc.clone(),
        created_ms: now_ms(),
        agent: true,
    }
    .issue(&held.current.keys().signing)
    .map_err(crypto)?;
    let c = containers(store)?;
    let mut keys = Vec::new();
    for ws in &scope.workspaces {
        let Ok(container) = Uuid::parse_str(ws) else {
            continue;
        };
        let Some((epoch, key)) = c
            .keys
            .get(&container.to_string())
            .and_then(|e| e.iter().max_by_key(|(e, _)| **e))
        else {
            continue;
        };
        let wrapped = wrap_key(
            &enc,
            WrapPurpose::ContainerToAgentDevice,
            &agent_context(&container, *epoch, &device),
            &SymKey::from_bytes(*key),
            &mut OsRandom,
        )
        .map_err(crypto)?;
        keys.push(json!({ "container": container, "epoch": epoch, "wrapped": b64(&wrapped) }));
    }
    if keys.is_empty() {
        return Err(invalid(
            "this device doesn't hold the keys of the workspaces that agent device may read",
        ));
    }
    if let Some(mut n) = answers.0.remove(&a.id) {
        n.zeroize();
    }
    Ok(json!({ "certificate": b64(&cert), "agentKeys": keys }))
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
    let mut body = json!({ "id": id, "tokenHash": b64(hash.as_bytes()) });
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
        // An agent device keeps its agent certificate and never gets the root key (§6.4).
        let wrapped = if old.agent {
            Vec::new()
        } else {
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
    Ok(load::<Held>(store, HELD)?.is_some() || is_agent(store)?)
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
/// of devices that sealed entries, checking each. A key or certificate that doesn't check out
/// is left out; the entries that need it are then quarantined.
pub(crate) fn accept(
    store: &mut Store,
    keys: &[drusite_proto::ContainerKey],
    certificates: &[drusite_proto::DeviceCertificate],
    accounts: &[drusite_proto::AccountKeys],
) -> Result<(), ApiError> {
    if keys.is_empty() && certificates.is_empty() && accounts.is_empty() {
        return Ok(());
    }
    if let Some(agent) = load::<AgentHeld>(store, AGENT)? {
        return accept_agent(store, &agent, keys, certificates);
    }
    let Some(held) = load::<Held>(store, HELD)? else {
        return Ok(());
    };
    let mut c = containers(store)?;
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
    for cert in certificates {
        let (Ok(device), Ok(user)) = (
            Uuid::from_slice(&cert.device),
            <[u8; 16]>::try_from(cert.user.as_slice()),
        ) else {
            continue;
        };
        // This account's own devices are checked against its own keys; other people's against
        // their account keys as this device trusts them (§3.6).
        let signer = if user == held.user {
            versions
                .iter()
                .find(|s| s.version == cert.account_version)
                .map(|s| s.keys().signing.public())
        } else {
            c.people
                .get(&Uuid::from_bytes(user).to_string())
                .filter(|p| !p.changed)
                .and_then(|p| p.signing.get(&cert.account_version))
                .map(|k| SigningPublic(*k))
        };
        let Some(signer) = signer else {
            continue;
        };
        if let Ok(checked) = DeviceCertificate::verify(&cert.certificate, &signer)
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

/// [`accept`], for an agent device: its own wraps, the epochs' chains, and certificates of its
/// own account's devices (other people's devices it takes as the server lists them only once
/// their account is checked by one of its person's devices: until then, entries wait).
fn accept_agent(
    store: &mut Store,
    agent: &AgentHeld,
    keys: &[drusite_proto::ContainerKey],
    certificates: &[drusite_proto::DeviceCertificate],
) -> Result<(), ApiError> {
    let mut c = containers(store)?;
    let enc = EncryptionKeyPair::from_seed(&agent.device_encryption);
    for k in keys
        .iter()
        .filter(|k| !k.wrapped.is_empty() && k.user == agent.device)
    {
        let Ok(container) = Uuid::from_slice(&k.container) else {
            continue;
        };
        let Ok(key) = unwrap_key(
            &enc,
            WrapPurpose::ContainerToAgentDevice,
            &agent_context(&container, k.epoch, &agent.device),
            &k.wrapped,
        ) else {
            continue;
        };
        c.keys
            .entry(container.to_string())
            .or_default()
            .insert(k.epoch, *key.as_bytes());
    }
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
    for cert in certificates {
        let (Ok(device), Ok(user)) = (
            Uuid::from_slice(&cert.device),
            <[u8; 16]>::try_from(cert.user.as_slice()),
        ) else {
            continue;
        };
        let signer = if user == agent.user {
            agent
                .account_signing
                .get(&cert.account_version)
                .map(|k| SigningPublic(*k))
        } else {
            c.people
                .get(&Uuid::from_bytes(user).to_string())
                .filter(|p| !p.changed)
                .and_then(|p| p.signing.get(&cert.account_version))
                .map(|k| SigningPublic(*k))
        };
        let Some(signer) = signer else { continue };
        if let Ok(checked) = DeviceCertificate::verify(&cert.certificate, &signer)
            && checked.device == *device.as_bytes()
            && checked.user == user
        {
            c.devices
                .insert(device.to_string(), (user, checked.signing.0));
        }
    }
    save(store, CONTAINERS, Some(&c))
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
        } else if let Some(agent) = load::<AgentHeld>(store, AGENT)? {
            (agent.device, agent.device_signing)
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
        entry
            .verify(&SigningPublic(*signing))
            .map_err(|_| OpenError::Bad("its signature doesn't verify".to_owned()))?;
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
        // This person's agent devices (§6.4): each certificate checked against the account's own
        // signing key before its key is trusted with anything.
        let agent_keys: Vec<_> = work
            .agents
            .iter()
            .filter_map(|cert| {
                if cert.user != held.user {
                    return None;
                }
                let signer = std::iter::once(&held.current)
                    .chain(held.earlier.iter())
                    .find(|s| s.version == cert.account_version)?
                    .keys()
                    .signing
                    .public();
                let checked = DeviceCertificate::verify(&cert.certificate, &signer).ok()?;
                if !checked.agent || checked.device.as_slice() != cert.device.as_slice() {
                    return None;
                }
                let wrapped = wrap_key(
                    &checked.encryption,
                    WrapPurpose::ContainerToAgentDevice,
                    &agent_context(&container, work.epoch, &checked.device),
                    &current,
                    &mut OsRandom,
                )
                .ok()?;
                Some(drusite_proto::ContainerKey {
                    container: container.as_bytes().to_vec(),
                    epoch: work.epoch,
                    account_version: 0,
                    wrapped,
                    chain: Vec::new(),
                    user: cert.device.clone(),
                })
            })
            .collect();
        let token_keys = token_wraps(&c, &held, &container, work.epoch, &current, &work.tokens);
        if !wraps.is_empty() || !agent_keys.is_empty() || !token_keys.is_empty() {
            out.push(Body::ShareKeys(drusite_proto::ShareKeys {
                workspace: work.workspace.clone(),
                keys: wraps,
                agent_keys,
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
