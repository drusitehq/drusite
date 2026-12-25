// SPDX-License-Identifier: AGPL-3.0-or-later

//! Workspaces of this device that aren't open, going up beside the open one.
//!
//! The open workspace syncs both ways. The others only send: whatever the server doesn't have of
//! them goes up, so a server that lost its data gets every workspace back without each being
//! opened. What's new there is fetched when a workspace is opened, so nothing here imports.
//!
//! One document at a time is subscribed to, given what the server lacks, and let go, a few at
//! once ([`AT_ONCE`]), so thousands of pages neither hold up the open workspace nor stay
//! subscribed.

use std::collections::{HashMap, VecDeque};

use drusite_crdt::VersionVector;
use drusite_model::{PageId, WorkspaceId};
use drusite_proto::{ClientMessage, DocKind as WireKind, Push, Subscribed, client_message};
use uuid::Uuid;

use crate::api::ApiError;
use crate::engine::Core;
use crate::store::DocKind;
use crate::workspaces::Elsewhere;
use crate::{Error, Result};

/// How many documents wait for an answer at once.
const AT_ONCE: usize = 32;
/// How many documents one call looks at, so the core isn't held for long.
const A_CALL: usize = 64;
/// Asks for none of a document's entries: this device only sends.
const NOTHING: u64 = u64::MAX;

/// What's left to send.
#[derive(Debug, Default)]
pub(crate) struct Others {
    queue: VecDeque<(WorkspaceId, Uuid, WireKind)>,
    /// The workspace being sent.
    there: Option<Elsewhere>,
    there_id: Option<WorkspaceId>,
    waiting: HashMap<Uuid, Waiting>,
}

/// A document subscribed to, waiting for the server's answer.
#[derive(Debug)]
struct Waiting {
    ws: WorkspaceId,
    kind: WireKind,
    encrypted: bool,
    /// The server was thought to have it.
    on_server: bool,
    create_version: Option<VersionVector>,
    /// What was pushed, as which push, waiting for its `Ack`.
    pushed: Option<(u64, VersionVector)>,
}

fn corrupt(e: ApiError) -> Error {
    Error::Corrupt(e.message)
}

impl Core {
    /// Whether `doc` is a document of a workspace that isn't open, being sent.
    pub(super) fn is_elsewhere(&self, doc: Uuid) -> bool {
        self.sync
            .as_ref()
            .and_then(|s| s.others.as_ref())
            .is_some_and(|o| o.waiting.contains_key(&doc))
    }

    /// The next documents to send of the workspaces that aren't open, once the open one's own
    /// document is in step. They don't wait for one that can't sync until it has its keys.
    pub(super) fn sync_others(&mut self) -> Result<Vec<ClientMessage>> {
        let ws = *self.workspace.id().as_uuid();
        let Some(session) = &self.sync else {
            return Ok(Vec::new());
        };
        let ready = session.subscribed.get(&ws).is_some_and(|s| s.ready);
        if session.joining.is_some()
            || (!ready && !self.workspace.is_guest() && !self.waits_for_keys())
        {
            return Ok(Vec::new());
        }
        let mut others = match self.sync.as_mut().and_then(|s| s.others.take()) {
            Some(o) => o,
            None => self.others_to_send()?,
        };
        let result = self.send_others(&mut others);
        let more = result.as_ref().is_ok_and(|(_, more)| *more);
        if others.queue.is_empty() {
            others.there = None;
            others.there_id = None;
        }
        if let Some(session) = self.sync.as_mut() {
            session.others = Some(others);
        }
        // More to look at, after whoever waits for the core has had it.
        if more && let Some(notify) = &self.on_change {
            notify();
        }
        result.map(|(out, _)| out)
    }

    /// Every document of the workspaces that aren't open that the server may lack something of.
    fn others_to_send(&mut self) -> Result<Others> {
        let account = self.store.account_workspaces()?;
        let mut others = Others::default();
        for ws in self.store.workspaces()? {
            if ws == self.workspace.id() {
                continue;
            }
            let id = ws.to_string();
            let role = account.iter().find(|(a, _, _)| *a == id).map(|a| &a.2);
            let on_server = self.store.sync_state(&id)?.on_server;
            match role.map(String::as_str) {
                Some("owner" | "editor") => {}
                Some(_) => continue,
                // It was on the server and this account doesn't have it now: what became of it is
                // asked when it's opened.
                None if on_server => continue,
                None => {}
            }
            let docs = self.store.unsent_docs(&id)?;
            if docs.is_empty() {
                continue;
            }
            // A workspace nobody ever used stays here.
            if !on_server && role.is_none() {
                let mut there = self.elsewhere(ws).map_err(corrupt)?;
                let nothing = self
                    .visit(&mut there, |core| {
                        Ok(core.workspace.is_guest()
                            || (crate::workspaces::is_unnamed(&core.workspace)
                                && core.is_untouched()?))
                    })
                    .map_err(corrupt)?;
                if nothing {
                    continue;
                }
            }
            for (doc, kind) in docs {
                if let Ok(doc) = doc.parse() {
                    let kind = match kind {
                        DocKind::Workspace => WireKind::Workspace,
                        DocKind::Tree => WireKind::Tree,
                        DocKind::Page => WireKind::Page,
                    };
                    others.queue.push_back((ws, doc, kind));
                }
            }
        }
        Ok(others)
    }

    /// Looks at the next documents. Answers what to send, and whether there are more to look at
    /// before an answer comes.
    fn send_others(&mut self, others: &mut Others) -> Result<(Vec<ClientMessage>, bool)> {
        let mut out = Vec::new();
        for _ in 0..A_CALL {
            if others.waiting.len() >= AT_ONCE {
                return Ok((out, false));
            }
            let Some(&(ws, doc, kind)) = others.queue.front() else {
                return Ok((out, false));
            };
            // An encrypted workspace, or a restricted tree, is on the server before what's in it:
            // that's sealed with the key it has there.
            let first = others
                .waiting
                .values()
                .any(|w| w.ws == ws && w.kind != WireKind::Page && w.encrypted && !w.on_server);
            if first {
                return Ok((out, false));
            }
            others.queue.pop_front();
            if others.there_id != Some(ws) {
                others.there = Some(self.elsewhere(ws).map_err(corrupt)?);
                others.there_id = Some(ws);
            }
            let Some(there) = others.there.as_mut() else {
                return Ok((out, false));
            };
            let made = self
                .visit(there, |core| Ok(core.other_subscription(doc, kind)?))
                .map_err(corrupt)?;
            match made {
                Sending::Subscribe(made) => {
                    let (message, waiting) = *made;
                    others.waiting.insert(doc, waiting);
                    out.push(message);
                }
                Sending::Nothing => {}
                // Encrypted, and this device doesn't hold the keys: none of it can go.
                Sending::Locked => others.queue.retain(|(w, _, _)| *w != ws),
            }
        }
        Ok((out, true))
    }

    /// Subscribes to `doc` of the visited workspace, if the server may lack something of it.
    fn other_subscription(&mut self, doc: Uuid, kind: WireKind) -> Result<Sending> {
        let key = doc.to_string();
        let state = self.store.sync_state(&key)?;
        if kind == WireKind::Page {
            let page = PageId::from_uuid(doc);
            // A page of a tree the server doesn't have can't go before the tree.
            if let Some(tree) = self.workspace.restricted_tree_of(page)
                && !self.store.sync_state(&tree.to_string())?.on_server
            {
                return Ok(Sending::Nothing);
            }
            // An account's own document goes up when its workspace is opened.
            if !self.workspace.all_pages().contains(&page)
                && self
                    .store
                    .load_page(page)
                    .is_ok_and(|(p, _)| p.is_account())
            {
                return Ok(Sending::Nothing);
            }
        }
        if state.on_server
            && let Some((version, _)) = self.local_changes(doc, kind, &state.server_vv)?
            && state.server_vv.includes_vv(&version)
        {
            self.store.all_sent(&key)?;
            return Ok(Sending::Nothing);
        }
        let Some(mut sealing) = self.sealing(None)? else {
            return Ok(Sending::Locked);
        };
        let (message, sub) = self.subscription(doc, kind, &mut sealing, Some(NOTHING))?;
        // Nothing to offer: a tree this person couldn't edit.
        if !state.on_server && sub.create_version.is_none() {
            return Ok(Sending::Nothing);
        }
        Ok(Sending::Subscribe(Box::new((
            message,
            Waiting {
                ws: self.workspace.id(),
                kind,
                encrypted: sub.encrypted,
                on_server: state.on_server,
                create_version: sub.create_version,
                pushed: None,
            },
        ))))
    }

    /// The server answered a subscription to a document of a workspace that isn't open: push
    /// what it lacks, or let go.
    pub(super) fn other_subscribed(
        &mut self,
        doc: Uuid,
        s: &Subscribed,
    ) -> Result<Vec<ClientMessage>> {
        let Some(mut others) = self.sync.as_mut().and_then(|x| x.others.take()) else {
            return Ok(Vec::new());
        };
        let result = self.answer_other(&mut others, doc, s);
        if let Some(session) = self.sync.as_mut() {
            session.others = Some(others);
        }
        let mut out = result?;
        out.extend(self.sync_others()?);
        Ok(out)
    }

    fn answer_other(
        &mut self,
        others: &mut Others,
        doc: Uuid,
        s: &Subscribed,
    ) -> Result<Vec<ClientMessage>> {
        let key = doc.to_string();
        let Some(mut waiting) = others.waiting.remove(&doc) else {
            return Ok(Vec::new());
        };
        let (ws, kind) = (waiting.ws, waiting.kind);
        if others.there_id != Some(ws) {
            others.there = Some(self.elsewhere(ws).map_err(corrupt)?);
            others.there_id = Some(ws);
        }
        let Some(there) = others.there.as_mut() else {
            return Ok(Vec::new());
        };
        // Offered sealed, and the server says it isn't: nothing goes. What became of it is found
        // out when its workspace is opened.
        if waiting.encrypted && !s.encrypted {
            if kind == WireKind::Workspace {
                others.queue.retain(|(w, _, _)| *w != ws);
            }
            return Ok(vec![unsubscribe(doc)]);
        }
        // The server lost this page: it's offered.
        if waiting.on_server
            && !s.created
            && !s.encrypted
            && s.version.is_empty()
            && kind == WireKind::Page
        {
            self.store.forget_docs(&[key])?;
            self.visit(there, |core| Ok(core.offer_files_of(doc, kind)?))
                .map_err(corrupt)?;
            others.queue.push_front((ws, doc, kind));
            return Ok(vec![unsubscribe(doc)]);
        }
        let mut state = self.store.sync_state(&key)?;
        if kind == WireKind::Workspace
            && !state.on_server
            && let Some(notify) = &self.on_change
        {
            // Its files, which waited for it, can go up.
            notify();
        }
        state.on_server = true;
        if !s.version.is_empty() {
            state.server_vv = VersionVector::decode(&s.version)
                .map_err(|e| Error::Corrupt(format!("the server's version: {e}")))?;
        } else if s.created
            && let Some(version) = &waiting.create_version
        {
            state.server_vv.merge(version);
        }
        self.store.set_sync_state(&key, &state)?;
        if s.created {
            self.store.sent(&key, crate::trash::now_ms())?;
            crate::e2ee::key_taken(&mut self.store, &doc).map_err(corrupt)?;
        }
        if s.created && kind == WireKind::Workspace {
            self.now_the_accounts(ws)?;
        }
        // The server had an encrypted one after all, with a key of its own that this device
        // takes when it opens the workspace: what's here goes up then.
        if s.encrypted && !s.created && !waiting.on_server {
            if kind != WireKind::Page {
                others.queue.retain(|(w, _, _)| *w != ws);
            }
            return Ok(vec![unsubscribe(doc)]);
        }
        if !s.writable {
            return Ok(vec![unsubscribe(doc)]);
        }
        let push = self
            .visit(there, |core| {
                let Some((version, updates)) = core.local_changes(doc, kind, &state.server_vv)?
                else {
                    return Ok(None);
                };
                if state.server_vv.includes_vv(&version) {
                    return Ok(None);
                }
                let update = if s.encrypted {
                    let container = core.container_of(doc);
                    let Some(sealer) =
                        crate::e2ee::Sealer::load(&core.store)?.filter(|s| s.holds(&container))
                    else {
                        return Ok(Some(None));
                    };
                    sealer.seal(ws.as_uuid(), &container, &doc, kind, &updates, None)?
                } else {
                    updates
                };
                Ok(Some(Some((version, update))))
            })
            .map_err(corrupt)?;
        let (version, update) = match push {
            Some(Some(p)) => p,
            // Its key isn't here (yet): it goes when its workspace is opened.
            Some(None) => return Ok(vec![unsubscribe(doc)]),
            None => {
                self.store.all_sent(&key)?;
                return Ok(vec![unsubscribe(doc)]);
            }
        };
        let Some(session) = self.sync.as_mut() else {
            return Ok(Vec::new());
        };
        session.next_push += 1;
        let push_id = session.next_push;
        waiting.pushed = Some((push_id, version));
        others.waiting.insert(doc, waiting);
        Ok(vec![ClientMessage::new(client_message::Body::Push(Push {
            doc: doc.as_bytes().to_vec(),
            push_id,
            update,
        }))])
    }

    /// A push for a workspace that isn't open is stored.
    pub(super) fn other_acked(&mut self, push_id: u64) -> Result<Vec<ClientMessage>> {
        let Some(others) = self.sync.as_mut().and_then(|s| s.others.as_mut()) else {
            return Ok(Vec::new());
        };
        let Some(doc) = others
            .waiting
            .iter()
            .find(|(_, w)| w.pushed.as_ref().is_some_and(|(id, _)| *id == push_id))
            .map(|(d, _)| *d)
        else {
            return Ok(Vec::new());
        };
        if let Some(Waiting {
            pushed: Some((_, version)),
            ..
        }) = others.waiting.remove(&doc)
        {
            let key = doc.to_string();
            let mut state = self.store.sync_state(&key)?;
            state.server_vv.merge(&version);
            self.store.set_sync_state(&key, &state)?;
            self.store.sent(&key, crate::trash::now_ms())?;
            self.store.all_sent(&key)?;
        }
        let mut out = vec![unsubscribe(doc)];
        out.extend(self.sync_others()?);
        Ok(out)
    }

    /// The server refused a document of a workspace that isn't open. Without the workspace, none
    /// of it can go: opening it says why.
    pub(super) fn other_refused(&mut self, doc: Uuid) -> Result<Vec<ClientMessage>> {
        if let Some(others) = self.sync.as_mut().and_then(|s| s.others.as_mut())
            && let Some(w) = others.waiting.remove(&doc)
            && w.kind == WireKind::Workspace
        {
            others.queue.retain(|(ws, _, _)| *ws != w.ws);
        }
        self.sync_others()
    }
}

enum Sending {
    Subscribe(Box<(ClientMessage, Waiting)>),
    /// The server has all of it, or this device can't offer it.
    Nothing,
    /// Encrypted, and the keys aren't here.
    Locked,
}

fn unsubscribe(doc: Uuid) -> ClientMessage {
    ClientMessage::new(client_message::Body::Unsubscribe(
        drusite_proto::Unsubscribe {
            doc: doc.as_bytes().to_vec(),
        },
    ))
}
