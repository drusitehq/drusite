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
//!
//! Giving out a key and taking away someone's access both hold the container's lock ([`lock`]), so
//! a key never goes to someone whose removal is under way: whichever comes second sees what the
//! first did.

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

/// Locks containers' keys, in id order, until the transaction ends: their first epoch's row, which
/// is there from the start and never changes. Taken after any workspace's, member's or tree's
/// lock. What it guards is read after it, not before.
async fn lock(conn: &mut PgConnection, containers: &[Uuid]) -> Result<(), DocError> {
    sqlx::query(
        "SELECT 1 FROM e2ee_container_epochs WHERE container = ANY($1) AND epoch = 1
         ORDER BY container FOR NO KEY UPDATE",
    )
    .bind(containers)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// [`lock`], for a device giving out keys: `people`'s accounts and the workspace first, which the
/// new rows refer to, so one being deleted meanwhile is waited for here and not while holding the
/// containers.
async fn lock_to_give(
    conn: &mut PgConnection,
    ws: Uuid,
    people: &[Uuid],
    containers: &[Uuid],
) -> Result<(), DocError> {
    sqlx::query("SELECT 1 FROM users WHERE id = ANY($1) ORDER BY id FOR KEY SHARE")
        .bind(people)
        .execute(&mut *conn)
        .await?;
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR KEY SHARE")
        .bind(ws)
        .execute(&mut *conn)
        .await?;
    lock(conn, containers).await
}

/// The people named by wraps, and whoever sends them.
fn people_of(keys: &[drusite_proto::ContainerKey], me: Uuid) -> Vec<Uuid> {
    keys.iter()
        .filter_map(|k| Uuid::from_slice(&k.user).ok())
        .chain([me])
        .collect()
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

/// Who may hold `container`'s key, among people with encryption keys: the workspace's members for
/// its own key; for a restricted tree, the people it's shared with (and every member, when it's
/// shared with everyone).
async fn access_list(
    conn: &mut PgConnection,
    ws: Uuid,
    container: Uuid,
) -> Result<Vec<Uuid>, DocError> {
    if container == ws {
        return keyed_members(conn, ws).await;
    }
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT u FROM (
             SELECT a.user_id AS u FROM page_access a WHERE a.tree_id = $2 AND a.user_id IS NOT NULL
             UNION
             SELECT m.user_id FROM workspace_members m
             WHERE m.workspace_id = $1
               AND EXISTS (SELECT 1 FROM page_access a WHERE a.tree_id = $2 AND a.user_id IS NULL)
         ) people
         WHERE EXISTS (SELECT 1 FROM e2ee_account_keys k WHERE k.user_id = people.u)
         ORDER BY u",
    )
    .bind(ws)
    .bind(container)
    .fetch_all(&mut *conn)
    .await?)
}

/// Whether `user` may give `container`'s key to others: whoever may invite, for the workspace's
/// key; a member who can edit the tree, for a tree's (guests can't share further).
async fn may_share_container(
    conn: &mut PgConnection,
    user: Uuid,
    ws: Uuid,
    container: Uuid,
) -> Result<bool, DocError> {
    if container == ws {
        return may_share(conn, user, ws).await;
    }
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members m WHERE m.workspace_id = $1 AND m.user_id = $2)
            AND EXISTS (SELECT 1 FROM page_access a
                        WHERE a.tree_id = $3 AND a.role = 'editor'
                          AND (a.user_id = $2 OR a.user_id IS NULL))",
    )
    .bind(ws)
    .bind(user)
    .bind(container)
    .fetch_one(&mut *conn)
    .await?)
}

/// The containers of encrypted workspace `ws`: its own, and each restricted tree's.
async fn containers(conn: &mut PgConnection, ws: Uuid) -> Result<Vec<Uuid>, DocError> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT container FROM e2ee_container_epochs WHERE workspace_id = $1 ORDER BY container",
    )
    .bind(ws)
    .fetch_all(&mut *conn)
    .await?)
}

/// The key work `user`'s device can do for encrypted workspace `ws` now, if any.
pub async fn work_for(state: &AppState, user: UserId, ws: Uuid) -> Result<Vec<KeyWork>, DocError> {
    let mut tx = state.db().as_system().await?;
    let me = *user.as_uuid();
    let mut out = Vec::new();
    for container in containers(&mut tx, ws).await? {
        let Some((current, rotate)) = epoch(&mut tx, container).await? else {
            continue;
        };
        if !holds(&mut tx, me, container, current).await? {
            continue;
        }
        let people = access_list(&mut tx, ws, container).await?;
        if !people.contains(&me) {
            continue;
        }
        let mut waiting = Vec::new();
        if !rotate && may_share_container(&mut tx, me, ws, container).await? {
            let mut need = Vec::new();
            for p in &people {
                if !holds(&mut tx, *p, container, current).await? {
                    need.push(*p);
                }
            }
            waiting = account_keys(&mut tx, &need).await?;
        }
        let keep = if rotate {
            account_keys(&mut tx, &people).await?
        } else {
            Vec::new()
        };
        // Live agent tokens that may read it (docs/security/e2ee.md §6.9): for a rotation, every
        // one, so the new key reaches them too; otherwise the ones without the current key, for a
        // device that may share to give it them.
        let tokens = if rotate {
            live_tokens(&mut tx, ws, container, None).await?
        } else if may_share_container(&mut tx, me, ws, container).await? {
            live_tokens(&mut tx, ws, container, Some(current)).await?
        } else {
            Vec::new()
        };
        if waiting.is_empty() && tokens.is_empty() && !rotate {
            continue;
        }
        out.push(KeyWork {
            workspace: ws.as_bytes().to_vec(),
            container: container.as_bytes().to_vec(),
            epoch: u32::try_from(current).unwrap_or_default(),
            waiting,
            rotate,
            keep,
            tokens,
        });
    }
    tx.commit().await?;
    Ok(out)
}

/// A token, its person, the account key version its certificate is by, the certificate and its scope.
type TokenRow = (Uuid, Uuid, i32, Vec<u8>, Option<Vec<u8>>);

/// The live agent tokens that may hold `container` of `ws`: not revoked or run out, of a member
/// who is still in it, given the container's key before (they hold a wrap of some epoch), and
/// still naming the workspace. With `lacking`, only those without a wrap of that epoch. Each one's
/// certificate, which its person's account key signed.
async fn live_tokens(
    conn: &mut PgConnection,
    ws: Uuid,
    container: Uuid,
    lacking: Option<i32>,
) -> Result<Vec<drusite_proto::DeviceCertificate>, DocError> {
    if container != ws {
        // Tokens read only what everyone in the workspace can.
        return Ok(Vec::new());
    }
    let rows: Vec<TokenRow> = sqlx::query_as(
        "SELECT t.grant_id, t.user_id, t.version, t.certificate, t.scope
         FROM e2ee_token_certificates t
         JOIN oauth_grants g ON g.id = t.grant_id
         JOIN workspace_members m ON m.workspace_id = $1 AND m.user_id = t.user_id
         WHERE g.revoked_at IS NULL AND g.absolute_expires_at > now()
           AND g.access -> 'workspaces' ? $1::text
           AND EXISTS (SELECT 1 FROM e2ee_token_keys k WHERE k.grant_id = t.grant_id AND k.container = $2)
           AND ($3::int IS NULL OR NOT EXISTS (
               SELECT 1 FROM e2ee_token_keys k
               WHERE k.grant_id = t.grant_id AND k.container = $2 AND k.epoch = $3))
         ORDER BY t.grant_id",
    )
    .bind(ws)
    .bind(container)
    .bind(lacking)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(grant, user, version, certificate, scope)| drusite_proto::DeviceCertificate {
                device: grant.as_bytes().to_vec(),
                user: user.as_bytes().to_vec(),
                account_version: u32::try_from(version).unwrap_or_default(),
                certificate,
                scope: scope.unwrap_or_default(),
            },
        )
        .collect())
}

/// Checks and stores wraps of `container`'s key at `epoch` to agent tokens: each to a live token
/// that may hold it (see [`live_tokens`]), and of the right length.
async fn store_token_keys(
    conn: &mut PgConnection,
    ws: Uuid,
    container: Uuid,
    epoch: i32,
    keys: &[drusite_proto::ContainerKey],
    by: Uuid,
) -> Result<(), DocError> {
    if keys.is_empty() {
        return Ok(());
    }
    let live: Vec<Uuid> = live_tokens(conn, ws, container, None)
        .await?
        .iter()
        .filter_map(|c| Uuid::from_slice(&c.device).ok())
        .collect();
    for k in keys {
        let to = Uuid::from_slice(&k.user).map_err(|_| bad("IDs are 16 bytes"))?;
        if k.container != container.as_bytes()
            || i64::from(k.epoch) != i64::from(epoch)
            || k.wrapped.len() != WRAPPED_LEN
        {
            return Err(bad("a token's wrap is for another key"));
        }
        if !live.contains(&to) {
            // A revoked or expired token, or one that was never given this: nothing for it.
            return Err(bad("that isn't a live agent token of this workspace"));
        }
        sqlx::query(
            "INSERT INTO e2ee_token_keys (grant_id, workspace_id, container, epoch, wrapped, wrapped_by)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(to)
        .bind(ws)
        .bind(container)
        .bind(epoch)
        .bind(&k.wrapped)
        .bind(by)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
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
    let named: Vec<Uuid> = s
        .keys
        .iter()
        .chain(&s.token_keys)
        .filter_map(|k| Uuid::from_slice(&k.container).ok())
        .collect();
    lock_to_give(&mut tx, ws, &people_of(&s.keys, me), &named).await?;
    let known = containers(&mut tx, ws).await?;
    let mut given = Vec::new();
    for k in &s.keys {
        let container = Uuid::from_slice(&k.container).map_err(|_| bad("IDs are 16 bytes"))?;
        let to = Uuid::from_slice(&k.user).map_err(|_| bad("IDs are 16 bytes"))?;
        if !known.contains(&container) {
            return Err(DocError::NotFound);
        }
        if !may_share_container(&mut tx, me, ws, container).await? {
            return Err(DocError::Forbidden);
        }
        let Some((current, rotate)) = epoch(&mut tx, container).await? else {
            return Err(DocError::NotFound);
        };
        if rotate
            || i64::from(k.epoch) != i64::from(current)
            || !holds(&mut tx, me, container, current).await?
        {
            return Err(DocError::StaleEpoch);
        }
        if !access_list(&mut tx, ws, container).await?.contains(&to)
            || k.wrapped.len() != WRAPPED_LEN
        {
            return Err(bad("that isn't a wrap for someone with access"));
        }
        if account_version(&mut tx, to).await? != i32::try_from(k.account_version).ok() {
            return Err(bad("the wrap is for another version of their keys"));
        }
        let inserted = sqlx::query(
            "INSERT INTO e2ee_container_keys
                 (workspace_id, container, epoch, user_id, account_version, wrapped, wrapped_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(container)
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
    // Keys for agent tokens without the current one: whoever may share it may give it them.
    let mut by_container: Vec<(Uuid, Vec<drusite_proto::ContainerKey>)> = Vec::new();
    for k in &s.token_keys {
        let container = Uuid::from_slice(&k.container).map_err(|_| bad("IDs are 16 bytes"))?;
        match by_container.iter_mut().find(|(c, _)| *c == container) {
            Some((_, list)) => list.push(k.clone()),
            None => by_container.push((container, vec![k.clone()])),
        }
    }
    for (container, keys) in by_container {
        if !known.contains(&container) {
            return Err(DocError::NotFound);
        }
        if !may_share_container(&mut tx, me, ws, container).await? {
            return Err(DocError::Forbidden);
        }
        let Some((current, rotate)) = epoch(&mut tx, container).await? else {
            return Err(DocError::NotFound);
        };
        if rotate || !holds(&mut tx, me, container, current).await? {
            return Err(DocError::StaleEpoch);
        }
        store_token_keys(&mut tx, ws, container, current, &keys, grant).await?;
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
    let mut tx = state.db().as_system().await?;
    let me = *user.as_uuid();
    lock_to_give(&mut tx, ws, &people_of(&r.keys, me), &[container]).await?;
    if !containers(&mut tx, ws).await?.contains(&container) {
        return Err(DocError::NotFound);
    }
    let Some((current, _)) = epoch(&mut tx, container).await? else {
        return Err(DocError::NotFound);
    };
    if i64::from(r.epoch) != i64::from(current) + 1 {
        return Err(DocError::StaleEpoch);
    }
    if !holds(&mut tx, me, container, current).await? {
        return Err(DocError::Forbidden);
    }
    let members = access_list(&mut tx, ws, container).await?;
    // Someone who lost access may still have the old key: the next one isn't theirs to make.
    if !members.contains(&me) {
        return Err(DocError::Forbidden);
    }
    if r.chain.len() < 2 + 24 + 32 + 16 {
        return Err(bad("a new epoch seals the one before it"));
    }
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
        return Err(bad("the new key must go to exactly the people with access"));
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
    // The new key to live agent tokens, so they keep working (docs/security/e2ee.md §6.9). A
    // revoked one gets nothing: its wraps are gone, and a wrap to it is refused. One left out (an
    // older app rotated) gets it later from a device that may share it.
    store_token_keys(&mut tx, ws, container, epoch, &r.token_keys, grant).await?;
    tx.commit().await?;
    tracing::info!(%ws, epoch, "an encrypted workspace's key was replaced");
    Ok(members)
}

/// Someone lost access to `ws` (removed, or a device of theirs was): its key is due to be
/// replaced. Inside the caller's (system) transaction, after what gave them access is gone.
/// Returns whether `ws` is encrypted.
pub async fn rotation_due(conn: &mut PgConnection, ws: Uuid) -> Result<bool, DocError> {
    // Its own key and every restricted tree's: whoever lost access may have had any of them.
    let all = containers(conn, ws).await?;
    due(conn, &all).await
}

/// Someone lost access to one restricted tree: its key is due to be replaced. Returns whether it
/// has keys (it's in an encrypted workspace).
pub async fn tree_rotation_due(conn: &mut PgConnection, tree: Uuid) -> Result<bool, DocError> {
    due(conn, &[tree]).await
}

/// Marks the containers' current keys due to be replaced, and deletes the wraps of whoever can't
/// reach them any more. Returns whether any has keys.
async fn due(conn: &mut PgConnection, containers: &[Uuid]) -> Result<bool, DocError> {
    // A device replacing or sharing one of these keys finishes first, and what it stored is seen
    // below.
    lock(conn, containers).await?;
    // A tree whose document is gone says nothing about who had it: its wraps stay.
    sqlx::query(
        "DELETE FROM e2ee_container_keys k
         WHERE k.container = ANY($1)
           AND (k.container = k.workspace_id
                OR EXISTS (SELECT 1 FROM documents d WHERE d.id = k.container))
           AND NOT EXISTS (SELECT 1 FROM page_access a
                           WHERE a.tree_id = k.container AND a.user_id = k.user_id)
           AND NOT EXISTS (SELECT 1 FROM workspace_members m
                           WHERE m.workspace_id = k.workspace_id AND m.user_id = k.user_id
                             AND (k.container = k.workspace_id
                                  OR EXISTS (SELECT 1 FROM page_access a
                                             WHERE a.tree_id = k.container AND a.user_id IS NULL)))",
    )
    .bind(containers)
    .execute(&mut *conn)
    .await?;
    // Their agent tokens' too.
    sqlx::query(
        "DELETE FROM e2ee_token_keys k USING oauth_grants g
         WHERE g.id = k.grant_id AND k.container = ANY($1)
           AND (g.revoked_at IS NOT NULL
                OR NOT EXISTS (SELECT 1 FROM workspace_members m
                               WHERE m.workspace_id = k.workspace_id AND m.user_id = g.user_id))",
    )
    .bind(containers)
    .execute(&mut *conn)
    .await?;
    let done = sqlx::query(
        "UPDATE e2ee_container_epochs e SET rotation_due = true
         WHERE e.container = ANY($1)
           AND e.epoch = (SELECT max(epoch) FROM e2ee_container_epochs x WHERE x.container = e.container)",
    )
    .bind(containers)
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
    crate::members::notify_members(state, users.to_vec()).await;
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
