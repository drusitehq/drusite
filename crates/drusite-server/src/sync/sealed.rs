// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end encrypted documents on the server (docs/phase11.md §4): what it checks of a sealed
//! entry without any key, how it stores entries as they came, and compaction done by devices.
//!
//! For each pushed entry the server checks, as §4.2 says:
//! - the header is this document's: workspace, document, kind and container;
//! - it's sealed under the container's current epoch (older ones are `StaleEpoch`);
//! - the device in the header is the pushing sign-in, and its signature verifies against that
//!   device's certificate;
//! - every Loro peer it declares is unclaimed or already this person's (history's register).
//!
//! It can't check the ciphertext is a Loro update, or that a snapshot covers the log: every
//! device checks those (`drusite-core`'s sync), and a device that finds a snapshot missing
//! changes says so ([`bad_snapshot`]), which puts the replaced log back.

use drusite_e2ee::entry::{EntryKind, ParsedEntry};
use drusite_e2ee::identity::DeviceCertificate;
use drusite_model::UserId;
use drusite_proto::{Compacted, ContainerKey, DeviceCertificate as WireCertificate, DocKind};
use sqlx::PgConnection;
use uuid::Uuid;

use super::store::{DocError, Writer};

/// Updates since the last snapshot before a device is asked to compact.
pub const COMPACT_AFTER: i64 = super::store::COMPACT_AFTER;
// A device has 10 minutes to send the snapshot it was asked for, and replaced updates are kept
// 14 days: both are in the SQL below.

/// What the server stored for a sealed push.
#[derive(Debug, Clone, Copy)]
pub struct Stored {
    pub seq: i64,
    /// The log is long: ask the pushing device to compact it.
    pub compact_wanted: bool,
}

fn bad(message: impl Into<String>) -> DocError {
    DocError::BadEntry(message.into())
}

/// The kind byte a header carries for a sync document kind.
pub fn kind_byte(kind: DocKind) -> u8 {
    kind as u8
}

/// The container a document is sealed under (§3.1): a restricted tree's own key for the tree
/// document and the pages listed in it, the workspace's for everything else.
pub async fn container_of(
    conn: &mut PgConnection,
    doc: Uuid,
    workspace: Uuid,
) -> Result<Uuid, DocError> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT CASE WHEN kind = 'tree' THEN id ELSE coalesce(tree_id, workspace_id) END
         FROM documents WHERE id = $1 AND workspace_id = $2",
    )
    .bind(doc)
    .bind(workspace)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(found.unwrap_or(workspace))
}

/// The container's current epoch.
pub async fn current_epoch(
    conn: &mut PgConnection,
    container: Uuid,
) -> Result<Option<u32>, DocError> {
    let epoch: Option<i32> =
        sqlx::query_scalar("SELECT max(epoch) FROM e2ee_container_epochs WHERE container = $1")
            .bind(container)
            .fetch_one(&mut *conn)
            .await?;
    Ok(epoch.and_then(|e| u32::try_from(e).ok()))
}

/// The newest certificate of a device (sign-in grant), or of an agent token that carries keys
/// (docs/security/e2ee.md §6.9), with its account version.
async fn certificate(
    conn: &mut PgConnection,
    grant: Uuid,
) -> Result<Option<(Uuid, i32, Vec<u8>, Vec<u8>)>, DocError> {
    Ok(sqlx::query_as(
        "SELECT c.user_id, c.version, c.certificate, a.signing_public
         FROM (SELECT grant_id, user_id, version, certificate FROM e2ee_device_keys
               UNION ALL
               SELECT grant_id, user_id, version, certificate FROM e2ee_token_certificates) c
         JOIN e2ee_account_keys a ON a.user_id = c.user_id AND a.version = c.version
         WHERE c.grant_id = $1 ORDER BY c.version DESC LIMIT 1",
    )
    .bind(grant)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Checks a sealed entry pushed (or offered as a document's first) by `grant`, for `doc`.
pub async fn check<'a>(
    conn: &mut PgConnection,
    user: UserId,
    grant: Option<Uuid>,
    doc: Uuid,
    workspace: Uuid,
    kind: DocKind,
    bytes: &'a [u8],
) -> Result<ParsedEntry<'a>, DocError> {
    let entry = ParsedEntry::parse(bytes).map_err(|e| bad(format!("not a sealed entry: {e}")))?;
    let h = &entry.header;
    if h.workspace != *workspace.as_bytes() || h.document != *doc.as_bytes() {
        return Err(bad("the entry is for another document"));
    }
    if h.document_kind != kind_byte(kind) {
        return Err(bad("the entry is for another kind of document"));
    }
    let container = container_of(conn, doc, workspace).await?;
    if h.container != *container.as_bytes() {
        return Err(bad("the entry is sealed for another container"));
    }
    match current_epoch(conn, container).await? {
        Some(e) if h.epoch == e => {}
        Some(e) if h.epoch < e => return Err(DocError::StaleEpoch),
        _ => return Err(bad("the entry is sealed with a key that doesn't exist")),
    }
    let grant = grant.ok_or_else(|| bad("only a device can push sealed entries"))?;
    if h.device != *grant.as_bytes() {
        return Err(bad("the entry is signed for another device"));
    }
    let (cert_user, _, cert, account) = certificate(conn, grant)
        .await?
        .ok_or_else(|| bad("this device doesn't hold encryption keys"))?;
    if cert_user != *user.as_uuid() {
        return Err(bad("the device isn't this person's"));
    }
    let account: [u8; 32] = account
        .as_slice()
        .try_into()
        .map_err(|_| DocError::Server(anyhow::anyhow!("a stored signing key isn't 32 bytes")))?;
    let cert = DeviceCertificate::verify(&cert, &drusite_e2ee::identity::SigningPublic(account))
        .map_err(|_| bad("the device's certificate doesn't verify"))?;
    entry
        .verify(&cert.signing)
        .map_err(|_| bad("the entry's signature doesn't verify"))?;
    Ok(entry)
}

/// Records the peers an entry declares, as history's register does for a standard document:
/// a peer someone else already wrote as is refused.
async fn record_peers(
    conn: &mut PgConnection,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    peers: &[u64],
) -> Result<(), DocError> {
    for peer in peers {
        let bits = i64::from_ne_bytes(peer.to_ne_bytes());
        let owner: Option<Option<Uuid>> = sqlx::query_scalar(
            "WITH ins AS (
                 INSERT INTO document_peers (doc_id, workspace_id, peer, user_id, grant_id, kind)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (doc_id, peer) DO UPDATE SET last_seen = now()
                     WHERE document_peers.user_id IS NOT DISTINCT FROM excluded.user_id
                 RETURNING user_id)
             SELECT user_id FROM ins
             UNION ALL
             SELECT user_id FROM document_peers WHERE doc_id = $1 AND peer = $3
             LIMIT 1",
        )
        .bind(doc)
        .bind(workspace)
        .bind(bits)
        .bind(user.as_uuid())
        .bind(writer.grant)
        .bind(writer.kind)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(Some(owner)) = owner
            && owner != *user.as_uuid()
        {
            return Err(bad("the entry claims another person's changes"));
        }
    }
    Ok(())
}

/// Appends a checked sealed entry to an encrypted document's log, inside the caller's
/// transaction. A snapshot replaces the log up to its `through_seq`.
#[allow(clippy::too_many_arguments)]
pub async fn append(
    conn: &mut PgConnection,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    kind: DocKind,
    bytes: &[u8],
    origin: Option<Uuid>,
) -> Result<Stored, DocError> {
    let row: Option<(i64, i64, bool, bool, Option<Uuid>)> = sqlx::query_as(
        "SELECT head_seq, snapshot_seq, encrypted,
                coalesce(compacting_until > now(), false), bad_compactor
         FROM documents WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(doc)
    .bind(workspace)
    .fetch_optional(&mut *conn)
    .await?;
    let (head, snapshot_seq, encrypted, compacting, bad_compactor) =
        row.ok_or(DocError::NotFound)?;
    if !encrypted {
        return Err(bad("this document isn't encrypted"));
    }
    let entry = check(conn, user, writer.grant, doc, workspace, kind, bytes).await?;
    record_peers(conn, user, writer, doc, workspace, &entry.header.peers).await?;

    if entry.header.kind == EntryKind::Snapshot {
        let through = i64::try_from(entry.header.through_seq).map_err(|_| bad("too far"))?;
        if through > head {
            return Err(bad("the snapshot isn't of this log"));
        }
        if through <= snapshot_seq {
            // Already compacted this far (another device answered first): nothing to store, and
            // nothing wrong with this device's push.
            return Ok(Stored {
                seq: snapshot_seq,
                compact_wanted: false,
            });
        }
        if writer.grant.is_some() && writer.grant == bad_compactor {
            return Err(DocError::Forbidden);
        }
        // The checks are done: storing a snapshot is the system's to do, as the server's own
        // compactor does for a standard document (only it writes snapshots, by row-level
        // security). For the rest of this push's transaction only.
        sqlx::query("SELECT set_config('drusite.system', 'on', true)")
            .execute(&mut *conn)
            .await?;
        // Keep the snapshot it replaces, and mark (not delete) the updates it covers.
        sqlx::query(
            "INSERT INTO document_snapshots (doc_id, workspace_id, through_seq, data, made_by)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (doc_id) DO UPDATE
                 SET previous_through = document_snapshots.through_seq,
                     previous_data = document_snapshots.data,
                     through_seq = excluded.through_seq, data = excluded.data,
                     made_by = excluded.made_by, created_at = now()",
        )
        .bind(doc)
        .bind(workspace)
        .bind(through)
        .bind(bytes)
        .bind(writer.grant)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE document_updates SET replaced_at = now()
             WHERE doc_id = $1 AND seq <= $2 AND replaced_at IS NULL",
        )
        .bind(doc)
        .bind(through)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE documents SET snapshot_seq = $2, compacting_until = NULL, updated_at = now()
             WHERE id = $1",
        )
        .bind(doc)
        .bind(through)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "DELETE FROM document_updates WHERE doc_id = $1 AND replaced_at < now() - interval '14 days'",
        )
        .bind(doc)
        .execute(&mut *conn)
        .await?;
        notify(conn, doc).await?;
        return Ok(Stored {
            seq: through,
            compact_wanted: false,
        });
    }

    let seq = head + 1;
    sqlx::query(
        "INSERT INTO document_updates (doc_id, workspace_id, seq, data, origin, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(doc)
    .bind(workspace)
    .bind(seq)
    .bind(bytes)
    .bind(origin)
    .bind(user.as_uuid())
    .execute(&mut *conn)
    .await?;
    let wanted = seq - snapshot_seq >= COMPACT_AFTER
        && !compacting
        && (writer.grant.is_none() || writer.grant != bad_compactor);
    if wanted {
        sqlx::query(
            "UPDATE documents SET head_seq = $2, updated_at = now(),
                 compacting_until = now() + interval '10 minutes' WHERE id = $1",
        )
        .bind(doc)
        .bind(seq)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query("UPDATE documents SET head_seq = $2, updated_at = now() WHERE id = $1")
            .bind(doc)
            .bind(seq)
            .execute(&mut *conn)
            .await?;
    }
    notify(conn, doc).await?;
    Ok(Stored {
        seq,
        compact_wanted: wanted,
    })
}

async fn notify(conn: &mut PgConnection, doc: Uuid) -> Result<(), DocError> {
    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(super::CHANNEL)
        .bind(doc.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// A device found the snapshot through `through` missing changes it knows the server had: the
/// snapshot it replaced and the updates it covered come back, and its maker isn't asked to
/// compact this document again. (The reporting device also pushes what it has again.)
pub async fn bad_snapshot(
    conn: &mut PgConnection,
    doc: Uuid,
    through: i64,
) -> Result<bool, DocError> {
    let row: Option<(i64, Option<i64>, Option<Uuid>)> = sqlx::query_as(
        "SELECT through_seq, previous_through, made_by FROM document_snapshots
         WHERE doc_id = $1 FOR UPDATE",
    )
    .bind(doc)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((current, previous, maker)) = row else {
        return Ok(false);
    };
    if current != through {
        return Ok(false);
    }
    let previous = previous.unwrap_or(0);
    // Taking the snapshot away is only safe if what it replaced is all still here: the updates
    // after the previous snapshot (or from the first, with none), every one of them. Replaced
    // updates are deleted after a while, and a page's move or a workspace's conversion deletes
    // the log outright; without them the snapshot is the only copy of the document's base, and
    // dropping it would lose the document. Keep it: a device that finds it short pushes what it
    // has beyond it anyway.
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM document_updates WHERE doc_id = $1 AND seq > $2 AND seq <= $3",
    )
    .bind(doc)
    .bind(previous)
    .bind(through)
    .fetch_one(&mut *conn)
    .await?;
    if kept != through - previous {
        tracing::warn!(
            %doc, through, previous, kept,
            "a device found a snapshot missing changes, but the log it replaced is gone: keeping it"
        );
        return Ok(false);
    }
    if previous == 0 {
        sqlx::query("DELETE FROM document_snapshots WHERE doc_id = $1")
            .bind(doc)
            .execute(&mut *conn)
            .await?;
    } else {
        sqlx::query(
            "UPDATE document_snapshots SET through_seq = previous_through, data = previous_data,
                 previous_through = NULL, previous_data = NULL, made_by = NULL
             WHERE doc_id = $1",
        )
        .bind(doc)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "UPDATE document_updates SET replaced_at = NULL WHERE doc_id = $1 AND seq > $2 AND seq <= $3",
    )
    .bind(doc)
    .bind(previous)
    .bind(through)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE documents SET snapshot_seq = $2, bad_compactor = $3, compacting_until = NULL
         WHERE id = $1",
    )
    .bind(doc)
    .bind(previous)
    .bind(maker)
    .execute(&mut *conn)
    .await?;
    tracing::warn!(%doc, through, "a device found a snapshot missing changes; the log is back");
    Ok(true)
}

/// Whether the server lacks an encrypted document's base: its log doesn't start at 1 and no
/// snapshot covers what's missing before it. (A snapshot taken away while the log it replaced
/// was already gone, as 1.2.0 could, leaves a document like this.) If so, and no device is
/// compacting it already, it asks for a snapshot: `true` says to tell the subscribing device
/// to compact, and lifts any `bad_compactor` mark, which was what took the base away.
pub async fn ask_for_missing_base(conn: &mut PgConnection, doc: Uuid) -> Result<bool, DocError> {
    let row: Option<(bool, i64, Option<i64>, Option<i64>, bool)> = sqlx::query_as(
        "SELECT d.encrypted, d.head_seq, s.through_seq,
                (SELECT min(u.seq) FROM document_updates u
                 WHERE u.doc_id = d.id AND u.seq > coalesce(s.through_seq, 0)),
                coalesce(d.compacting_until > now(), false)
         FROM documents d LEFT JOIN document_snapshots s ON s.doc_id = d.id
         WHERE d.id = $1 FOR UPDATE OF d",
    )
    .bind(doc)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((encrypted, head, through, first, compacting)) = row else {
        return Ok(false);
    };
    let base = through.unwrap_or(0);
    let whole = head <= base || first == Some(base + 1);
    if !encrypted || whole || compacting {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE documents SET compacting_until = now() + interval '10 minutes', bad_compactor = NULL
         WHERE id = $1",
    )
    .bind(doc)
    .execute(&mut *conn)
    .await?;
    tracing::warn!(
        %doc, head, through = base, first,
        "an encrypted document's log is missing its start: asking a device for a snapshot"
    );
    Ok(true)
}

/// A wrapped container key: container, epoch, account version, the wrap, and the epoch chain.
type KeyRow = (Uuid, i32, i32, Vec<u8>, Vec<u8>);

/// The container keys of `workspace` for `user`: their wraps, and every epoch's chain (with no
/// wrap where they have none), so a key of one epoch opens all the ones before it.
pub async fn keys_for(
    conn: &mut PgConnection,
    user: UserId,
    workspace: Uuid,
) -> Result<Vec<ContainerKey>, DocError> {
    let rows: Vec<KeyRow> = sqlx::query_as(
        "SELECT e.container, e.epoch, coalesce(k.account_version, 0), coalesce(k.wrapped, ''), e.chain
         FROM e2ee_container_epochs e
         LEFT JOIN e2ee_container_keys k
             ON k.container = e.container AND k.epoch = e.epoch AND k.user_id = $2
         WHERE e.workspace_id = $1
         ORDER BY e.container, e.epoch",
    )
    .bind(workspace)
    .bind(user.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(key_rows(rows))
}

/// An agent device's keys (docs/phase11.md §6.4): every epoch's chain, and the wraps to its own
/// key (`user` names it) of what it holds. Read as the system.
pub async fn agent_keys_for(
    conn: &mut PgConnection,
    grant: Uuid,
    workspace: Uuid,
) -> Result<Vec<ContainerKey>, DocError> {
    let rows: Vec<KeyRow> = sqlx::query_as(
        "SELECT e.container, e.epoch, 0, coalesce(k.wrapped, ''), e.chain
         FROM e2ee_container_epochs e
         LEFT JOIN e2ee_agent_keys k
             ON k.container = e.container AND k.epoch = e.epoch AND k.grant_id = $2
         WHERE e.workspace_id = $1
         ORDER BY e.container, e.epoch",
    )
    .bind(workspace)
    .bind(grant)
    .fetch_all(&mut *conn)
    .await?;
    let mut keys = key_rows(rows);
    for k in keys.iter_mut().filter(|k| !k.wrapped.is_empty()) {
        k.user = grant.as_bytes().to_vec();
    }
    Ok(keys)
}

fn key_rows(rows: Vec<KeyRow>) -> Vec<ContainerKey> {
    rows.into_iter()
        .map(|(container, epoch, version, wrapped, chain)| ContainerKey {
            container: container.as_bytes().to_vec(),
            epoch: u32::try_from(epoch).unwrap_or_default(),
            account_version: u32::try_from(version).unwrap_or_default(),
            wrapped,
            chain,
            user: Vec::new(),
        })
        .collect()
}

/// The certificates of the devices (and agent tokens) that sealed `entries`, every version each
/// held.
pub async fn certificates_for(
    conn: &mut PgConnection,
    devices: &[Uuid],
) -> Result<Vec<WireCertificate>, DocError> {
    if devices.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(Uuid, Uuid, i32, Vec<u8>)> = sqlx::query_as(
        "SELECT grant_id, user_id, version, certificate FROM e2ee_device_keys
         WHERE grant_id = ANY($1)
         UNION ALL
         SELECT grant_id, user_id, version, certificate FROM e2ee_token_certificates
         WHERE grant_id = ANY($1)
         ORDER BY 1, 3",
    )
    .bind(devices)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(device, user, version, certificate)| WireCertificate {
            device: device.as_bytes().to_vec(),
            user: user.as_bytes().to_vec(),
            account_version: u32::try_from(version).unwrap_or_default(),
            certificate,
        })
        .collect())
}

/// The devices that sealed a batch of entries.
pub fn signers(entries: &[drusite_proto::Entry]) -> Vec<Uuid> {
    let mut out: Vec<Uuid> = entries
        .iter()
        .filter_map(|e| ParsedEntry::parse(&e.data).ok())
        .map(|p| Uuid::from_bytes(p.header.device))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The notice for devices whose cursor is past a fresh snapshot: its header and sealed version.
pub async fn compacted_notice(
    conn: &mut PgConnection,
    doc: Uuid,
) -> Result<Option<Compacted>, DocError> {
    let row: Option<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT through_seq, data FROM document_snapshots WHERE doc_id = $1")
            .bind(doc)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((through, data)) = row else {
        return Ok(None);
    };
    let Ok(entry) = ParsedEntry::parse(&data) else {
        return Ok(None);
    };
    let Some((header, sealed)) = entry.detached_version() else {
        return Ok(None);
    };
    Ok(Some(Compacted {
        through_seq: u64::try_from(through).unwrap_or_default(),
        header: header.to_vec(),
        sealed_version: sealed.to_vec(),
    }))
}

/// Makes a container's first key (a new restricted tree's): epoch 1, wrapped to its creator.
pub async fn create_container_key(
    conn: &mut PgConnection,
    user: UserId,
    grant: Option<Uuid>,
    workspace: Uuid,
    container: Uuid,
    key: &ContainerKey,
) -> Result<(), DocError> {
    if key.container != container.as_bytes() || key.epoch != 1 || !key.chain.is_empty() {
        return Err(bad("a new container's first key is its own, at epoch 1"));
    }
    if key.wrapped.len() != 2 + drusite_e2ee::wrap::ENCAPPED_LEN + 32 + 16 {
        return Err(bad("that isn't a wrapped key"));
    }
    let version: Option<i32> =
        sqlx::query_scalar("SELECT max(version) FROM e2ee_account_keys WHERE user_id = $1")
            .bind(user.as_uuid())
            .fetch_one(&mut *conn)
            .await?;
    if version.and_then(|v| u32::try_from(v).ok()) != Some(key.account_version) {
        return Err(bad(
            "the key is wrapped to another version of your account's keys",
        ));
    }
    sqlx::query(
        "INSERT INTO e2ee_container_epochs (workspace_id, container, epoch) VALUES ($1, $2, 1)",
    )
    .bind(workspace)
    .bind(container)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO e2ee_container_keys
             (workspace_id, container, epoch, user_id, account_version, wrapped, wrapped_by)
         VALUES ($1, $2, 1, $3, $4, $5, $6)",
    )
    .bind(workspace)
    .bind(container)
    .bind(user.as_uuid())
    .bind(i32::try_from(key.account_version).unwrap_or_default())
    .bind(&key.wrapped)
    .bind(grant)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Makes a new encrypted workspace's first key: epoch 1, wrapped to its creator.
pub async fn create_keys(
    conn: &mut PgConnection,
    user: UserId,
    grant: Option<Uuid>,
    workspace: Uuid,
    keys: &[ContainerKey],
) -> Result<(), DocError> {
    let [key] = keys else {
        return Err(bad(
            "a new encrypted workspace needs exactly one key, for its creator",
        ));
    };
    if key.container != workspace.as_bytes() || key.epoch != 1 || !key.chain.is_empty() {
        return Err(bad("the first key is the workspace's own, at epoch 1"));
    }
    if key.wrapped.len() != 2 + drusite_e2ee::wrap::ENCAPPED_LEN + 32 + 16 {
        return Err(bad("that isn't a wrapped key"));
    }
    let version: Option<i32> =
        sqlx::query_scalar("SELECT max(version) FROM e2ee_account_keys WHERE user_id = $1")
            .bind(user.as_uuid())
            .fetch_one(&mut *conn)
            .await?;
    if version.and_then(|v| u32::try_from(v).ok()) != Some(key.account_version) {
        return Err(bad(
            "the key is wrapped to another version of your account's keys",
        ));
    }
    sqlx::query(
        "INSERT INTO e2ee_container_epochs (workspace_id, container, epoch) VALUES ($1, $1, 1)",
    )
    .bind(workspace)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO e2ee_container_keys
             (workspace_id, container, epoch, user_id, account_version, wrapped, wrapped_by)
         VALUES ($1, $1, 1, $2, $3, $4, $5)",
    )
    .bind(workspace)
    .bind(user.as_uuid())
    .bind(i32::try_from(key.account_version).unwrap_or_default())
    .bind(&key.wrapped)
    .bind(grant)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
