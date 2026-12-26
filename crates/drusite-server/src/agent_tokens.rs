// SPDX-License-Identifier: AGPL-3.0-or-later

//! Agent tokens that carry their key (docs/security/e2ee.md §6.9): how an agent uses an end-to-end
//! encrypted workspace through this server's own `/mcp`, with one copy of the notes, the sealed
//! one here.
//!
//! The person's app makes the token: 32 random bytes it never sends here. From them it derives a
//! signing and an encryption key pair (`drusite_e2ee::token`), certifies the signing key with the
//! account's key, wraps each chosen encrypted workspace's current key to the encryption key, and
//! sends only the token's lookup hash, the certificate and the wraps
//! (`POST /api/v1/agent-tokens`).
//!
//! On each MCP request with the token, [`unlock`] derives the private keys from the token
//! presented. Reading a document opens the wrap, walks the epoch chain back as far as the
//! document needs, and opens its entries, checking each one's signature as a device does. Writing
//! seals and signs with the token's own keys, and the server checks the entry like any device's.
//! The keys and the plaintext live in this request's memory only: nothing readable is written to
//! the database, the object store or the logs, and nothing is kept between requests. If a key
//! can't be unwrapped, the call fails: nothing falls back to anything readable.
//!
//! The rest of the routes: listing a person's agents (tokens and browser-connected ones), changing
//! what one may do without making a new token, and revoking it, which deletes its wraps at once
//! and replaces the keys of the workspaces it could read.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_crdt::{Page, Workspace};
use drusite_e2ee::SymKey;
use drusite_e2ee::entry::{EntryHeader, EntryKind, ParsedEntry, seal_entry};
use drusite_e2ee::identity::{DeviceCertificate, SigningPublic};
use drusite_e2ee::token::TokenKeys;
use drusite_e2ee::wrap::{WrapPurpose, container_context, unwrap_key};
use drusite_mcp::{Activity, Agent, Change, Hit, ToolError, ToolResult};
use drusite_model::{PageId, UserId};
use drusite_proto::DocKind;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::e2ee::B64;
use crate::policy::Role;
use crate::sync::sealed;
use crate::sync::store::{self, DocError, Sealing, Writer};

/// A wrapped 32-byte key's length.
const WRAPPED_LEN: usize = 2 + drusite_e2ee::wrap::ENCAPPED_LEN + 32 + 16;
/// The client ID of a token made on the account page or in the app.
pub const TOKEN_CLIENT: &str = "drusite-agent-token";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/agent-tokens", get(list).post(make))
        .route("/api/v1/agent-tokens/{id}", patch(change).delete(revoke))
        .route("/api/v1/agent-tokens/{id}/rotate", post(rotate))
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

fn server<E: std::fmt::Display>(e: E) -> ToolError {
    ToolError::Server(e.to_string())
}

fn doc_error(e: DocError) -> ToolError {
    match e {
        DocError::Forbidden => ToolError::Forbidden("not allowed".to_owned()),
        DocError::NotFound => ToolError::NotFound("no such page".to_owned()),
        DocError::Invalid(m) => ToolError::Invalid(m),
        DocError::StaleEpoch => {
            ToolError::Invalid("the workspace's key changed while this ran; try again".to_owned())
        }
        other => ToolError::Server(other.to_string()),
    }
}

// ---- The token's keys, for one request -----------------------------------------------------

/// What a token unlocks for the one request it came with: its keys, derived from its secret.
/// Never stored; dropped (and wiped) with the request.
pub struct Unlocked {
    pub grant: Uuid,
    keys: TokenKeys,
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unlocked")
            .field("grant", &self.grant)
            .finish_non_exhaustive()
    }
}

/// The raw 32 bytes of an access token's text (`dra_…`).
fn secret_of(token: &str) -> Option<Zeroizing<Vec<u8>>> {
    let body = token.strip_prefix("dra_")?;
    let raw = Zeroizing::new(URL_SAFE_NO_PAD.decode(body).ok()?);
    (raw.len() == drusite_e2ee::token::SECRET_LEN).then_some(raw)
}

/// The keys `token` (the grant's live access token, already checked) carries, if its person's app
/// made it with keys. A token whose keys don't match its certificate unlocks nothing.
pub async fn unlock(
    state: &AppState,
    grant: Uuid,
    token: &str,
) -> Result<Option<Arc<Unlocked>>, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT t.certificate, a.signing_public FROM e2ee_token_certificates t
         JOIN e2ee_account_keys a ON a.user_id = t.user_id AND a.version = t.version
         WHERE t.grant_id = $1",
    )
    .bind(grant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let Some((certificate, account)) = row else {
        return Ok(None);
    };
    let Some(secret) = secret_of(token) else {
        return Ok(None);
    };
    let keys = TokenKeys::derive(&secret).map_err(internal)?;
    let account: [u8; 32] = account
        .as_slice()
        .try_into()
        .map_err(|_| internal("a stored signing key isn't 32 bytes"))?;
    let cert = DeviceCertificate::verify(&certificate, &SigningPublic(account))
        .map_err(|_| internal("an agent token's certificate doesn't verify"))?;
    if cert.signing != keys.signing.public()
        || &cert.encryption != keys.encryption.public()
        || cert.device != *grant.as_bytes()
    {
        tracing::warn!(%grant, "an agent token's keys don't match its certificate");
        return Ok(None);
    }
    Ok(Some(Arc::new(Unlocked { grant, keys })))
}

/// The request's unlocked keys, if its token carries any.
pub fn unlocked(agent: &Agent) -> Option<&Unlocked> {
    agent.unlock.as_ref()?.downcast_ref::<Unlocked>()
}

/// A container's keys, as far as a token holds them: the current epoch, and the key of each epoch
/// from the newest it holds back to the first. Wiped when dropped.
struct ContainerKeys {
    current: u32,
    epochs: BTreeMap<u32, SymKey>,
}

impl ContainerKeys {
    fn at(&self, epoch: u32) -> ToolResult<&SymKey> {
        self.epochs.get(&epoch).ok_or_else(no_key)
    }

    fn current(&self) -> ToolResult<(u32, &SymKey)> {
        Ok((self.current, self.at(self.current)?))
    }
}

fn no_key() -> ToolError {
    ToolError::Forbidden(
        "this token doesn't hold the workspace's current key: it changed since the token was \
         made, and none of its person's devices has given it the new one yet. Open Drusite on \
         one of them; if that doesn't help, rotate the token there (Settings → Agents)"
            .to_owned(),
    )
}

/// Opens the token's newest wrap of `container`, and walks the epoch chain back from it.
async fn container_keys(
    conn: &mut PgConnection,
    unlocked: &Unlocked,
    ws: Uuid,
    container: Uuid,
) -> ToolResult<ContainerKeys> {
    let rows: Vec<(i32, Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT e.epoch, e.chain, k.wrapped FROM e2ee_container_epochs e
         LEFT JOIN e2ee_token_keys k
             ON k.container = e.container AND k.epoch = e.epoch AND k.grant_id = $3
         WHERE e.container = $1 AND e.workspace_id = $2
         ORDER BY e.epoch DESC",
    )
    .bind(container)
    .bind(ws)
    .bind(unlocked.grant)
    .fetch_all(&mut *conn)
    .await
    .map_err(server)?;
    let Some(current) = rows.first().map(|r| r.0) else {
        return Err(no_key());
    };
    let current = u32::try_from(current).map_err(server)?;
    let mut epochs = BTreeMap::new();
    // Newest first: each epoch's key comes from the chain of the one after it, or else from the
    // token's own wrap of it. Epochs newer than the newest wrap stay without a key.
    let mut from_chain: Option<SymKey> = None;
    for (epoch, chain, wrapped) in &rows {
        let epoch = u32::try_from(*epoch).map_err(server)?;
        let key = match (from_chain.take(), wrapped) {
            (Some(k), _) => k,
            (None, Some(w)) => {
                let context =
                    container_context(container.as_bytes(), epoch, unlocked.grant.as_bytes(), 0);
                // Fails closed: a wrap that doesn't open gives nothing, and nothing else is tried.
                unwrap_key(
                    &unlocked.keys.encryption,
                    WrapPurpose::ContainerToToken,
                    &context,
                    w,
                )
                .map_err(|_| no_key())?
            }
            (None, None) => continue,
        };
        if epoch > 1 && !chain.is_empty() {
            from_chain =
                drusite_e2ee::wrap::chain_open(&key, container.as_bytes(), epoch, chain).ok();
        }
        epochs.insert(epoch, key);
    }
    Ok(ContainerKeys { current, epochs })
}

// ---- Reading ---------------------------------------------------------------------------------

/// Checks the signers of a document's entries, as a device does: each device's (or token's)
/// certificate, against its person's account key.
#[derive(Default)]
struct Signers(HashMap<Uuid, Option<SigningPublic>>);

impl Signers {
    async fn get(
        &mut self,
        conn: &mut PgConnection,
        device: Uuid,
    ) -> ToolResult<Option<SigningPublic>> {
        if let Some(k) = self.0.get(&device) {
            return Ok(*k);
        }
        let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT d.certificate, a.signing_public FROM e2ee_device_keys d
             JOIN e2ee_account_keys a ON a.user_id = d.user_id AND a.version = d.version
             WHERE d.grant_id = $1
             UNION ALL
             SELECT t.certificate, a.signing_public FROM e2ee_token_certificates t
             JOIN e2ee_account_keys a ON a.user_id = t.user_id AND a.version = t.version
             WHERE t.grant_id = $1",
        )
        .bind(device)
        .fetch_all(&mut *conn)
        .await
        .map_err(server)?;
        let found = rows.into_iter().find_map(|(cert, account)| {
            let account: [u8; 32] = account.as_slice().try_into().ok()?;
            let c = DeviceCertificate::verify(&cert, &SigningPublic(account)).ok()?;
            (c.device == *device.as_bytes()).then_some(c.signing)
        });
        self.0.insert(device, found);
        Ok(found)
    }
}

/// An encrypted document's Loro parts, opened in memory.
pub struct Opened {
    pub workspace: Uuid,
    pub parts: Vec<Zeroizing<Vec<u8>>>,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("workspace", &self.workspace)
            .field("parts", &self.parts.len())
            .finish()
    }
}

impl Opened {
    pub fn parts(&self) -> Vec<&[u8]> {
        self.parts.iter().map(|p| p.as_slice()).collect()
    }
}

/// Opens encrypted document `doc` (of kind `kind`: "page" or "workspace") with the token's keys,
/// as `user` may see it. `None` when there's no such document of that kind here.
pub async fn open(
    state: &AppState,
    unlocked: &Unlocked,
    user: UserId,
    doc: Uuid,
    kind: &str,
) -> ToolResult<Option<Opened>> {
    // Row-level security first: what the person can't see, the token can't either.
    let mut tx = state.db().as_user_consistent(user).await.map_err(server)?;
    let row: Option<(Uuid, String, bool)> =
        sqlx::query_as("SELECT workspace_id, kind, encrypted FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_optional(&mut *tx)
            .await
            .map_err(server)?;
    let Some((ws, stored, true)) = row else {
        return Ok(None);
    };
    if stored != kind {
        return Ok(None);
    }
    let container = sealed::container_of(&mut tx, doc, ws)
        .await
        .map_err(doc_error)?;
    if container != ws {
        return Err(ToolError::Forbidden(
            "that page is private, or shared with only some people: an agent token reads only \
             what everyone in the workspace can"
                .to_owned(),
        ));
    }
    let snapshot: Option<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT through_seq, data FROM document_snapshots WHERE doc_id = $1 AND workspace_id = $2",
    )
    .bind(doc)
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await
    .map_err(server)?;
    let from = snapshot.as_ref().map_or(0, |s| s.0);
    let updates: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT data FROM document_updates
         WHERE doc_id = $1 AND workspace_id = $2 AND seq > $3 AND replaced_at IS NULL ORDER BY seq",
    )
    .bind(doc)
    .bind(ws)
    .bind(from)
    .fetch_all(&mut *tx)
    .await
    .map_err(server)?;
    tx.commit().await.map_err(server)?;

    let mut sys = state.db().as_system().await.map_err(server)?;
    let keys = container_keys(&mut sys, unlocked, ws, container).await?;
    let mut signers = Signers::default();
    let doc_kind = if kind == "workspace" {
        DocKind::Workspace
    } else {
        DocKind::Page
    };
    let mut parts = Vec::new();
    for entry in snapshot.iter().map(|s| &s.1).chain(updates.iter()) {
        match open_entry(
            &mut sys,
            &keys,
            &mut signers,
            ws,
            doc,
            doc_kind,
            container,
            entry,
        )
        .await
        {
            Ok(loro) => parts.push(loro),
            Err(Bad::Key(e)) => return Err(e),
            // As a device quarantines an entry it can't trust: left out, never read.
            Err(Bad::Entry(why)) => {
                tracing::warn!(%doc, why, "an agent token left out an entry it couldn't trust");
            }
        }
    }
    sys.commit().await.map_err(server)?;
    Ok(Some(Opened {
        workspace: ws,
        parts,
    }))
}

enum Bad {
    /// No key for it: the whole read fails.
    Key(ToolError),
    /// It doesn't check out: left out.
    Entry(&'static str),
}

#[allow(clippy::too_many_arguments)]
async fn open_entry(
    conn: &mut PgConnection,
    keys: &ContainerKeys,
    signers: &mut Signers,
    ws: Uuid,
    doc: Uuid,
    kind: DocKind,
    container: Uuid,
    bytes: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Bad> {
    let entry = ParsedEntry::parse(bytes).map_err(|_| Bad::Entry("not a sealed entry"))?;
    let h = &entry.header;
    if h.workspace != *ws.as_bytes()
        || h.document != *doc.as_bytes()
        || h.document_kind != sealed::kind_byte(kind)
        || h.container != *container.as_bytes()
    {
        return Err(Bad::Entry("sealed for another document"));
    }
    let signer = signers
        .get(conn, Uuid::from_bytes(h.device))
        .await
        .map_err(Bad::Key)?
        .ok_or(Bad::Entry("its device isn't certified"))?;
    entry
        .verify(&signer)
        .map_err(|_| Bad::Entry("its signature doesn't verify"))?;
    let key = keys.at(h.epoch).map_err(Bad::Key)?;
    let doc_key =
        drusite_e2ee::key::document_key(key, container.as_bytes(), h.epoch, doc.as_bytes());
    let loro = Zeroizing::new(
        entry
            .open(&doc_key)
            .map_err(|_| Bad::Entry("it doesn't open"))?,
    );
    if h.kind == EntryKind::Update {
        let carried =
            drusite_crdt::blob_peers(&loro).map_err(|_| Bad::Entry("not a Loro update"))?;
        if !carried.iter().all(|p| h.peers.binary_search(p).is_ok()) {
            return Err(Bad::Entry("it carries changes it doesn't declare"));
        }
    }
    Ok(loro)
}

/// The workspace document, opened with the token's keys.
pub async fn workspace(
    state: &AppState,
    unlocked: &Unlocked,
    user: UserId,
    ws: Uuid,
) -> ToolResult<Workspace> {
    let opened = open(state, unlocked, user, ws, "workspace")
        .await?
        .ok_or_else(|| ToolError::NotFound("no such workspace".to_owned()))?;
    Ok(Workspace::load_all(&opened.parts())?)
}

/// A page, opened with the token's keys.
pub async fn page(
    state: &AppState,
    unlocked: &Unlocked,
    user: UserId,
    ws: Uuid,
    page: Uuid,
) -> ToolResult<Page> {
    let opened = open(state, unlocked, user, page, "page")
        .await?
        .filter(|o| o.workspace == ws)
        .ok_or_else(|| ToolError::NotFound("that page hasn't reached the server yet".to_owned()))?;
    Ok(Page::load_all(&opened.parts())?)
}

/// Whether the token holds a key of `ws` at all.
pub async fn holds(state: &AppState, unlocked: &Unlocked, ws: Uuid) -> ToolResult<bool> {
    let mut tx = state.db().as_system().await.map_err(server)?;
    let held: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM e2ee_token_keys WHERE grant_id = $1 AND workspace_id = $2)",
    )
    .bind(unlocked.grant)
    .bind(ws)
    .fetch_one(&mut *tx)
    .await
    .map_err(server)?;
    tx.commit().await.map_err(server)?;
    Ok(held)
}

/// Search, for an encrypted workspace: every page the token can open is opened and scanned, in
/// this request, and dropped. No index or embedding is made or kept.
pub async fn search(
    state: &AppState,
    unlocked: &Unlocked,
    user: UserId,
    ws: Uuid,
    query: &str,
    only: Option<&[PageId]>,
    limit: usize,
) -> ToolResult<Vec<Hit>> {
    /// The most pages one search opens.
    const MAX_PAGES: usize = 5_000;
    /// The most different words one search looks for: each is looked for in every block.
    const MAX_TERMS: usize = 200;
    // Each word once, in the order given.
    let mut seen = std::collections::HashSet::new();
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| seen.insert(t.clone()))
        .take(MAX_TERMS + 1)
        .collect();
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    if terms.len() > MAX_TERMS {
        return Err(ToolError::Invalid(format!(
            "search for at most {MAX_TERMS} different words at a time"
        )));
    }
    let tree = workspace(state, unlocked, user, ws).await?;
    let mut scored: Vec<(usize, Hit)> = Vec::new();
    let nodes = tree.pages()?;
    let wanted = nodes
        .into_iter()
        .filter(|n| only.is_none_or(|o| o.contains(&n.id)));
    for node in wanted.take(MAX_PAGES) {
        let title = node.title.to_lowercase();
        let page = match self::page(state, unlocked, user, ws, *node.id.as_uuid()).await {
            Ok(p) => p,
            // A private page, or one that hasn't synced: not in the results.
            Err(ToolError::Forbidden(_) | ToolError::NotFound(_)) => continue,
            Err(e) => return Err(e),
        };
        let blocks = page.blocks().unwrap_or_default();
        // Each block's text, and the same in lower case to look in.
        let texts: Vec<(drusite_model::BlockId, String, String)> = blocks
            .iter()
            .map(|b| {
                let text = b.text();
                let lower = text.to_lowercase();
                (b.id, text, lower)
            })
            .collect();
        let found = |t: &String| {
            title.contains(t.as_str()) || texts.iter().any(|(_, _, s)| s.contains(t.as_str()))
        };
        if !terms.iter().all(found) {
            continue;
        }
        let score = terms.iter().filter(|t| title.contains(t.as_str())).count() * 10
            + texts
                .iter()
                .map(|(_, _, s)| terms.iter().filter(|t| s.contains(t.as_str())).count())
                .sum::<usize>();
        let first = texts.iter().find(|(_, _, s)| s.contains(terms[0].as_str()));
        scored.push((
            score,
            Hit {
                page: node.id,
                block: first.map(|(id, _, _)| *id),
                title: node.title.clone(),
                snippet: first
                    .map(|(_, s, _)| s.chars().take(200).collect())
                    .unwrap_or_default(),
            },
        ));
    }
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    Ok(scored.into_iter().take(limit).map(|(_, h)| h).collect())
}

// ---- Writing ---------------------------------------------------------------------------------

/// Seals `loro` for `doc` with the token's keys: signed by the token, sealed under the
/// container's current epoch.
fn seal(
    unlocked: &Unlocked,
    keys: &ContainerKeys,
    ws: Uuid,
    container: Uuid,
    doc: Uuid,
    kind: DocKind,
    loro: &[u8],
) -> ToolResult<Vec<u8>> {
    let (epoch, key) = keys.current()?;
    let doc_key = drusite_e2ee::key::document_key(key, container.as_bytes(), epoch, doc.as_bytes());
    let header = EntryHeader {
        kind: EntryKind::Update,
        workspace: *ws.as_bytes(),
        document: *doc.as_bytes(),
        document_kind: sealed::kind_byte(kind),
        container: *container.as_bytes(),
        epoch,
        device: *unlocked.grant.as_bytes(),
        through_seq: 0,
        peers: drusite_crdt::blob_peers(loro).map_err(server)?,
    };
    seal_entry(
        &header,
        &doc_key,
        &unlocked.keys.signing,
        loro,
        None,
        &mut drusite_e2ee::OsRandom,
    )
    .map_err(server)
}

/// Saves a tool call's change to encrypted workspace `ws`, sealed and signed by the token, and
/// records what it did with its summary sealed under the workspace's key.
pub async fn save(
    state: &AppState,
    unlocked: &Unlocked,
    agent: &Agent,
    user: UserId,
    ws: Uuid,
    change: Change,
    activity: Activity,
) -> ToolResult<()> {
    let mut sys = state.db().as_system().await.map_err(server)?;
    let keys = container_keys(&mut sys, unlocked, ws, ws).await?;
    sys.commit().await.map_err(server)?;
    // Before anything is written: the token must hold the current key.
    keys.current()?;
    let writer = Writer::agent(unlocked.grant);
    let origin = Uuid::now_v7();
    let sealing = Sealing {
        protocol2: true,
        encrypted: true,
        create_keys: Vec::new(),
        everyone: None,
    };
    for (page, snapshot) in &change.created {
        let id = *page.as_uuid();
        let entry = seal(unlocked, &keys, ws, ws, id, DocKind::Page, snapshot)?;
        store::open_with(
            state,
            user,
            writer,
            id,
            ws,
            DocKind::Page,
            &entry,
            origin,
            None,
            &sealing,
        )
        .await
        .map_err(doc_error)?;
    }
    let mut tx = state.db().as_user(user).await.map_err(server)?;
    let updates = change
        .pages
        .iter()
        .map(|(p, u)| (*p.as_uuid(), DocKind::Page, u))
        .chain(
            change
                .workspace
                .as_ref()
                .map(|u| (ws, DocKind::Workspace, u)),
        );
    for (doc, kind, update) in updates {
        let container = sealed::container_of(&mut tx, doc, ws)
            .await
            .map_err(doc_error)?;
        if container != ws {
            return Err(ToolError::Forbidden(
                "an agent token can't change private pages".to_owned(),
            ));
        }
        let entry = seal(unlocked, &keys, ws, container, doc, kind, update)?;
        sealed::append(&mut tx, user, writer, doc, ws, kind, &entry, Some(origin))
            .await
            .map_err(doc_error)?;
    }
    record(&mut tx, &keys, agent, user, ws, &activity).await?;
    tx.commit().await.map_err(server)?;
    Ok(())
}

/// Records an agent call in an encrypted workspace, its summary sealed with the workspace's key.
async fn record(
    conn: &mut PgConnection,
    keys: &ContainerKeys,
    agent: &Agent,
    user: UserId,
    ws: Uuid,
    activity: &Activity,
) -> ToolResult<()> {
    let id = Uuid::now_v7();
    let (epoch, key) = keys.current()?;
    let summary = drusite_e2ee::token::seal_summary(
        key,
        ws.as_bytes(),
        epoch,
        id.as_bytes(),
        &activity.summary,
        &mut drusite_e2ee::OsRandom,
    )
    .map_err(server)?;
    let effects = serde_json::to_value(&activity.effects).map_err(server)?;
    // What a member's device undoes: sealed now, while the key is here, so nobody can put
    // something else in its place later.
    let sealed_effects = drusite_e2ee::token::seal_effects(
        key,
        ws.as_bytes(),
        epoch,
        id.as_bytes(),
        &effects.to_string(),
        &mut drusite_e2ee::OsRandom,
    )
    .map_err(server)?;
    sqlx::query(
        "INSERT INTO agent_activity (id, workspace_id, user_id, grant_id, agent_name, tool,
             summary, effects, e2ee, sealed_effects)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, true, $9)",
    )
    .bind(id)
    .bind(ws)
    .bind(user.as_uuid())
    .bind(agent.grant)
    .bind(&agent.name)
    .bind(&activity.tool)
    .bind(summary)
    .bind(effects)
    .bind(sealed_effects)
    .execute(&mut *conn)
    .await
    .map_err(server)?;
    Ok(())
}

/// Publishes a page of an encrypted workspace through a token, or takes it down: the server keeps
/// a readable copy of that one page, which is what publishing it means, and the share is written
/// into the workspace document (sealed) for the person's devices to show.
pub async fn share(
    state: &AppState,
    unlocked: &Unlocked,
    agent: &Agent,
    user: UserId,
    ws: Uuid,
    page: Uuid,
    request: &drusite_mcp::ShareRequest,
) -> ToolResult<crate::publish::ShareState> {
    use crate::publish::{Actor, ShareChange};
    let actor = Actor {
        user,
        agent: Some(crate::policy::AgentRights {
            publish: agent.access.publish,
        }),
    };
    let auth_error = |e: AuthError| match e {
        AuthError::NotFound => ToolError::NotFound("no such page".to_owned()),
        AuthError::Forbidden(_, m) => ToolError::Forbidden(m.to_owned()),
        AuthError::BadRequest(_, m) => ToolError::Invalid(m),
        other => ToolError::Server(other.to_string()),
    };
    let mut tree = workspace(state, unlocked, user, ws).await?;
    let id = PageId::from_uuid(page);
    if tree.is_trashed(id)? {
        return Err(ToolError::Invalid(
            "this page is in the trash; restore it to publish it".to_owned(),
        ));
    }
    let share = match request {
        drusite_mcp::ShareRequest::Publish {
            include_subpages,
            allow_search_engines,
        } => {
            if *include_subpages == Some(true) {
                return Err(ToolError::Invalid(
                    "in an end-to-end encrypted workspace an agent publishes one page at a \
                     time; publish the subpages from Drusite, or one by one"
                        .to_owned(),
                ));
            }
            let share = crate::publish::publish(
                state,
                actor,
                ws,
                page,
                ShareChange {
                    include_subpages: Some(false),
                    allow_indexing: *allow_search_engines,
                    ..ShareChange::default()
                },
            )
            .await
            .map_err(auth_error)?;
            // The readable copy of this one page.
            let node = tree
                .pages()?
                .into_iter()
                .find(|n| n.id == id)
                .ok_or_else(|| ToolError::NotFound("no such page".to_owned()))?;
            let content = self::page(state, unlocked, user, ws, page).await?;
            let (blocks, shapes) = if content.is_canvas() {
                (Vec::new(), content.shapes()?)
            } else {
                (content.blocks()?, Vec::new())
            };
            let copy = drusite_model::published::PublishedCopy {
                nodes: vec![drusite_model::published::CopyNode {
                    id,
                    parent: node.parent,
                    title: node.title.clone(),
                    children: Vec::new(),
                    kind: node.kind,
                    properties: node.properties.clone(),
                }],
                pages: vec![drusite_model::published::CopyPage { id, blocks, shapes }],
                trashed: false,
            };
            let json = serde_json::to_value(&copy).map_err(server)?;
            let mut tx = state.db().as_user(user).await.map_err(server)?;
            sqlx::query(
                "INSERT INTO published_copies (page_id, workspace_id, copy, updated_by)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (page_id) DO UPDATE
                     SET copy = excluded.copy, updated_by = excluded.updated_by, updated_at = now()",
            )
            .bind(page)
            .bind(ws)
            .bind(json)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(server)?;
            tx.commit().await.map_err(server)?;
            share
        }
        drusite_mcp::ShareRequest::Unpublish => crate::publish::unpublish(state, actor, ws, page)
            .await
            .map_err(auth_error)?,
    };
    // Into the workspace document, sealed, as the publishing device would.
    let wanted = share.url.as_ref().map(|url| drusite_crdt::ShareMirror {
        url: url.clone(),
        include_subpages: share.include_subpages,
        allow_indexing: share.allow_indexing,
        expires_at: share.expires_at,
        has_password: share.has_password,
    });
    let mut change = Change::default();
    if tree.share(id)? != wanted {
        let before = tree.version();
        tree.set_share(id, wanted.as_ref())?;
        change.workspace = Some(tree.export_updates(&before)?);
    }
    let summary = match (request, &share.url) {
        (drusite_mcp::ShareRequest::Unpublish, _) => "Took a page off the web".to_owned(),
        (_, Some(_)) => "Published a page to the web".to_owned(),
        _ => "Changed how a page is published".to_owned(),
    };
    save(
        state,
        unlocked,
        agent,
        user,
        ws,
        change,
        Activity {
            tool: "publish_page".to_owned(),
            summary,
            effects: Vec::new(),
        },
    )
    .await?;
    Ok(share)
}

// ---- Making, listing, changing and revoking tokens ------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedKey {
    workspace: Uuid,
    container: Uuid,
    epoch: u32,
    wrapped: B64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewToken {
    /// The token's ID, the app's choice (a new UUID): its certificate names it.
    id: Uuid,
    name: String,
    days: u32,
    #[serde(default)]
    write: bool,
    #[serde(default)]
    journal: bool,
    #[serde(default)]
    publish: bool,
    #[serde(default)]
    delete: bool,
    workspaces: Vec<Uuid>,
    /// BLAKE3 of the token's text, which is how it's looked up. The token never comes here.
    token_hash: B64,
    /// Its last few characters, to tell it apart in lists.
    #[serde(default)]
    token_hint: String,
    /// For encrypted workspaces: the token's certificate, by its person's account key at
    /// `account_version`, and each one's current key wrapped to it.
    #[serde(default)]
    certificate: Option<B64>,
    /// Which encrypted workspaces it's for, signed by the same key (apps from 0.14.1), for the
    /// devices that give it their next keys.
    #[serde(default)]
    scope: Option<B64>,
    #[serde(default)]
    account_version: u32,
    #[serde(default)]
    keys: Vec<SealedKey>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Made {
    id: Uuid,
    mcp_url: String,
    /// Unix milliseconds.
    expires_at: i64,
}

fn ms(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

/// Refuses an agent asking to manage agents: only the person's own devices may.
async fn a_persons_device(auth: &Authenticated) -> Result<(), AuthError> {
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can only read",
        ));
    }
    Ok(())
}

/// A token's secret parts as the app sends them: its ID, its hash, and for encrypted workspaces
/// its certificate and each one's key wrapped to it.
struct Keyed<'a> {
    id: Uuid,
    token_hash: &'a [u8],
    token_hint: &'a str,
    certificate: Option<&'a [u8]>,
    scope: Option<&'a [u8]>,
    account_version: u32,
    keys: &'a [SealedKey],
}

/// What a token entry is, apart from its secret: kept as it is when the token is rotated.
struct Entry {
    name: String,
    access: drusite_mcp::Access,
    until: OffsetDateTime,
    created: OffsetDateTime,
}

/// Checks a token's keys for the `encrypted` workspaces it may use: a certificate by this
/// person's current account key, for this token, and a wrap of each one's current key, which
/// they hold.
async fn check_keys(
    tx: &mut PgConnection,
    me: Uuid,
    body: &Keyed<'_>,
    encrypted: &[Uuid],
) -> Result<(), AuthError> {
    if body.token_hash.len() != 32 {
        return Err(AuthError::bad("bad_token", "that isn't a token's hash"));
    }
    if body.token_hint.len() > 4
        || !body
            .token_hint
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(AuthError::bad(
            "bad_token",
            "a token's hint is at most its last 4 characters",
        ));
    }
    if encrypted.is_empty() {
        return Ok(());
    }
    let cert = body
        .certificate
        .ok_or_else(|| AuthError::bad("no_keys", "an encrypted workspace's token needs its key"))?;
    let version = i32::try_from(body.account_version)
        .map_err(|_| AuthError::bad("bad_keys", "no such key version"))?;
    let signing: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT signing_public FROM e2ee_account_keys WHERE user_id = $1 AND version = $2
           AND version = (SELECT max(version) FROM e2ee_account_keys WHERE user_id = $1)",
    )
    .bind(me)
    .bind(version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let signing: [u8; 32] = signing
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| AuthError::bad("bad_keys", "that isn't your account's current key"))?;
    let checked = DeviceCertificate::verify(cert, &SigningPublic(signing))
        .map_err(|_| AuthError::bad("bad_keys", "the token's certificate doesn't verify"))?;
    if checked.user != *me.as_bytes()
        || checked.device != *body.id.as_bytes()
        || !checked.agent
        || checked.account_version != body.account_version
    {
        return Err(AuthError::bad(
            "bad_keys",
            "the certificate isn't this token's",
        ));
    }
    if let Some(scope) = body.scope {
        let said = drusite_e2ee::token::Scope::verify(scope, &SigningPublic(signing))
            .map_err(|_| AuthError::bad("bad_keys", "the token's workspaces aren't signed"))?;
        if said.user != checked.user
            || said.token != checked.device
            || said.account_version != checked.account_version
            || !encrypted
                .iter()
                .all(|w| said.workspaces.contains(w.as_bytes()))
        {
            return Err(AuthError::bad(
                "bad_keys",
                "the token is signed for other workspaces",
            ));
        }
    }
    for ws in encrypted {
        let Some(k) = body.keys.iter().find(|k| k.workspace == *ws) else {
            return Err(AuthError::bad(
                "no_keys",
                "a chosen encrypted workspace has no key",
            ));
        };
        if k.container != *ws || k.wrapped.0.len() != WRAPPED_LEN {
            return Err(AuthError::bad("bad_keys", "that isn't the workspace's key"));
        }
        let current: Option<i32> = sqlx::query_scalar(
            "SELECT max(epoch) FROM e2ee_container_epochs WHERE container = $1 AND workspace_id = $1",
        )
        .bind(ws)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        let holds: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM e2ee_container_keys
                            WHERE container = $1 AND epoch = $2 AND user_id = $3)",
        )
        .bind(ws)
        .bind(current)
        .bind(me)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if current.and_then(|c| u32::try_from(c).ok()) != Some(k.epoch) || !holds {
            return Err(AuthError::bad(
                "stale_key",
                "the workspace's key changed; try again once this device has the new one",
            ));
        }
    }
    Ok(())
}

/// Stores a checked token: its grant, its hash, and for encrypted workspaces its certificate and
/// wraps. Inside the caller's transaction.
async fn insert(
    state: &AppState,
    tx: &mut PgConnection,
    auth: &Authenticated,
    body: &Keyed<'_>,
    entry: &Entry,
    encrypted: &[Uuid],
) -> Result<(), AuthError> {
    let me = *auth.user.as_uuid();
    sqlx::query(
        "INSERT INTO oauth_grants (id, user_id, client_id, scope, dpop_jkt, auth_method,
             device_name, idle_expires_at, absolute_expires_at, resource, access, client_name,
             created_at, token_hint)
         VALUES ($1, $2, $3, $4, NULL,
                 (SELECT auth_method FROM oauth_grants WHERE id = $9), '', $5, $5, $6, $7, $8, $10,
                 $11)",
    )
    .bind(body.id)
    .bind(me)
    .bind(TOKEN_CLIENT)
    .bind(scope_of(&entry.access))
    .bind(entry.until)
    .bind(crate::auth::oauth::mcp_resource(state))
    .bind(serde_json::to_value(&entry.access).map_err(internal)?)
    .bind(&entry.name)
    .bind(auth.grant.0)
    .bind(entry.created)
    .bind(body.token_hint)
    .execute(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AuthError::bad("taken", "that token ID is taken")
        }
        other => internal(other),
    })?;
    sqlx::query("INSERT INTO access_tokens (token_hash, grant_id, expires_at) VALUES ($1, $2, $3)")
        .bind(body.token_hash)
        .bind(body.id)
        .bind(entry.until)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    if encrypted.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO e2ee_token_certificates (grant_id, user_id, version, certificate, made_by, scope)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(body.id)
    .bind(me)
    .bind(i32::try_from(body.account_version).unwrap_or_default())
    .bind(body.certificate)
    .bind(auth.grant.0)
    .bind(body.scope)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    for k in body
        .keys
        .iter()
        .filter(|k| encrypted.contains(&k.workspace))
    {
        sqlx::query(
            "INSERT INTO e2ee_token_keys (grant_id, workspace_id, container, epoch, wrapped, wrapped_by)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(body.id)
        .bind(k.workspace)
        .bind(k.container)
        .bind(i32::try_from(k.epoch).unwrap_or_default())
        .bind(&k.wrapped.0)
        .bind(auth.grant.0)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    Ok(())
}

/// `POST /api/v1/agent-tokens`: a token the person's app made, for an agent that can't sign in
/// with a browser. For an end-to-end encrypted workspace it brings the workspace's key, wrapped
/// to the token's own key; the server checks every part and keeps none of it readable.
async fn make(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<NewToken>,
) -> Result<Json<Made>, AuthError> {
    a_persons_device(&auth).await?;
    let agents = &state.config().agents;
    if !agents.enabled {
        return Err(AuthError::bad(
            "agents_off",
            "agents can't connect to this server",
        ));
    }
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(AuthError::bad(
            "bad_name",
            "give the agent a name of up to 100 characters",
        ));
    }
    if body.days == 0 || body.days > agents.max_token_days {
        return Err(AuthError::BadRequest(
            "bad_days",
            format!("a token lasts from 1 to {} days", agents.max_token_days),
        ));
    }
    let user = auth.user;
    let me = *user.as_uuid();
    let theirs = crate::sync::store::workspaces_with_encryption(&state, user)
        .await
        .map_err(internal)?;
    let mut chosen: Vec<Uuid> = Vec::new();
    let mut encrypted: Vec<Uuid> = Vec::new();
    for w in &body.workspaces {
        let Some((id, _, e2ee, _)) = theirs.iter().find(|t| t.0 == *w) else {
            return Err(AuthError::bad(
                "not_a_member",
                "that isn't one of your workspaces",
            ));
        };
        if !chosen.contains(id) {
            chosen.push(*id);
            if *e2ee {
                encrypted.push(*id);
            }
        }
    }
    if chosen.is_empty() {
        return Err(AuthError::bad(
            "no_workspace",
            "choose at least one workspace",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::auth::tokens::hold_grant(&mut tx, user, auth.grant).await?;
    let keyed = Keyed {
        id: body.id,
        token_hash: &body.token_hash.0,
        token_hint: &body.token_hint,
        certificate: body.certificate.as_ref().map(|c| c.0.as_slice()),
        scope: body.scope.as_ref().map(|s| s.0.as_slice()),
        account_version: body.account_version,
        keys: &body.keys,
    };
    check_keys(&mut tx, me, &keyed, &encrypted).await?;
    let access = drusite_mcp::Access {
        write: body.write,
        journal: body.write && body.journal,
        publish: body.write && body.publish,
        delete: body.write && body.delete,
        workspaces: Some(
            chosen
                .iter()
                .copied()
                .map(drusite_model::WorkspaceId::from_uuid)
                .collect(),
        ),
    };
    let until = OffsetDateTime::now_utc() + Duration::days(i64::from(body.days));
    insert(
        &state,
        &mut tx,
        &auth,
        &keyed,
        &Entry {
            name: name.chars().take(100).collect(),
            access,
            until,
            created: OffsetDateTime::now_utc(),
        },
        &encrypted,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(grant = %body.id, %user, encrypted = encrypted.len(), "agent token made");
    for ws in &encrypted {
        // The other members' devices see that it can read their workspace.
        crate::sync::keywork::nudge(&state, *ws).await;
    }
    Ok(Json(Made {
        id: body.id,
        mcp_url: crate::auth::oauth::mcp_resource(&state),
        expires_at: ms(until),
    }))
}

fn scope_of(access: &drusite_mcp::Access) -> &'static str {
    match (access.write, access.journal) {
        (false, _) => "read",
        (true, false) => "read write",
        (true, true) => "read write journal",
    }
}

/// One of the person's agents, as Settings → Agents lists it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentView {
    id: Uuid,
    name: String,
    /// `token` (made on the account page or in the app), or `oauth` (connected in a browser).
    kind: &'static str,
    access: drusite_mcp::Access,
    /// The encrypted workspaces it holds a key of.
    encrypted_workspaces: Vec<Uuid>,
    /// It doesn't say which those are in a way devices can check (made by an app before 0.14.1), so
    /// they give it no new keys: it stops working once a workspace's key is replaced.
    unsigned: bool,
    /// A token's last few characters, as the app sent them; empty if not known.
    token_hint: String,
    created_at: i64,
    last_used_at: Option<i64>,
    expires_at: i64,
    /// It ran out (it's listed until it's swept, so the person sees why it stopped).
    expired: bool,
}

type AgentRow = (
    Uuid,
    String,
    String,
    Option<serde_json::Value>,
    OffsetDateTime,
    Option<OffsetDateTime>,
    OffsetDateTime,
    Vec<Uuid>,
    String,
    bool,
);

/// `GET /api/v1/agent-tokens`: the person's agents through this server that aren't revoked,
/// those that ran out too.
async fn list(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<Vec<AgentView>>, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let rows: Vec<AgentRow> = sqlx::query_as(
        "SELECT g.id, g.client_name, g.client_id, g.access, g.created_at, g.last_used_at,
                g.absolute_expires_at,
                coalesce((SELECT array_agg(DISTINCT k.workspace_id) FROM e2ee_token_keys k
                          WHERE k.grant_id = g.id), '{}'),
                g.token_hint,
                EXISTS (SELECT 1 FROM e2ee_token_certificates t
                        WHERE t.grant_id = g.id AND t.scope IS NULL)
         FROM oauth_grants g
         WHERE g.user_id = $1 AND g.resource = $2 AND g.revoked_at IS NULL
         ORDER BY g.created_at DESC",
    )
    .bind(auth.user.as_uuid())
    .bind(crate::auth::oauth::mcp_resource(&state))
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(id, name, client, access, created, used, expires, keyed, hint, unsigned)| {
                    AgentView {
                        id,
                        name,
                        kind: if client == TOKEN_CLIENT {
                            "token"
                        } else {
                            "oauth"
                        },
                        access: access
                            .and_then(|a| serde_json::from_value(a).ok())
                            .unwrap_or_else(drusite_mcp::Access::read_only),
                        encrypted_workspaces: keyed,
                        unsigned,
                        token_hint: hint,
                        created_at: ms(created),
                        last_used_at: used.map(ms),
                        expires_at: ms(expires),
                        expired: expires <= OffsetDateTime::now_utc(),
                    }
                },
            )
            .collect(),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Permissions {
    write: bool,
    #[serde(default)]
    journal: bool,
    #[serde(default)]
    publish: bool,
    #[serde(default)]
    delete: bool,
}

/// `PATCH /api/v1/agent-tokens/{id}`: what one of the person's agents may do, changed without a
/// new token. It takes effect on the agent's next call: every call reads it afresh.
async fn change(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(body): Json<Permissions>,
) -> Result<Json<drusite_mcp::Access>, AuthError> {
    a_persons_device(&auth).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let current: Option<Option<serde_json::Value>> = sqlx::query_scalar(
        "SELECT access FROM oauth_grants
         WHERE id = $1 AND user_id = $2 AND resource = $3 AND revoked_at IS NULL FOR UPDATE",
    )
    .bind(id)
    .bind(auth.user.as_uuid())
    .bind(crate::auth::oauth::mcp_resource(&state))
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(current) = current else {
        return Err(AuthError::NotFound);
    };
    let mut access: drusite_mcp::Access = current
        .and_then(|a| serde_json::from_value(a).ok())
        .unwrap_or_else(drusite_mcp::Access::read_only);
    access.write = body.write;
    access.journal = body.write && body.journal;
    access.publish = body.write && body.publish;
    access.delete = body.write && body.delete;
    sqlx::query("UPDATE oauth_grants SET access = $2, scope = $3 WHERE id = $1")
        .bind(id)
        .bind(serde_json::to_value(&access).map_err(internal)?)
        .bind(scope_of(&access))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(grant = %id, "an agent's permissions changed");
    Ok(Json(access))
}

/// `DELETE /api/v1/agent-tokens/{id}`: revokes one of the person's agents at once.
async fn revoke(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AuthError> {
    a_persons_device(&auth).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let theirs: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM oauth_grants WHERE id = $1 AND user_id = $2 AND resource = $3)",
    )
    .bind(id)
    .bind(auth.user.as_uuid())
    .bind(crate::auth::oauth::mcp_resource(&state))
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if !theirs {
        return Err(AuthError::NotFound);
    }
    crate::auth::tokens::revoke_grant(&state, crate::auth::tokens::GrantId(id), "disconnected")
        .await?;
    Ok(Json(serde_json::json!({ "status": "revoked" })))
}

/// A new secret for a token, as the app made it: its new ID and hash, and for encrypted
/// workspaces its new certificate and keys.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rotation {
    id: Uuid,
    token_hash: B64,
    #[serde(default)]
    token_hint: String,
    #[serde(default)]
    certificate: Option<B64>,
    #[serde(default)]
    scope: Option<B64>,
    #[serde(default)]
    account_version: u32,
    #[serde(default)]
    keys: Vec<SealedKey>,
}

/// `POST /api/v1/agent-tokens/{id}/rotate`: a new secret for one of the person's tokens. The
/// entry keeps its name, what it may do, its workspaces, when it was made and when it runs out;
/// the old secret stops working in the same transaction. For an end-to-end encrypted workspace
/// the app made new key pairs, a new certificate and new wraps, as for a new token, and the old
/// token's wraps go and the workspace's key is due to be replaced, as when one is disconnected:
/// whoever copied the old secret can't read what's written after.
async fn rotate(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(old): Path<Uuid>,
    Json(body): Json<Rotation>,
) -> Result<Json<Made>, AuthError> {
    a_persons_device(&auth).await?;
    if !state.config().agents.enabled {
        return Err(AuthError::bad(
            "agents_off",
            "agents can't connect to this server",
        ));
    }
    let me = *auth.user.as_uuid();
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::auth::tokens::hold_grant(&mut tx, auth.user, auth.grant).await?;
    let row: Option<(
        String,
        Option<serde_json::Value>,
        OffsetDateTime,
        OffsetDateTime,
    )> = sqlx::query_as(
        "SELECT client_name, access, created_at, absolute_expires_at FROM oauth_grants
             WHERE id = $1 AND user_id = $2 AND resource = $3 AND client_id = $4
               AND revoked_at IS NULL AND absolute_expires_at > now()
             FOR UPDATE",
    )
    .bind(old)
    .bind(me)
    .bind(crate::auth::oauth::mcp_resource(&state))
    .bind(TOKEN_CLIENT)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some((name, access, created, until)) = row else {
        // An agent that signed in in a browser has no secret here to replace.
        return Err(AuthError::NotFound);
    };
    let access: drusite_mcp::Access = access
        .and_then(|a| serde_json::from_value(a).ok())
        .unwrap_or_else(drusite_mcp::Access::read_only);
    // The new secret carries the keys the old one did: of the encrypted workspaces it held a key
    // of (and is still allowed).
    let named: Vec<Uuid> = access
        .workspaces
        .iter()
        .flatten()
        .map(|w| *w.as_uuid())
        .collect();
    let encrypted: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT workspace_id FROM e2ee_token_keys WHERE grant_id = $1")
            .bind(old)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|w| named.contains(w))
            .collect();
    let keyed = Keyed {
        id: body.id,
        token_hash: &body.token_hash.0,
        token_hint: &body.token_hint,
        certificate: body.certificate.as_ref().map(|c| c.0.as_slice()),
        scope: body.scope.as_ref().map(|s| s.0.as_slice()),
        account_version: body.account_version,
        keys: &body.keys,
    };
    check_keys(&mut tx, me, &keyed, &encrypted).await?;
    insert(
        &state,
        &mut tx,
        &auth,
        &keyed,
        &Entry {
            name,
            access,
            until,
            created,
        },
        &encrypted,
    )
    .await?;
    sqlx::query(
        "UPDATE oauth_grants SET revoked_at = now(), revoked_reason = 'rotated'
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(old)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    for sql in [
        "DELETE FROM access_tokens WHERE grant_id = $1",
        "DELETE FROM refresh_tokens WHERE grant_id = $1",
    ] {
        sqlx::query(sql)
            .bind(old)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    let mut nudge = forget(&mut tx, old).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(old = %old, grant = %body.id, encrypted = encrypted.len(), "agent token rotated");
    nudge.extend(encrypted);
    nudge.sort_unstable();
    nudge.dedup();
    for ws in nudge {
        crate::sync::keywork::nudge(&state, ws).await;
    }
    Ok(Json(Made {
        id: body.id,
        mcp_url: crate::auth::oauth::mcp_resource(&state),
        expires_at: ms(until),
    }))
}

/// A token was revoked or ran out: its wraps go at once, and the keys of the workspaces it could
/// read are due to be replaced, in case it was copied with the database. Inside the caller's
/// transaction; returns the workspaces whose members to nudge.
pub async fn forget(conn: &mut PgConnection, grant: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    let ws: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT workspace_id FROM e2ee_token_keys WHERE grant_id = $1
         ORDER BY workspace_id",
    )
    .bind(grant)
    .fetch_all(&mut *conn)
    .await?;
    for w in &ws {
        crate::sync::keywork::rotation_due(conn, *w)
            .await
            .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    }
    // After the keys' lock: a device replacing one meanwhile may just have wrapped it to the token.
    sqlx::query("DELETE FROM e2ee_token_keys WHERE grant_id = $1")
        .bind(grant)
        .execute(&mut *conn)
        .await?;
    Ok(ws)
}

/// The members of `ws`'s live agent tokens with keys there, for the members' list: id, name,
/// whose, and whether it may edit (up to its person's role).
pub async fn readers_of(
    conn: &mut PgConnection,
    ws: Uuid,
) -> Result<Vec<(Uuid, String, Uuid, bool)>, sqlx::Error> {
    let rows: Vec<(Uuid, String, Uuid, Option<serde_json::Value>, String)> = sqlx::query_as(
        "SELECT g.id, g.client_name, g.user_id, g.access, m.role
         FROM oauth_grants g
         JOIN workspace_members m ON m.workspace_id = $1 AND m.user_id = g.user_id
         WHERE g.revoked_at IS NULL AND g.absolute_expires_at > now()
           AND EXISTS (SELECT 1 FROM e2ee_token_keys k WHERE k.grant_id = g.id AND k.workspace_id = $1)
         ORDER BY g.created_at",
    )
    .bind(ws)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, user, access, role)| {
            let write = access
                .and_then(|a| serde_json::from_value::<drusite_mcp::Access>(a).ok())
                .is_some_and(|a| a.write);
            (id, name, user, write && role != "viewer")
        })
        .collect())
}

/// Whether `role` lets the person change a workspace: what an agent's edit needs too.
pub fn may_edit(role: Option<Role>) -> bool {
    matches!(role, Some(Role::Owner | Role::Editor))
}
