// SPDX-License-Identifier: AGPL-3.0-or-later

//! Providers people add to their own account, kept on the server.
//!
//! Their API keys are sealed (XChaCha20-Poly1305) with a data key of the account's own, which
//! is stored only wrapped by the server's key source, as workspace keys are: a database dump
//! holds ciphertext. A sealed key is bound to its account, its provider's ID and its address, so
//! it can't be moved to another row, and changing the vendor or the address drops it. Keys are opened
//! only for the call that needs them, never logged, and never returned: apps see the last four
//! characters.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use drusite_ai::{Kind, Provider};
use drusite_model::{UserId, WorkspaceId};
use sqlx::PgConnection;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::catalog::ModelInfo;
use crate::config::Reach;
use crate::crypto::WorkspaceKey;
use crate::keys::{KeyError, KeySource};

/// A provider in someone's account, without its key.
#[derive(Debug, Clone)]
pub struct AccountProvider {
    pub id: Uuid,
    pub kind: Kind,
    pub name: String,
    pub base_url: Option<String>,
    pub key_hint: Option<String>,
    pub models: Vec<ModelInfo>,
}

type Row = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    serde_json::Value,
);

fn from_row((id, kind, name, base_url, key_hint, models): Row) -> Option<AccountProvider> {
    Some(AccountProvider {
        id,
        kind: serde_json::from_value(serde_json::Value::String(kind)).ok()?,
        name,
        base_url,
        key_hint,
        models: serde_json::from_value(models).unwrap_or_default(),
    })
}

pub fn kind_name(kind: Kind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn key_hint(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let chars: Vec<char> = key.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(4)..].iter().collect();
    Some(format!("…{tail}"))
}

/// The ID an account's data key is wrapped under. The key source binds a wrapped key to a
/// workspace ID; an account's is derived from the user's, in a space of its own, so it can never
/// be a workspace's.
pub(crate) fn key_owner(user: Uuid) -> WorkspaceId {
    let bytes = blake3::derive_key("drusite 2026 account data key owner", user.as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&bytes[..16]);
    WorkspaceId::from_uuid(Uuid::from_bytes(id))
}

/// What a sealed API key is bound to.
fn context(provider: Uuid, base_url: Option<&str>) -> Vec<u8> {
    let mut c = b"drusite ai provider key\0".to_vec();
    c.extend_from_slice(provider.as_bytes());
    c.extend_from_slice(base_url.unwrap_or("").as_bytes());
    c
}

/// Accounts' data keys, unwrapped on first use and kept in memory after that.
#[derive(Debug, Default)]
pub struct AccountKeys {
    cache: RwLock<HashMap<(Uuid, u32), Arc<WorkspaceKey>>>,
}

impl AccountKeys {
    /// Seals a secret of the account's (a calendar's sign-in) with its data key, bound to
    /// `context` (what it is and where it belongs).
    pub(crate) async fn seal_secret(
        &self,
        source: &KeySource,
        conn: &mut PgConnection,
        user: Uuid,
        context: &[u8],
        secret: &[u8],
    ) -> Result<Vec<u8>, AccountError> {
        let key = self.current(source, conn, user).await?;
        Ok(key.encrypt(context, secret)?)
    }

    /// Opens what [`Self::seal_secret`] sealed, for the same context.
    pub(crate) async fn open_secret(
        &self,
        source: &KeySource,
        conn: &mut PgConnection,
        user: Uuid,
        context: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, AccountError> {
        let version = crate::crypto::sealed_key_version(sealed)?;
        let key = self.version(source, conn, user, version).await?;
        Ok(Zeroizing::new(key.decrypt(context, sealed)?))
    }

    /// The account's newest data key, for a file of the account's own (an installed font) to
    /// be sealed with in the blob store.
    pub(crate) async fn data_key(
        &self,
        source: &KeySource,
        conn: &mut PgConnection,
        user: Uuid,
    ) -> Result<Arc<WorkspaceKey>, KeyError> {
        self.current(source, conn, user).await
    }

    /// One version of the account's data key, to open what [`Self::data_key`] sealed.
    pub(crate) async fn data_key_version(
        &self,
        source: &KeySource,
        conn: &mut PgConnection,
        user: Uuid,
        version: u32,
    ) -> Result<Arc<WorkspaceKey>, KeyError> {
        self.version(source, conn, user, version).await
    }

    fn cached(&self, user: Uuid, version: u32) -> Option<Arc<WorkspaceKey>> {
        self.cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(user, version))
            .cloned()
    }

    fn remember(&self, user: Uuid, key: WorkspaceKey) -> Arc<WorkspaceKey> {
        let key = Arc::new(key);
        self.cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((user, key.version()), Arc::clone(&key));
        key
    }

    /// The account's newest data key, made on first use.
    async fn current(
        &self,
        source: &KeySource,
        conn: &mut PgConnection,
        user: Uuid,
    ) -> Result<Arc<WorkspaceKey>, KeyError> {
        let latest: Option<(i32, Vec<u8>)> = sqlx::query_as(
            "SELECT version, wrapped FROM account_keys WHERE user_id = $1
             ORDER BY version DESC LIMIT 1",
        )
        .bind(user)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some((version, wrapped)) = latest {
            let version = u32::try_from(version).map_err(|_| crate::crypto::CryptoError::Format)?;
            return self.open(source, user, version, &wrapped).await;
        }
        let key = WorkspaceKey::generate(key_owner(user), 1)?;
        let (master_key_id, wrapped) = source.wrap(&key).await?;
        sqlx::query(
            "INSERT INTO account_keys (user_id, version, master_key_id, wrapped)
             VALUES ($1, 1, $2, $3)",
        )
        .bind(user)
        .bind(master_key_id)
        .bind(wrapped)
        .execute(&mut *conn)
        .await?;
        Ok(self.remember(user, key))
    }

    async fn version(
        &self,
        source: &KeySource,
        conn: &mut PgConnection,
        user: Uuid,
        version: u32,
    ) -> Result<Arc<WorkspaceKey>, KeyError> {
        // Read through the transaction even when cached, so row-level security decides.
        let wrapped: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT wrapped FROM account_keys WHERE user_id = $1 AND version = $2",
        )
        .bind(user)
        .bind(i32::try_from(version).map_err(|_| crate::crypto::CryptoError::Format)?)
        .fetch_optional(&mut *conn)
        .await?;
        let wrapped = wrapped.ok_or(KeyError::NoKey(key_owner(user)))?;
        self.open(source, user, version, &wrapped).await
    }

    async fn open(
        &self,
        source: &KeySource,
        user: Uuid,
        version: u32,
        wrapped: &[u8],
    ) -> Result<Arc<WorkspaceKey>, KeyError> {
        if let Some(key) = self.cached(user, version) {
            return Ok(key);
        }
        let key = source.unwrap(key_owner(user), version, wrapped).await?;
        Ok(self.remember(user, key))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Keys(#[from] KeyError),
    #[error(transparent)]
    Crypto(#[from] crate::crypto::CryptoError),
}

/// The providers in `user`'s account, oldest first.
pub async fn list(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<Vec<AccountProvider>, AccountError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, name, base_url, key_hint, models FROM ai_providers
         WHERE user_id = $1 ORDER BY created_at, id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().filter_map(from_row).collect())
}

pub async fn get(
    conn: &mut PgConnection,
    user: Uuid,
    id: Uuid,
) -> Result<Option<AccountProvider>, AccountError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, kind, name, base_url, key_hint, models FROM ai_providers
         WHERE user_id = $1 AND id = $2",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(from_row))
}

/// What's saved: `api_key` is `None` to keep the saved key (dropped anyway if the vendor or the
/// address changed), `Some("")` to remove it.
pub struct Save<'a> {
    pub id: Option<Uuid>,
    pub kind: Kind,
    pub name: &'a str,
    pub base_url: Option<&'a str>,
    pub api_key: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for Save<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Save")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("key", &self.api_key.as_ref().map(|_| "…"))
            .finish_non_exhaustive()
    }
}

/// A saved provider's kind, address, sealed key and key hint.
type Saved = (String, Option<String>, Option<Vec<u8>>, Option<String>);

/// Creates or changes a provider; returns its ID, and whether a saved key was dropped because
/// the vendor or the address changed.
pub async fn save(
    keys: &AccountKeys,
    source: &KeySource,
    conn: &mut PgConnection,
    user: Uuid,
    save: Save<'_>,
) -> Result<Option<(Uuid, bool)>, AccountError> {
    let existing: Option<Saved> = match save.id {
        Some(id) => {
            let row = sqlx::query_as(
                "SELECT kind, base_url, api_key, key_hint FROM ai_providers WHERE user_id = $1 AND id = $2",
            )
            .bind(user)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
            if row.is_none() {
                return Ok(None);
            }
            row
        }
        None => None,
    };
    let id = save.id.unwrap_or_else(Uuid::now_v7);
    let moved = existing.as_ref().is_some_and(|(kind, old, _, _)| {
        *kind != kind_name(save.kind) || old.as_deref() != save.base_url
    });
    let (sealed, hint, dropped) = match save.api_key {
        Some(k) if k.trim().is_empty() => (None, None, false),
        Some(k) => {
            let key = keys.current(source, conn, user).await?;
            let sealed = key.encrypt(&context(id, save.base_url), k.trim().as_bytes())?;
            (Some(sealed), key_hint(&k), false)
        }
        None => match existing {
            // A key goes only to the vendor and address it was saved with.
            Some((_, _, Some(_), _)) if moved => (None, None, true),
            Some((_, _, sealed, hint)) => (sealed, hint, false),
            None => (None, None, false),
        },
    };
    sqlx::query(
        "INSERT INTO ai_providers (id, user_id, kind, name, base_url, api_key, key_hint)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (id) DO UPDATE SET kind = $3, name = $4, base_url = $5, api_key = $6,
             key_hint = $7, updated_at = now()",
    )
    .bind(id)
    .bind(user)
    .bind(kind_name(save.kind))
    .bind(save.name)
    .bind(save.base_url)
    .bind(sealed)
    .bind(hint)
    .execute(&mut *conn)
    .await?;
    Ok(Some((id, dropped)))
}

pub async fn delete(conn: &mut PgConnection, user: Uuid, id: Uuid) -> Result<bool, AccountError> {
    let done = sqlx::query("DELETE FROM ai_providers WHERE user_id = $1 AND id = $2")
        .bind(user)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn set_models(
    conn: &mut PgConnection,
    user: Uuid,
    id: Uuid,
    models: &[ModelInfo],
) -> Result<bool, AccountError> {
    let done = sqlx::query(
        "UPDATE ai_providers SET models = $3, updated_at = now() WHERE user_id = $1 AND id = $2",
    )
    .bind(user)
    .bind(id)
    .bind(serde_json::to_value(models).unwrap_or_default())
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The provider, ready to call with `http`, with its key opened for as long as the `Provider`
/// lives. Its address is checked against `reach` again: it may have been saved while the server
/// allowed more, and an IP address in it never goes through the client's resolver.
pub async fn open(
    keys: &AccountKeys,
    source: &KeySource,
    (http, reach): (&reqwest::Client, Reach),
    conn: &mut PgConnection,
    user: UserId,
    id: Uuid,
) -> Result<Option<Result<(AccountProvider, Provider), String>>, AccountError> {
    let user = *user.as_uuid();
    type WithKey = (
        Uuid,
        String,
        String,
        Option<String>,
        Option<String>,
        serde_json::Value,
        Option<Vec<u8>>,
    );
    let row: Option<(Row, Option<Vec<u8>>)> = sqlx::query_as::<_, WithKey>(
        "SELECT id, kind, name, base_url, key_hint, models, api_key FROM ai_providers
         WHERE user_id = $1 AND id = $2",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .map(|(a, b, c, d, e, f, g)| ((a, b, c, d, e, f), g));
    let Some((row, sealed)) = row else {
        return Ok(None);
    };
    let Some(p) = from_row(row) else {
        return Ok(None);
    };
    let key = match sealed {
        Some(sealed) => {
            let version = crate::crypto::sealed_key_version(&sealed)?;
            let data_key = keys.version(source, conn, user, version).await?;
            let plain =
                Zeroizing::new(data_key.decrypt(&context(id, p.base_url.as_deref()), &sealed)?);
            Some(Zeroizing::new(String::from_utf8_lossy(&plain).into_owned()))
        }
        None => None,
    };
    let base = match p.base_url.as_deref().map(Url::parse).transpose() {
        Ok(b) => b,
        Err(e) => return Ok(Some(Err(e.to_string()))),
    };
    if let Some(why) = base.as_ref().and_then(|b| super::net::refused(b, reach)) {
        return Ok(Some(Err(why)));
    }
    Ok(Some(
        Provider::new(http.clone(), p.kind, base.as_ref(), key)
            .map(|provider| (p, provider))
            .map_err(|e| e.to_string()),
    ))
}

/// `user`'s choices per feature, as stored.
pub async fn choices(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<HashMap<String, String>, AccountError> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT feature, model FROM ai_choices WHERE user_id = $1")
            .bind(user)
            .fetch_all(&mut *conn)
            .await?;
    Ok(rows.into_iter().collect())
}

pub async fn set_choice(
    conn: &mut PgConnection,
    user: Uuid,
    feature: &str,
    model: Option<&str>,
) -> Result<(), AccountError> {
    match model {
        Some(m) => {
            sqlx::query(
                "INSERT INTO ai_choices (user_id, feature, model) VALUES ($1, $2, $3)
                 ON CONFLICT (user_id, feature) DO UPDATE SET model = $3",
            )
            .bind(user)
            .bind(feature)
            .bind(m)
            .execute(&mut *conn)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM ai_choices WHERE user_id = $1 AND feature = $2")
                .bind(user)
                .bind(feature)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_key_owners_are_their_own() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        assert_eq!(key_owner(a), key_owner(a));
        assert_ne!(key_owner(a), key_owner(b));
        assert_ne!(*key_owner(a).as_uuid(), a);
        assert_ne!(context(a, Some("https://x")), context(a, Some("https://y")));
        assert_eq!(key_hint(" sk-abcdef ").as_deref(), Some("…cdef"));
    }
}
