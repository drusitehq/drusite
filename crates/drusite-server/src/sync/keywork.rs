// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who holds an encrypted workspace's key (docs/phase11.md §5.1, §5.5): the server can't make a
//! wrap or a new key, so it asks a member's device to, and checks what comes back.
//!
//! - **Someone joins** (or sets up encryption after joining): a device of someone who may invite
//!   gets [`KeyWork::waiting`], wraps the current key to each of them, and sends `ShareKeys`.
//! - **Someone loses access** (removed, or one of their devices was lost and their account's
//!   keys were replaced): the container is marked `rotation_due`. The next member's device to
//!   connect gets [`KeyWork::rotate`], makes the next epoch, wraps it to everyone who keeps
//!   access, seals the old key under it, and sends `Rotate`. The first one wins.
//!
//! Either way the people affected are told to reconnect, and get their keys with their next
//! entries.

use drusite_model::UserId;
use drusite_proto::{AccountKeys, KeyWork, Rotate, ShareKeys};
use sqlx::PgConnection;
use uuid::Uuid;

use super::store::DocError;
use crate::app::AppState;

fn bad(message: impl Into<String>) -> DocError {
    DocError::BadEntry(message.into())
}

const WRAPPED_LEN: usize = 2 + drusite_e2ee::wrap::ENCAPPED_LEN + 32 + 16;

/// The account keys of `users`, each with the signed steps from their first version. Read as
/// the system: these are public keys, for people the reader shares a workspace with.
pub async fn account_keys(
    conn: &mut PgConnection,
    users: &[Uuid],
) -> Result<Vec<AccountKeys>, DocError> {
    if users.is_empty() {
        return Ok(Vec::new());
    }
    type Row = (Uuid, i32, Vec<u8>, Vec<u8>, Option<Vec<u8>>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT user_id, version, signing_public, encryption_public, key_change
         FROM e2ee_account_keys WHERE user_id = ANY($1) ORDER BY user_id, version",
    )
    .bind(users)
    .fetch_all(&mut *conn)
    .await?;
    let mut out: Vec<AccountKeys> = Vec::new();
    for (user, version, signing, encryption, change) in rows {
        let version = u32::try_from(version).unwrap_or_default();
        match out.last_mut().filter(|a| a.user == user.as_bytes()) {
            Some(a) => {
                a.version = version;
                a.signing_public = signing.clone();
                a.encryption_public = encryption;
                a.steps.push(change.unwrap_or_default());
                a.signing_history.push(signing);
            }
            None => out.push(AccountKeys {
                user: user.as_bytes().to_vec(),
                version,
                signing_public: signing.clone(),
                encryption_public: encryption,
                steps: Vec::new(),
                signing_history: vec![signing],
            }),
        }
    }
    Ok(out)
}

/// The container's current epoch, and whether it's due to be replaced.
async fn epoch(conn: &mut PgConnection, container: Uuid) -> Result<Option<(i32, bool)>, DocError> {
    Ok(sqlx::query_as(
        "SELECT epoch, rotation_due FROM e2ee_container_epochs
         WHERE container = $1 ORDER BY epoch DESC LIMIT 1",
    )
    .bind(container)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Whether `user` may give the workspace's key to others: whoever may invite.
async fn may_share(conn: &mut PgConnection, user: Uuid, ws: Uuid) -> Result<bool, DocError> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce((SELECT m.role = 'owner' OR (m.role = 'editor' AND w.editors_can_invite)
                          FROM workspace_members m JOIN workspaces w ON w.id = m.workspace_id
                          WHERE m.workspace_id = $1 AND m.user_id = $2), false)",
    )
    .bind(ws)
    .bind(user)
    .fetch_one(&mut *conn)
    .await?)
}

/// Whether `user` holds a wrap of `container`'s `epoch`.
async fn holds(
    conn: &mut PgConnection,
    user: Uuid,
    container: Uuid,
    epoch: i32,
) -> Result<bool, DocError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM e2ee_container_keys
                        WHERE container = $1 AND epoch = $2 AND user_id = $3)",
    )
    .bind(container)
    .bind(epoch)
    .bind(user)
    .fetch_one(&mut *conn)
    .await?)
}

/// The members of `ws` who have encryption keys.
async fn keyed_members(conn: &mut PgConnection, ws: Uuid) -> Result<Vec<Uuid>, DocError> {
    Ok(sqlx::query_scalar(
        "SELECT m.user_id FROM workspace_members m
         WHERE m.workspace_id = $1
           AND EXISTS (SELECT 1 FROM e2ee_account_keys a WHERE a.user_id = m.user_id)
         ORDER BY m.user_id",
    )
    .bind(ws)
    .fetch_all(&mut *conn)
    .await?)
}

/// The key work `user`'s device can do for encrypted workspace `ws` now, if any.
pub async fn work_for(
    state: &AppState,
    user: UserId,
    ws: Uuid,
) -> Result<Option<KeyWork>, DocError> {
    let mut tx = state.db().as_system().await?;
    let me = *user.as_uuid();
    let container = ws;
    let Some((current, rotate)) = epoch(&mut tx, container).await? else {
        return Ok(None);
    };
    if !holds(&mut tx, me, container, current).await? {
        return Ok(None);
    }
    let members = keyed_members(&mut tx, ws).await?;
    let mut waiting = Vec::new();
    if !rotate && may_share(&mut tx, me, ws).await? {
        let mut need = Vec::new();
        for m in &members {
            if !holds(&mut tx, *m, container, current).await? {
                need.push(*m);
            }
        }
        waiting = account_keys(&mut tx, &need).await?;
    }
    let keep = if rotate {
        account_keys(&mut tx, &members).await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    if waiting.is_empty() && !rotate {
        return Ok(None);
    }
    Ok(Some(KeyWork {
        workspace: ws.as_bytes().to_vec(),
        container: container.as_bytes().to_vec(),
        epoch: u32::try_from(current).unwrap_or_default(),
        waiting,
        rotate,
        keep,
    }))
}

/// The newest account version of `user`, if they have keys.
async fn account_version(conn: &mut PgConnection, user: Uuid) -> Result<Option<i32>, DocError> {
    Ok(
        sqlx::query_scalar("SELECT max(version) FROM e2ee_account_keys WHERE user_id = $1")
            .bind(user)
            .fetch_one(&mut *conn)
            .await?,
    )
}

/// Checks and stores wraps of the current key a device made for people waiting for it. Returns
/// who got one.
pub async fn share(
    state: &AppState,
    user: UserId,
    grant: Uuid,
    s: &ShareKeys,
) -> Result<Vec<Uuid>, DocError> {
    let ws = Uuid::from_slice(&s.workspace).map_err(|_| bad("IDs are 16 bytes"))?;
    let mut tx = state.db().as_system().await?;
    let me = *user.as_uuid();
    if !may_share(&mut tx, me, ws).await? {
        return Err(DocError::Forbidden);
    }
    let Some((current, rotate)) = epoch(&mut tx, ws).await? else {
        return Err(DocError::NotFound);
    };
    if rotate {
        return Err(DocError::StaleEpoch);
    }
    let members = keyed_members(&mut tx, ws).await?;
    let mut given = Vec::new();
    for k in &s.keys {
        let to = Uuid::from_slice(&k.user).map_err(|_| bad("IDs are 16 bytes"))?;
        if k.container != ws.as_bytes() || i64::from(k.epoch) != i64::from(current) {
            return Err(DocError::StaleEpoch);
        }
        if !members.contains(&to) || k.wrapped.len() != WRAPPED_LEN {
            return Err(bad("that isn't a wrap for a member of this workspace"));
        }
        if account_version(&mut tx, to).await? != i32::try_from(k.account_version).ok() {
            return Err(bad("the wrap is for another version of their keys"));
        }
        let inserted = sqlx::query(
            "INSERT INTO e2ee_container_keys
                 (workspace_id, container, epoch, user_id, account_version, wrapped, wrapped_by)
             VALUES ($1, $1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(current)
        .bind(to)
        .bind(i32::try_from(k.account_version).unwrap_or_default())
        .bind(&k.wrapped)
        .bind(grant)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() > 0 {
            given.push(to);
        }
    }
    tx.commit().await?;
    Ok(given)
}

/// Checks and stores a container's next epoch: its key wrapped to exactly the people who keep
/// access, with the old key sealed under it. Returns everyone to tell.
pub async fn rotate(
    state: &AppState,
    user: UserId,
    grant: Uuid,
    r: &Rotate,
) -> Result<Vec<Uuid>, DocError> {
    let ws = Uuid::from_slice(&r.workspace).map_err(|_| bad("IDs are 16 bytes"))?;
    let container = Uuid::from_slice(&r.container).map_err(|_| bad("IDs are 16 bytes"))?;
    if container != ws {
        return Err(bad("restricted trees rotate with their own keys"));
    }
    let mut tx = state.db().as_system().await?;
    let me = *user.as_uuid();
    let Some((current, _)) = epoch(&mut tx, container).await? else {
        return Err(DocError::NotFound);
    };
    if i64::from(r.epoch) != i64::from(current) + 1 {
        return Err(DocError::StaleEpoch);
    }
    if !holds(&mut tx, me, container, current).await? {
        return Err(DocError::Forbidden);
    }
    if r.chain.len() < 2 + 24 + 32 + 16 {
        return Err(bad("a new epoch seals the one before it"));
    }
    let members = keyed_members(&mut tx, ws).await?;
    let mut wrapped_to: Vec<Uuid> = Vec::new();
    for k in &r.keys {
        let to = Uuid::from_slice(&k.user).map_err(|_| bad("IDs are 16 bytes"))?;
        if k.container != container.as_bytes()
            || k.epoch != r.epoch
            || k.wrapped.len() != WRAPPED_LEN
        {
            return Err(bad("a wrap is for another key"));
        }
        if account_version(&mut tx, to).await? != i32::try_from(k.account_version).ok() {
            return Err(bad("a wrap is for another version of someone's keys"));
        }
        wrapped_to.push(to);
    }
    wrapped_to.sort_unstable();
    wrapped_to.dedup();
    if wrapped_to != members {
        // Everyone who keeps access, and nobody else.
        return Err(bad(
            "the new key must go to exactly the workspace's members",
        ));
    }
    let epoch = i32::try_from(r.epoch).map_err(|_| bad("too far"))?;
    sqlx::query(
        "INSERT INTO e2ee_container_epochs (workspace_id, container, epoch, chain)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(ws)
    .bind(container)
    .bind(epoch)
    .bind(&r.chain)
    .execute(&mut *tx)
    .await?;
    for k in &r.keys {
        sqlx::query(
            "INSERT INTO e2ee_container_keys
                 (workspace_id, container, epoch, user_id, account_version, wrapped, wrapped_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ws)
        .bind(container)
        .bind(epoch)
        .bind(Uuid::from_slice(&k.user).map_err(|_| bad("IDs are 16 bytes"))?)
        .bind(i32::try_from(k.account_version).unwrap_or_default())
        .bind(&k.wrapped)
        .bind(grant)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    tracing::info!(%ws, epoch, "an encrypted workspace's key was replaced");
    Ok(members)
}

/// Someone lost access to `ws` (removed, or a device of theirs was): its key is due to be
/// replaced. Inside the caller's (system) transaction. Returns whether `ws` is encrypted.
pub async fn rotation_due(conn: &mut PgConnection, ws: Uuid) -> Result<bool, DocError> {
    let done = sqlx::query(
        "UPDATE e2ee_container_epochs SET rotation_due = true
         WHERE container = $1
           AND epoch = (SELECT max(epoch) FROM e2ee_container_epochs WHERE container = $1)",
    )
    .bind(ws)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The encrypted workspaces `user` is a member of.
pub async fn encrypted_workspaces(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<Vec<Uuid>, DocError> {
    Ok(sqlx::query_scalar(
        "SELECT w.id FROM workspaces w JOIN workspace_members m ON m.workspace_id = w.id
         WHERE m.user_id = $1 AND w.encryption = 'encrypted'",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?)
}

/// Every member of `ws`, so their devices can be told to reconnect.
pub async fn members(conn: &mut PgConnection, ws: Uuid) -> Result<Vec<Uuid>, DocError> {
    Ok(
        sqlx::query_scalar("SELECT user_id FROM workspace_members WHERE workspace_id = $1")
            .bind(ws)
            .fetch_all(&mut *conn)
            .await?,
    )
}

/// Tells each of `users`' connections to start over, so their devices see new keys or work.
pub async fn tell(state: &AppState, users: &[Uuid]) {
    for u in users {
        crate::members::notify_member(state, UserId::from_uuid(*u)).await;
    }
}

/// The members of `ws` (an encrypted workspace) whose devices should look at its keys again: all
/// of them (someone may need to rotate, or to share with a newcomer).
pub async fn nudge(state: &AppState, ws: Uuid) {
    let users = async {
        let mut tx = state.db().as_system().await?;
        let users = members(&mut tx, ws).await?;
        tx.commit().await?;
        Ok::<_, DocError>(users)
    }
    .await
    .unwrap_or_default();
    tell(state, &users).await;
}
