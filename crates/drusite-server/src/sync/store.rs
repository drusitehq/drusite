// SPDX-License-Identifier: AGPL-3.0-or-later

//! Documents on the server: each one a log of Loro updates and, once compacted, a snapshot.
//!
//! Every read and write runs as the user it's for, so row-level security has the last word
//! after Cedar. Entries are sealed with the workspace's key, bound to their document and
//! sequence number.

use drusite_model::{UserId, WorkspaceId};
use drusite_proto::{DocKind, Entry};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::crypto::sealed_key_version;
use crate::policy::{Action, Principal, Resource, Role};

/// Updates since the snapshot before the server compacts a document.
pub const COMPACT_AFTER: i64 = 500;
/// The biggest single update or snapshot accepted.
pub const MAX_UPDATE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("not allowed")]
    Forbidden,
    #[error("no such document")]
    NotFound,
    #[error("{0}")]
    Invalid(String),
    #[error("too large")]
    TooLarge,
    /// The update builds on changes the log doesn't have. Carries what the log does have.
    #[error("the update builds on changes the server doesn't have")]
    Gap(Vec<u8>),
    /// An end-to-end encrypted document, for a device or writer that can't read one.
    #[error("this workspace is end-to-end encrypted; update Drusite to open it")]
    NeedsUpdate,
    /// An end-to-end encrypted document, subscribed to as a standard one.
    #[error("this workspace is end-to-end encrypted; subscribe to it as encrypted")]
    Encrypted,
    /// A standard document (its workspace is being converted, docs/phase11.md §8), subscribed to
    /// as an encrypted one.
    #[error("this document isn't encrypted yet; subscribe to it as standard")]
    Standard,
    /// A sealed entry under a container key that has been replaced.
    #[error("sealed with a key that has been replaced; seal with the current one")]
    StaleEpoch,
    /// A sealed entry that doesn't check out.
    #[error("{0}")]
    BadEntry(String),
    #[error(transparent)]
    Server(#[from] anyhow::Error),
}

macro_rules! server_error {
    ($($t:ty),*) => {$(
        impl From<$t> for DocError {
            fn from(e: $t) -> Self {
                Self::Server(e.into())
            }
        }
    )*};
}
server_error!(
    sqlx::Error,
    crate::db::DbError,
    crate::crypto::CryptoError,
    crate::keys::KeyError
);

/// What a sealed entry is bound to.
fn context(doc: Uuid, seq: i64, snapshot: bool) -> Vec<u8> {
    let mut c = b"drusite doc entry\0".to_vec();
    c.extend(doc.as_bytes());
    c.extend(seq.to_be_bytes());
    c.push(u8::from(snapshot));
    c
}

/// The user's role in a workspace, read through row-level security.
pub async fn role(conn: &mut PgConnection, ws: Uuid) -> Result<Option<Role>, DocError> {
    // A workspace its owner deleted is nobody's any more, until it's restored.
    let role: Option<String> = sqlx::query_scalar(
        "SELECT m.role FROM workspace_members m JOIN workspaces w ON w.id = m.workspace_id
         WHERE m.workspace_id = $1 AND m.user_id = drusite_user_id() AND w.deleting_at IS NULL",
    )
    .bind(ws)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(role.and_then(|r| r.parse().ok()))
}

fn allowed(
    state: &AppState,
    user: UserId,
    role: Option<Role>,
    action: Action,
    resource: Resource,
) -> bool {
    state.policy().is_allowed(
        &Principal {
            user,
            disabled: false,
            role,
            agent: None,
        },
        action,
        &resource,
    )
}

/// Checks a Loro blob is well-formed before it's stored, so nobody can poison a document for
/// everyone else.
pub fn check_blob(bytes: &[u8]) -> Result<loro::ImportBlobMetadata, DocError> {
    if bytes.len() > MAX_UPDATE_BYTES {
        return Err(DocError::TooLarge);
    }
    loro::LoroDoc::decode_import_blob_meta(bytes, true)
        .map_err(|e| DocError::Invalid(format!("not a valid Loro update: {e}")))
}

fn decode_version(bytes: &[u8]) -> Result<loro::VersionVector, DocError> {
    if bytes.is_empty() {
        return Ok(loro::VersionVector::default());
    }
    loro::VersionVector::decode(bytes)
        .map_err(|e| DocError::Server(anyhow::anyhow!("a stored version doesn't decode: {e}")))
}

/// Checks a new document's first snapshot really is that document.
fn check_first_snapshot(doc: Uuid, kind: DocKind, snapshot: &[u8]) -> Result<(), DocError> {
    let _ = check_blob(snapshot)?;
    let id = match kind {
        DocKind::Page => drusite_crdt::Page::load(snapshot)
            .map(|p| *p.id().as_uuid())
            .map_err(|e| DocError::Invalid(format!("not a page: {e}")))?,
        DocKind::Workspace | DocKind::Tree => drusite_crdt::Workspace::load(snapshot)
            .map(|w| *w.id().as_uuid())
            .map_err(|e| DocError::Invalid(format!("not a workspace: {e}")))?,
        DocKind::Unspecified => return Err(DocError::Invalid("no document kind".to_owned())),
    };
    if id != doc {
        return Err(DocError::Invalid(
            "the snapshot is of another document".to_owned(),
        ));
    }
    Ok(())
}

/// A subscription the server has accepted.
#[derive(Debug, Clone)]
pub struct Opened {
    pub workspace: Uuid,
    pub writable: bool,
    pub created: bool,
    /// Every version the server's log holds; empty for a page that doesn't exist yet, and for
    /// an encrypted document (devices work it out themselves).
    pub version: Vec<u8>,
    /// The last sequence number in the server's log; 0 when it has none.
    pub head: i64,
    /// The document is end-to-end encrypted.
    pub encrypted: bool,
}

/// What the server's log of `doc` holds: its version, and its last sequence number.
async fn version_and_head(conn: &mut PgConnection, doc: Uuid) -> Result<(Vec<u8>, i64), DocError> {
    let row: Option<(Option<Vec<u8>>, i64)> =
        sqlx::query_as("SELECT known_version, head_seq FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_optional(conn)
            .await?;
    let (version, head) = row.unwrap_or_default();
    Ok((version.unwrap_or_default(), head))
}

/// Opens a document for `user`, creating it (and, for a workspace document, the workspace) from
/// `create` if it doesn't exist yet.
#[allow(clippy::too_many_arguments)]
pub async fn open(
    state: &AppState,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    kind: DocKind,
    create: &[u8],
    origin: Uuid,
    tree: Option<Uuid>,
) -> Result<Opened, DocError> {
    open_with(
        state,
        user,
        writer,
        doc,
        workspace,
        kind,
        create,
        origin,
        tree,
        &Sealing::default(),
    )
    .await
}

/// What a subscriber says about end-to-end encryption (protocol 2).
#[derive(Debug, Clone, Default)]
pub struct Sealing {
    /// The subscriber speaks protocol 2, so it can take sealed entries.
    pub protocol2: bool,
    /// The subscription is for an encrypted document: `create` is a sealed entry.
    pub encrypted: bool,
    /// For a new encrypted workspace: its first key, wrapped to its creator.
    pub create_keys: Vec<drusite_proto::ContainerKey>,
    /// For a restricted tree brought back from a device: every member had it, as this.
    pub everyone: Option<&'static str>,
}

/// Makes a restricted tree again from a device's copy: this server doesn't have it, because it
/// lost it (its data is gone, or was restored from before the tree was made). Trees are otherwise
/// made here, when a page is moved to Private or shared. Whoever brings it back has it, and every
/// member if they all did; the server can't know who else it was shared with.
#[allow(clippy::too_many_arguments)]
async fn restore_tree(
    state: &AppState,
    tx: &mut PgConnection,
    user: UserId,
    writer: Writer,
    tree: Uuid,
    workspace: Uuid,
    create: &[u8],
    origin: Uuid,
    sealing: &Sealing,
) -> Result<(), DocError> {
    if !sealing.encrypted {
        check_first_snapshot(tree, DocKind::Tree, create)?;
    }
    // The rows a tree's policies read are written as the system: the checks are done.
    sqlx::query("SELECT set_config('drusite.system', 'on', true)")
        .execute(&mut *tx)
        .await?;
    let inserted = sqlx::query(
        "INSERT INTO documents (id, workspace_id, kind, created_by, encrypted)
         VALUES ($1, $2, 'tree', $3, $4) ON CONFLICT DO NOTHING",
    )
    .bind(tree)
    .bind(workspace)
    .bind(user.as_uuid())
    .bind(sealing.encrypted)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        // It's here, and not this person's.
        return Err(DocError::Forbidden);
    }
    sqlx::query(
        "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role, added_by)
         VALUES ($1, $2, $3, 'editor', 'editor', $3)",
    )
    .bind(tree)
    .bind(workspace)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?;
    if let Some(role) = sealing.everyone {
        sqlx::query(
            "INSERT INTO page_access (tree_id, workspace_id, user_id, role, added_by)
             VALUES ($1, $2, NULL, $3, $4)",
        )
        .bind(tree)
        .bind(workspace)
        .bind(role)
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await?;
    }
    if sealing.encrypted {
        let [key] = sealing.create_keys.as_slice() else {
            return Err(DocError::BadEntry(
                "a restricted tree needs its first key, wrapped to you".to_owned(),
            ));
        };
        super::sealed::create_container_key(tx, user, writer.grant, workspace, tree, key).await?;
        super::sealed::append(
            tx,
            user,
            writer,
            tree,
            workspace,
            DocKind::Tree,
            create,
            Some(origin),
        )
        .await?;
    } else {
        append_as(
            state,
            tx,
            user,
            writer,
            tree,
            workspace,
            create,
            Some(origin),
        )
        .await?;
    }
    sqlx::query("SELECT set_config('drusite.system', 'off', true)")
        .execute(&mut *tx)
        .await?;
    tracing::info!(%workspace, %tree, %user, "a restricted tree was brought back from a device");
    Ok(())
}

/// Opens (or, the first time, makes) a member's own document in an encrypted workspace: listed
/// in a tree of its own that only they are in, sealed under its own key, wrapped to them alone.
#[allow(clippy::too_many_arguments)]
async fn open_account(
    mut tx: crate::db::UserTx<'static>,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    create: &[u8],
    origin: Uuid,
    sealing: &Sealing,
) -> Result<Opened, DocError> {
    let existing: Option<(Uuid, String)> =
        sqlx::query_as("SELECT workspace_id, kind FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_optional(&mut *tx)
            .await?;
    let created = match existing {
        Some((ws, kind)) if ws == workspace && kind == "account" => false,
        Some(_) => {
            return Err(DocError::Invalid(
                "the document belongs elsewhere".to_owned(),
            ));
        }
        // Nothing to make it from yet: it waits, as a page does.
        None if create.is_empty() => false,
        None => {
            let [key] = sealing.create_keys.as_slice() else {
                return Err(DocError::BadEntry(
                    "your own document needs its first key, wrapped to you".to_owned(),
                ));
            };
            // The rows a tree's policies read are written as the system: the checks are done.
            sqlx::query("SELECT set_config('drusite.system', 'on', true)")
                .execute(&mut *tx)
                .await?;
            let inserted = sqlx::query(
                "INSERT INTO documents (id, workspace_id, kind, created_by, tree_id, encrypted)
                 VALUES ($1, $2, 'account', $3, $1, true) ON CONFLICT DO NOTHING",
            )
            .bind(doc)
            .bind(workspace)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await?;
            if inserted.rows_affected() == 0 {
                return Err(DocError::Forbidden);
            }
            sqlx::query(
                "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role, added_by)
                 VALUES ($1, $2, $3, 'editor', 'editor', $3)",
            )
            .bind(doc)
            .bind(workspace)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await?;
            super::sealed::create_container_key(&mut tx, user, writer.grant, workspace, doc, key)
                .await?;
            super::sealed::append(
                &mut tx,
                user,
                writer,
                doc,
                workspace,
                DocKind::Page,
                create,
                Some(origin),
            )
            .await?;
            true
        }
    };
    let (version, head) = version_and_head(&mut tx, doc).await?;
    tx.commit().await?;
    Ok(Opened {
        workspace,
        writable: true,
        created,
        version,
        head,
        encrypted: true,
    })
}

/// [`open`], for a subscriber that may speak protocol 2.
#[allow(clippy::too_many_arguments)]
pub async fn open_with(
    state: &AppState,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    kind: DocKind,
    create: &[u8],
    origin: Uuid,
    tree: Option<Uuid>,
    sealing: &Sealing,
) -> Result<Opened, DocError> {
    if kind == DocKind::Workspace && doc != workspace {
        return Err(DocError::Invalid(
            "a workspace document's ID is its workspace's".to_owned(),
        ));
    }
    let mut tx = state.db().as_user(user).await?;
    let mut role = role(&mut tx, workspace).await?;
    // An encrypted workspace's documents are sealed entries: only a protocol 2 device that
    // says so may open them, and nothing restricted is encrypted yet (step 4 of the plan).
    let ws_encrypted: Option<bool> =
        sqlx::query_scalar("SELECT encryption = 'encrypted' FROM workspaces WHERE id = $1")
            .bind(workspace)
            .fetch_optional(&mut *tx)
            .await?;
    if ws_encrypted == Some(true) {
        // While it's being converted (docs/phase11.md §8), each document is standard until its
        // turn: one that isn't sealed yet is opened as standard, by any app.
        let doc_encrypted: Option<bool> = sqlx::query_scalar(
            "SELECT encrypted FROM documents WHERE id = $1 AND workspace_id = $2",
        )
        .bind(doc)
        .bind(workspace)
        .fetch_optional(&mut *tx)
        .await?;
        match (doc_encrypted, sealing.encrypted) {
            (Some(false), false) => {}
            (Some(false), true) => return Err(DocError::Standard),
            (_, false) if !sealing.protocol2 => return Err(DocError::NeedsUpdate),
            (_, false) => return Err(DocError::Encrypted),
            (_, true) => {}
        }
    } else if ws_encrypted == Some(false)
        && sealing.encrypted
        && !crate::conversion::proofs_of(&mut tx, workspace)
            .await?
            .is_empty()
    {
        // Turned off while this device was away (or in a browser, which only hears of it here): it's
        // shown the proof, and subscribes again.
        return Err(DocError::Standard);
    } else if sealing.encrypted && !(ws_encrypted.is_none() && kind == DocKind::Workspace) {
        return Err(DocError::Invalid(
            "this workspace isn't end-to-end encrypted".to_owned(),
        ));
    }
    // The asker's own document in an encrypted workspace: theirs alone (docs/phase11.md §6.3).
    if kind == DocKind::Page
        && ws_encrypted == Some(true)
        && doc == drusite_model::ask::account_document(workspace, *user.as_uuid())
    {
        if role.is_none() {
            return Err(DocError::Forbidden);
        }
        return open_account(tx, user, writer, doc, workspace, create, origin, sealing).await;
    }
    // Row-level security hides a restricted tree, and the pages listed in it, from anyone
    // it isn't shared with: to them it doesn't exist.
    let mut existing: Option<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT workspace_id, kind, tree_id FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_optional(&mut *tx)
            .await?;
    let mut restored = false;
    if kind == DocKind::Tree
        && existing.is_none()
        && !create.is_empty()
        && matches!(role, Some(Role::Owner | Role::Editor))
    {
        restore_tree(
            state, &mut tx, user, writer, doc, workspace, create, origin, sealing,
        )
        .await?;
        existing = Some((workspace, "tree".to_owned(), None));
        restored = true;
    }
    // A restricted tree, or a page in one: what the person's access to the tree says.
    let restricted = match (&existing, kind) {
        (_, DocKind::Tree) => Some(doc),
        (Some((_, _, Some(t))), _) => Some(*t),
        (None, DocKind::Page) => tree,
        _ => None,
    };
    if let Some(t) = restricted {
        let tree_role: Option<String> = sqlx::query_scalar("SELECT drusite_tree_role($1)")
            .bind(t)
            .fetch_one(&mut *tx)
            .await?;
        let Some(tree_role) = tree_role else {
            return Err(DocError::Forbidden);
        };
        let writable = tree_role == "editor";
        let created = match &existing {
            Some((ws, stored_kind, _)) => {
                let expected = if kind == DocKind::Tree {
                    "tree"
                } else {
                    "page"
                };
                if *ws != workspace || stored_kind != expected {
                    return Err(DocError::Invalid(
                        "the document belongs elsewhere".to_owned(),
                    ));
                }
                restored
            }
            // Trees are made by the server, when a page is shared, or brought back above.
            None if kind == DocKind::Tree => return Err(DocError::NotFound),
            None if create.is_empty() => false,
            None => {
                if !writable {
                    return Err(DocError::Forbidden);
                }
                // A page is listed in a tree of its own workspace.
                let here: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1 AND workspace_id = $2)",
                )
                .bind(t)
                .bind(workspace)
                .fetch_one(&mut *tx)
                .await?;
                if !here {
                    return Err(DocError::Invalid(
                        "the document belongs elsewhere".to_owned(),
                    ));
                }
                if !sealing.encrypted {
                    check_first_snapshot(doc, kind, create)?;
                }
                let inserted = sqlx::query(
                    "INSERT INTO documents (id, workspace_id, kind, created_by, tree_id, encrypted)
                     VALUES ($1, $2, 'page', $3, $4, $5) ON CONFLICT DO NOTHING",
                )
                .bind(doc)
                .bind(workspace)
                .bind(user.as_uuid())
                .bind(t)
                .bind(sealing.encrypted)
                .execute(&mut *tx)
                .await?;
                if inserted.rows_affected() == 0 {
                    drop(tx);
                    return open_taken(
                        state, user, writer, doc, workspace, kind, create, origin, tree, sealing,
                    )
                    .await;
                }
                if sealing.encrypted {
                    // Sealed under the tree's own key: `sealed::check` looks up the container.
                    super::sealed::append(
                        &mut tx,
                        user,
                        writer,
                        doc,
                        workspace,
                        kind,
                        create,
                        Some(origin),
                    )
                    .await?;
                } else {
                    append_as(
                        state,
                        &mut tx,
                        user,
                        writer,
                        doc,
                        workspace,
                        create,
                        Some(origin),
                    )
                    .await?;
                }
                true
            }
        };
        let (version, head) = version_and_head(&mut tx, doc).await?;
        tx.commit().await?;
        return Ok(Opened {
            workspace,
            writable,
            created,
            version,
            head,
            encrypted: sealing.encrypted,
        });
    }
    let created = match existing.map(|(w, k, _)| (w, k)) {
        Some((ws, stored_kind)) => {
            let expected = if kind == DocKind::Workspace {
                "workspace"
            } else {
                "page"
            };
            if ws != workspace || stored_kind != expected {
                return Err(DocError::Invalid(
                    "the document belongs elsewhere".to_owned(),
                ));
            }
            false
        }
        // A page this device has seen in the tree before its creator has put it here: the
        // subscription waits for it, and the page arrives when it's created. A workspace that
        // doesn't exist is something to join, so that's an error.
        None if create.is_empty() && kind == DocKind::Page && role.is_some() => false,
        None if create.is_empty() => {
            return Err(if role.is_some() {
                DocError::NotFound
            } else {
                DocError::Forbidden
            });
        }
        None => {
            if !sealing.encrypted {
                check_first_snapshot(doc, kind, create)?;
            }
            if kind == DocKind::Workspace {
                // The first device to sync a workspace claims it for its user.
                claim_workspace(state, &mut tx, user, workspace, writer.grant, sealing).await?;
                role = Some(Role::Owner);
            } else if !allowed(
                state,
                user,
                role,
                Action::CreateDocument,
                Resource::Workspace(WorkspaceId::from_uuid(workspace)),
            ) {
                return Err(DocError::Forbidden);
            }
            let inserted = sqlx::query(
                "INSERT INTO documents (id, workspace_id, kind, created_by, encrypted)
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            )
            .bind(doc)
            .bind(workspace)
            .bind(if kind == DocKind::Workspace {
                "workspace"
            } else {
                "page"
            })
            .bind(user.as_uuid())
            .bind(sealing.encrypted)
            .execute(&mut *tx)
            .await?;
            if inserted.rows_affected() == 0 {
                drop(tx);
                return open_taken(
                    state, user, writer, doc, workspace, kind, create, origin, tree, sealing,
                )
                .await;
            }
            if sealing.encrypted {
                super::sealed::append(
                    &mut tx,
                    user,
                    writer,
                    doc,
                    workspace,
                    kind,
                    create,
                    Some(origin),
                )
                .await?;
            } else {
                append_as(
                    state,
                    &mut tx,
                    user,
                    writer,
                    doc,
                    workspace,
                    create,
                    Some(origin),
                )
                .await?;
            }
            true
        }
    };
    let resource = Resource::Document {
        workspace: WorkspaceId::from_uuid(workspace),
        document: doc,
    };
    if !allowed(state, user, role, Action::ReadDocument, resource) {
        return Err(DocError::Forbidden);
    }
    let writable = allowed(state, user, role, Action::WriteDocument, resource);
    let (version, head) = version_and_head(&mut tx, doc).await?;
    tx.commit().await?;
    Ok(Opened {
        workspace,
        writable,
        created,
        version,
        head,
        encrypted: sealing.encrypted,
    })
}

/// Opens a document that turned out to be there while it was being created: another device offered
/// the same one at the same moment (a day of the journal, which every device makes alike), or it's
/// one this user can't see.
#[allow(clippy::too_many_arguments)]
async fn open_taken(
    state: &AppState,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    kind: DocKind,
    create: &[u8],
    origin: Uuid,
    tree: Option<Uuid>,
    sealing: &Sealing,
) -> Result<Opened, DocError> {
    if !visible(state, user, doc).await? {
        return Err(DocError::Forbidden);
    }
    // It's there now, so this doesn't come back here.
    Box::pin(open_with(
        state, user, writer, doc, workspace, kind, create, origin, tree, sealing,
    ))
    .await
}

async fn claim_workspace(
    state: &AppState,
    tx: &mut PgConnection,
    user: UserId,
    workspace: Uuid,
    grant: Option<Uuid>,
    sealing: &Sealing,
) -> Result<(), DocError> {
    // What the server's owner offers (docs/phase11.md §2).
    let e2ee = &state.config().e2ee;
    use crate::config::NewWorkspaces;
    if sealing.encrypted && (!e2ee.enabled || e2ee.new_workspaces == NewWorkspaces::Standard) {
        return Err(DocError::Invalid(
            "this server makes standard workspaces only".to_owned(),
        ));
    }
    if !sealing.encrypted && e2ee.enabled && e2ee.new_workspaces == NewWorkspaces::Encrypted {
        return Err(DocError::Invalid(
            "this server makes end-to-end encrypted workspaces only: set up encryption in \
             Settings → Security, then make the workspace again"
                .to_owned(),
        ));
    }
    let inserted = sqlx::query(
        "INSERT INTO workspaces (id, created_by, encryption) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace)
    .bind(user.as_uuid())
    .bind(if sealing.encrypted {
        "encrypted"
    } else {
        "standard"
    })
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        // Someone else's: this user isn't a member, or the document row would be visible.
        return Err(DocError::Forbidden);
    }
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(workspace)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?;
    // Why they have it (DRU-13): they made it.
    sqlx::query(
        "INSERT INTO member_sources (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(workspace)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?;
    if sealing.encrypted {
        // End-to-end encrypted: its key is its members', wrapped to each. The server has none.
        super::sealed::create_keys(tx, user, grant, workspace, &sealing.create_keys).await?;
    } else {
        state
            .keys()
            .create(tx, WorkspaceId::from_uuid(workspace))
            .await?;
    }
    tracing::info!(%workspace, %user, encrypted = sealing.encrypted, "workspace claimed");
    Ok(())
}

/// Who is writing an update: the sign-in (a device's or an agent's grant) and what kind of
/// writer it is, for history's record of who wrote each change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Writer {
    pub grant: Option<Uuid>,
    /// `app`, `agent` or `server`.
    pub kind: &'static str,
}

impl Writer {
    /// The server's own writes (a meeting job, a publish mirror), for the person they're for.
    pub const SERVER: Self = Self {
        grant: None,
        kind: "server",
    };

    pub fn app(grant: Uuid) -> Self {
        Self {
            grant: Some(grant),
            kind: "app",
        }
    }

    pub fn agent(grant: Uuid) -> Self {
        Self {
            grant: Some(grant),
            kind: "agent",
        }
    }
}

/// Appends an update inside the caller's transaction, as the server's own write; returns its
/// sequence number and whether the document is due for compaction.
pub(crate) async fn append_in(
    state: &AppState,
    tx: &mut PgConnection,
    user: UserId,
    doc: Uuid,
    workspace: Uuid,
    update: &[u8],
    origin: Option<Uuid>,
) -> Result<(i64, bool), DocError> {
    append_as(
        state,
        tx,
        user,
        Writer::SERVER,
        doc,
        workspace,
        update,
        origin,
    )
    .await
}

/// Appends an update inside the caller's transaction, written by `writer`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_as(
    state: &AppState,
    tx: &mut PgConnection,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    update: &[u8],
    origin: Option<Uuid>,
) -> Result<(i64, bool), DocError> {
    append_from(
        state, tx, user, writer, doc, workspace, update, origin, false,
    )
    .await
}

/// A whole document, readable again: `snapshot` is all of it, everyone's changes together, from the
/// device of whoever converted it (`user`). A change is still its writer's: whose each peer is was
/// recorded as they pushed it, sealed, and that stays. The rest is `user`'s.
pub(crate) async fn append_converted(
    state: &AppState,
    tx: &mut PgConnection,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    snapshot: &[u8],
) -> Result<(i64, bool), DocError> {
    append_from(
        state, tx, user, writer, doc, workspace, snapshot, None, true,
    )
    .await
}

/// `everyones`: the update may bring changes others are recorded as the writers of.
#[allow(clippy::too_many_arguments)]
async fn append_from(
    state: &AppState,
    tx: &mut PgConnection,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    update: &[u8],
    origin: Option<Uuid>,
    everyones: bool,
) -> Result<(i64, bool), DocError> {
    let meta = check_blob(update)?;
    let row: Option<(i64, i64, Vec<u8>, bool)> = sqlx::query_as(
        "SELECT head_seq, snapshot_seq, known_version, encrypted FROM documents
         WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(doc)
    .bind(workspace)
    .fetch_optional(&mut *tx)
    .await?;
    let (head, snapshot, known, sealed) = row.ok_or(DocError::NotFound)?;
    // Encrypted since this device subscribed (its workspace was converted): it seals from now.
    if sealed {
        return Err(DocError::Encrypted);
    }
    // A log with a hole can't be compacted without losing what's after the hole, and nobody
    // could import it whole. Refuse, and say what the log has.
    let mut known = decode_version(&known)?;
    if !known.includes_vv(&meta.partial_start_vv) {
        return Err(DocError::Gap(known.encode()));
    }
    if !known.is_empty() && may_touch_creation(update, &meta) {
        check_creation(state, tx, doc, update).await?;
    }
    record_peers(
        tx,
        user,
        writer,
        doc,
        workspace,
        &known,
        &meta.partial_end_vv,
        everyones,
    )
    .await?;
    let before = known.clone();
    known.merge(&meta.partial_end_vv);
    let seq = head + 1;
    let key = state
        .keys()
        .current(tx, WorkspaceId::from_uuid(workspace))
        .await?;
    let sealed = key.encrypt(&context(doc, seq, false), update)?;
    sqlx::query(
        "INSERT INTO document_updates (doc_id, workspace_id, seq, data, origin, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(doc)
    .bind(workspace)
    .bind(seq)
    .bind(sealed)
    .bind(origin)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE documents SET head_seq = $2, files_seq = $2, known_version = $3, updated_at = now()
         WHERE id = $1",
    )
    .bind(doc)
    .bind(seq)
    .bind(known.encode())
    .execute(&mut *tx)
    .await?;
    if everyones || crate::files::may_name_files(update, &meta) {
        crate::files::look_at_change(state, tx, workspace, doc, before, everyones).await?;
    }
    // Delivered to every node's listener when the transaction commits.
    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(super::CHANNEL)
        .bind(doc.to_string())
        .execute(&mut *tx)
        .await?;
    Ok((seq, seq - snapshot >= COMPACT_AFTER))
}

/// Whether an update may touch what's written once, when a document is made (its `meta` map). An
/// update names the maps it writes to, as they are; anything else (a snapshot is compressed) may.
fn may_touch_creation(update: &[u8], meta: &loro::ImportBlobMetadata) -> bool {
    !matches!(meta.mode, loro::EncodedBlobMode::Updates) || update.windows(4).any(|w| w == b"meta")
}

/// Refuses an update that writes to what's written once, when a document is made: every device would
/// refuse it, and all that builds on it. Only for the few that [`may_touch_creation`], since it takes
/// the whole document.
async fn check_creation(
    state: &AppState,
    tx: &mut PgConnection,
    doc: Uuid,
    update: &[u8],
) -> Result<(), DocError> {
    let Some(opened) = load(state, tx, doc).await? else {
        return Ok(());
    };
    let update = update.to_vec();
    let foreign = tokio::task::spawn_blocking(move || {
        let imported = if opened.kind == "page" {
            drusite_crdt::Page::load_all(&opened.parts()).map(|mut p| p.import(&update).map(|_| ()))
        } else {
            drusite_crdt::Workspace::load_all(&opened.parts()).map(|mut w| w.import(&update))
        };
        // One that can't be read as it is says nothing about the update.
        matches!(imported, Ok(Err(drusite_crdt::Error::WrongDocument)))
    })
    .await
    .map_err(|e| DocError::Server(e.into()))?;
    if foreign {
        return Err(DocError::Invalid(
            "the update belongs to another document".to_owned(),
        ));
    }
    Ok(())
}

/// Records who wrote the changes an update brings that the log doesn't have yet: each Loro
/// peer with new changes, the first time it's seen, belongs to `user` through `writer`. New
/// changes from a peer someone else already wrote as are refused: nobody can make their edits
/// look like someone else's. (Changes the log already has, sent again, are fine.) With `everyones`
/// they're taken, and stay that other person's ([`append_converted`]).
#[allow(clippy::too_many_arguments)]
async fn record_peers(
    tx: &mut PgConnection,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    known: &loro::VersionVector,
    end: &loro::VersionVector,
    everyones: bool,
) -> Result<(), DocError> {
    for (peer, counter) in end.iter() {
        if *counter <= known.get(peer).copied().unwrap_or(0) {
            continue;
        }
        let bits = i64::from_ne_bytes(peer.to_ne_bytes());
        let owner: Option<Option<Uuid>> = sqlx::query_scalar(
            "WITH others AS (
                 SELECT 1 FROM document_peers
                 WHERE doc_id = $1 AND peer = $3 AND user_id IS DISTINCT FROM $4),
             ins AS (
                 INSERT INTO document_peers (doc_id, workspace_id, peer, user_id, grant_id, kind)
                 SELECT $1, $2, $3, $4, $5, $6 WHERE NOT EXISTS (SELECT 1 FROM others)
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
        .fetch_optional(&mut *tx)
        .await?;
        // (Nobody's: whoever it was has deleted their account.)
        if owner.is_some_and(|owner| owner != Some(*user.as_uuid())) && !everyones {
            return Err(DocError::Invalid(
                "changes from this device couldn't be checked; restart Drusite".to_owned(),
            ));
        }
    }
    Ok(())
}

/// A writer as `peers_after` reads it: row ID, peer, kind, name, email, device, agent.
type PeerRow = (
    i64,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Who wrote `doc`'s changes, for history: the peers recorded after `after` (a row ID), as
/// `(row id, peer, author JSON)`. Row-level security leaves out everything for a viewer.
pub async fn peers_after(
    tx: &mut PgConnection,
    doc: Uuid,
    after: i64,
) -> Result<Vec<(i64, u64, String)>, DocError> {
    let rows: Vec<PeerRow> = sqlx::query_as(
        "SELECT p.id, p.peer, p.kind, u.display_name, u.email, g.device_name,
                    (SELECT a.agent_name FROM agent_activity a
                     WHERE a.grant_id = p.grant_id ORDER BY a.created_at LIMIT 1)
             FROM document_peers p
             LEFT JOIN users u ON u.id = p.user_id
             LEFT JOIN oauth_grants g ON g.id = p.grant_id
             WHERE p.doc_id = $1 AND p.id > $2
             ORDER BY p.id",
    )
    .bind(doc)
    .bind(after)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, peer, kind, name, email, device, agent)| {
            let name = name
                .filter(|n| !n.is_empty())
                .or_else(|| {
                    email
                        .as_ref()
                        .map(|e| e.split('@').next().unwrap_or(e).to_owned())
                })
                .unwrap_or_else(|| "Deleted user".to_owned());
            let author = serde_json::json!({
                "name": name,
                "email": email,
                "device": match kind.as_str() {
                    "server" => Some("Server".to_owned()),
                    _ => device.filter(|d| !d.is_empty()),
                },
                "you": false,
                "agent": (kind == "agent").then(|| agent.unwrap_or_else(|| "An agent".to_owned())),
            });
            (
                id,
                u64::from_ne_bytes(peer.to_ne_bytes()),
                author.to_string(),
            )
        })
        .collect())
}

/// Whether `user` can see `doc`: row-level security decides.
pub async fn visible(state: &AppState, user: UserId, doc: Uuid) -> Result<bool, DocError> {
    let mut tx = state.db().as_user(user).await?;
    let visible = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
        .bind(doc)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(visible)
}

/// Appends a pushed update. The caller has checked the subscription may write.
pub async fn append(
    state: &AppState,
    user: UserId,
    writer: Writer,
    doc: Uuid,
    workspace: Uuid,
    update: &[u8],
    origin: Uuid,
) -> Result<(i64, bool), DocError> {
    let mut tx = state.db().as_user(user).await?;
    let result = append_as(
        state,
        &mut tx,
        user,
        writer,
        doc,
        workspace,
        update,
        Some(origin),
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}

/// Everything after `after`, as `user` sees it: the snapshot first if the log has been
/// compacted past `after`, then the updates. Entries from `skip_origin` are left out but still
/// count, so the returned high-water mark moves past them.
pub async fn entries_after(
    state: &AppState,
    user: UserId,
    doc: Uuid,
    workspace: Uuid,
    after: i64,
    skip_origin: Option<Uuid>,
) -> Result<(Vec<Entry>, i64), DocError> {
    // One consistent view, so a compaction in between can't drop updates from under us.
    let mut tx = state.db().as_user_consistent(user).await?;
    let encrypted: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT encrypted FROM documents WHERE id = $1), false)",
    )
    .bind(doc)
    .fetch_one(&mut *tx)
    .await?;
    let mut entries = Vec::new();
    let mut high = after;
    let snapshot: Option<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT through_seq, data FROM document_snapshots WHERE doc_id = $1 AND workspace_id = $2",
    )
    .bind(doc)
    .bind(workspace)
    .fetch_optional(&mut *tx)
    .await?;
    let mut from = after;
    if let Some((through, sealed)) = snapshot
        && through > after
    {
        let data = if encrypted {
            sealed
        } else {
            open_sealed(state, &mut tx, workspace, doc, through, true, &sealed).await?
        };
        entries.push(Entry {
            seq: u64::try_from(through).unwrap_or_default(),
            data,
            snapshot: true,
        });
        from = through;
        high = through;
    }
    let rows: Vec<(i64, Vec<u8>, Option<Uuid>)> = sqlx::query_as(
        "SELECT seq, data, origin FROM document_updates
         WHERE doc_id = $1 AND workspace_id = $2 AND seq > $3 AND replaced_at IS NULL ORDER BY seq",
    )
    .bind(doc)
    .bind(workspace)
    .bind(from)
    .fetch_all(&mut *tx)
    .await?;
    for (seq, sealed, origin) in rows {
        high = seq;
        if origin.is_some() && origin == skip_origin {
            continue;
        }
        let data = if encrypted {
            sealed
        } else {
            open_sealed(state, &mut tx, workspace, doc, seq, false, &sealed).await?
        };
        entries.push(Entry {
            seq: u64::try_from(seq).unwrap_or_default(),
            data,
            snapshot: false,
        });
    }
    tx.commit().await?;
    Ok((entries, high))
}

async fn open_sealed(
    state: &AppState,
    conn: &mut PgConnection,
    workspace: Uuid,
    doc: Uuid,
    seq: i64,
    snapshot: bool,
    sealed: &[u8],
) -> Result<Vec<u8>, DocError> {
    let version = sealed_key_version(sealed)?;
    let key = state
        .keys()
        .version(conn, WorkspaceId::from_uuid(workspace), version)
        .await?;
    Ok(key.decrypt(&context(doc, seq, snapshot), sealed)?)
}

/// A stored document, opened: its snapshot (if any) and every update after it, in order, ready
/// for `Page::load_all` or `Workspace::load_all`.
#[derive(Debug)]
pub struct OpenedDoc {
    pub workspace: Uuid,
    /// `"page"` or `"workspace"`.
    pub kind: String,
    pub parts: Vec<Vec<u8>>,
}

impl OpenedDoc {
    pub fn parts(&self) -> Vec<&[u8]> {
        self.parts.iter().map(Vec::as_slice).collect()
    }
}

/// Opens document `doc` through `conn`, whose row-level security decides whether it may.
pub async fn load(
    state: &AppState,
    conn: &mut PgConnection,
    doc: Uuid,
) -> Result<Option<OpenedDoc>, DocError> {
    let row: Option<(Uuid, String, i64, bool)> = sqlx::query_as(
        "SELECT workspace_id, kind, head_seq, encrypted FROM documents WHERE id = $1",
    )
    .bind(doc)
    .fetch_optional(&mut *conn)
    .await?;
    // An end-to-end encrypted document can't be read here: to the server's own features (search,
    // Ask, agents, meetings, publishing) it isn't there.
    let Some((workspace, kind, head, false)) = row else {
        return Ok(None);
    };
    let mut parts = Vec::new();
    let snapshot: Option<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT through_seq, data FROM document_snapshots WHERE doc_id = $1")
            .bind(doc)
            .fetch_optional(&mut *conn)
            .await?;
    let mut after = 0;
    if let Some((through, sealed)) = snapshot {
        parts.push(open_sealed(state, conn, workspace, doc, through, true, &sealed).await?);
        after = through;
    }
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, data FROM document_updates WHERE doc_id = $1 AND seq > $2 AND seq <= $3
         ORDER BY seq",
    )
    .bind(doc)
    .bind(after)
    .bind(head)
    .fetch_all(&mut *conn)
    .await?;
    for (seq, sealed) in rows {
        parts.push(open_sealed(state, conn, workspace, doc, seq, false, &sealed).await?);
    }
    Ok(Some(OpenedDoc {
        workspace,
        kind,
        parts,
    }))
}

/// The workspaces `user` belongs to, and their role in each.
pub async fn workspaces(state: &AppState, user: UserId) -> Result<Vec<(Uuid, String)>, DocError> {
    Ok(workspaces_with_encryption(state, user)
        .await?
        .into_iter()
        .map(|(id, role, _, _)| (id, role))
        .collect())
}

/// [`workspaces`], with whether each is end-to-end encrypted.
pub async fn workspaces_with_encryption(
    state: &AppState,
    user: UserId,
) -> Result<Vec<(Uuid, String, bool, bool)>, DocError> {
    let mut tx = state.db().as_user(user).await?;
    let rows = sqlx::query_as(
        "SELECT m.workspace_id, m.role, w.encryption = 'encrypted', w.server_ai
         FROM workspace_members m
         JOIN workspaces w ON w.id = m.workspace_id
         WHERE m.user_id = drusite_user_id() AND w.deleting_at IS NULL
         ORDER BY m.added_at",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// The workspaces where `user` is a guest (has some pages, isn't a member).
pub async fn guest_workspaces(state: &AppState, user: UserId) -> Result<Vec<Uuid>, DocError> {
    let mut tx = state.db().as_system().await?;
    let rows = sqlx::query_scalar(
        "SELECT g.workspace_id FROM workspace_guests g JOIN workspaces w ON w.id = g.workspace_id
         WHERE g.user_id = $1 AND w.deleting_at IS NULL ORDER BY g.added_at",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// A workspace's name, read from its workspace document's settings ("Personal" when it was
/// never named, as the apps say); empty when the document isn't on the server yet.
pub async fn workspace_name(state: &AppState, user: UserId, ws: Uuid) -> Result<String, DocError> {
    let mut tx = state.db().as_user(user).await?;
    let opened = load(state, &mut tx, ws).await?;
    tx.commit().await?;
    let Some(opened) = opened else {
        return Ok(String::new());
    };
    let doc = drusite_crdt::Workspace::load_all(&opened.parts())
        .map_err(|e| DocError::Invalid(e.to_string()))?;
    let name = doc
        .settings()
        .map_err(|e| DocError::Invalid(e.to_string()))?
        .into_iter()
        .find_map(|(k, v)| match v {
            drusite_crdt::SettingValue::Text(t) if k == "workspaceName" => Some(t),
            _ => None,
        })
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Personal".to_owned());
    Ok(name)
}

/// Folds a document's log into one snapshot and drops the updates it covers. Runs as the
/// system, with the document locked, so pushes wait for it rather than race it.
pub async fn compact(state: &AppState, doc: Uuid) -> Result<(), DocError> {
    let mut tx = state.db().as_system().await?;
    let row: Option<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT workspace_id, head_seq, snapshot_seq FROM documents
         WHERE id = $1 AND NOT encrypted FOR UPDATE",
    )
    .bind(doc)
    .fetch_optional(&mut *tx)
    .await?;
    // Encrypted documents are compacted by devices (`sealed`).
    let Some((workspace, head, snapshot_seq)) = row else {
        return Ok(());
    };
    if head <= snapshot_seq {
        return Ok(());
    }
    let loro = loro::LoroDoc::new();
    let snapshot: Option<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT through_seq, data FROM document_snapshots WHERE doc_id = $1")
            .bind(doc)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((through, sealed)) = snapshot {
        let data = open_sealed(state, &mut tx, workspace, doc, through, true, &sealed).await?;
        loro.import(&data)
            .map_err(|e| DocError::Invalid(format!("stored snapshot: {e}")))?;
    }
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, data FROM document_updates WHERE doc_id = $1 AND seq <= $2 ORDER BY seq",
    )
    .bind(doc)
    .bind(head)
    .fetch_all(&mut *tx)
    .await?;
    let mut batch = Vec::with_capacity(rows.len());
    for (seq, sealed) in rows {
        batch.push(open_sealed(state, &mut tx, workspace, doc, seq, false, &sealed).await?);
    }
    let status = loro
        .import_batch(&batch)
        .map_err(|e| DocError::Invalid(format!("stored update: {e}")))?;
    if let Some(pending) = status.pending {
        // An update can depend on another writer's changes that haven't arrived yet: a device
        // pushes them again after a push failed. Keep the whole log until they do; a snapshot
        // now would drop the waiting update. The next push asks for compaction again.
        tracing::warn!(%doc, ?pending, "not compacting yet: some updates wait for changes still to come");
        return Ok(());
    }
    let snapshot = loro
        .export(loro::ExportMode::Snapshot)
        .map_err(|e| DocError::Server(anyhow::anyhow!("exporting a snapshot: {e}")))?;
    let key = state
        .keys()
        .current(&mut tx, WorkspaceId::from_uuid(workspace))
        .await?;
    let sealed = key.encrypt(&context(doc, head, true), &snapshot)?;
    sqlx::query(
        "INSERT INTO document_snapshots (doc_id, workspace_id, through_seq, data)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (doc_id) DO UPDATE
             SET through_seq = excluded.through_seq, data = excluded.data, created_at = now()",
    )
    .bind(doc)
    .bind(workspace)
    .bind(head)
    .bind(sealed)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM document_updates WHERE doc_id = $1 AND seq <= $2")
        .bind(doc)
        .bind(head)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE documents SET snapshot_seq = $2 WHERE id = $1")
        .bind(doc)
        .bind(head)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::debug!(%doc, through = head, "compacted");
    Ok(())
}
