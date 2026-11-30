// SPDX-License-Identifier: AGPL-3.0-or-later

//! One device's WebSocket.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use drusite_model::UserId;
use std::collections::HashSet;

use drusite_proto::{
    Ack, ClientMessage, DocKind, ErrorCode, MAX_FRAME_BYTES, PeerAuthor, Pong, Push, SUBPROTOCOL,
    SUBPROTOCOL_V1, ServerMessage, Subscribe, Subscribed, Updates, Welcome, client_message,
    server_message::Body,
};
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use super::EVERYTHING;
use super::store::{self, DocError};
use crate::app::AppState;
use crate::auth::Authenticated;
use crate::auth::tokens::{self, GrantId};

/// How often a connection checks its device is still signed in.
const RECHECK: Duration = Duration::from_secs(60);
/// Devices ping every 30 seconds; one silent for this long is gone (a phone that lost its
/// network without closing), so its connection is closed rather than kept forever.
const SILENT_FOR: Duration = Duration::from_secs(150);
/// Close codes (4000–4999 are the application's).
const CLOSE_SIGNED_OUT: u16 = 4001;
/// The person's workspaces or pages changed: reconnect and look again.
const CLOSE_MEMBERSHIP: u16 = 4002;

pub(super) async fn upgrade(
    State(state): State<AppState>,
    auth: Authenticated,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let offered: Vec<String> = headers
        .get_all("sec-websocket-protocol")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|p| p.trim().to_owned())
        .collect();
    // Protocol 2 when the device offers it; protocol 1 devices still sync standard workspaces.
    let protocol = if offered.iter().any(|p| p == SUBPROTOCOL) {
        SUBPROTOCOL
    } else if offered.iter().any(|p| p == SUBPROTOCOL_V1) {
        SUBPROTOCOL_V1
    } else {
        return (
            StatusCode::BAD_REQUEST,
            format!("offer the WebSocket subprotocol {SUBPROTOCOL}"),
        )
            .into_response();
    };
    ws.protocols([protocol])
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            // An agent device reaches only what it was given (docs/phase11.md §6.4).
            let agent = crate::agent_devices::scope_of(&state, auth.grant.0)
                .await
                .ok()
                .flatten();
            let mut connection = Connection {
                agent,
                state,
                user: auth.user,
                grant: auth.grant,
                can_write: auth.can_write(),
                protocol2: protocol == SUBPROTOCOL,
                sent_keys: HashSet::new(),
                sent_certificates: HashSet::new(),
                origin: Uuid::now_v7(),
                subscriptions: HashMap::new(),
                socket,
            };
            if let Err(error) = connection.run().await {
                tracing::debug!(%error, "sync connection ended");
            }
        })
}

#[derive(Debug)]
struct Subscription {
    workspace: Uuid,
    /// The highest sequence number sent (or skipped as this connection's own).
    cursor: i64,
    writable: bool,
    /// The last row of the document's writers (`document_peers`) this device was sent.
    peers: i64,
    /// End-to-end encrypted: entries are sealed, and keys and certificates go with them.
    encrypted: bool,
    kind: DocKind,
    /// The last snapshot this device was told of (its `through_seq`), for an encrypted document.
    compacted_seen: i64,
    /// A standard document of an encrypted workspace: being converted (docs/phase11.md §8), it
    /// may be sealed any time, and then this subscription must end.
    converting: bool,
}

/// The container keys a device gets for `workspace`: its person's, or an agent device's own.
async fn keys_of(
    state: &AppState,
    agent: bool,
    user: UserId,
    grant: Uuid,
    workspace: Uuid,
) -> Result<Vec<drusite_proto::ContainerKey>, DocError> {
    if agent {
        let mut tx = state.db().as_system().await?;
        let keys = super::sealed::agent_keys_for(&mut tx, grant, workspace).await?;
        tx.commit().await?;
        return Ok(keys);
    }
    let mut tx = state.db().as_user(user).await?;
    let keys = super::sealed::keys_for(&mut tx, user, workspace).await?;
    tx.commit().await?;
    Ok(keys)
}

/// Whether an agent device may open `doc`: in a workspace it was given, never its person's own
/// document, and in a restricted tree only if it was given that tree.
async fn agent_may_open(
    state: &AppState,
    scope: &crate::agent_devices::Scope,
    doc: Uuid,
    workspace: Uuid,
    kind: DocKind,
) -> bool {
    if doc == drusite_model::ask::account_document(workspace, scope.user) {
        return false;
    }
    let check = async {
        let mut tx = state.db().as_system().await?;
        let container = if kind == DocKind::Tree {
            Some(doc)
        } else {
            sqlx::query_scalar::<_, Option<Uuid>>(
                "SELECT tree_id FROM documents WHERE id = $1 AND workspace_id = $2",
            )
            .bind(doc)
            .bind(workspace)
            .fetch_optional(&mut *tx)
            .await?
            .flatten()
        };
        let ok = scope
            .may_hold(&mut tx, workspace, container.unwrap_or(workspace))
            .await?;
        tx.commit().await?;
        Ok::<_, DocError>(ok)
    };
    check.await.unwrap_or(false)
}

struct Connection {
    /// An agent device's scope: what it may subscribe to.
    agent: Option<crate::agent_devices::Scope>,
    state: AppState,
    user: UserId,
    grant: GrantId,
    /// The token's scope allows writing.
    can_write: bool,
    /// The device speaks protocol 2: it can take end-to-end encrypted documents.
    protocol2: bool,
    /// Workspaces whose container keys this connection was sent.
    sent_keys: HashSet<Uuid>,
    /// Devices whose certificates this connection was sent.
    sent_certificates: HashSet<Uuid>,
    /// Marks this connection's pushes, so they aren't sent back to it.
    origin: Uuid,
    subscriptions: HashMap<Uuid, Subscription>,
    socket: WebSocket,
}

fn error(code: ErrorCode, message: impl Into<String>, doc: &[u8], push_id: u64) -> ServerMessage {
    ServerMessage::new(Body::Error(drusite_proto::Error {
        code: code as i32,
        message: message.into(),
        doc: doc.to_vec(),
        push_id,
        version: Vec::new(),
    }))
}

fn doc_error(e: &DocError, doc: &[u8], push_id: u64) -> ServerMessage {
    let code = match e {
        DocError::Forbidden => ErrorCode::Forbidden,
        DocError::NotFound => ErrorCode::NotFound,
        DocError::Invalid(_) => ErrorCode::InvalidUpdate,
        DocError::TooLarge => ErrorCode::TooLarge,
        DocError::NeedsUpdate => ErrorCode::NeedsUpdate,
        DocError::Encrypted => ErrorCode::Encrypted,
        DocError::Standard => ErrorCode::Standard,
        DocError::StaleEpoch => ErrorCode::StaleEpoch,
        DocError::BadEntry(_) => ErrorCode::BadEntry,
        DocError::Gap(version) => {
            return ServerMessage::new(Body::Error(drusite_proto::Error {
                code: ErrorCode::MissingDependencies as i32,
                message: e.to_string(),
                doc: doc.to_vec(),
                push_id,
                version: version.clone(),
            }));
        }
        DocError::Server(cause) => {
            tracing::error!(error = format!("{cause:#}"), "sync request failed");
            return error(
                ErrorCode::Internal,
                "something went wrong on the server",
                doc,
                push_id,
            );
        }
    };
    error(code, e.to_string(), doc, push_id)
}

fn uuid(bytes: &[u8]) -> Option<Uuid> {
    Uuid::from_slice(bytes).ok()
}

impl Connection {
    async fn send(&mut self, message: &ServerMessage) -> anyhow::Result<()> {
        self.socket
            .send(Message::Binary(drusite_proto::encode(message).into()))
            .await?;
        Ok(())
    }

    async fn run(&mut self) -> anyhow::Result<()> {
        self.send(&ServerMessage::new(Body::Welcome(Welcome {
            protocol_version: if self.protocol2 { 2 } else { 1 },
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            max_frame_bytes: u32::try_from(MAX_FRAME_BYTES).unwrap_or(u32::MAX),
        })))
        .await?;
        let mut announcements = self.state.hub().subscribe();
        let mut recheck = tokio::time::interval(RECHECK);
        recheck.tick().await;
        let mut heard = tokio::time::Instant::now();
        loop {
            tokio::select! {
                incoming = self.socket.recv() => {
                    heard = tokio::time::Instant::now();
                    match incoming {
                        Some(Ok(Message::Binary(frame))) => self.handle_frame(&frame).await?,
                        Some(Ok(Message::Close(_))) | None => return Ok(()),
                        Some(Ok(_)) => {} // text, ping and pong carry nothing for us
                        Some(Err(e)) => return Err(e.into()),
                    }
                }
                announced = announcements.recv() => {
                    match announced {
                        Ok(doc) if doc == EVERYTHING => self.deliver_all().await?,
                        Ok(doc) if doc == *self.user.as_uuid() => {
                            // This person's access changed: start over, so every subscription
                            // is checked again.
                            let _ = self.socket.send(Message::Close(Some(CloseFrame {
                                code: CLOSE_MEMBERSHIP,
                                reason: "access changed".into(),
                            }))).await;
                            return Ok(());
                        }
                        Ok(doc) => {
                            if self.subscriptions.contains_key(&doc) {
                                self.deliver(doc).await?;
                            }
                        }
                        // Fell behind: some announcements are gone, so check everything.
                        Err(RecvError::Lagged(_)) => self.deliver_all().await?,
                        Err(RecvError::Closed) => return Ok(()),
                    }
                }
                _ = recheck.tick() => {
                    if heard.elapsed() > SILENT_FOR {
                        return Ok(());
                    }
                    if !tokens::grant_is_live(&self.state, self.grant).await.unwrap_or(true) {
                        let _ = self.socket.send(Message::Close(Some(CloseFrame {
                            code: CLOSE_SIGNED_OUT,
                            reason: "signed out".into(),
                        }))).await;
                        return Ok(());
                    }
                }
            }
        }
    }

    async fn handle_frame(&mut self, frame: &[u8]) -> anyhow::Result<()> {
        let message: ClientMessage = match drusite_proto::decode(frame) {
            Ok(m) => m,
            Err(e) => {
                return self
                    .send(&error(ErrorCode::BadRequest, e.to_string(), &[], 0))
                    .await;
            }
        };
        match message.body {
            Some(client_message::Body::Subscribe(s)) => self.subscribe(s).await,
            Some(client_message::Body::Unsubscribe(u)) => {
                if let Some(doc) = uuid(&u.doc) {
                    self.subscriptions.remove(&doc);
                }
                Ok(())
            }
            Some(client_message::Body::Push(p)) => self.push(p).await,
            Some(client_message::Body::BadSnapshot(b)) => self.bad_snapshot(b).await,
            // An agent device does no key work: its person's devices give it its keys.
            Some(client_message::Body::ShareKeys(_) | client_message::Body::Rotate(_))
                if self.agent.is_some() =>
            {
                self.send(&doc_error(&DocError::Forbidden, &[], 0)).await
            }
            Some(client_message::Body::ShareKeys(k)) => {
                match super::keywork::share(&self.state, self.user, self.grant.0, &k).await {
                    Ok(given) => {
                        super::keywork::tell(&self.state, &given).await;
                        Ok(())
                    }
                    // Not about a document: the device carries on syncing.
                    Err(e) => self.send(&doc_error(&e, &[], 0)).await,
                }
            }
            Some(client_message::Body::Rotate(r)) => {
                match super::keywork::rotate(&self.state, self.user, self.grant.0, &r).await {
                    // Everyone, this device included, reconnects to get the new key.
                    Ok(members) => {
                        super::keywork::tell(&self.state, &members).await;
                        Ok(())
                    }
                    Err(e) => self.send(&doc_error(&e, &[], 0)).await,
                }
            }
            Some(client_message::Body::Ping(p)) => {
                self.send(&ServerMessage::new(Body::Pong(Pong { nonce: p.nonce })))
                    .await
            }
            None => {
                self.send(&error(ErrorCode::BadRequest, "empty message", &[], 0))
                    .await
            }
        }
    }

    async fn subscribe(&mut self, s: Subscribe) -> anyhow::Result<()> {
        let (Some(doc), Some(workspace)) = (uuid(&s.doc), uuid(&s.workspace)) else {
            return self
                .send(&error(ErrorCode::BadRequest, "IDs are 16 bytes", &s.doc, 0))
                .await;
        };
        let kind = DocKind::try_from(s.kind).unwrap_or(DocKind::Unspecified);
        if kind == DocKind::Unspecified {
            return self
                .send(&error(ErrorCode::BadRequest, "no document kind", &s.doc, 0))
                .await;
        }
        let scope = self.agent.clone();
        if let Some(scope) = &scope
            && !agent_may_open(&self.state, scope, doc, workspace, kind).await
        {
            return self.send(&doc_error(&DocError::Forbidden, &s.doc, 0)).await;
        }
        let create = if self.can_write {
            s.create.as_slice()
        } else {
            &[]
        };
        let sealing = store::Sealing {
            protocol2: self.protocol2,
            encrypted: s.encrypted && self.protocol2,
            create_keys: s.create_keys.clone(),
        };
        let opened = match store::open_with(
            &self.state,
            self.user,
            store::Writer::app(self.grant.0),
            doc,
            workspace,
            kind,
            create,
            self.origin,
            uuid(&s.tree),
            &sealing,
        )
        .await
        {
            Ok(o) => o,
            Err(e) => return self.send(&doc_error(&e, &s.doc, 0)).await,
        };
        let after = i64::try_from(s.after_seq).unwrap_or(i64::MAX);
        let converting = !opened.encrypted
            && crate::access::is_encrypted(&self.state, opened.workspace)
                .await
                .unwrap_or(false);
        self.subscriptions.insert(
            doc,
            Subscription {
                workspace: opened.workspace,
                cursor: after,
                writable: opened.writable && self.can_write,
                peers: 0,
                encrypted: opened.encrypted,
                kind,
                compacted_seen: 0,
                converting,
            },
        );
        // An encrypted document: the container's keys first, if this connection hasn't had them
        // (a new epoch since, or nothing to catch up on that would carry them).
        if opened.encrypted && !self.sent_keys.contains(&opened.workspace) {
            let keys = keys_of(
                &self.state,
                self.agent.is_some(),
                self.user,
                self.grant.0,
                opened.workspace,
            )
            .await;
            match keys {
                Ok(keys) => {
                    self.sent_keys.insert(opened.workspace);
                    self.send(&ServerMessage::new(Body::Updates(Updates {
                        doc: s.doc.clone(),
                        encrypted: true,
                        keys,
                        ..Updates::default()
                    })))
                    .await?;
                }
                Err(e) => tracing::error!(%doc, error = %e, "keys for an encrypted document"),
            }
        }
        // The catch-up includes the creating snapshot only if the device didn't send it.
        let skip = opened.created.then_some(self.origin);
        let head = self.deliver_from(doc, skip).await?;
        let peers = self.new_peers(doc).await;
        // A device that can write an encrypted document holds all of it: if the server's copy
        // lacks its base, this device is asked for a snapshot that puts it back.
        let compact_wanted = opened.encrypted
            && opened.writable
            && self.can_write
            && self.ask_for_missing_base(doc).await;
        self.send(&ServerMessage::new(Body::Subscribed(Subscribed {
            doc: s.doc,
            head_seq: u64::try_from(head).unwrap_or_default(),
            created: opened.created,
            writable: opened.writable && self.can_write,
            version: opened.version,
            peers,
            encrypted: opened.encrypted,
            compact_wanted,
        })))
        .await?;
        // An encrypted workspace's own document: any key work this device can do. An agent
        // device does none: its person's devices give it its keys.
        if opened.encrypted && doc == workspace && self.agent.is_none() {
            match super::keywork::work_for(&self.state, self.user, workspace).await {
                Ok(work) => {
                    for w in work {
                        self.send(&ServerMessage::new(Body::KeyWork(w))).await?;
                    }
                }
                Err(e) => {
                    tracing::error!(%workspace, error = %e, "key work for an encrypted workspace")
                }
            }
        }
        Ok(())
    }

    async fn push(&mut self, p: Push) -> anyhow::Result<()> {
        let Some(doc) = uuid(&p.doc) else {
            return self
                .send(&error(
                    ErrorCode::BadRequest,
                    "IDs are 16 bytes",
                    &p.doc,
                    p.push_id,
                ))
                .await;
        };
        let Some(sub) = self.subscriptions.get(&doc) else {
            return self
                .send(&error(
                    ErrorCode::NotSubscribed,
                    "subscribe first",
                    &p.doc,
                    p.push_id,
                ))
                .await;
        };
        if !sub.writable {
            return self
                .send(&doc_error(&DocError::Forbidden, &p.doc, p.push_id))
                .await;
        }
        let workspace = sub.workspace;
        if sub.encrypted {
            let kind = sub.kind;
            let stored = async {
                let mut tx = self.state.db().as_user(self.user).await?;
                let stored = super::sealed::append(
                    &mut tx,
                    self.user,
                    store::Writer::app(self.grant.0),
                    doc,
                    workspace,
                    kind,
                    &p.update,
                    Some(self.origin),
                )
                .await?;
                tx.commit().await?;
                Ok::<_, DocError>(stored)
            }
            .await;
            return match stored {
                Ok(stored) => {
                    self.send(&ServerMessage::new(Body::Ack(Ack {
                        doc: p.doc,
                        push_id: p.push_id,
                        seq: u64::try_from(stored.seq).unwrap_or_default(),
                        compact_wanted: stored.compact_wanted,
                    })))
                    .await
                }
                Err(e) => self.send(&doc_error(&e, &p.doc, p.push_id)).await,
            };
        }
        match store::append(
            &self.state,
            self.user,
            store::Writer::app(self.grant.0),
            doc,
            workspace,
            &p.update,
            self.origin,
        )
        .await
        {
            Ok((seq, compact)) => {
                if compact {
                    self.state.hub().request_compaction(doc);
                }
                self.send(&ServerMessage::new(Body::Ack(Ack {
                    doc: p.doc,
                    push_id: p.push_id,
                    seq: u64::try_from(seq).unwrap_or_default(),
                    compact_wanted: false,
                })))
                .await
            }
            Err(e) => self.send(&doc_error(&e, &p.doc, p.push_id)).await,
        }
    }

    async fn deliver_all(&mut self) -> anyhow::Result<()> {
        let docs: Vec<Uuid> = self.subscriptions.keys().copied().collect();
        for doc in docs {
            self.deliver(doc).await?;
        }
        Ok(())
    }

    async fn deliver(&mut self, doc: Uuid) -> anyhow::Result<()> {
        self.deliver_from(doc, Some(self.origin)).await.map(|_| ())
    }

    /// Sends the document's entries after the subscription's cursor; returns the new cursor.
    async fn deliver_from(&mut self, doc: Uuid, skip: Option<Uuid>) -> anyhow::Result<i64> {
        let Some(sub) = self.subscriptions.get(&doc) else {
            return Ok(0);
        };
        let (workspace, after, converting) = (sub.workspace, sub.cursor, sub.converting);
        // Sealed since this device subscribed to it as standard: it subscribes again, as
        // encrypted, and never gets sealed bytes as an update.
        if converting {
            let sealed = async {
                let mut tx = self.state.db().as_system().await?;
                let sealed: bool = sqlx::query_scalar(
                    "SELECT coalesce((SELECT encrypted FROM documents WHERE id = $1), false)",
                )
                .bind(doc)
                .fetch_one(&mut *tx)
                .await?;
                tx.commit().await?;
                Ok::<_, DocError>(sealed)
            }
            .await
            .unwrap_or(false);
            if sealed {
                self.subscriptions.remove(&doc);
                self.send(&doc_error(&DocError::Encrypted, doc.as_bytes(), 0))
                    .await?;
                return Ok(after);
            }
        }
        let (entries, high) =
            match store::entries_after(&self.state, self.user, doc, workspace, after, skip).await {
                Ok(r) => r,
                Err(e) => {
                    self.send(&doc_error(&e, doc.as_bytes(), 0)).await?;
                    return Ok(after);
                }
            };
        if let Some(sub) = self.subscriptions.get_mut(&doc) {
            sub.cursor = sub.cursor.max(high);
        }
        // Keep each frame well under the limit: a big catch-up goes in several messages.
        let mut batch = Vec::new();
        let mut size = 0;
        for entry in entries {
            if size + entry.data.len() > MAX_FRAME_BYTES / 2 && !batch.is_empty() {
                self.send_updates(doc, std::mem::take(&mut batch)).await?;
                size = 0;
            }
            size += entry.data.len();
            batch.push(entry);
        }
        if !batch.is_empty() {
            self.send_updates(doc, batch).await?;
        }
        self.tell_compacted(doc).await?;
        Ok(high)
    }

    /// For an encrypted document compacted past what this device has: the snapshot's header and
    /// sealed version, so the device can check it covers everything (§4.4).
    async fn tell_compacted(&mut self, doc: Uuid) -> anyhow::Result<()> {
        let Some(sub) = self.subscriptions.get(&doc) else {
            return Ok(());
        };
        if !sub.encrypted {
            return Ok(());
        }
        let (seen, cursor) = (sub.compacted_seen, sub.cursor);
        let notice = async {
            let mut tx = self.state.db().as_user(self.user).await?;
            let notice = super::sealed::compacted_notice(&mut tx, doc).await?;
            tx.commit().await?;
            Ok::<_, DocError>(notice)
        }
        .await
        .ok()
        .flatten();
        let Some(notice) = notice else {
            return Ok(());
        };
        let through = i64::try_from(notice.through_seq).unwrap_or_default();
        if through <= seen || through > cursor {
            return Ok(());
        }
        if let Some(sub) = self.subscriptions.get_mut(&doc) {
            sub.compacted_seen = through;
        }
        self.send(&ServerMessage::new(Body::Updates(Updates {
            doc: doc.as_bytes().to_vec(),
            encrypted: true,
            compacted: Some(notice),
            ..Updates::default()
        })))
        .await
    }

    /// See [`super::sealed::ask_for_missing_base`]. A failure only delays the repair.
    async fn ask_for_missing_base(&mut self, doc: Uuid) -> bool {
        let asked = async {
            let mut tx = self.state.db().as_system().await?;
            let asked = super::sealed::ask_for_missing_base(&mut tx, doc).await?;
            tx.commit().await?;
            Ok::<_, DocError>(asked)
        }
        .await;
        asked.unwrap_or_else(|e| {
            tracing::error!(%doc, error = %e, "checking an encrypted document's log is whole");
            false
        })
    }

    /// A device found an encrypted document's snapshot missing changes (§4.4).
    async fn bad_snapshot(&mut self, b: drusite_proto::BadSnapshot) -> anyhow::Result<()> {
        let Some(doc) = uuid(&b.doc) else {
            return Ok(());
        };
        if !self.subscriptions.get(&doc).is_some_and(|s| s.encrypted) {
            return Ok(());
        }
        let through = i64::try_from(b.through_seq).unwrap_or_default();
        let restored = async {
            let mut tx = self.state.db().as_system().await?;
            let restored = super::sealed::bad_snapshot(&mut tx, doc, through).await?;
            tx.commit().await?;
            Ok::<_, DocError>(restored)
        }
        .await;
        if let Err(e) = restored {
            tracing::error!(%doc, error = %e, "restoring a document's log after a bad snapshot");
        }
        Ok(())
    }

    /// Who wrote the document's changes, that this device hasn't been told yet. History is
    /// for owners and editors; row-level security gives a viewer nothing. A failure here only
    /// costs names in history, so it isn't the connection's problem.
    async fn new_peers(&mut self, doc: Uuid) -> Vec<PeerAuthor> {
        let Some(sub) = self.subscriptions.get(&doc) else {
            return Vec::new();
        };
        let after = sub.peers;
        let rows = async {
            let mut tx = self.state.db().as_user(self.user).await?;
            let rows = store::peers_after(&mut tx, doc, after).await?;
            tx.commit().await?;
            Ok::<_, DocError>(rows)
        }
        .await
        .unwrap_or_default();
        if let (Some(sub), Some((last, _, _))) = (self.subscriptions.get_mut(&doc), rows.last()) {
            sub.peers = *last;
        }
        rows.into_iter()
            .map(|(_, peer, author)| PeerAuthor { peer, author })
            .collect()
    }

    async fn send_updates(
        &mut self,
        doc: Uuid,
        entries: Vec<drusite_proto::Entry>,
    ) -> anyhow::Result<()> {
        let peers = self.new_peers(doc).await;
        let Some(sub) = self.subscriptions.get(&doc) else {
            return Ok(());
        };
        let (encrypted, workspace) = (sub.encrypted, sub.workspace);
        let mut keys = Vec::new();
        let mut certificates = Vec::new();
        let mut accounts = Vec::new();
        if encrypted {
            // The container keys first, then the certificates of whoever sealed these entries.
            let new_keys = !self.sent_keys.contains(&workspace);
            let signers: Vec<Uuid> = super::sealed::signers(&entries)
                .into_iter()
                .filter(|d| !self.sent_certificates.contains(d))
                .collect();
            let (agent, user, grant) = (self.agent.is_some(), self.user, self.grant.0);
            let fetched = async {
                let keys = if new_keys {
                    keys_of(&self.state, agent, user, grant, workspace).await?
                } else {
                    Vec::new()
                };
                // Certificates and account keys are public keys, of people this reader shares the
                // workspace with: read as the system (each person's own rows are otherwise theirs).
                let mut sys = self.state.db().as_system().await?;
                let certs = super::sealed::certificates_for(&mut sys, &signers).await?;
                let mut users: Vec<Uuid> = certs
                    .iter()
                    .filter_map(|c| Uuid::from_slice(&c.user).ok())
                    .collect();
                users.sort_unstable();
                users.dedup();
                let accounts = super::keywork::account_keys(&mut sys, &users).await?;
                sys.commit().await?;
                Ok::<_, DocError>((keys, certs, accounts))
            }
            .await;
            match fetched {
                Ok((k, c, a)) => {
                    if new_keys {
                        self.sent_keys.insert(workspace);
                    }
                    self.sent_certificates.extend(signers);
                    keys = k;
                    certificates = c;
                    accounts = a;
                }
                Err(e) => {
                    tracing::error!(%doc, error = %e, "keys and certificates for an encrypted document")
                }
            }
        }
        self.send(&ServerMessage::new(Body::Updates(Updates {
            doc: doc.as_bytes().to_vec(),
            entries,
            peers,
            encrypted,
            keys,
            certificates,
            compacted: None,
            accounts,
        })))
        .await
    }
}
