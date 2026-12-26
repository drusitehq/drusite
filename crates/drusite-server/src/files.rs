// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who may have a file of a standard workspace. Everything that hands one out (downloads, meeting
//! jobs, agents, published pages) asks [`find`].
//!
//! A file is named by its hash, which is no secret: it's in every page that shows it, and stays in
//! whatever was copied from one. So knowing it isn't enough, and neither is a page that names it,
//! since anyone may write any hash into a page of theirs. A file is given to someone only through a
//! document they can read now (row-level security on `documents` decides), where it's **proven**
//! that whoever wrote it there had the file:
//!
//! - they sent its bytes to this workspace (`file_holders`: every upload carries the whole file,
//!   and is checked against its hash), or
//! - they could read a document where it was proven already.
//!
//! One more thing can make a reference worthless: someone who has the file may copy, without
//! knowing it, a reference that someone who doesn't have it put in a page they share, and so vouch
//! for it. So a place is **doubted** when its writer could have copied it from such a page, until
//! that one is proven, or the writer sends the file after it (adding it again does).
//!
//! The server looks for files in a change as it takes it ([`look_at_change`]): in the operations it
//! brings, not the blocks they leave, so earlier versions, covers, icons, canvases and database rows
//! count too, and each has its writer. A document from before this is looked through once
//! ([`look`]), and what it named by then counts as proven: nothing says who had what. Until all of a
//! workspace's have been, a file that isn't found is "later", never "no".
//!
//! A document that was end-to-end encrypted comes back whole from whoever converted it, and the
//! server never knew who had its files. There, the key a file had in the document is the proof: only
//! someone who had the file could write a key and an ID that match it.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_model::{SealedFile, UserId, WorkspaceId};
use futures_util::StreamExt as _;
use loro::json::{JsonOpContent, ListOp, MapOp, MovableListOp, TextOp};
use loro::{ContainerID, LoroValue, VersionVector};
use sqlx::PgConnection;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::app::AppState;
use crate::attachments::{lookup, row_of};
use crate::crypto::WorkspaceKey;
use crate::storage::BlobId;
use crate::sync::store::{self, DocError};

/// Documents looked through at once by this server: each is opened whole.
const AT_ONCE: usize = 4;
static LOOKING: Semaphore = Semaphore::const_new(AT_ONCE);
/// How long someone asking for a file waits for documents that haven't been looked through yet.
const PATIENCE: Duration = Duration::from_secs(3);
/// Different keys of one file kept as proof in one document. Honest documents have one or two.
const KEYS_KEPT: usize = 16;
/// People whose references to one file are gone through at a time.
const WRITERS: i64 = 200;

/// Who a file is for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum For {
    /// Someone, through any document they can read.
    Person(UserId),
    /// An agent of someone's: through what agents see, which isn't the private and shared pages.
    Agent(UserId),
    /// Whoever is shown this document (a published page).
    Shown(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// Its key version and its address in the store.
    File(i32, BlobId),
    /// Not on the server, or not for them.
    Missing,
    /// Not found yet, and there are documents still to look through: ask again.
    Later,
}

/// The file `blob` of the standard workspace `ws`, if it may be given to `to`.
pub(crate) async fn find(
    state: &AppState,
    ws: Uuid,
    blob: &BlobId,
    to: For,
) -> anyhow::Result<Found> {
    let mut tx = state.db().as_system().await?;
    let Some(key) = first_key(state, &mut tx, ws).await? else {
        return Ok(Found::Missing);
    };
    tx.commit().await?;
    let file = lookup(&key, blob);
    if !given(state, ws, &file, to).await? {
        settle(state, ws, &file).await?;
        if !given(state, ws, &file, to).await? {
            let left = look_first(state, ws, to).await?;
            settle(state, ws, &file).await?;
            if !given(state, ws, &file, to).await? {
                // The same whether or not the file is stored, which isn't theirs to know.
                return Ok(if left { Found::Later } else { Found::Missing });
            }
        }
    }
    let mut tx = state.db().as_system().await?;
    let row = row_of(state, &mut tx, ws, blob).await?;
    tx.commit().await?;
    Ok(row
        .and_then(|(version, address)| Some(Found::File(version, BlobId::parse(&address)?)))
        .unwrap_or(Found::Missing))
}

/// Which files are really in which documents ([`placed`]).
#[derive(Debug, Default)]
pub(crate) struct Placed {
    pub there: HashSet<(Uuid, String)>,
    /// Those that aren't there may still be: ask again.
    pub later: bool,
}

/// Of files named in documents, those proven there, in documents `user` can read: by the same rule
/// as [`find`], for many at once.
pub(crate) async fn placed(
    state: &AppState,
    ws: Uuid,
    user: UserId,
    named: &[(Uuid, BlobId)],
) -> anyhow::Result<Placed> {
    let mut tx = state.db().as_system().await?;
    let key = first_key(state, &mut tx, ws).await?;
    tx.commit().await?;
    let Some(key) = key.filter(|_| !named.is_empty()) else {
        return Ok(Placed::default());
    };
    let mut files: HashMap<(Uuid, String), String> = HashMap::with_capacity(named.len());
    for (doc, blob) in named {
        files.insert((*doc, lookup(&key, blob)), blob.as_str().to_owned());
    }
    let mut there = HashSet::new();
    let mut later = false;
    // As they are; then with what can be proven now; then once documents still due, which one may
    // have been copied from, are looked through.
    for round in 0..3 {
        if round > 0 {
            let docs: Vec<Uuid> = files.keys().map(|(d, _)| *d).collect();
            look_if_due(state, ws, &docs).await?;
            if round == 2 {
                later = look_first(state, ws, For::Person(user)).await?;
            }
            settle_some(state, ws, files.keys().map(|(_, f)| f.clone()).collect()).await?;
        }
        let (docs, lookups): (Vec<Uuid>, Vec<String>) = files.keys().cloned().unzip();
        let mut tx = state.db().as_user(user).await?;
        let found: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT p.doc_id, p.lookup FROM unnest($2::uuid[], $3::text[]) AS n(doc, lookup)
             JOIN file_places p ON p.workspace_id = $1 AND p.lookup = n.lookup
                  AND p.doc_id = n.doc AND p.proven
             JOIN documents d ON d.id = p.doc_id AND d.workspace_id = $1",
        )
        .bind(ws)
        .bind(&docs)
        .bind(&lookups)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        for (doc, file) in found {
            if let Some(blob) = files.remove(&(doc, file)) {
                there.insert((doc, blob));
            }
        }
        if files.is_empty() {
            return Ok(Placed {
                there,
                later: false,
            });
        }
    }
    Ok(Placed { there, later })
}

/// Settles those of `files` with places still to be proven.
async fn settle_some(state: &AppState, ws: Uuid, files: Vec<String>) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    let waiting: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT lookup FROM file_places
         WHERE workspace_id = $1 AND lookup = ANY($2) AND NOT proven",
    )
    .bind(ws)
    .bind(&files)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for file in waiting {
        settle(state, ws, &file).await?;
    }
    Ok(())
}

/// The key files are looked up by here: the first version, so that a place is found whatever version
/// the file itself was stored under. None for a workspace with no key of the server's.
async fn first_key(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
) -> anyhow::Result<Option<std::sync::Arc<WorkspaceKey>>> {
    match state
        .keys()
        .version(conn, WorkspaceId::from_uuid(ws), 1)
        .await
    {
        Ok(k) => Ok(Some(k)),
        Err(crate::keys::KeyError::NoKey(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Whether a proven place of the file is in a document `to` can read.
async fn given(state: &AppState, ws: Uuid, file: &str, to: For) -> anyhow::Result<bool> {
    let (mut tx, shown, agent) = match to {
        For::Person(u) => (state.db().as_user(u).await?, None, false),
        For::Agent(u) => (state.db().as_user(u).await?, None, true),
        For::Shown(doc) => (state.db().as_system().await?, Some(doc), false),
    };
    let found = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM file_places p
             JOIN documents d ON d.id = p.doc_id AND d.workspace_id = p.workspace_id
             JOIN workspaces w ON w.id = p.workspace_id AND w.deleting_at IS NULL
             WHERE p.workspace_id = $1 AND p.lookup = $2 AND p.proven
               AND ($3::uuid IS NULL OR p.doc_id = $3)
               AND (NOT $4 OR (d.tree_id IS NULL AND d.kind <> 'tree')))",
    )
    .bind(ws)
    .bind(file)
    .bind(shown)
    .bind(agent)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(found)
}

/// `user` sent the file's bytes. Returns whether they hadn't before.
pub(crate) async fn held(
    state: &AppState,
    ws: Uuid,
    blob: &BlobId,
    user: UserId,
) -> anyhow::Result<bool> {
    let mut tx = state.db().as_system().await?;
    let Some(key) = first_key(state, &mut tx, ws).await? else {
        anyhow::bail!("the workspace has no key");
    };
    let file = lookup(&key, blob);
    let new = sqlx::query_scalar(
        "INSERT INTO file_holders (workspace_id, lookup, user_id) VALUES ($1, $2, $3)
         ON CONFLICT (workspace_id, lookup, user_id) DO UPDATE SET put_at = now()
         RETURNING xmax = 0",
    )
    .bind(ws)
    .bind(&file)
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    // The page that names it may have come first.
    settle(state, ws, &file).await?;
    Ok(new)
}

// ---- What a document names ----

/// A file a change names.
#[derive(Debug)]
struct Name {
    blob: BlobId,
    peer: u64,
    counter: i32,
    /// The keys it's given beside it, in a document that was encrypted.
    keys: Vec<SealedFile>,
}

/// Whether an update may name a file. One names the maps' keys and texts it writes as they are, so
/// most (typing) are passed over without opening the document; anything else is opened.
pub(crate) fn may_name_files(update: &[u8], meta: &loro::ImportBlobMetadata) -> bool {
    let has = |what: &[u8]| update.windows(what.len()).any(|w| w == what);
    !matches!(meta.mode, loro::EncodedBlobMode::Updates)
        || has(b"blob")
        // JSON may spell it another way.
        || has(b"\\u")
}

/// Finds what names a file in the changes of the document made of `parts` that `from` doesn't have:
/// a block's or a canvas picture's `blob`, and one inside JSON (a callout's picture, a page's icon
/// or cover, the icon library, a file in a database).
fn names_in(parts: &[Vec<u8>], from: &VersionVector) -> Result<Vec<Name>, String> {
    let doc = loro::LoroDoc::new();
    doc.import_batch(parts).map_err(|e| e.to_string())?;
    let changes = doc
        .export_json_updates_without_peer_compression(from, &doc.oplog_vv())
        .map_err(|e| e.to_string())?
        .changes;
    let mut out = Vec::new();
    // An attachment block's key is written beside its file, as two values of the same map.
    let mut in_map: Vec<(usize, ContainerID)> = Vec::new();
    let mut last_id: HashMap<ContainerID, String> = HashMap::new();
    let mut keys: HashMap<ContainerID, Vec<SealedFile>> = HashMap::new();
    for change in changes {
        for op in change.ops {
            let mut add = |blob: &str, key: Option<SealedFile>| {
                if let Some(blob) = BlobId::parse(blob) {
                    out.push(Name {
                        blob,
                        peer: change.id.peer,
                        counter: op.counter,
                        keys: key.into_iter().collect(),
                    });
                    return true;
                }
                false
            };
            match op.content {
                JsonOpContent::Map(MapOp::Insert { key, value }) => {
                    if let LoroValue::String(s) = &value {
                        match key.as_str() {
                            "blob" => {
                                if add(s, None) {
                                    in_map.push((out.len() - 1, op.container));
                                }
                                continue;
                            }
                            "sealedId" => {
                                last_id.insert(op.container, s.to_string());
                                continue;
                            }
                            "sealedKey" => {
                                if let Some(id) = last_id.get(&op.container) {
                                    let k = SealedFile {
                                        id: id.clone(),
                                        key: s.to_string(),
                                    };
                                    keys.entry(op.container).or_default().push(k);
                                }
                                continue;
                            }
                            _ => {}
                        }
                    }
                    in_value(&value, 0, &mut add);
                }
                JsonOpContent::List(ListOp::Insert { value, .. })
                | JsonOpContent::MovableList(MovableListOp::Insert { value, .. }) => {
                    for v in &value {
                        in_value(v, 0, &mut add);
                    }
                }
                JsonOpContent::MovableList(MovableListOp::Set { value, .. })
                | JsonOpContent::Text(TextOp::Mark {
                    style_value: value, ..
                }) => in_value(&value, 0, &mut add),
                _ => {}
            }
        }
    }
    for (at, map) in in_map {
        if let Some(k) = keys.get(&map) {
            out[at].keys.extend(k.iter().cloned());
        }
    }
    Ok(out)
}

/// Deeper than anything the apps write.
const DEPTH: u8 = 16;

fn in_value(v: &LoroValue, depth: u8, add: &mut impl FnMut(&str, Option<SealedFile>) -> bool) {
    if depth > DEPTH {
        return;
    }
    match v {
        LoroValue::String(s) if s.contains("blob") || s.contains("\\u") => {
            if let Ok(json) = serde_json::from_str(s) {
                in_json(&json, add);
            }
        }
        LoroValue::List(l) => l.iter().for_each(|v| in_value(v, depth + 1, add)),
        LoroValue::Map(m) => {
            if let Some(LoroValue::String(s)) = m.get("blob") {
                add(s, None);
            }
            m.values().for_each(|v| in_value(v, depth + 1, add));
        }
        _ => {}
    }
}

/// As [`in_value`], in JSON, which serde has kept to a depth of its own.
fn in_json(v: &serde_json::Value, add: &mut impl FnMut(&str, Option<SealedFile>) -> bool) {
    match v {
        serde_json::Value::Array(l) => l.iter().for_each(|v| in_json(v, add)),
        serde_json::Value::Object(m) => {
            if let Some(blob) = m.get("blob").and_then(|b| b.as_str()) {
                let key = m
                    .get("sealed")
                    .and_then(|s| serde_json::from_value(s.clone()).ok());
                add(blob, key);
            }
            m.values().for_each(|v| in_json(v, add));
        }
        _ => {}
    }
}

// ---- Recording it ----

/// What the changes being looked through are.
#[derive(Debug, Clone, Copy)]
enum Changes<'a> {
    /// As they were pushed.
    Pushed,
    /// A whole document that was end-to-end encrypted until now.
    Decrypted,
    /// A document's from before the server kept this, up to that version.
    Before(&'a VersionVector),
}

/// Makes the transaction act as `user`, or as the system.
async fn act_as(conn: &mut PgConnection, user: Option<Uuid>) -> Result<(), sqlx::Error> {
    act(
        conn,
        if user.is_some() { "off" } else { "on" },
        &user.map(|u| u.to_string()).unwrap_or_default(),
    )
    .await
}

async fn act(conn: &mut PgConnection, system: &str, user: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT set_config('drusite.system', $1, true), set_config('drusite.user_id', $2, true)",
    )
    .bind(system)
    .bind(user)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Looks through the change just added to `doc`, in the same transaction: `before` is the version
/// the document had. `decrypted`: it's a whole document that was end-to-end encrypted.
pub(crate) async fn look_at_change(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    doc: Uuid,
    before: VersionVector,
    decrypted: bool,
) -> Result<(), DocError> {
    let (system, user): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT current_setting('drusite.system', true), current_setting('drusite.user_id', true)",
    )
    .fetch_one(&mut *conn)
    .await?;
    act_as(conn, None).await?;
    if let Some(opened) = store::load(state, conn, doc).await? {
        // Not taken if it can't be read: nothing would be known of what it names.
        let names = tokio::task::spawn_blocking(move || names_in(&opened.parts, &before))
            .await
            .map_err(|e| DocError::Server(e.into()))?
            .map_err(|e| DocError::Invalid(format!("the update can't be read: {e}")))?;
        let changes = if decrypted {
            Changes::Decrypted
        } else {
            Changes::Pushed
        };
        record(state, conn, ws, doc, names, changes)
            .await
            .map_err(DocError::Server)?;
    }
    act(
        conn,
        system.as_deref().unwrap_or_default(),
        user.as_deref().unwrap_or_default(),
    )
    .await?;
    Ok(())
}

/// Records the files `names` names in `doc`, as the system. Returns them, as they're looked up.
async fn record(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    doc: Uuid,
    names: Vec<Name>,
    changes: Changes<'_>,
) -> anyhow::Result<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let key = first_key(state, conn, ws)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the workspace has no key"))?;
    let peers: Vec<i64> = names
        .iter()
        .map(|n| i64::from_ne_bytes(n.peer.to_ne_bytes()))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let writers: HashMap<i64, Option<Uuid>> = sqlx::query_as(
        "SELECT peer, user_id FROM document_peers WHERE doc_id = $1 AND peer = ANY($2)",
    )
    .bind(doc)
    .bind(&peers)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();

    let mut before: HashSet<String> = HashSet::new();
    let mut by_writer: HashMap<Option<Uuid>, HashSet<String>> = HashMap::new();
    let mut kept: HashMap<String, (BlobId, Vec<SealedFile>)> = HashMap::new();
    for n in names {
        let file = lookup(&key, &n.blob);
        match changes {
            Changes::Before(v) if v.get(&n.peer).is_some_and(|c| n.counter < *c) => {
                before.insert(file);
            }
            Changes::Decrypted => {
                let (_, keys) = kept.entry(file).or_insert_with(|| (n.blob, Vec::new()));
                for k in n.keys {
                    if keys.len() < KEYS_KEPT && !keys.contains(&k) {
                        keys.push(k);
                    }
                }
            }
            _ => {
                let writer = writers
                    .get(&i64::from_ne_bytes(n.peer.to_ne_bytes()))
                    .copied()
                    .flatten();
                by_writer.entry(writer).or_default().insert(file);
            }
        }
    }

    let mut all: Vec<String> = before
        .iter()
        .chain(by_writer.values().flatten())
        .chain(kept.keys())
        .cloned()
        .collect();
    all.sort_unstable();
    all.dedup();

    let mut add = Rows::default();
    for file in before {
        add.push(file, None, true, false, None);
    }
    for (writer, files) in by_writer {
        let files: Vec<String> = files.into_iter().collect();
        for (file, had, doubted) in vouched(conn, ws, writer, &files).await? {
            add.push(file, writer, had && !doubted, doubted, None);
        }
    }
    for (file, (blob, keys)) in kept {
        if keys.is_empty() {
            add.push(file, None, false, true, None);
            continue;
        }
        for k in keys {
            let proof = serde_json::to_vec(&(blob.as_str(), &k))?;
            let sealed = key.encrypt(&proof_context(ws, &file), &proof)?;
            add.push(file.clone(), None, false, true, Some(sealed));
        }
    }
    sqlx::query(
        "INSERT INTO file_places (workspace_id, lookup, doc_id, writer, proven, doubted, proof)
         SELECT $1, n.lookup, $2, n.writer, n.proven, n.doubted, n.proof
         FROM unnest($3::text[], $4::uuid[], $5::bool[], $6::bool[], $7::bytea[])
              AS n(lookup, writer, proven, doubted, proof)
         WHERE NOT EXISTS (SELECT 1 FROM file_places p
                           WHERE p.workspace_id = $1 AND p.lookup = n.lookup AND p.doc_id = $2
                             AND p.proven)
         ON CONFLICT DO NOTHING",
    )
    .bind(ws)
    .bind(doc)
    .bind(&add.files)
    .bind(&add.writers)
    .bind(&add.proven)
    .bind(&add.doubted)
    .bind(&add.proofs)
    .execute(&mut *conn)
    .await?;
    tidy(conn, ws, &all, &[doc]).await?;
    Ok(all)
}

/// Places to add, a column each.
#[derive(Default)]
struct Rows {
    files: Vec<String>,
    writers: Vec<Option<Uuid>>,
    proven: Vec<bool>,
    doubted: Vec<bool>,
    proofs: Vec<Option<Vec<u8>>>,
}

impl Rows {
    fn push(
        &mut self,
        file: String,
        writer: Option<Uuid>,
        proven: bool,
        doubted: bool,
        proof: Option<Vec<u8>>,
    ) {
        self.files.push(file);
        self.writers.push(writer);
        self.proven.push(proven);
        self.doubted.push(doubted);
        self.proofs.push(proof);
    }
}

/// A document needs one proven place of a file: what else was written there about it goes.
async fn tidy(
    conn: &mut PgConnection,
    ws: Uuid,
    files: &[String],
    docs: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM file_places w USING file_places p
         WHERE w.workspace_id = $1 AND w.lookup = ANY($2) AND w.doc_id = ANY($3) AND NOT w.proven
           AND p.workspace_id = $1 AND p.lookup = w.lookup AND p.doc_id = w.doc_id AND p.proven",
    )
    .bind(ws)
    .bind(files)
    .bind(docs)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// For each of `files`, whether `writer` has it (they sent it, or can read a document where it's
/// proven), and whether they may have copied it from someone who isn't known to have it.
async fn vouched(
    conn: &mut PgConnection,
    ws: Uuid,
    writer: Option<Uuid>,
    files: &[String],
) -> Result<Vec<(String, bool, bool)>, sqlx::Error> {
    let Some(writer) = writer else {
        return Ok(files.iter().map(|f| (f.clone(), false, true)).collect());
    };
    // As the writer: row-level security leaves the places they can read.
    act_as(conn, Some(writer)).await?;
    let rows = sqlx::query_as(
        "SELECT f.lookup,
                h.put_at IS NOT NULL
                OR EXISTS (SELECT 1 FROM file_places p
                           WHERE p.workspace_id = $1 AND p.lookup = f.lookup AND p.proven),
                EXISTS (SELECT 1 FROM file_places s
                        WHERE s.workspace_id = $1 AND s.lookup = f.lookup AND NOT s.proven
                          AND s.writer IS DISTINCT FROM $2
                          AND (h.put_at IS NULL OR s.seen_at >= h.put_at))
         FROM unnest($3::text[]) AS f(lookup)
         LEFT JOIN file_holders h
                ON h.workspace_id = $1 AND h.lookup = f.lookup AND h.user_id = $2",
    )
    .bind(ws)
    .bind(writer)
    .bind(files)
    .fetch_all(&mut *conn)
    .await?;
    act_as(conn, None).await?;
    Ok(rows)
}

// ---- Proving what couldn't be yet ----

fn proof_context(ws: Uuid, file: &str) -> Vec<u8> {
    let mut c = b"drusite file proof\0".to_vec();
    c.extend(ws.as_bytes());
    c.extend(file.as_bytes());
    c
}

/// Proves the places of a file that can be now: its writer has sent it since, or can read one that
/// has been proven since, by the same rule and so on along a chain of copies.
async fn settle(state: &AppState, ws: Uuid, file: &str) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    let (people, keys): (bool, bool) = sqlx::query_as(
        "SELECT coalesce(bool_or(writer IS NOT NULL), false),
                coalesce(bool_or(proof IS NOT NULL), false)
         FROM file_places WHERE workspace_id = $1 AND lookup = $2 AND NOT proven",
    )
    .bind(ws)
    .bind(file)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if keys {
        check_keys(state, ws, file).await?;
    }
    if !people {
        return Ok(());
    }
    let mut tx = state.db().as_system().await?;
    lock(&mut tx, ws, file).await?;
    loop {
        let writers: Vec<Uuid> = sqlx::query_scalar(
            "SELECT writer FROM file_places
             WHERE workspace_id = $1 AND lookup = $2 AND NOT proven AND writer IS NOT NULL
             GROUP BY writer ORDER BY min(id) LIMIT $3",
        )
        .bind(ws)
        .bind(file)
        .bind(WRITERS)
        .fetch_all(&mut *tx)
        .await?;
        let mut proven = Vec::new();
        for writer in writers {
            let had = vouched(&mut tx, ws, Some(writer), &[file.to_owned()])
                .await?
                .into_iter()
                .any(|(_, had, _)| had);
            if !had {
                continue;
            }
            // One that was doubted as it was written stays so while any it may be a copy of is
            // unproven, whether or not its writer can still read that; unless they sent the file
            // after it.
            let docs: Vec<Uuid> = sqlx::query_scalar(
                "UPDATE file_places p SET proven = true
                 WHERE p.workspace_id = $1 AND p.lookup = $2 AND p.writer = $3 AND NOT p.proven
                   AND p.doc_id IS NOT NULL
                   AND (NOT p.doubted OR NOT EXISTS (
                       SELECT 1 FROM file_places s
                       WHERE s.workspace_id = $1 AND s.lookup = $2 AND NOT s.proven
                         AND s.id < p.id AND s.writer IS DISTINCT FROM $3
                         AND s.seen_at >= coalesce(
                             (SELECT h.put_at FROM file_holders h
                              WHERE h.workspace_id = $1 AND h.lookup = $2 AND h.user_id = $3),
                             '-infinity')))
                 RETURNING p.doc_id",
            )
            .bind(ws)
            .bind(file)
            .bind(writer)
            .fetch_all(&mut *tx)
            .await?;
            tidy(&mut tx, ws, &[file.to_owned()], &docs).await?;
            proven.extend(docs);
        }
        if proven.is_empty() {
            break;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Holds a file's places until the transaction ends. Nothing else is waited for meanwhile.
async fn lock(conn: &mut PgConnection, ws: Uuid, file: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 46))")
        .bind(format!("{ws}/{file}"))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Checks the keys a file had in documents that were end-to-end encrypted, once the file is here: a
/// key is its own if sealing the file with it gives the ID beside it.
async fn check_keys(state: &AppState, ws: Uuid, file: &str) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    let Some(key) = first_key(state, &mut tx, ws).await? else {
        return Ok(());
    };
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT id, proof FROM file_places
         WHERE workspace_id = $1 AND lookup = $2 AND NOT proven AND proof IS NOT NULL
         ORDER BY id LIMIT 500",
    )
    .bind(ws)
    .bind(file)
    .fetch_all(&mut *tx)
    .await?;
    let mut blob = None;
    let mut claims: HashMap<(String, String), Vec<i64>> = HashMap::new();
    for (id, proof) in rows {
        let (b, k): (String, SealedFile) =
            serde_json::from_slice(&key.decrypt(&proof_context(ws, file), &proof)?)?;
        blob = BlobId::parse(&b);
        claims.entry((k.id, k.key)).or_default().push(id);
    }
    let Some(blob) = blob else { return Ok(()) };
    let Some((version, address)) = row_of(state, &mut tx, ws, &blob).await? else {
        return Ok(()); // It hasn't come up yet.
    };
    let stored = state
        .keys()
        .version(
            &mut tx,
            WorkspaceId::from_uuid(ws),
            u32::try_from(version).unwrap_or(0),
        )
        .await?;
    tx.commit().await?;
    let address = BlobId::parse(&address).ok_or_else(|| anyhow::anyhow!("bad address"))?;
    let bytes = state.blobs().get(&stored, &address).await?;
    let (good, bad) = tokio::task::spawn_blocking(move || {
        let mut good = Vec::new();
        let mut bad = Vec::new();
        for ((id, key), rows) in claims {
            if is_its_key(ws, &bytes, &id, &key) {
                good.extend(rows);
            } else {
                bad.extend(rows);
            }
        }
        (good, bad)
    })
    .await?;
    let mut tx = state.db().as_system().await?;
    lock(&mut tx, ws, file).await?;
    let docs: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE file_places SET proven = true, proof = NULL WHERE id IN (
             SELECT min(k.id) FROM file_places k
             WHERE k.id = ANY($1) AND k.doc_id IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM file_places p
                 WHERE p.workspace_id = k.workspace_id AND p.lookup = k.lookup
                   AND p.doc_id = k.doc_id AND p.proven)
             GROUP BY k.doc_id)
         RETURNING doc_id",
    )
    .bind(&good)
    .fetch_all(&mut *tx)
    .await?;
    tidy(&mut tx, ws, &[file.to_owned()], &docs).await?;
    sqlx::query("UPDATE file_places SET proof = NULL WHERE id = ANY($1)")
        .bind(&bad)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn is_its_key(ws: Uuid, file: &[u8], id: &str, key: &str) -> bool {
    let Ok(raw) = URL_SAFE_NO_PAD.decode(key.trim_end_matches('=')) else {
        return false;
    };
    let Ok(key) = <[u8; 32]>::try_from(raw.as_slice()) else {
        return false;
    };
    let key = drusite_e2ee::SymKey::from_bytes(key);
    drusite_e2ee::file::seal_file_keyed(&key, ws.as_bytes(), file)
        .is_ok_and(|sealed| drusite_e2ee::file::file_id(&sealed) == id)
}

/// Proves what can be of what `user` wrote, before their account goes: after, nothing says any more
/// what they sent or could read.
pub(crate) async fn settle_all_of(state: &AppState, user: UserId) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    let waiting: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT DISTINCT workspace_id, lookup FROM file_places
         WHERE writer = $1 AND NOT proven LIMIT 10000",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for (ws, file) in waiting {
        settle(state, ws, &file).await?;
    }
    Ok(())
}

// ---- Documents from before ----

/// Looks through all of `doc`, if that's still due and no one else is at it. Returns whether it did.
pub(crate) async fn look(state: &AppState, doc: Uuid) -> anyhow::Result<bool> {
    let _permit = LOOKING.acquire().await?;
    let done = look_through(state, doc).await;
    if done.is_err() {
        // The database, the store of keys: not the document's fault. Again in a while.
        let mut tx = state.db().as_system().await?;
        sqlx::query(
            "UPDATE documents SET files_due = now() + interval '1 minute'
             WHERE id = $1 AND files_due IS NOT NULL",
        )
        .bind(doc)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    done
}

async fn look_through(state: &AppState, doc: Uuid) -> anyhow::Result<bool> {
    let mut tx = state.db().as_system().await?;
    // Held, so that nothing is added to it meanwhile.
    let due: Option<(Uuid, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT workspace_id, files_before FROM documents
         WHERE id = $1 AND files_due IS NOT NULL AND NOT encrypted FOR UPDATE SKIP LOCKED",
    )
    .bind(doc)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((ws, before)) = due else {
        return Ok(false);
    };
    let before = match before.as_deref() {
        None | Some([]) => VersionVector::default(),
        Some(b) => VersionVector::decode(b)?,
    };
    let parts = store::load(state, &mut tx, doc)
        .await?
        .map(|d| d.parts)
        .unwrap_or_default();
    let names = tokio::task::spawn_blocking(move || names_in(&parts, &VersionVector::default()))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    let found = match names {
        Ok(names) => record(state, &mut tx, ws, doc, names, Changes::Before(&before)).await?,
        // No app can open it either.
        Err(error) => {
            tracing::error!(%doc, %error, "a document can't be read, so its files can't be found");
            Vec::new()
        }
    };
    sqlx::query(
        "UPDATE documents SET files_due = NULL, files_before = NULL, files_seq = head_seq
         WHERE id = $1",
    )
    .bind(doc)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    // Copies made of its files since are waiting for it.
    settle_some(state, ws, found).await?;
    Ok(true)
}

/// Looks through the documents still due that `to` can read, the last changed first, for as long as
/// someone can wait. Returns whether any in the workspace are left.
async fn look_first(state: &AppState, ws: Uuid, to: For) -> anyhow::Result<bool> {
    let until = tokio::time::Instant::now() + PATIENCE;
    loop {
        let mut tx = state.db().as_system().await?;
        let left: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM documents
                            WHERE workspace_id = $1 AND files_due IS NOT NULL)",
        )
        .bind(ws)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if !left || tokio::time::Instant::now() >= until {
            return Ok(left);
        }
        let (mut tx, shown) = match to {
            For::Person(u) | For::Agent(u) => (state.db().as_user(u).await?, None),
            For::Shown(doc) => (state.db().as_system().await?, Some(doc)),
        };
        let theirs: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM documents
             WHERE workspace_id = $1 AND files_due <= now() AND ($2::uuid IS NULL OR id = $2)
             ORDER BY updated_at DESC LIMIT 32",
        )
        .bind(ws)
        .bind(shown)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        if look_at_all(state, theirs).await == 0 {
            // None to do, or others are at them.
            return Ok(true);
        }
    }
}

/// Looks through those of `docs` that are still due.
pub(crate) async fn look_if_due(state: &AppState, ws: Uuid, docs: &[Uuid]) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM documents
         WHERE workspace_id = $1 AND id = ANY($2) AND files_due IS NOT NULL",
    )
    .bind(ws)
    .bind(docs)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    look_at_all(state, due).await;
    Ok(())
}

/// Looks through `docs`, a few at once. Returns how many it did.
async fn look_at_all(state: &AppState, docs: Vec<Uuid>) -> usize {
    futures_util::stream::iter(docs)
        .map(|doc| async move {
            look(state, doc).await.unwrap_or_else(|error| {
                tracing::warn!(%doc, error = format!("{error:#}"), "looking for files in a document");
                false
            })
        })
        .buffer_unordered(AT_ONCE)
        .filter(|did| std::future::ready(*did))
        .count()
        .await
}

/// Looks through every document that's due, on each server, until it stops: all of them after the
/// upgrade that brought this, and hardly any after.
pub fn spawn_looker(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let did = async {
                let mut tx = state.db().as_system().await?;
                let due: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM documents WHERE files_due <= now()
                     ORDER BY files_due LIMIT 64",
                )
                .fetch_all(&mut *tx)
                .await?;
                tx.commit().await?;
                anyhow::Ok(look_at_all(&state, due).await)
            }
            .await;
            match did {
                Ok(0) => tokio::time::sleep(Duration::from_secs(5)).await,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "looking for files in documents"
                    );
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use drusite_crdt::{Page, Workspace};
    use drusite_model::canvas::{Shape, ShapeEdit, ShapeKind};
    use drusite_model::database::{FileRef, PropertyDef, PropertyKind, Value};
    use drusite_model::{BlockKind, PageFile, PageIcon};

    use super::*;

    fn blob(what: &str) -> String {
        blake3::hash(what.as_bytes()).to_hex().to_string()
    }

    fn file(what: &str) -> PageFile {
        PageFile {
            blob: blob(what),
            mime: "image/png".to_owned(),
            sealed: None,
        }
    }

    fn attachment(what: &str, sealed: Option<SealedFile>) -> BlockKind {
        BlockKind::Attachment {
            blob: blob(what),
            name: "a.png".to_owned(),
            mime: "image/png".to_owned(),
            size: 1,
            sealed,
        }
    }

    /// The files an update names, given the document it's for: found when it's looked through, and
    /// only if the update isn't passed over.
    fn found(before: &[u8], from: &VersionVector, update: Vec<u8>) -> Vec<String> {
        let meta = loro::LoroDoc::decode_import_blob_meta(&update, true).unwrap();
        let names = names_in(&[before.to_vec(), update.clone()], from).unwrap();
        assert_eq!(
            may_name_files(&update, &meta),
            !names.is_empty(),
            "passed over: {names:?}"
        );
        names.iter().map(|n| n.blob.as_str().to_owned()).collect()
    }

    fn in_page(change: impl FnOnce(&mut Page)) -> Vec<String> {
        let mut page = Page::create().unwrap();
        let (before, from) = (page.export_snapshot().unwrap(), page.version());
        change(&mut page);
        found(&before, &from, page.export_updates(&from).unwrap())
    }

    fn in_workspace(change: impl FnOnce(&mut Workspace)) -> Vec<String> {
        let mut ws = Workspace::create().unwrap();
        let (before, from) = (ws.export_snapshot().unwrap(), ws.version());
        change(&mut ws);
        found(&before, &from, ws.export_updates(&from).unwrap())
    }

    #[test]
    fn whatever_names_a_file_is_found() {
        let typed = in_page(|p| {
            let (id, _) = p.insert_block_after(None, BlockKind::Paragraph).unwrap();
            // A hash in the text is no file: it may be a list of checksums.
            p.insert_text(id, 0, &blob("typed")).unwrap();
        });
        assert!(typed.is_empty());
        let block = in_page(|p| {
            p.insert_block_after(None, attachment("block", None))
                .unwrap();
        });
        assert_eq!(block, [blob("block")]);
        let callout = in_page(|p| {
            let kind = BlockKind::Callout {
                icon: String::new(),
                image: Some(file("callout")),
                variant: None,
            };
            p.insert_block_after(None, kind).unwrap();
        });
        assert_eq!(callout, [blob("callout")]);
        let canvas = in_page(|p| {
            let mut shape = Shape::new(ShapeKind::Image, [0.0, 0.0], [10.0, 10.0]);
            shape.blob = Some(blob("canvas"));
            let put = ShapeEdit::Put {
                shape: Box::new(shape),
            };
            p.edit_shapes(&[put]).unwrap();
        });
        assert_eq!(canvas, [blob("canvas")]);
        let gone = in_page(|p| {
            let (id, _) = p
                .insert_block_after(None, attachment("gone", None))
                .unwrap();
            p.delete_block(id).unwrap();
        });
        assert_eq!(gone, [blob("gone")]);

        let entries = in_workspace(|w| {
            let page = w.create_page(None, "Page").unwrap().id();
            let icon = PageIcon::Image { file: file("icon") };
            w.set_icon(page, Some(&icon)).unwrap();
        });
        assert_eq!(entries, [blob("icon")]);
        let library = in_workspace(|w| {
            let icon = drusite_model::WorkspaceIcon {
                id: "one".to_owned(),
                name: "one".to_owned(),
                file: file("library"),
            };
            w.set_library_icon("one", Some(&icon)).unwrap();
        });
        assert_eq!(library, [blob("library")]);
        let row = in_workspace(|w| {
            let db = w.create_database(None, "Rows", false).unwrap().0.id();
            let def = PropertyDef {
                id: "files".to_owned(),
                name: "Files".to_owned(),
                kind: PropertyKind::Files,
                options: Vec::new(),
                position: 1.0,
                description: None,
            };
            w.put_property(db, &def).unwrap();
            let row = w.create_page(Some(db), "Row").unwrap().id();
            let files = Value::Files(vec![FileRef {
                name: "a.pdf".to_owned(),
                blob: Some(blob("row")),
                url: None,
            }]);
            w.set_value(row, "files", Some(&files)).unwrap();
        });
        assert_eq!(row, [blob("row")]);
    }

    /// JSON may spell a hash, or the word before it, so that the bytes don't show it; the apps read
    /// it all the same, so it's found.
    #[test]
    fn a_file_named_in_disguise_is_found() {
        let hidden = blob("hidden");
        let first = format!("\\u{:04x}", u32::from(hidden.as_bytes()[0]));
        for json in [
            format!(r#"{{"\u0062lob":"{hidden}","mime":"image/png"}}"#),
            format!(r#"{{"blob":"{first}{}","mime":"image/png"}}"#, &hidden[1..]),
        ] {
            let doc = loro::LoroDoc::new();
            let (before, from) = (
                doc.export(loro::ExportMode::Snapshot).unwrap(),
                doc.oplog_vv(),
            );
            doc.get_map("block").insert("image", json).unwrap();
            doc.commit();
            let update = doc.export(loro::ExportMode::updates(&from)).unwrap();
            assert_eq!(found(&before, &from, update), [hidden.as_str()]);
        }
    }

    /// A key counts beside its own file, also when someone else sealed the block's file later.
    #[test]
    fn a_blocks_key_is_found_with_its_file() {
        let key = |n: &str| SealedFile {
            id: blob(n),
            key: "a".repeat(43),
        };
        let mut page = Page::create().unwrap();
        page.insert_block_after(None, attachment("plain", None))
            .unwrap();
        page.insert_block_after(None, attachment("sealed", Some(key("one"))))
            .unwrap();
        let mut later = Page::load(&page.export_snapshot().unwrap()).unwrap();
        for b in later.blocks().unwrap() {
            let (what, sealed) = match b.kind {
                BlockKind::Attachment { blob: b, .. } if b == blob("plain") => {
                    ("plain", Some(key("two")))
                }
                // Decrypting takes the key away; the history keeps it.
                BlockKind::Attachment { .. } => ("sealed", None),
                _ => continue,
            };
            later.set_kind(b.id, &attachment(what, sealed)).unwrap();
        }
        let whole = later.export_snapshot().unwrap();
        let names = names_in(&[whole], &VersionVector::default()).unwrap();
        let keys: HashMap<&str, &[SealedFile]> = names
            .iter()
            .map(|n| (n.blob.as_str(), n.keys.as_slice()))
            .collect();
        assert_eq!(keys[blob("plain").as_str()], [key("two")]);
        assert_eq!(keys[blob("sealed").as_str()], [key("one")]);
    }

    #[test]
    fn only_a_files_own_key_proves_it() {
        let ws = Uuid::now_v7();
        let raw = [7u8; 32];
        let key = drusite_e2ee::SymKey::from_bytes(raw);
        let sealed = drusite_e2ee::file::seal_file_keyed(&key, ws.as_bytes(), b"file").unwrap();
        let id = drusite_e2ee::file::file_id(&sealed);
        let key = URL_SAFE_NO_PAD.encode(raw);
        assert!(is_its_key(ws, b"file", &id, &key));
        assert!(!is_its_key(ws, b"another", &id, &key));
        assert!(!is_its_key(Uuid::now_v7(), b"file", &id, &key));
        assert!(!is_its_key(ws, b"file", &blob("made up"), &key));
        assert!(!is_its_key(ws, b"file", &id, "not a key"));
    }
}
