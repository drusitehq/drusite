// SPDX-License-Identifier: AGPL-3.0-or-later

//! Keys on Windows and Linux: 32-byte secrets kept by the system for the signed-in user, as the
//! Keychain keeps them on Apple platforms ([`drusite_core::key::keychain`]).
//!
//! - **Windows**: the Credential Manager, as generic credentials that stay on this computer
//!   (`CRED_PERSIST_LOCAL_MACHINE`, so they don't roam with a domain profile). Windows encrypts
//!   them with DPAPI under the user's logon secret.
//! - **Linux**: the desktop's keyring through the freedesktop Secret Service (GNOME Keyring,
//!   KWallet, KeePassXC…), in its default collection, which the keyring unlocks at login.
//!
//! Each secret is saved as 64 hex digits, like the Keychain's, under a service and an account.
//! Losing it means losing what it opens, so it is made once and never replaced: when the keyring
//! can't be read, opening fails rather than making a new key.

use std::collections::HashMap;
use std::sync::Arc;

use drusite_core::StoreKey;
use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use zeroize::Zeroizing;

use crate::{Error, Result};

/// The 32 random bytes kept under `service` and `account`, made and saved on first use.
pub(crate) fn secret(service: &str, account: &str, label: &str) -> Result<Zeroizing<[u8; 32]>> {
    let store = store()?;
    let entry = entry(&store, service, account, label)?;
    match entry.get_password() {
        Ok(hex) => {
            let hex = Zeroizing::new(hex);
            let key = StoreKey::from_hex(&hex).map_err(|_| {
                Error::Platform(format!(
                    "the {where_} holds something that isn't a Drusite key under \
                     {service}/{account}; it was left as it is",
                    where_ = WHERE
                ))
            })?;
            Ok(key.to_bytes())
        }
        Err(KeyringError::NoEntry) => {
            let key = StoreKey::generate()?;
            entry
                .set_password(&key.to_hex())
                .map_err(|e| failure("can't save a key in", e))?;
            Ok(key.to_bytes())
        }
        Err(e) => Err(failure("can't read a key from", e)),
    }
}

/// Removes a secret, if there is one. Whatever it opened can't be read again.
#[cfg(test)]
pub(crate) fn delete(service: &str, account: &str) -> Result<()> {
    let store = store()?;
    match entry(&store, service, account, "")?.delete_credential() {
        Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
        Err(e) => Err(failure("can't delete a key from", e)),
    }
}

#[cfg(target_os = "windows")]
const WHERE: &str = "Windows Credential Manager";
#[cfg(target_os = "linux")]
const WHERE: &str = "keyring";

#[cfg(target_os = "windows")]
fn store() -> Result<Arc<CredentialStore>> {
    windows_native_keyring_store::Store::new()
        .map(|s| s as Arc<CredentialStore>)
        .map_err(|e| failure("can't open", e))
}

#[cfg(target_os = "linux")]
fn store() -> Result<Arc<CredentialStore>> {
    zbus_secret_service_keyring_store::Store::new()
        .map(|s| s as Arc<CredentialStore>)
        .map_err(|e| Error::Platform(no_keyring(&e.to_string())))
}

#[cfg(target_os = "windows")]
fn entry(
    store: &Arc<CredentialStore>,
    service: &str,
    account: &str,
    _label: &str,
) -> Result<Entry> {
    // On this computer only: a domain's roaming profile doesn't carry it to others.
    let modifiers = HashMap::from([("persistence", "Local")]);
    store
        .build(service, account, Some(&modifiers))
        .map_err(|e| failure("can't use", e))
}

#[cfg(target_os = "linux")]
fn entry(store: &Arc<CredentialStore>, service: &str, account: &str, label: &str) -> Result<Entry> {
    // What the keyring's own app (Seahorse, KWalletManager) lists the item as.
    let modifiers = if label.is_empty() {
        HashMap::new()
    } else {
        HashMap::from([("label", label)])
    };
    store
        .build(service, account, Some(&modifiers))
        .map_err(|e| failure("can't use", e))
}

fn failure(what: &str, e: KeyringError) -> Error {
    #[cfg(target_os = "linux")]
    if let KeyringError::NoStorageAccess(_) = e {
        return Error::Platform(format!(
            "Drusite {what} your keyring: it is locked, or unlocking it was cancelled ({e}). \
             Unlock it (your desktop asks for your login password), then open Drusite again."
        ));
    }
    #[cfg(target_os = "linux")]
    if let KeyringError::PlatformFailure(_) = e {
        return Error::Platform(no_keyring(&e.to_string()));
    }
    Error::Platform(format!("Drusite {what} the {WHERE}: {e}"))
}

/// What to do when no Secret Service answers: the usual case on a bare window manager, a
/// server or a container.
#[cfg(target_os = "linux")]
fn no_keyring(detail: &str) -> String {
    format!(
        "Drusite keeps the key to your notes in your desktop's keyring, and no keyring answered \
         ({detail}). Install and start one that offers the Secret Service: GNOME Keyring \
         (gnome-keyring), KWallet (kwalletd6 with its Secret Service on) or KeePassXC (with \
         Secret Service integration on). Without a desktop session, start one with \
         `dbus-run-session` and run `gnome-keyring-daemon --unlock --components=secrets` in it. \
         Then open Drusite again."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes to the real Credential Manager or keyring, so it only runs when asked:
    /// `DRUSITE_TEST_KEYCHAIN=1 cargo test -p tauri-plugin-drusite keys`.
    #[test]
    fn makes_a_key_once_then_returns_the_same_key() {
        if std::env::var_os("DRUSITE_TEST_KEYCHAIN").is_none() {
            return;
        }
        let service = "app.drusite.test";
        let account = format!("test-{}", std::process::id());
        let first = secret(service, &account, "Drusite test key").unwrap();
        let second = secret(service, &account, "Drusite test key").unwrap();
        assert_eq!(first.as_ref(), second.as_ref());
        assert_ne!(first.as_ref(), &[0u8; 32]);
        delete(service, &account).unwrap();
        let third = secret(service, &account, "Drusite test key").unwrap();
        assert_ne!(first.as_ref(), third.as_ref());
        delete(service, &account).unwrap();
    }

    /// With no Secret Service to reach, the error says what to install and how to start it.
    /// Run in CI with the session bus pointed nowhere: `DRUSITE_TEST_NO_KEYRING=1`.
    #[cfg(target_os = "linux")]
    #[test]
    fn says_what_to_do_without_a_keyring() {
        if std::env::var_os("DRUSITE_TEST_NO_KEYRING").is_none() {
            return;
        }
        let err = secret("app.drusite.test", "none", "Drusite test key").unwrap_err();
        let message = err.to_string();
        assert!(message.contains("no keyring answered"), "{message}");
        assert!(message.contains("gnome-keyring"), "{message}");
    }
}
