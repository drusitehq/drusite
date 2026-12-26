// SPDX-License-Identifier: AGPL-3.0-or-later

//! Keeping this device's documents in step with the server: the client side of
//! `drusite-proto`.
//!
//! This is only the logic. It turns server messages into imports and local changes into
//! messages, and never touches a network itself, so the app's driver ([`net`] on native
//! platforms) and the simulation tests can both run it.
//!
//! What it keeps per document, in the store, survives restarts:
//! - the last server log entry imported, so a reconnect asks only for what's new;
//! - every version the server is known to hold (imported from it, or pushed and acknowledged),
//!   so a reconnect pushes exactly what the server may lack. Pushing something twice is
//!   harmless: Loro ignores what it already has.
//!
//! A document is created on the server once, by the subscription that carries its first
//! snapshot; every other copy comes from there.

#[cfg(feature = "net")]
mod copies;
#[cfg(feature = "net")]
mod files;
#[cfg(test)]
mod hostile;
#[cfg(feature = "net")]
pub mod net;
mod others;

use std::collections::{HashMap, HashSet};

use drusite_crdt::{Page, Pair, VersionVector};
use drusite_model::{PageId, WorkspaceId};
use drusite_proto::{
    ClientMessage, DocKind as WireKind, Entry, ErrorCode, Push, ServerMessage, Subscribe,
    client_message, server_message,
};
use uuid::Uuid;

use crate::api::Event;
use crate::engine::{Core, patch_for};
use crate::store::{DocKind, SyncState};
use crate::{Error, Result};

/// How often drivers call [`Core::sync_settle`]. A device that's there has parted two answers well
/// within that.
pub const SETTLE_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// One connection's worth of sync state; a new connection starts a new session.
#[derive(Debug, Default)]
pub struct Session {
    /// Documents subscribed on this connection, and whether this device may write them.
    pub(crate) subscribed: HashMap<Uuid, Subscription>,
    /// Pushes waiting for their `Ack`: the version each one brings the server to.
    in_flight: HashMap<u64, (Uuid, VersionVector)>,
    next_push: u64,
    /// Subscriptions the server hasn't answered, by document, in the order they were sent: whether
    /// each asked for it sealed. One may have been sent over another, when the document's workspace
    /// began to be converted meanwhile; the server answers both.
    unanswered: HashMap<Uuid, std::collections::VecDeque<bool>>,
    /// Documents that may have changed beyond what was pushed: changed locally, or just
    /// subscribed. Only these are looked at for pushing.
    dirty: HashSet<Uuid>,
    /// Joining this workspace from the server in place of this blank device's own.
    joining: Option<Uuid>,
    /// Documents whose push failed on the server, to push again on the next retry tick.
    retry: HashSet<Uuid>,
    /// Encrypted documents the server asked this device to compact (docs/phase11.md §4.4).
    compact: HashSet<Uuid>,
    /// Documents fetched again from their start on this connection, because this device didn't
    /// have something the server did: once each.
    refetched: HashSet<Uuid>,
    /// The server has less than it did when this device last saw it (it was restored from an
    /// older backup): every document of an encrypted workspace was fetched again.
    went_back: bool,
    /// Account documents from another server were looked for (`gather_account_documents`).
    gathered: bool,
    /// The server showed no trace of a page that has also left this person's list, or refused it:
    /// it may be someone else's now. What they can reach is asked again (`Core::take_access_in_doubt`).
    access_in_doubt: bool,
    /// Workspaces of this device that aren't open, going up beside the open one.
    others: Option<others::Others>,
    /// What the server showed, on this connection, as proof that someone turned encryption off, by
    /// container. Checked when it says a document this device seals is readable there.
    turned_off: HashMap<[u8; 16], Vec<u8>>,
}

/// The most proofs one connection keeps: one for each private or shared tree of a workspace.
const MAX_PROOFS: usize = 20_000;

#[derive(Debug)]
pub(crate) struct Subscription {
    kind: WireKind,
    /// The server has answered `Subscribed`.
    pub(crate) ready: bool,
    /// The server has refused it.
    refused: bool,
    pub(crate) writable: bool,
    /// Pushed on this connection, acknowledged or not: the next push starts from here.
    pushed: VersionVector,
    /// The version of the first snapshot this subscription offered to create the document with.
    create_version: Option<VersionVector>,
    /// End-to-end encrypted: entries are sealed (docs/phase11.md §4).
    encrypted: bool,
    /// Encrypted only: what the server is known, on this connection, to hold at a sequence
    /// number (entries it sent, and this device's pushes it stored), until a snapshot through
    /// that far has been checked. A snapshot through `t` must cover these up to `t`, and
    /// nothing after: the log goes on past a snapshot.
    held: Vec<(u64, VersionVector)>,
    /// Encrypted only: fetched from its start, so what came (`seen`) is all the server has.
    from_start: bool,
    /// Every version in the entries that came on this subscription.
    seen: VersionVector,
}

/// What sealing a workspace's documents takes: nothing for a standard one.
#[derive(Default)]
struct Sealing {
    sealer: Option<crate::e2ee::Sealer>,
    /// This account's own document there.
    account: Option<Uuid>,
    /// Which documents may be readable, while the workspace is being converted.
    readable: crate::e2ee::Readable,
}

/// How one document stands with the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocSyncStatus {
    pub doc: String,
    /// The last server log entry imported.
    pub server_seq: u64,
    pub on_server: bool,
    /// Subscribed on the current connection.
    pub subscribed: bool,
    /// The server has answered the subscription.
    pub ready: bool,
    pub writable: bool,
}

/// What to say when the account isn't in the workspace this device has open.
pub const NOT_YOURS: &str = "This account isn't in this workspace on the server. Your notes are \
     safe on this device, but they aren't syncing: sign in with the account they belong to, or ask \
     someone in the workspace to invite you.";

/// What to say while an encrypted workspace can't sync for want of this device's keys.
pub const NO_KEYS: &str = "This workspace is end-to-end encrypted, and this device doesn't have its \
     keys on this server yet, so it isn't syncing. Finish in Settings → Security.";

/// What to say when the server has an encrypted workspace readable, and nothing shows that anyone in
/// it turned encryption off.
pub const NOT_TURNED_OFF: &str = "This workspace is end-to-end encrypted, but your server says it \
     isn't, and nothing shows that an owner turned encryption off. So nothing is sent to it: your \
     notes are safe on this device. If encryption is being turned on, this ends by itself. If an \
     owner is turning it off, they need the newest Drusite app and server. If one did before Drusite \
     0.14, remove the workspace from this device and open it again.";

/// What to say when the server has another key for an encrypted workspace than this device.
pub const OTHER_KEY: &str = "Your server sent a different key for this end-to-end encrypted \
     workspace, and nothing shows it's from someone who has the one on this device. So nothing is \
     sent: your notes are safe on this device. Check with the people in it. To take the server's \
     copy instead, remove the workspace from this device and open it again.";

/// The server refused something that sync can't get past by itself.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("the server refused access to this workspace: {0}")]
    Forbidden(String),
    #[error("The server didn't take this workspace: {0}. Its notes are safe on this device.")]
    Refused(String),
    #[error("{NOT_TURNED_OFF}")]
    NotTurnedOff,
    #[error("{OTHER_KEY}")]
    OtherKey,
    #[error(transparent)]
    Core(#[from] Error),
}

#[allow(clippy::too_many_arguments)]
fn subscribe(
    doc: Uuid,
    workspace: WorkspaceId,
    kind: WireKind,
    after: u64,
    create: Vec<u8>,
    tree: Option<WorkspaceId>,
    encrypted: bool,
    create_keys: Vec<drusite_proto::ContainerKey>,
    everyone: &str,
) -> ClientMessage {
    ClientMessage::new(client_message::Body::Subscribe(Subscribe {
        doc: doc.as_bytes().to_vec(),
        workspace: workspace.as_uuid().as_bytes().to_vec(),
        kind: kind as i32,
        after_seq: after,
        create,
        tree: tree
            .map(|t| t.as_uuid().as_bytes().to_vec())
            .unwrap_or_default(),
        encrypted,
        create_keys,
        everyone: everyone.to_owned(),
    }))
}

/// What a device syncs: see [`Core::workspace_to_join`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Its own workspace.
    Own,
    /// The account's, in place of this blank device's own.
    Take(WorkspaceId),
    /// Neither: this device has notes, and the account has a workspace from elsewhere.
    Conflict,
}

fn choose(mine: WorkspaceId, blank: bool, account: &[(WorkspaceId, bool)]) -> Join {
    if account.is_empty() || account.iter().any(|(id, _)| *id == mine) {
        return Join::Own;
    }
    // A device with notes of its own keeps them: they become another of the account's
    // workspaces.
    if !blank {
        return Join::Own;
    }
    account
        .iter()
        .find(|(_, owned)| *owned)
        .or_else(|| account.first())
        .map_or(Join::Own, |(id, _)| Join::Take(*id))
}

#[cfg(test)]
#[test]
fn a_device_syncs_its_own_workspace_or_takes_the_accounts() {
    let mine = WorkspaceId::new();
    let other = WorkspaceId::new();
    let shared = WorkspaceId::new();
    // The account has nothing yet: this device's becomes its first.
    assert_eq!(choose(mine, false, &[]), Join::Own);
    // The account has this device's.
    assert_eq!(choose(mine, false, &[(mine, true)]), Join::Own);
    // A blank device takes the account's, the one it owns first.
    let account = [(shared, false), (other, true)];
    assert_eq!(choose(mine, true, &account), Join::Take(other));
    // A device with notes of its own adds them as another workspace.
    assert_eq!(choose(mine, false, &account), Join::Own);
}

impl Core {
    /// The workspace this device holds.
    pub fn workspace_id(&self) -> WorkspaceId {
        self.workspace.id()
    }

    /// Whether this device has never synced and holds nothing of its own: it can take its
    /// account's existing workspace instead of its own empty one.
    pub fn is_blank(&self) -> Result<bool> {
        let id = self.workspace.id().to_string();
        if self.store.sync_state(&id)?.on_server {
            return Ok(false);
        }
        // A device that holds other workspaces isn't a new install: an empty one open here was
        // made here, on purpose, and becomes another of the account's. (Taking the account's in
        // its place failed, since the device has that one already, and the new workspace never
        // reached the server.)
        if self.store.workspaces()?.len() > 1 {
            return Ok(false);
        }
        self.is_untouched()
    }

    /// Whether the open workspace holds nothing worth keeping: no pages, or only untitled, empty
    /// ones, and the Welcome page as it was made here (crate::welcome): a new install opens on
    /// that.
    pub(crate) fn is_untouched(&self) -> Result<bool> {
        for node in self.workspace.pages()? {
            let (page, _) = self.store.load_page(node.id)?;
            if self.untouched_welcome(node.id, &node.title, &page) {
                continue;
            }
            if !node.title.is_empty() {
                return Ok(false);
            }
            let blocks = page.blocks()?;
            if blocks.len() > 1 || blocks.iter().any(|b| !b.text().is_empty()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Which workspace to sync, given the account's workspaces on the server as `(id, owned)`:
    /// this device's own (already there, or becoming the account's first), the account's (for a
    /// blank device to take), or neither. The server is asked every time rather than trusting
    /// that this device synced before: if it no longer has this device's workspace (its data
    /// was reset, or this is another account), what this device believed it had is forgotten.
    pub fn workspace_to_join(&mut self, account: &[(WorkspaceId, bool)]) -> Result<Join> {
        // One the person asked to open, which this device doesn't have yet.
        if let Some(wanted) = self.wanted_workspace {
            if account.iter().any(|(id, _)| *id == wanted) {
                return Ok(Join::Take(wanted));
            }
            self.wanted_workspace = None;
        }
        let mine = self.workspace_id();
        if account.iter().any(|(id, _)| *id == mine) {
            return Ok(Join::Own);
        }
        if self.store.sync_state(&mine.to_string())?.on_server {
            self.forget_open_workspace()?;
        }
        let blank = self.is_blank()?;
        Ok(choose(mine, blank, account))
    }

    /// Replaces this blank device's workspace with the account's, from the server's entries for
    /// it. See [`Self::is_blank`].
    pub fn adopt_workspace(&mut self, id: WorkspaceId, entries: &[Entry]) -> Result<()> {
        let wanted = self.wanted_workspace == Some(id);
        if !wanted && !self.is_blank()? {
            return Err(Error::Corrupt(
                "this device already has notes of its own; it can't take another workspace".into(),
            ));
        }
        let parts: Vec<&[u8]> = entries.iter().map(|e| e.data.as_slice()).collect();
        let workspace = drusite_crdt::Workspace::load_all(&parts)?;
        if workspace.id() != id {
            return Err(Error::Corrupt("the server sent another workspace".into()));
        }
        // A blank device's own empty workspace goes; one the person asked to open joins the
        // others here.
        if !wanted || self.is_blank()? {
            self.store.clear()?;
        }
        self.store.set_current(&id.to_string())?;
        self.open.clear();
        self.workspace_at = self.store.create_workspace(&workspace)?;
        self.keep_waiting(&id.to_string(), entries, &workspace.version())?;
        let state = SyncState {
            server_seq: entries.last().map_or(0, |e| e.seq),
            server_vv: workspace.version(),
            on_server: true,
        };
        self.store.set_sync_state(&id.to_string(), &state)?;
        self.workspace = workspace;
        self.wanted_workspace = None;
        self.wanted_trees.clear();
        self.tree_at.clear();
        self.search.reset();
        (self.events)(Event::WorkspaceChanged { workspace: id });
        self.announce_workspace()
            .map_err(|e| Error::Corrupt(e.message))?;
        self.settle_workspace()
            .map_err(|e| Error::Corrupt(e.message))?;
        if let Ok(workspaces) = self.list_workspaces() {
            (self.events)(Event::WorkspacesChanged { workspaces });
        }
        Ok(())
    }

    /// How each document stands with the server, for a sync indicator (and for tests).
    pub fn sync_status(&self) -> Result<Vec<DocSyncStatus>> {
        let mut docs = vec![self.workspace.id().to_string()];
        docs.extend(self.store.docs(DocKind::Page)?);
        let mut out = Vec::new();
        for id in docs {
            let state = self.store.sync_state(&id)?;
            let sub = id
                .parse::<Uuid>()
                .ok()
                .and_then(|u| self.sync.as_ref().and_then(|s| s.subscribed.get(&u)));
            out.push(DocSyncStatus {
                doc: id,
                server_seq: state.server_seq,
                on_server: state.on_server,
                subscribed: sub.is_some(),
                ready: sub.is_some_and(|s| s.ready),
                writable: sub.is_some_and(|s| s.writable),
            });
        }
        Ok(out)
    }

    /// Lets a sync driver know when something changes locally, so it can push.
    pub fn set_change_listener(&mut self, listener: Option<Box<dyn Fn() + Send>>) {
        self.on_change = listener;
    }

    /// Starts a session on a new connection: subscribes to the workspace and every page.
    pub fn sync_start(&mut self) -> Result<Vec<ClientMessage>> {
        self.sync = Some(Session::default());
        let mut out = self.sync_subscribe_missing()?;
        // Nothing the server answers will set the others off then.
        if self.waits_for_keys() {
            out.extend(self.sync_others()?);
        }
        Ok(out)
    }

    /// Records a sign-in: see [`crate::store::Store::sign_in`]. `user` is the account's ID there.
    pub fn signed_in(&mut self, server: &str, token: &str, user: Option<&str>) -> Result<()> {
        if self.store.sign_in(server, token, user)? {
            // Another account's keys are no use here.
            self.store.drop_keys()?;
            return crate::e2ee::forget_proof_keys(&mut self.store)
                .map_err(|e| Error::Corrupt(e.message));
        }
        // The same account on the same server: signing out dropped this device's keys, and with
        // them whatever had come that it couldn't open yet. That comes again.
        for ws in self.store.workspaces()? {
            if crate::e2ee::is_encrypted(&self.store, ws.as_uuid())
                .map_err(|e| Error::Corrupt(e.message))?
            {
                self.store.fetch_again(&ws.to_string())?;
            }
        }
        Ok(())
    }

    /// Notes who this device is signed in as, where the page it runs in holds the sign-in (a
    /// browser). Another account than last time, or a server set up again (which knows the same
    /// person under a new ID): what the last one had is forgotten, and everything here is
    /// offered again.
    pub fn set_account_user(&mut self, user: &str) -> Result<()> {
        let known = self.store.account_user()?;
        if known.as_deref().is_some_and(|k| k != user) {
            self.store.forget_server()?;
            self.store.drop_keys()?;
            crate::e2ee::forget_proof_keys(&mut self.store)
                .map_err(|e| Error::Corrupt(e.message))?;
        }
        if known.as_deref() != Some(user) {
            self.store.set_account_user(user)?;
        }
        Ok(())
    }

    /// Notes the email the page this runs in is signed in with, or that it no longer is. A browser's
    /// core has no account of its own, so without this it takes your other devices for someone else,
    /// and doesn't know who made a row.
    pub fn set_account_email(&mut self, email: Option<&str>) -> Result<()> {
        self.store.set_page_account_email(email)
    }

    /// Forgets what the server had of the open workspace: it doesn't have it (any more).
    fn forget_open_workspace(&mut self) -> Result<()> {
        let ws = self.workspace.id();
        let mut containers = vec![*ws.as_uuid()];
        containers.extend(self.workspace.tree_ids().iter().map(|t| *t.as_uuid()));
        crate::e2ee::start_epochs_again(&mut self.store, &containers)
            .map_err(|e| Error::Corrupt(e.message))?;
        self.store.forget_workspace(&ws.to_string())
    }

    /// The open workspace is end-to-end encrypted and this device doesn't hold the account's keys,
    /// so it can't sync.
    pub fn waits_for_keys(&self) -> bool {
        crate::e2ee::is_encrypted(&self.store, self.workspace.id().as_uuid()).unwrap_or(false)
            && !crate::e2ee::ready(&self.store).unwrap_or(true)
    }

    /// The account's own document of an encrypted workspace (its Ask chats) is named after the
    /// account, and a new server knows the account under another ID. One left from before is
    /// nobody's there: its chats go into the current one, and it never goes up as a page, which
    /// the workspace's other members could read.
    fn gather_account_documents(&mut self) -> Result<()> {
        let ws = *self.workspace.id().as_uuid();
        if self.workspace.is_guest()
            || !crate::e2ee::is_encrypted(&self.store, &ws)
                .map_err(|e| Error::Corrupt(e.message))?
        {
            return Ok(());
        }
        let Some(current) = crate::e2ee::account_document(&self.store, &ws)
            .map_err(|e| Error::Corrupt(e.message))?
        else {
            return Ok(());
        };
        for old in self.unlisted_account_documents()? {
            if *old.as_uuid() == current {
                continue;
            }
            let (from, _) = self.store.load_page(old)?;
            let chats = from.chats()?;
            if !chats.is_empty() {
                self.ensure_account_document(true)?;
                let (mut into, mut at) = self.store.load_page(PageId::from_uuid(current))?;
                for c in chats {
                    if let Some((summary, messages)) = from.chat(&c.id)? {
                        into.chat_add(&c.id, &summary.title, summary.updated_at, &messages)?;
                    }
                }
                self.store.save_page(&into, &mut at)?;
            }
            self.open.remove(&old);
            self.store.delete_doc(&old.to_string())?;
        }
        Ok(())
    }

    /// Accounts' own documents here, whoever's they are: pages no tree lists.
    fn unlisted_account_documents(&self) -> Result<Vec<PageId>> {
        let listed: HashSet<PageId> = self.workspace.all_pages().into_iter().collect();
        let mut out = Vec::new();
        for id in self.store.docs(DocKind::Page)? {
            let Ok(id) = id.parse::<PageId>() else {
                continue;
            };
            if !listed.contains(&id) && self.store.load_page(id).is_ok_and(|(p, _)| p.is_account())
            {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Starts a session that takes the account's workspace `id` from the server in place of this
    /// blank device's own (see [`Self::is_blank`]), then syncs it as usual.
    pub fn sync_start_join(&mut self, id: WorkspaceId) -> Result<Vec<ClientMessage>> {
        if id == self.workspace.id() {
            return self.sync_start();
        }
        if self.wanted_workspace != Some(id) && !self.is_blank()? {
            return Err(Error::Corrupt(
                "this device already has notes of its own; it can't take another workspace".into(),
            ));
        }
        let doc = *id.as_uuid();
        let encrypted =
            crate::e2ee::is_encrypted(&self.store, &doc).map_err(|e| Error::Corrupt(e.message))?;
        let mut session = Session {
            joining: Some(doc),
            ..Session::default()
        };
        session.subscribed.insert(
            doc,
            Subscription {
                kind: WireKind::Workspace,
                ready: false,
                refused: false,
                writable: false,
                pushed: VersionVector::default(),
                create_version: None,
                encrypted,
                held: Vec::new(),
                from_start: true,
                seen: VersionVector::default(),
            },
        );
        self.sync = Some(session);
        Ok(vec![subscribe(
            doc,
            id,
            WireKind::Workspace,
            0,
            Vec::new(),
            None,
            encrypted,
            Vec::new(),
            "",
        )])
    }

    /// The connection is gone. Unacknowledged pushes are pushed again next time.
    pub fn sync_stop(&mut self) {
        self.sync = None;
    }

    /// Subscriptions for documents this device has, or the workspace lists, that the session
    /// hasn't subscribed to yet.
    fn sync_subscribe_missing(&mut self) -> Result<Vec<ClientMessage>> {
        let Some(session) = &self.sync else {
            return Ok(Vec::new());
        };
        if session.joining.is_some() {
            // Nothing else until the account's workspace is here.
            return Ok(Vec::new());
        }
        let ws = self.workspace.id();
        let encrypted_here = crate::e2ee::is_encrypted(&self.store, ws.as_uuid())
            .map_err(|e| Error::Corrupt(e.message))?;
        // This account's own document, with its Ask chats (docs/phase11.md §6.3). A device makes
        // it with its first chat; until then, this one waits for another's.
        let account = if encrypted_here && !self.workspace.is_guest() {
            crate::e2ee::account_document(&self.store, ws.as_uuid())
                .map_err(|e| Error::Corrupt(e.message))?
        } else {
            None
        };
        let Some(session) = &self.sync else {
            return Ok(Vec::new());
        };
        // An end-to-end encrypted workspace syncs only once this device holds the keys: until
        // then it has nothing to seal or open with.
        let mut sealing = match self.sealing(account)? {
            Some(s) => s,
            None => return Ok(Vec::new()),
        };
        let encrypted = sealing.sealer.is_some();
        if encrypted && !session.gathered {
            self.gather_account_documents()?;
            if let Some(session) = self.sync.as_mut() {
                session.gathered = true;
            }
        }
        // A guest's stand-in is never synced: only the trees shared with them are.
        let mut wanted: Vec<(Uuid, WireKind)> = if self.workspace.is_guest() {
            Vec::new()
        } else {
            vec![(*ws.as_uuid(), WireKind::Workspace)]
        };
        // An encrypted workspace goes to a server before anything in it: if another device
        // brought it there first, its key comes with the answer, and everything is sealed with
        // that one.
        if !encrypted
            || self.workspace.is_guest()
            || self.store.sync_state(&ws.to_string())?.on_server
        {
            let mut pages: HashSet<Uuid> = HashSet::new();
            for id in self.store.docs(DocKind::Page)? {
                if let Ok(uuid) = id.parse::<Uuid>() {
                    pages.insert(uuid);
                }
            }
            // Pages another device made: in the tree (or its trash), not here yet.
            for id in self.workspace.all_pages() {
                pages.insert(*id.as_uuid());
            }
            if !encrypted {
                // Chats kept while the workspace was encrypted: nobody else's to read.
                for id in self.unlisted_account_documents()? {
                    pages.remove(id.as_uuid());
                }
            }
            // Restricted trees: those here, and those the server listed that haven't come yet.
            let trees: Vec<WorkspaceId> = self.workspace.tree_ids();
            for tree in trees.iter().copied().chain(self.wanted_trees()) {
                wanted.push((*tree.as_uuid(), WireKind::Tree));
            }
            // The pages of a tree the server doesn't have wait until it does.
            let mut waiting: HashSet<WorkspaceId> = HashSet::new();
            for tree in trees {
                if !self.store.sync_state(&tree.to_string())?.on_server
                    && (encrypted || self.tree_to_restore(tree)?.is_none())
                {
                    waiting.insert(tree);
                }
            }
            wanted.extend(
                pages
                    .into_iter()
                    .filter(|p| {
                        waiting.is_empty()
                            || self
                                .workspace
                                .tree_of(PageId::from_uuid(*p))
                                .is_none_or(|t| !waiting.contains(&t))
                    })
                    .map(|p| (p, WireKind::Page)),
            );
            if let Some(doc) = account.filter(|_| encrypted)
                && !wanted.iter().any(|(d, _)| *d == doc)
            {
                wanted.push((doc, WireKind::Page));
            }
        }

        let refetch = if encrypted {
            crate::e2ee::refetch(&self.store).map_err(|e| Error::Corrupt(e.message))?
        } else {
            std::collections::BTreeSet::new()
        };
        if let Some(session) = &self.sync {
            wanted.retain(|(doc, _)| !session.subscribed.contains_key(doc));
        }
        let mut out = Vec::new();
        let mut new_subs = Vec::new();
        for (doc, kind) in wanted {
            // Another workspace's document, listed in this one's tree, isn't offered as its own.
            if self.store.is_elsewhere(&doc.to_string())? {
                continue;
            }
            // Fetched again from the start (see `trust_grew`): what's here already is a no-op.
            let from_start = refetch.contains(&doc.to_string());
            let (message, sub) =
                self.subscription(doc, kind, &mut sealing, from_start.then_some(0))?;
            out.push(message);
            new_subs.push((doc, sub));
        }
        let session = self
            .sync
            .as_mut()
            .ok_or_else(|| Error::Corrupt("no session".into()))?;
        for (doc, sub) in new_subs {
            // What was pushed on a subscription before this one is settled by this one's answer.
            session.in_flight.retain(|_, (d, _)| *d != doc);
            session
                .unanswered
                .entry(doc)
                .or_default()
                .push_back(sub.encrypted);
            session.subscribed.insert(doc, sub);
        }
        Ok(out)
    }

    /// What sealing the open workspace's documents takes. None while it's encrypted and this
    /// device doesn't hold the account's keys.
    fn sealing(&self, account: Option<Uuid>) -> Result<Option<Sealing>> {
        let corrupt = |e: crate::api::ApiError| Error::Corrupt(e.message);
        if !crate::e2ee::is_encrypted(&self.store, self.workspace.id().as_uuid())
            .map_err(corrupt)?
        {
            return Ok(Some(Sealing::default()));
        }
        let Some(sealer) = crate::e2ee::Sealer::load(&self.store).map_err(corrupt)? else {
            return Ok(None);
        };
        Ok(Some(Sealing {
            sealer: Some(sealer),
            account,
            readable: self.readable()?,
        }))
    }

    /// Which documents of the open workspace may be readable on the server.
    pub(crate) fn readable(&self) -> Result<crate::e2ee::Readable> {
        crate::e2ee::Readable::load(&self.store, self.workspace.id().as_uuid())
            .map_err(|e| Error::Corrupt(e.message))
    }

    /// Whether a readable copy of `doc` (or of the workspace this device is joining) is to be taken
    /// from the server, or sent to it, now.
    fn is_readable(&self, doc: Uuid) -> Result<bool> {
        match self.sync.as_ref().and_then(|s| s.joining) {
            Some(ws) => Ok(crate::e2ee::Readable::load(&self.store, &ws)
                .map_err(|e| Error::Corrupt(e.message))?
                .is(&doc, || doc)),
            None => Ok(self.readable()?.is(&doc, || self.container_of(doc))),
        }
    }

    /// The server has `doc` readable, and it shouldn't be: this connection leaves it alone. Without
    /// the workspace's own document there's nothing to sync, so that ends it, and says why.
    fn refuse_readable(&mut self, doc: Uuid) -> Result<Vec<ClientMessage>, SyncError> {
        let joining = self.sync.as_ref().and_then(|s| s.joining);
        if joining.unwrap_or(*self.workspace.id().as_uuid()) == doc {
            return Err(SyncError::NotTurnedOff);
        }
        if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
            sub.refused = true;
            sub.writable = false;
        }
        Ok(Vec::new())
    }

    /// Whether this device may make restricted tree `tree` again on a server that lost it: only
    /// someone who could edit it does (a guest can't make anything there). Answers what every
    /// member had it as: empty when only some people had it.
    fn tree_to_restore(&self, tree: WorkspaceId) -> Result<Option<String>> {
        if self.workspace.is_guest() {
            return Ok(None);
        }
        Ok(self
            .store
            .tree_access()?
            .into_iter()
            .find(|t| t.id == tree && t.role == "editor")
            .map(|t| if t.everyone { t.role } else { String::new() }))
    }

    /// The subscription for one document of the open workspace, offering this device's copy if
    /// the server isn't known to have it. `after` is where to go on from, if not from the last
    /// entry seen.
    fn subscription(
        &mut self,
        doc: Uuid,
        kind: WireKind,
        sealing: &mut Sealing,
        after: Option<u64>,
    ) -> Result<(ClientMessage, Subscription)> {
        let corrupt = |e: crate::api::ApiError| Error::Corrupt(e.message);
        let ws = self.workspace.id();
        let state = self.store.sync_state(&doc.to_string())?;
        let after = after.unwrap_or(state.server_seq);
        let mut everyone = String::new();
        let created = if state.on_server {
            None
        } else {
            match kind {
                WireKind::Workspace => {
                    Some((self.workspace.export_snapshot()?, self.workspace.version()))
                }
                // The server makes restricted trees: a device receives them, and gives back one
                // the server lost.
                WireKind::Tree => {
                    let tree = WorkspaceId::from_uuid(doc);
                    match self.tree_to_restore(tree)? {
                        Some(e) if self.workspace.tree_ids().contains(&tree) => {
                            everyone = e;
                            Some((
                                self.workspace.tree_export_snapshot(tree)?,
                                self.workspace.tree_version(tree)?,
                            ))
                        }
                        _ => None,
                    }
                }
                // `None` for a page that isn't here yet: it comes from the server.
                _ => self.page_snapshot(PageId::from_uuid(doc))?,
            }
        };
        let (create, create_version) = match created {
            Some((bytes, version)) => (bytes, Some(version)),
            None => (Vec::new(), None),
        };
        let tree = (kind == WireKind::Page)
            .then(|| self.workspace.tree_of(PageId::from_uuid(doc)))
            .flatten();
        // While its workspace is being converted (docs/phase11.md §8), a document is standard
        // until its turn.
        let sealed_doc =
            sealing.sealer.is_some() && !sealing.readable.is(&doc, || self.container_of(doc));
        // A container the server may not have: with the key it has here, or a first one.
        let container = matches!(kind, WireKind::Workspace | WireKind::Tree);
        if sealed_doc && container && !create.is_empty() {
            crate::e2ee::start_epochs_again(&mut self.store, &[doc]).map_err(corrupt)?;
            crate::e2ee::first_key(&mut self.store, &doc).map_err(corrupt)?;
            sealing.sealer = crate::e2ee::Sealer::load(&self.store).map_err(corrupt)?;
        }
        // Without the key to seal it with (yet), it isn't offered.
        let (create, create_version) = if sealed_doc
            && Some(doc) != sealing.account
            && sealing
                .sealer
                .as_ref()
                .is_some_and(|s| !s.holds(&self.container_of(doc)))
        {
            (Vec::new(), None)
        } else {
            (create, create_version)
        };
        let (create, create_keys) = match sealing.sealer.as_ref().filter(|_| sealed_doc) {
            Some(sealer) => {
                let sealed = if create.is_empty() {
                    create
                } else {
                    sealer
                        .seal(
                            ws.as_uuid(),
                            &self.container_of(doc),
                            &doc,
                            kind,
                            &create,
                            None,
                        )
                        .map_err(corrupt)?
                };
                let keys = if container && !state.on_server && !sealed.is_empty() {
                    crate::e2ee::create_keys(&self.store, &doc).map_err(corrupt)?
                } else if Some(doc) == sealing.account && !state.on_server && !sealed.is_empty() {
                    crate::e2ee::account_document_keys(&mut self.store, ws.as_uuid(), &doc)
                        .map_err(corrupt)?
                } else {
                    Vec::new()
                };
                (sealed, keys)
            }
            None => (create, Vec::new()),
        };
        Ok((
            subscribe(
                doc,
                ws,
                kind,
                after,
                create,
                tree,
                sealed_doc,
                create_keys,
                &everyone,
            ),
            Subscription {
                kind,
                ready: false,
                refused: false,
                writable: false,
                pushed: state.server_vv,
                create_version,
                encrypted: sealed_doc,
                held: Vec::new(),
                from_start: after == 0,
                seen: VersionVector::default(),
            },
        ))
    }

    /// Whether to ask again what this person can reach (see [`Session`]): once the server has
    /// answered for every document, so one question covers them all.
    pub fn take_access_in_doubt(&mut self) -> bool {
        self.sync.as_mut().is_some_and(|s| {
            s.access_in_doubt
                && s.subscribed.values().all(|sub| sub.ready || sub.refused)
                && std::mem::take(&mut s.access_in_doubt)
        })
    }

    /// The server doesn't have `docs` any more: they're offered again, with their files, and a
    /// restricted tree of an encrypted workspace with a new key.
    pub(crate) fn server_lost(&mut self, docs: &[Uuid]) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        let keys: Vec<String> = docs.iter().map(Uuid::to_string).collect();
        self.store.forget_docs(&keys)?;
        let trees: Vec<Uuid> = self
            .workspace
            .tree_ids()
            .iter()
            .map(|t| *t.as_uuid())
            .filter(|t| docs.contains(t))
            .collect();
        crate::e2ee::start_epochs_again(&mut self.store, &trees)
            .map_err(|e| Error::Corrupt(e.message))?;
        for doc in docs {
            let kind = if trees.contains(doc) {
                WireKind::Tree
            } else {
                WireKind::Page
            };
            self.offer_files_of(*doc, kind)?;
        }
        if let Some(session) = self.sync.as_mut() {
            session.subscribed.retain(|d, _| !docs.contains(d));
        }
        Ok(())
    }

    /// Subscribes to `doc` again from the start of its log: the server has something of it this
    /// device doesn't, and won't send it otherwise. Once for each connection.
    fn fetch_from_start(&mut self, doc: Uuid) -> Result<()> {
        let key = doc.to_string();
        let mut state = self.store.sync_state(&key)?;
        state.server_seq = 0;
        self.store.set_sync_state(&key, &state)?;
        if let Some(session) = self.sync.as_mut() {
            session.refetched.insert(doc);
            session.subscribed.remove(&doc);
            session.in_flight.retain(|_, (d, _)| *d != doc);
        }
        Ok(())
    }

    /// The server lost part of `doc`: the files it shows are offered again with it.
    fn offer_files_of(&mut self, doc: Uuid, kind: WireKind) -> Result<()> {
        let files = match kind {
            WireKind::Workspace | WireKind::Tree => {
                crate::attachments::entry_files(&self.workspace)
                    .into_iter()
                    .map(|(_, f)| f.blob)
                    .collect()
            }
            _ => self.files_of_page(PageId::from_uuid(doc))?,
        };
        for f in &files {
            self.store.set_blob_pending(f)?;
        }
        if !files.is_empty()
            && let Some(notify) = &self.on_change
        {
            notify();
        }
        Ok(())
    }

    /// This account's own document in the open (encrypted) workspace: its ID, made here first if
    /// this device doesn't have it (and `make`). None until this device holds the account's
    /// keys, or when it isn't here and isn't to be made.
    pub(crate) fn ensure_account_document(&mut self, make: bool) -> Result<Option<Uuid>> {
        let ws = *self.workspace.id().as_uuid();
        let Some(doc) = crate::e2ee::account_document(&self.store, &ws)
            .map_err(|e| Error::Corrupt(e.message))?
        else {
            return Ok(None);
        };
        if self.store.load(&doc.to_string())?.is_none() {
            if !make {
                return Ok(None);
            }
            // Its key first: what seals its first snapshot.
            crate::e2ee::account_document_keys(&mut self.store, &ws, &doc)
                .map_err(|e| Error::Corrupt(e.message))?;
            let page = drusite_crdt::Page::create_account(PageId::from_uuid(doc))?;
            self.store.create_page(&page)?;
            // Subscribed while it wasn't here: again, with its first snapshot.
            if let Some(session) = self.sync.as_mut() {
                session.subscribed.remove(&doc);
            }
        }
        Ok(Some(doc))
    }

    /// Two devices each made this account's own document before either heard of the other's:
    /// the server's copy is the one, and the chats made here go into it.
    fn adopt_account_copy(&mut self, mine: &Page, parts: &[&[u8]]) -> Result<VersionVector> {
        let mut theirs = Page::load_all(parts)?;
        for c in mine.chats()? {
            if let Some((summary, messages)) = mine.chat(&c.id)? {
                theirs.chat_add(&c.id, &summary.title, summary.updated_at, &messages)?;
            }
        }
        let key = mine.id().to_string();
        let state = self.store.sync_state(&key)?;
        self.store.delete_doc(&key)?;
        self.store.create_page(&theirs)?;
        self.store.set_sync_state(&key, &state)?;
        self.mark_changed(*mine.id().as_uuid());
        Ok(theirs.version())
    }

    /// Whether `doc` is this account's own document in the open workspace.
    pub(crate) fn is_account_document(&self, doc: Uuid) -> bool {
        crate::e2ee::account_document(&self.store, self.workspace.id().as_uuid())
            .ok()
            .flatten()
            == Some(doc)
    }

    /// A page's snapshot and the version it holds, if this device has the page in the open
    /// workspace.
    pub(crate) fn page_snapshot(&self, id: PageId) -> Result<Option<(Vec<u8>, VersionVector)>> {
        if self.store.is_elsewhere(&id.to_string())? {
            return Ok(None);
        }
        if let Some(open) = self.open.get(&id) {
            return Ok(Some((open.page.export_snapshot()?, open.page.version())));
        }
        if self.store.load(&id.to_string())?.is_none() {
            return Ok(None);
        }
        let (page, _) = self.store.load_page(id)?;
        Ok(Some((page.export_snapshot()?, page.version())))
    }

    /// The container a document of the open workspace is sealed under (docs/phase11.md §3.1): a
    /// restricted tree's key for the tree and the pages listed in it (whatever the workspace's own
    /// tree lists), the workspace's otherwise.
    pub(crate) fn container_of(&self, doc: Uuid) -> Uuid {
        let ws = *self.workspace.id().as_uuid();
        // This account's own document is sealed under its own key.
        if self.is_account_document(doc) {
            return doc;
        }
        let as_tree = WorkspaceId::from_uuid(doc);
        if self.workspace.tree_ids().contains(&as_tree) {
            return doc;
        }
        self.workspace
            .tree_of(PageId::from_uuid(doc))
            .map_or(ws, |t| *t.as_uuid())
    }

    /// How many encrypted entries didn't check out and weren't applied since the app started
    /// (docs/phase11.md §4.2).
    pub fn quarantined(&self) -> u64 {
        self.quarantined
    }

    /// Notes that a document changed here, so the next [`Self::sync_outgoing`] looks at it.
    pub(crate) fn mark_changed(&mut self, doc: Uuid) {
        if let Some(session) = self.sync.as_mut() {
            session.dirty.insert(doc);
        }
    }

    /// The version of a document this device has and the updates since `since`, without
    /// keeping it open. `None` if the device doesn't have it.
    fn local_changes(
        &self,
        doc: Uuid,
        kind: WireKind,
        since: &VersionVector,
    ) -> Result<Option<(VersionVector, Vec<u8>)>> {
        if kind == WireKind::Workspace {
            // Only this device's own workspace: never another one's document under its ID.
            if doc != *self.workspace.id().as_uuid() {
                return Ok(None);
            }
            let v = self.workspace.version();
            return Ok(Some((v, self.workspace.export_updates(since)?)));
        }
        if kind == WireKind::Tree {
            let tree = WorkspaceId::from_uuid(doc);
            if !self.workspace.tree_ids().contains(&tree) {
                return Ok(None);
            }
            return Ok(Some((
                self.workspace.tree_version(tree)?,
                self.workspace.tree_export_updates(tree, since)?,
            )));
        }
        if self.store.is_elsewhere(&doc.to_string())? {
            return Ok(None);
        }
        let id = PageId::from_uuid(doc);
        if let Some(open) = self.open.get(&id) {
            return Ok(Some((
                open.page.version(),
                open.page.export_updates(since)?,
            )));
        }
        if self.store.load(&doc.to_string())?.is_none() {
            return Ok(None);
        }
        let (page, _) = self.store.load_page(id)?;
        Ok(Some((page.version(), page.export_updates(since)?)))
    }

    /// Remembers clashes another device may part (see `drusite_crdt`'s `page/apart`), to look at
    /// again in [`Self::sync_settle`].
    fn wait_with(&mut self, doc: &str, pairs: Vec<Pair>) -> Result<()> {
        let mut all: Vec<Pair> = self
            .store
            .clashes_waiting()?
            .into_iter()
            .find(|(d, _)| d == doc)
            .and_then(|(_, json)| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        all.extend(pairs);
        let json = serde_json::to_string(&all).map_err(|e| Error::Corrupt(e.to_string()))?;
        self.store.set_clashes_waiting(doc, Some(&json))?;
        self.clashes_seen
            .get_or_insert_default()
            .insert(doc.to_owned(), 0);
        Ok(())
    }

    /// Drivers call this every [`SETTLE_EVERY`] while connected. Two answers to one line that the
    /// device which wrote the first should have parted, and hasn't since the last time this was
    /// called, are parted by this one: the other isn't there. Cheap when there are none.
    pub fn sync_settle(&mut self) -> Result<()> {
        let seen = match &self.clashes_seen {
            Some(seen) if seen.is_empty() => return Ok(()),
            Some(seen) => seen.clone(),
            // Since the app was opened.
            None => self
                .store
                .clashes_waiting()?
                .into_iter()
                .map(|(doc, _)| (doc, 0))
                .collect(),
        };
        let mut left = HashMap::new();
        for (doc, times) in seen {
            if times == 0 {
                left.insert(doc, 1);
            } else {
                self.settle_page(&doc)?;
            }
        }
        self.clashes_seen = Some(left);
        Ok(())
    }

    fn settle_page(&mut self, doc: &str) -> Result<()> {
        let Ok(id) = doc.parse::<PageId>() else {
            return Ok(());
        };
        // Another workspace's: when that one is open.
        if !self.workspace.all_pages().contains(&id) {
            return Ok(());
        }
        let pairs: Vec<Pair> = self
            .store
            .clashes_waiting()?
            .into_iter()
            .find(|(d, _)| d == doc)
            .and_then(|(_, json)| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        self.store.set_clashes_waiting(doc, None)?;
        let own: HashSet<u64> = self
            .store
            .peers(doc)?
            .into_iter()
            .filter(|(_, author)| author == "own")
            .map(|(peer, _)| peer)
            .collect();
        self.change_page(id, |page| {
            page.part_waiting(&pairs, |p| own.contains(&p))?;
            Ok(())
        })
        .map_err(|e| Error::Corrupt(e.message))?;
        (self.events)(Event::ClashesChanged { page: id });
        Ok(())
    }

    /// Pushes again what failed on the server. Drivers call this now and then (with their ping),
    /// so a push that met a passing server error goes through without waiting for the next edit.
    pub fn sync_retry(&mut self) -> Result<Vec<ClientMessage>> {
        if let Some(session) = self.sync.as_mut() {
            let retry: Vec<Uuid> = session.retry.drain().collect();
            session.dirty.extend(retry);
        }
        self.sync_outgoing()
    }

    /// Pushes for every subscribed, writable document that has changed beyond what the
    /// server has or has been sent, and subscriptions for any new documents.
    pub fn sync_outgoing(&mut self) -> Result<Vec<ClientMessage>> {
        let mut out = self.sync_subscribe_missing()?;
        let Some(session) = &self.sync else {
            return Ok(out);
        };
        // While joining, this device's documents aren't the account's yet: push nothing.
        if session.joining.is_some() {
            return Ok(out);
        }
        // Nothing of the open workspace to look at: the others may go on.
        if session.dirty.is_empty() && session.compact.is_empty() {
            out.extend(self.sync_others()?);
            return Ok(out);
        }
        let ready: Vec<(Uuid, WireKind, VersionVector, bool)> = session
            .dirty
            .iter()
            .filter_map(|d| session.subscribed.get(d).map(|s| (d, s)))
            .filter(|(_, s)| s.ready && s.writable)
            .map(|(d, s)| (*d, s.kind, s.pushed.clone(), s.encrypted))
            .collect();
        let compact: Vec<(Uuid, WireKind)> = session
            .compact
            .iter()
            .filter_map(|d| session.subscribed.get(d).map(|s| (d, s)))
            .filter(|(_, s)| s.ready && s.writable && s.encrypted)
            .map(|(d, s)| (*d, s.kind))
            .collect();
        let ws = *self.workspace.id().as_uuid();
        let sealer = if ready.iter().any(|r| r.3) || !compact.is_empty() {
            crate::e2ee::Sealer::load(&self.store).map_err(|e| Error::Corrupt(e.message))?
        } else {
            None
        };
        let session_pushing: HashSet<Uuid> = self
            .sync
            .iter()
            .flat_map(|s| s.in_flight.values().map(|(d, _)| *d))
            .collect();
        let readable = if ready.iter().any(|r| !r.3) {
            Some(self.readable()?)
        } else {
            None
        };
        let mut pushes = Vec::new();
        let mut behind = Vec::new();
        // Waiting for the key they're sealed with.
        let mut later = Vec::new();
        for (doc, kind, pushed, encrypted) in ready {
            let Some((version, updates)) = self.local_changes(doc, kind, &pushed)? else {
                continue;
            };
            // The server holds changes this device never got, though it was asked for everything
            // new: its log isn't the one this device last saw (restored from an older backup, and
            // written to since).
            if !encrypted && !version.includes_vv(&pushed) {
                behind.push(doc);
            }
            if !pushed.includes_vv(&version) {
                let update = if encrypted {
                    let Some(sealer) = &sealer else { continue };
                    let container = self.container_of(doc);
                    if !sealer.holds(&container) {
                        later.push(doc);
                        continue;
                    }
                    sealer
                        .seal(&ws, &container, &doc, kind, &updates, None)
                        .map_err(|e| Error::Corrupt(e.message))?
                } else if readable
                    .as_ref()
                    .is_some_and(|r| r.is(&doc, || self.container_of(doc)))
                {
                    updates
                } else {
                    // Sealed since it was subscribed to: subscribed to again, that way.
                    continue;
                };
                pushes.push((doc, version, update));
            } else if !session_pushing.contains(&doc) {
                self.store.all_sent(&doc.to_string())?;
            }
        }
        // Snapshots the server asked for: everything this device has, history included, replacing
        // the log through what it has imported.
        for (doc, kind) in compact {
            let Some(sealer) = &sealer else { break };
            if !sealer.holds(&self.container_of(doc)) {
                continue;
            }
            let through = self.store.sync_state(&doc.to_string())?.server_seq;
            if through == 0 {
                continue;
            }
            let Some((snapshot, version)) = (match kind {
                WireKind::Workspace => {
                    Some((self.workspace.export_snapshot()?, self.workspace.version()))
                }
                _ => self.page_snapshot(PageId::from_uuid(doc))?,
            }) else {
                continue;
            };
            let sealed = sealer
                .seal(
                    &ws,
                    &self.container_of(doc),
                    &doc,
                    kind,
                    &snapshot,
                    Some((through, &version.encode())),
                )
                .map_err(|e| Error::Corrupt(e.message))?;
            pushes.push((doc, version, sealed));
        }
        let session = self
            .sync
            .as_mut()
            .ok_or_else(|| Error::Corrupt("no session".into()))?;
        // Ready documents have been looked at; ones still waiting for `Subscribed` stay dirty.
        session
            .dirty
            .retain(|d| session.subscribed.get(d).is_some_and(|s| !s.ready));
        session
            .compact
            .retain(|d| session.subscribed.get(d).is_some_and(|s| !s.ready));
        session.retry.extend(later);
        for (doc, version, update) in pushes {
            session.next_push += 1;
            let push_id = session.next_push;
            if let Some(sub) = session.subscribed.get_mut(&doc) {
                sub.pushed.merge(&version);
            }
            session.in_flight.insert(push_id, (doc, version));
            out.push(ClientMessage::new(client_message::Body::Push(Push {
                doc: doc.as_bytes().to_vec(),
                push_id,
                update,
            })));
        }
        let refetch: Vec<Uuid> = behind
            .into_iter()
            .filter(|d| !session.refetched.contains(d))
            .collect();
        if !refetch.is_empty() {
            for doc in refetch {
                self.fetch_from_start(doc)?;
            }
            out.extend(self.sync_subscribe_missing()?);
        }
        out.extend(self.sync_others()?);
        Ok(out)
    }

    /// Whether this device asked for `doc` sealed, and still does. What comes sealed otherwise
    /// answers what it asked before: encryption was turned off meanwhile, and `doc` was asked for
    /// again, readable. Taking it would mark the workspace encrypted again, with nothing left to
    /// show that it isn't.
    fn asked_sealed(&self, doc: Uuid) -> bool {
        self.sync
            .as_ref()
            .and_then(|s| s.subscribed.get(&doc))
            .is_some_and(|sub| sub.encrypted)
    }

    /// The server answered the first subscription to `doc` it hadn't yet: whether that one asked for
    /// it sealed.
    fn answered(&mut self, doc: Uuid) -> Option<bool> {
        let session = self.sync.as_mut()?;
        let waiting = session.unanswered.get_mut(&doc)?;
        let asked = waiting.pop_front();
        if waiting.is_empty() {
            session.unanswered.remove(&doc);
        }
        asked
    }

    /// Keeps who wrote a document's changes, as the server named them, for history.
    fn keep_peers(&mut self, doc: Uuid, peers: &[drusite_proto::PeerAuthor]) {
        if peers.is_empty() {
            return;
        }
        let rows: Vec<(u64, String)> = peers.iter().map(|p| (p.peer, p.author.clone())).collect();
        let _ = self.store.set_peers(&doc.to_string(), &rows);
    }

    /// Handles one message from the server; returns what to send back.
    pub fn sync_receive(
        &mut self,
        message: ServerMessage,
    ) -> Result<Vec<ClientMessage>, SyncError> {
        use server_message::Body;
        match message.body {
            Some(Body::Updates(u)) => {
                let Ok(doc) = Uuid::from_slice(&u.doc) else {
                    return Ok(Vec::new());
                };
                // A workspace that isn't open only goes up: it's fetched when it's opened.
                if self.is_elsewhere(doc) || self.store.is_elsewhere(&doc.to_string())? {
                    return Ok(Vec::new());
                }
                if u.encrypted && !self.asked_sealed(doc) {
                    return Ok(Vec::new());
                }
                let mut out = Vec::new();
                if u.encrypted {
                    let (entries, more) = self.open_entries(doc, &u)?;
                    if !u.keys.is_empty() {
                        self.check_key()?;
                    }
                    out.extend(more);
                    self.import_entries(doc, &entries)?;
                } else {
                    // Nothing in it is signed: only a document that isn't sealed takes it.
                    if !self.is_readable(doc)? {
                        return Ok(Vec::new());
                    }
                    self.import_entries(doc, &u.entries)?;
                    if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
                        for entry in &u.entries {
                            let version =
                                drusite_crdt::blob_version(&entry.data).map_err(Error::from)?;
                            sub.seen.merge(&version);
                        }
                    }
                }
                self.keep_peers(doc, &u.peers);
                // Pages another device made appear in the workspace: subscribe to them.
                out.extend(self.sync_subscribe_missing()?);
                Ok(out)
            }
            Some(Body::Subscribed(s)) => {
                let Ok(doc) = Uuid::from_slice(&s.doc) else {
                    return Ok(Vec::new());
                };
                if self.is_elsewhere(doc) {
                    return Ok(self.other_subscribed(doc, &s)?);
                }
                let asked = self.answered(doc);
                if self.store.is_elsewhere(&doc.to_string())?
                    || (s.encrypted && !self.asked_sealed(doc))
                {
                    return Ok(Vec::new());
                }
                if !s.encrypted {
                    let sealed = self
                        .sync
                        .as_ref()
                        .and_then(|x| x.subscribed.get(&doc))
                        .is_some_and(|sub| sub.encrypted);
                    if sealed && asked == Some(false) {
                        // It answers what this device asked before it asked for it sealed, whose
                        // answer is still to come.
                        return Ok(Vec::new());
                    }
                    if sealed || !self.is_readable(doc)? {
                        return self.refuse_readable(doc);
                    }
                } else if self.sync.as_ref().is_some_and(|x| x.joining.is_none()) {
                    let ws = *self.workspace.id().as_uuid();
                    crate::e2ee::now_sealed(&mut self.store, &ws, &[doc])
                        .map_err(|e| Error::Corrupt(e.message))?;
                    if s.created {
                        crate::e2ee::key_taken(&mut self.store, &doc)
                            .map_err(|e| Error::Corrupt(e.message))?;
                    }
                }
                self.keep_peers(doc, &s.peers);
                let key = doc.to_string();
                if s.encrypted {
                    // Caught up: a fetch from the start (if this was one) is done.
                    crate::e2ee::refetched(&mut self.store, &key)
                        .map_err(|e| Error::Corrupt(e.message))?;
                }
                let mut kind = WireKind::Page;
                let mut from_start = false;
                let mut seen = VersionVector::default();
                let create_version = self
                    .sync
                    .as_mut()
                    .and_then(|x| x.subscribed.get_mut(&doc))
                    .and_then(|sub| {
                        sub.ready = true;
                        sub.writable = s.writable;
                        sub.encrypted |= s.encrypted;
                        kind = sub.kind;
                        from_start = sub.from_start;
                        seen = std::mem::take(&mut sub.seen);
                        sub.create_version.take()
                    });
                // The server lacks part of this encrypted document (or its log is long): a
                // snapshot of everything here puts it right.
                if s.encrypted
                    && s.compact_wanted
                    && let Some(session) = self.sync.as_mut()
                {
                    session.compact.insert(doc);
                }
                if self.store.load(&key)?.is_some() {
                    let mut state = self.store.sync_state(&key)?;
                    // The server had this page and doesn't now: it was restored from a backup made
                    // before the page. It gets this device's copy.
                    let empty = if s.encrypted {
                        s.head_seq == 0
                    } else {
                        s.version.is_empty()
                    };
                    if state.on_server && !s.created && empty && kind == WireKind::Page {
                        // Or it's there, and not for this person any more: the server doesn't say
                        // which. A page that has left the list too isn't offered back unasked.
                        if !self.workspace.has_page(PageId::from_uuid(doc))
                            && !self.is_account_document(doc)
                        {
                            if let Some(session) = self.sync.as_mut() {
                                session.access_in_doubt = true;
                            }
                            return Ok(Vec::new());
                        }
                        self.server_lost(&[doc])?;
                        return Ok(self.sync_subscribe_missing()?);
                    }
                    // It has less of it than it did. (It sent all it has, from the start.)
                    let went_back = state.on_server && s.head_seq < state.server_seq;
                    if went_back {
                        state.server_seq = s.head_seq;
                        self.offer_files_of(doc, kind)?;
                    }
                    if kind == WireKind::Workspace
                        && !state.on_server
                        && let Some(notify) = &self.on_change
                    {
                        // Its files, which waited for it, can go up.
                        notify();
                    }
                    state.on_server = true;
                    if s.encrypted {
                        // The catch-up brought everything up to the server's head (this device's own
                        // creating entry aside, which it has): a snapshot it makes may cover that far.
                        state.server_seq = state.server_seq.max(s.head_seq);
                        // All the server has came: that's what the next push starts from, whatever
                        // this device remembers sending.
                        if from_start || went_back {
                            state.server_vv = seen.clone();
                            if s.created
                                && let Some(version) = &create_version
                            {
                                state.server_vv.merge(version);
                            }
                        }
                    }
                    if !s.version.is_empty() {
                        // The server says exactly what its log holds: that, not this device's
                        // own bookkeeping, is what the next push starts from. It may have said so
                        // before the last of what it sent.
                        state.server_vv = VersionVector::decode(&s.version)
                            .map_err(|e| Error::Corrupt(format!("the server's version: {e}")))?;
                        state.server_vv.merge(&seen);
                    } else if s.created
                        && let Some(version) = &create_version
                    {
                        // An older server that doesn't say: it made the document from this
                        // device's snapshot, so it holds that version.
                        state.server_vv.merge(version);
                    }
                    if let Some(sub) = self.sync.as_mut().and_then(|x| x.subscribed.get_mut(&doc)) {
                        sub.pushed = state.server_vv.clone();
                    }
                    self.store.set_sync_state(&key, &state)?;
                    if s.created {
                        self.store.sent(&key, crate::trash::now_ms())?;
                    }
                    if went_back && s.encrypted {
                        self.server_went_back(doc)?;
                    }
                }
                if s.created && kind == WireKind::Workspace {
                    self.now_the_accounts(WorkspaceId::from_uuid(doc))?;
                }
                // Push whatever the server lacks.
                self.mark_changed(doc);
                Ok(self.sync_outgoing()?)
            }
            Some(Body::Ack(a)) => {
                let Some((doc, version)) = self
                    .sync
                    .as_mut()
                    .and_then(|s| s.in_flight.remove(&a.push_id))
                else {
                    return Ok(self.other_acked(a.push_id)?);
                };
                let key = doc.to_string();
                if self.store.load(&key)?.is_none() {
                    return Ok(Vec::new());
                }
                if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc))
                    && sub.encrypted
                {
                    sub.held.push((a.seq, version.clone()));
                }
                let mut state = self.store.sync_state(&key)?;
                state.server_vv.merge(&version);
                let all = self.sync.as_ref().is_some_and(|s| {
                    !s.dirty.contains(&doc) && !s.in_flight.values().any(|(d, _)| *d == doc)
                });
                // The server's sequence number for our own push needn't come back to us. Only
                // move forward over it if nothing from others is in between, which the next
                // `Updates` would otherwise fill in.
                if a.seq == state.server_seq + 1 {
                    state.server_seq = a.seq;
                }
                self.store.set_sync_state(&key, &state)?;
                self.store.sent(&key, crate::trash::now_ms())?;
                if all {
                    self.store.all_sent(&key)?;
                }
                if a.compact_wanted {
                    if let Some(session) = self.sync.as_mut() {
                        session.compact.insert(doc);
                    }
                    return Ok(self.sync_outgoing()?);
                }
                Ok(Vec::new())
            }
            Some(Body::Error(e)) => {
                let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
                let doc = Uuid::from_slice(&e.doc).ok();
                let joining = self.sync.as_ref().and_then(|s| s.joining);
                let is_workspace = doc == Some(*self.workspace.id().as_uuid())
                    || (doc.is_some() && doc == joining);
                // Without the workspace there is nothing to sync: end, and say why.
                if is_workspace && matches!(code, ErrorCode::Forbidden | ErrorCode::NotFound) {
                    return Err(SyncError::Forbidden(e.message));
                }
                // Offered to this server for the first time, and it said no: say so, rather than
                // look synced.
                if is_workspace
                    && e.push_id == 0
                    && joining.is_none()
                    && matches!(code, ErrorCode::InvalidUpdate | ErrorCode::BadEntry)
                    && !self.current_on_server()
                {
                    return Err(SyncError::Refused(e.message));
                }
                let Some(doc) = doc else {
                    return Ok(Vec::new());
                };
                if self.is_elsewhere(doc) {
                    return Ok(self.other_refused(doc)?);
                }
                if e.push_id == 0 {
                    self.answered(doc);
                } else if self
                    .sync
                    .as_ref()
                    .is_some_and(|s| !s.in_flight.contains_key(&e.push_id))
                {
                    // Pushed before the document was subscribed to again: that settles it.
                    return Ok(Vec::new());
                }
                if code == ErrorCode::Encrypted {
                    return Ok(self.resubscribe_encrypted(doc)?);
                }
                if code == ErrorCode::Standard {
                    return self.resubscribe_standard(doc);
                }
                if is_workspace && code == ErrorCode::NeedsUpdate {
                    return Err(SyncError::Forbidden(e.message));
                }
                if e.push_id != 0 {
                    return Ok(self.push_failed(doc, code, &e.version)?);
                }
                let listed = self.workspace.has_page(PageId::from_uuid(doc))
                    || self.is_account_document(doc);
                if matches!(code, ErrorCode::Forbidden)
                    && let Some(session) = self.sync.as_mut()
                    && let Some(sub) = session.subscribed.get_mut(&doc)
                {
                    sub.writable = false;
                    sub.refused = true;
                    session.access_in_doubt |= sub.kind == WireKind::Page && !listed;
                }
                Ok(Vec::new())
            }
            Some(Body::KeyWork(w)) => {
                let ws = *self.workspace.id().as_uuid();
                let trees: Vec<Uuid> = self
                    .workspace
                    .tree_ids()
                    .iter()
                    .map(|t| *t.as_uuid())
                    .collect();
                Ok(crate::e2ee::key_work(&mut self.store, &ws, &trees, &w)
                    .map_err(|e| Error::Corrupt(e.message))?
                    .into_iter()
                    .map(ClientMessage::new)
                    .collect())
            }
            Some(Body::TurnedOff(t)) => {
                if let Some(session) = self.sync.as_mut() {
                    for proof in t.proofs {
                        if proof.len() <= drusite_e2ee::proof::MAX_LEN
                            && session.turned_off.len() < MAX_PROOFS
                            && let Ok(container) = drusite_e2ee::proof::container_of(&proof)
                        {
                            session.turned_off.insert(container, proof);
                        }
                    }
                }
                Ok(Vec::new())
            }
            Some(Body::Welcome(_) | Body::Pong(_)) | None => Ok(Vec::new()),
        }
    }

    /// Ends the connection if the server has another key for the open workspace than this device:
    /// what's sealed with either, the other side can't open.
    fn check_key(&self) -> Result<(), SyncError> {
        let ws = *self.workspace.id().as_uuid();
        if crate::e2ee::is_disputed(&self.store, &ws).map_err(|e| Error::Corrupt(e.message))? {
            return Err(SyncError::OtherKey);
        }
        Ok(())
    }

    /// The server has less of an encrypted workspace than it did: it was restored from an older
    /// backup. Entries written since carry numbers this device has seen on others, so everything
    /// else is fetched from its start too. Once for each connection.
    fn server_went_back(&mut self, doc: Uuid) -> Result<()> {
        let Some(session) = self.sync.as_mut().filter(|s| !s.went_back) else {
            return Ok(());
        };
        session.went_back = true;
        session.subscribed.retain(|d, _| *d == doc);
        session.in_flight.retain(|_, (d, _)| *d == doc);
        let kept = self.store.sync_state(&doc.to_string())?;
        self.store.fetch_again(&self.workspace.id().to_string())?;
        self.store.set_sync_state(&doc.to_string(), &kept)
    }

    /// Opens what was held back ([`Self::open_entries`]) that this device can open now, and
    /// imports it. What builds on it, waiting until now, applies with it.
    pub(crate) fn release_held_back(&mut self) -> Result<()> {
        let list = crate::e2ee::held_back(&self.store).map_err(|e| Error::Corrupt(e.message))?;
        if list.is_empty() || self.sync.as_ref().is_some_and(|s| s.joining.is_some()) {
            return Ok(());
        }
        let Some(sealer) =
            crate::e2ee::Sealer::load(&self.store).map_err(|e| Error::Corrupt(e.message))?
        else {
            return Ok(());
        };
        let ws = *self.workspace.id().as_uuid();
        let mut keep = Vec::new();
        let mut opened: std::collections::BTreeMap<Uuid, Vec<Entry>> =
            std::collections::BTreeMap::new();
        for mut h in list {
            let (Ok(doc), Ok(kind), Some(bytes)) =
                (h.doc.parse::<Uuid>(), WireKind::try_from(h.kind), h.bytes())
            else {
                continue;
            };
            if h.ws != ws.to_string() {
                keep.push(h);
                continue;
            }
            match sealer.open(&ws, &doc, kind, &bytes) {
                Ok(data) => opened.entry(doc).or_default().push(Entry {
                    seq: h.seq,
                    data,
                    snapshot: h.snapshot,
                }),
                Err(e) => {
                    h.bad = matches!(e, crate::e2ee::OpenError::Bad(_));
                    keep.push(h);
                }
            }
        }
        if opened.is_empty() {
            return Ok(());
        }
        crate::e2ee::set_held_back(&mut self.store, &keep)
            .map_err(|e| Error::Corrupt(e.message))?;
        for (doc, mut entries) in opened {
            entries.sort_by_key(|e| e.seq);
            self.import_entries(doc, &entries)?;
        }
        Ok(())
    }

    /// This device now trusts more than it did (it learned its account's earlier keys, or someone's
    /// changed keys were accepted): checks the certificates it kept again, opens what it held back,
    /// and fetches the open workspace's documents again from the start, once, for what a device
    /// before 0.7.2 skipped and didn't keep.
    pub(crate) fn trust_grew(&mut self, refetch: bool) -> Result<()> {
        crate::e2ee::recheck_certificates(&mut self.store)
            .map_err(|e| Error::Corrupt(e.message))?;
        self.release_held_back()?;
        let ws = *self.workspace.id().as_uuid();
        if !refetch
            || !crate::e2ee::is_encrypted(&self.store, &ws)
                .map_err(|e| Error::Corrupt(e.message))?
        {
            return Ok(());
        }
        let mut docs: Vec<Uuid> = vec![ws];
        docs.extend(self.workspace.tree_ids().iter().map(|t| *t.as_uuid()));
        for id in self.store.docs(DocKind::Page)? {
            if let Ok(uuid) = id.parse::<Uuid>() {
                docs.push(uuid);
            }
        }
        crate::e2ee::mark_refetch(&mut self.store, docs.iter().map(Uuid::to_string))
            .map_err(|e| Error::Corrupt(e.message))?;
        // Subscribed already: subscribe again, from the start.
        if let Some(session) = self.sync.as_mut()
            && session.joining.is_none()
        {
            for d in &docs {
                session.subscribed.remove(d);
            }
            session.in_flight.retain(|_, (d, _)| !docs.contains(d));
            if let Some(f) = &self.on_change {
                f();
            }
        }
        Ok(())
    }

    /// Subscribes to the open workspace's document again, for the key work the server sends with
    /// it: work this device couldn't do with the keys it held when it last subscribed.
    pub(crate) fn ask_for_key_work(&mut self) {
        let ws = *self.workspace.id().as_uuid();
        if let Some(session) = self.sync.as_mut()
            && session.joining.is_none()
            && session.subscribed.remove(&ws).is_some()
            && let Some(f) = &self.on_change
        {
            f();
        }
    }

    /// Stores, as they came, the entries `local` doesn't include: updates waiting for another
    /// writer's changes that haven't arrived. Loro holds those in memory only, and saving a
    /// document saves what's applied, so without this a restart (or closing the page) would
    /// lose them. Loading the document imports them again, and they apply once what they wait
    /// for is here.
    fn keep_waiting(&mut self, key: &str, entries: &[Entry], local: &VersionVector) -> Result<()> {
        for entry in entries {
            if !local.includes_vv(&drusite_crdt::blob_version(&entry.data)?) {
                self.store.append(key, &entry.data)?;
            }
        }
        Ok(())
    }

    /// A push was refused. Every push for the document sent after it built on it, so none of
    /// them count: start again from what the server is known to have.
    fn push_failed(
        &mut self,
        doc: Uuid,
        code: ErrorCode,
        version: &[u8],
    ) -> Result<Vec<ClientMessage>> {
        let key = doc.to_string();
        let mut state = self.store.sync_state(&key)?;
        if code == ErrorCode::MissingDependencies && !version.is_empty() {
            state.server_vv = VersionVector::decode(version)
                .map_err(|e| Error::Corrupt(format!("the server's version: {e}")))?;
            if self.store.load(&key)?.is_some() {
                self.store.set_sync_state(&key, &state)?;
            }
        }
        // A sealed document's server can't say what it has. This device may have it wrong, and have
        // sent someone else's changes with its own: all of it comes again, once.
        if code == ErrorCode::BadEntry
            && self.sync.as_ref().is_some_and(|s| {
                !s.refetched.contains(&doc) && s.subscribed.get(&doc).is_some_and(|x| x.encrypted)
            })
        {
            self.fetch_from_start(doc)?;
            return self.sync_subscribe_missing();
        }
        let Some(session) = self.sync.as_mut() else {
            return Ok(Vec::new());
        };
        session.in_flight.retain(|_, (d, _)| *d != doc);
        if let Some(sub) = session.subscribed.get_mut(&doc) {
            sub.pushed = state.server_vv.clone();
            match code {
                // Pushing again won't help.
                ErrorCode::Forbidden
                | ErrorCode::InvalidUpdate
                | ErrorCode::TooLarge
                | ErrorCode::BadEntry
                | ErrorCode::NeedsUpdate => {
                    sub.writable = false;
                }
                _ => {}
            }
        }
        match code {
            // Push what the server lacks, now.
            ErrorCode::MissingDependencies => {
                self.mark_changed(doc);
                self.sync_outgoing()
            }
            // Try again on the driver's next retry tick (see [`Self::sync_retry`]), so a failing
            // server isn't hammered.
            ErrorCode::Internal
            | ErrorCode::NotSubscribed
            | ErrorCode::Unspecified
            | ErrorCode::StaleEpoch => {
                if let Some(session) = self.sync.as_mut() {
                    session.retry.insert(doc);
                }
                Ok(Vec::new())
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The server says a document is end-to-end encrypted: note its workspace is, and subscribe
    /// to it again as encrypted.
    fn resubscribe_encrypted(&mut self, doc: Uuid) -> Result<Vec<ClientMessage>> {
        let joining = self.sync.as_ref().and_then(|s| s.joining);
        let ws = joining.unwrap_or(*self.workspace.id().as_uuid());
        let already =
            crate::e2ee::is_encrypted(&self.store, &ws).map_err(|e| Error::Corrupt(e.message))?;
        // A document of a workspace being converted, sealed since: subscribed again, sealed.
        if already && self.is_readable(doc)? {
            crate::e2ee::now_sealed(&mut self.store, &ws, &[doc])
                .map_err(|e| Error::Corrupt(e.message))?;
            if let Some(session) = self.sync.as_mut() {
                session.subscribed.remove(&doc);
            }
            return self.sync_subscribe_missing();
        }
        crate::e2ee::mark_encrypted(&mut self.store, &ws).map_err(|e| Error::Corrupt(e.message))?;
        if already {
            // Subscribed as encrypted and still refused: nothing more to try now.
            return Ok(Vec::new());
        }
        if joining == Some(doc) {
            if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
                sub.encrypted = true;
            }
            return Ok(vec![subscribe(
                doc,
                WorkspaceId::from_uuid(ws),
                WireKind::Workspace,
                0,
                Vec::new(),
                None,
                true,
                Vec::new(),
                "",
            )]);
        }
        if let Some(session) = self.sync.as_mut() {
            session.subscribed.clear();
            session.in_flight.clear();
        }
        self.sync_subscribe_missing()
    }

    /// The server says a document of an encrypted workspace isn't sealed there (its workspace is
    /// being converted, docs/phase11.md §8): subscribe to it again as standard, if that may be.
    fn resubscribe_standard(&mut self, doc: Uuid) -> Result<Vec<ClientMessage>, SyncError> {
        let corrupt = |e: crate::api::ApiError| Error::Corrupt(e.message);
        if self.is_readable(doc)? {
            // Subscribed as standard and still refused: nothing more to try now.
            if !self.asked_sealed(doc) {
                return Ok(Vec::new());
            }
            if let Some(session) = self.sync.as_mut() {
                session.subscribed.remove(&doc);
            }
            return Ok(self.sync_subscribe_missing()?);
        }
        let proofs = self.proofs();
        crate::e2ee::take_proofs(&mut self.store, &proofs).map_err(corrupt)?;
        let joining = self.sync.as_ref().and_then(|s| s.joining);
        let may = if let Some(ws) = joining {
            crate::e2ee::Readable::load(&self.store, &ws)
                .map_err(corrupt)?
                .may_be(&doc, &doc, false)
        } else {
            let key = doc.to_string();
            let only_here =
                self.store.load(&key)?.is_some() && !self.store.sync_state(&key)?.on_server;
            self.readable()?
                .may_be(&doc, &self.container_of(doc), only_here)
        };
        if !may {
            return self.refuse_readable(doc);
        }
        crate::e2ee::set_standard(&mut self.store, &[doc], true).map_err(corrupt)?;
        if let Some(session) = self.sync.as_mut() {
            session.subscribed.remove(&doc);
        }
        Ok(self.sync_subscribe_missing()?)
    }

    /// The proofs that encryption was turned off the server showed on this connection.
    fn proofs(&self) -> Vec<Vec<u8>> {
        self.sync
            .as_ref()
            .map(|s| s.turned_off.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Checks and opens an encrypted document's entries (docs/phase11.md §4.2), taking the keys
    /// and certificates that came with them first. An entry that can't be opened yet (its key or
    /// its device's certificate isn't trusted here yet), or doesn't check out (quarantined), is
    /// held back: kept as it came, never imported until it opens ([`Self::release_held_back`]).
    /// Also checks a compacted snapshot covers what this device knows the server had (§4.4), and
    /// answers with what to send if it doesn't.
    fn open_entries(
        &mut self,
        doc: Uuid,
        u: &drusite_proto::Updates,
    ) -> Result<(Vec<Entry>, Vec<ClientMessage>)> {
        let joining = self.sync.as_ref().and_then(|s| s.joining);
        let ws = joining.unwrap_or(*self.workspace.id().as_uuid());
        crate::e2ee::mark_encrypted(&mut self.store, &ws).map_err(|e| Error::Corrupt(e.message))?;
        let proofs = self.proofs();
        let learned = crate::e2ee::accept(
            &mut self.store,
            &ws,
            &proofs,
            &u.keys,
            &u.certificates,
            &u.accounts,
        )
        .map_err(|e| Error::Corrupt(e.message))?;
        if learned {
            // What was held back for want of these may open now.
            self.release_held_back()?;
        }
        let kind = self
            .sync
            .as_ref()
            .and_then(|s| s.subscribed.get(&doc))
            .map_or(
                if doc == ws {
                    WireKind::Workspace
                } else {
                    WireKind::Page
                },
                |s| s.kind,
            );
        let Some(sealer) =
            crate::e2ee::Sealer::load(&self.store).map_err(|e| Error::Corrupt(e.message))?
        else {
            return Ok((Vec::new(), Vec::new()));
        };
        let mut opened = Vec::with_capacity(u.entries.len());
        let mut held_back = Vec::new();
        for entry in &u.entries {
            match sealer.open(&ws, &doc, kind, &entry.data) {
                Ok(data) => opened.push(Entry {
                    seq: entry.seq,
                    data,
                    snapshot: entry.snapshot,
                }),
                // Not openable yet (the key or the signer's certificate isn't trusted here yet),
                // or doesn't check out: never applied as it is, but kept, and opened once this
                // device learns what it lacked. (0.7.1 dropped these for good once a later entry
                // came, and everything that built on them stayed waiting.)
                Err(e) => {
                    let bad = matches!(e, crate::e2ee::OpenError::Bad(_));
                    if bad {
                        self.quarantined += 1;
                    }
                    held_back.push(crate::e2ee::HeldBack::new(
                        &ws,
                        &doc,
                        kind as i32,
                        entry.seq,
                        entry.snapshot,
                        &entry.data,
                        bad,
                    ));
                }
            }
        }
        crate::e2ee::hold_back(&mut self.store, held_back)
            .map_err(|e| Error::Corrupt(e.message))?;
        if !opened.is_empty() {
            crate::e2ee::now_sealed(&mut self.store, &ws, &[doc])
                .map_err(|e| Error::Corrupt(e.message))?;
        }
        if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
            for e in &opened {
                if let Ok(v) = drusite_crdt::blob_version(&e.data) {
                    sub.seen.merge(&v);
                    sub.held.push((e.seq, v));
                }
            }
        }
        let mut out = Vec::new();
        if let Some(c) = &u.compacted {
            // What the server is known to have held through the snapshot's sequence number.
            // Not everything this device knows the server has: changes logged after the
            // snapshot aren't in it, and needn't be (checking those made 0.3.0 devices report
            // good snapshots as bad).
            let mut known = VersionVector::default();
            if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
                for (_, v) in sub.held.iter().filter(|(seq, _)| *seq <= c.through_seq) {
                    known.merge(v);
                }
                sub.held.retain(|(seq, _)| *seq > c.through_seq);
            }
            match sealer
                .snapshot_version(&ws, &doc, &c.header, &c.sealed_version)
                .and_then(|v| VersionVector::decode(&v).ok())
            {
                Some(covered) if covered.includes_vv(&known) => {}
                Some(covered) => {
                    // Missing changes the server had: say so, and push everything beyond it.
                    out.push(ClientMessage::new(client_message::Body::BadSnapshot(
                        drusite_proto::BadSnapshot {
                            doc: doc.as_bytes().to_vec(),
                            through_seq: c.through_seq,
                        },
                    )));
                    if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
                        sub.pushed = covered;
                    }
                    self.mark_changed(doc);
                    out.extend(self.sync_outgoing()?);
                }
                // Sealed under a key this device doesn't have: checked when it does.
                None => {}
            }
        }
        Ok((opened, out))
    }

    /// Imports a server's entries for one document ([`Self::import_all`]). One that can't be
    /// applied (it touches what never changes, or isn't a Loro update) is left out, and the rest go
    /// on: whoever may edit one document can't stop the others.
    fn import_entries(&mut self, doc: Uuid, entries: &[Entry]) -> Result<()> {
        let refused = match self.import_all(doc, entries) {
            Err(Error::Document(e)) => e,
            other => return other,
        };
        if self.sync.as_ref().is_some_and(|s| s.joining == Some(doc)) {
            return Err(refused.into());
        }
        self.load_again(doc)?;
        for entry in entries {
            match self.import_all(doc, std::slice::from_ref(entry)) {
                Err(Error::Document(e)) => {
                    eprintln!("drusite: an update to a document wasn't applied: {e}");
                    self.quarantined += 1;
                    self.load_again(doc)?;
                    self.leave_out(doc, entry)?;
                }
                other => other?,
            }
        }
        Ok(())
    }

    /// An entry this device won't apply: it isn't asked for again, nor missed in a snapshot that
    /// lacks it. (A page not here yet records nothing, so all of it comes again next time.)
    fn leave_out(&mut self, doc: Uuid, entry: &Entry) -> Result<()> {
        let key = doc.to_string();
        if self.store.load(&key)?.is_some() {
            let mut state = self.store.sync_state(&key)?;
            state.server_seq = state.server_seq.max(entry.seq);
            self.store.set_sync_state(&key, &state)?;
        }
        if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
            sub.held.retain(|(seq, _)| *seq != entry.seq);
        }
        Ok(())
    }

    /// Goes back to `doc` as it was last saved: an import that failed partway leaves a document that
    /// can't be used.
    fn load_again(&mut self, doc: Uuid) -> Result<()> {
        let ws = self.workspace.id();
        if doc == *ws.as_uuid()
            || self
                .workspace
                .tree_ids()
                .contains(&WorkspaceId::from_uuid(doc))
        {
            let (workspace, at) = self.store.load_workspace(ws)?;
            self.workspace = workspace;
            self.workspace_at = at;
            self.own_peer(&ws.to_string(), self.workspace.peer());
            self.attach_trees()?;
            self.search.workspace_changed();
        } else if self.open.contains_key(&PageId::from_uuid(doc)) {
            let id = PageId::from_uuid(doc);
            let (page, at) = self.store.load_page(id)?;
            self.own_peer(&doc.to_string(), page.peer());
            if let Some(open) = self.open.get_mut(&id) {
                open.page = page;
                open.at = at;
            }
        }
        Ok(())
    }

    /// Imports a server's entries for one document, creating it here if it's new to this
    /// device, and records how far the server is known to be.
    fn import_all(&mut self, doc: Uuid, entries: &[Entry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let joining = self.sync.as_ref().and_then(|s| s.joining);
        if joining == Some(doc) {
            self.adopt_workspace(WorkspaceId::from_uuid(doc), entries)?;
            if let Some(session) = self.sync.as_mut() {
                session.joining = None;
                if let Some(sub) = session.subscribed.get_mut(&doc) {
                    sub.pushed = self.workspace.version();
                }
            }
            return Ok(());
        }
        let key = doc.to_string();
        let mut state = self.store.sync_state(&key)?;
        let parts: Vec<&[u8]> = entries.iter().map(|e| e.data.as_slice()).collect();
        let mut reached = VersionVector::default();
        for part in &parts {
            reached.merge(&drusite_crdt::blob_version(part)?);
        }

        // The version this device holds once the entries are in. An update that needs another
        // writer's changes not here yet waits in memory, unapplied: see `keep_waiting`.
        let local: VersionVector;
        let tree = WorkspaceId::from_uuid(doc);
        if self.workspace.tree_ids().contains(&tree) || self.wanted_trees.contains(&tree) {
            let deleted = self.workspace.deleted_pages()?;
            if self.workspace.tree_ids().contains(&tree) {
                for part in &parts {
                    self.workspace.tree_import(tree, part)?;
                }
                if let Some(at) = self.tree_at.get_mut(&tree) {
                    self.store.save_tree(&self.workspace, tree, at)?;
                }
            } else {
                self.adopt_tree(tree, &parts)?;
                state.on_server = true;
            }
            local = self.workspace.tree_version(tree)?;
            self.search.workspace_changed();
            self.keep_waiting(&key, entries, &local)?;
            state.server_vv.merge(&reached);
            state.server_seq = state
                .server_seq
                .max(entries.iter().map(|e| e.seq).max().unwrap_or(0));
            self.store.set_sync_state(&key, &state)?;
            if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
                sub.pushed.merge(&reached);
            }
            return self.workspace_came(&deleted);
        }
        self.search_changed(doc);
        let mut deleted = None;
        if doc == *self.workspace.id().as_uuid() {
            deleted = Some(self.workspace.deleted_pages()?);
            for part in &parts {
                self.workspace.import(part)?;
            }
            local = self.workspace.version();
            self.store
                .save_workspace(&self.workspace, &mut self.workspace_at)?;
        } else {
            let id = PageId::from_uuid(doc);
            let mut parted = false;
            let mut waiting = Vec::new();
            let mut clashes = false;
            if let Some(open) = self.open.get_mut(&id) {
                let before = open.page.version();
                let mut updated = Vec::new();
                let mut removed = Vec::new();
                let mut shapes = Vec::new();
                let mut shapes_removed = Vec::new();
                for part in &parts {
                    let patch = open.page.import(part)?;
                    updated.extend(patch.updated);
                    removed.extend(patch.removed);
                    shapes.extend(patch.shapes);
                    shapes_removed.extend(patch.shapes_removed);
                }
                let split = open.page.part_clashes(&before, &updated, &removed, |p| {
                    self.store.is_own_peer(&key, p)
                })?;
                parted = !split.patch.is_empty();
                updated.extend(split.patch.updated);
                removed.extend(split.patch.removed);
                waiting = split.waiting;
                clashes = open.page.has_clashes();
                updated.sort_unstable();
                updated.dedup();
                local = open.page.version();
                self.store.save_page(&open.page, &mut open.at)?;
                let mut patch = patch_for(&open.page, &updated, &removed)
                    .map_err(|e| Error::Corrupt(e.message))?;
                shapes.sort_unstable();
                shapes.dedup();
                crate::engine::add_shapes(&mut patch, &open.page, &shapes, &shapes_removed)
                    .map_err(|e| Error::Corrupt(e.message))?;
                if !patch.is_empty() {
                    (self.events)(Event::PageChanged { page: id, patch });
                }
            } else if self.store.load(&key)?.is_some() {
                let (mut page, mut at) = self.store.load_page(id)?;
                let mut other = false;
                let before = page.version();
                let mut updated = Vec::new();
                let mut removed = Vec::new();
                for part in &parts {
                    match page.import(part) {
                        Err(drusite_crdt::Error::WrongDocument) if page.is_account() => {
                            other = true;
                            break;
                        }
                        r => {
                            let patch = r?;
                            updated.extend(patch.updated);
                            removed.extend(patch.removed);
                        }
                    }
                }
                if other {
                    local = self.adopt_account_copy(&page, &parts)?;
                } else {
                    updated.sort_unstable();
                    updated.dedup();
                    let split = page.part_clashes(&before, &updated, &removed, |p| {
                        self.store.is_own_peer(&key, p)
                    })?;
                    if !split.patch.is_empty() {
                        parted = true;
                        self.own_peer(&key, page.peer());
                    }
                    waiting = split.waiting;
                    local = page.version();
                    self.store.save_page(&page, &mut at)?;
                }
            } else if self.store.is_elsewhere(&key)? {
                // Another workspace's page, listed in this one's tree: not this one's to have.
                return Ok(());
            } else if !self.workspace.all_pages().contains(&id) && !self.is_account_document(doc) {
                // Deleted for good here while its subscription was still open: not brought back.
                return Ok(());
            } else {
                // New to this device: made from the server's copy.
                let page = Page::load_all(&parts)?;
                if page.id() != id {
                    return Err(drusite_crdt::Error::WrongDocument.into());
                }
                local = page.version();
                self.store.create_page(&page)?;
                state.on_server = true;
            }
            if parted {
                self.changed(doc);
            }
            if !waiting.is_empty() {
                self.wait_with(&key, waiting)?;
            }
            if clashes {
                (self.events)(Event::ClashesChanged { page: id });
            }
        }
        self.keep_waiting(&key, entries, &local)?;
        // What the server has, it has, applied here or not.
        state.server_vv.merge(&reached);
        state.server_seq = state
            .server_seq
            .max(entries.iter().map(|e| e.seq).max().unwrap_or(0));
        self.store.set_sync_state(&key, &state)?;
        // Nothing here that didn't come from there.
        if state.server_vv.includes_vv(&local) {
            self.store.all_sent(&key)?;
        }
        if let Some(sub) = self.sync.as_mut().and_then(|s| s.subscribed.get_mut(&doc)) {
            sub.pushed.merge(&reached);
        }
        match deleted {
            Some(deleted) => self.workspace_came(&deleted),
            None => Ok(()),
        }
    }

    /// Changes to the page tree came in and are saved. What this device has to put right goes
    /// before telling the UI, which would leave a page that's about to come back. `deleted` is what
    /// was in the trash before.
    fn workspace_came(&mut self, deleted: &HashMap<PageId, i64>) -> Result<()> {
        self.keep_written(deleted)
            .and_then(|()| self.settle_workspace())
            .and_then(|()| self.announce_workspace())
            .map_err(|e| Error::Corrupt(e.message))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::StoreKey;
    use crate::api::Command;
    use drusite_proto::{Subscribed, server_message::Body};

    fn core() -> (Core, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        (core, dir)
    }

    fn pushes(messages: &[ClientMessage]) -> usize {
        messages
            .iter()
            .filter(|m| matches!(m.body, Some(client_message::Body::Push(_))))
            .count()
    }

    /// A device joining its account's workspace must never push its own workspace's history
    /// into the account's, even if the server answers `Subscribed` without sending anything.
    #[test]
    fn a_joining_device_never_pushes_its_own_workspace_as_the_accounts() {
        let (mut phone, _d) = core();
        let account = WorkspaceId::new();
        phone.sync_start_join(account).unwrap();
        let replies = phone
            .sync_receive(ServerMessage::new(Body::Subscribed(Subscribed {
                doc: account.as_uuid().as_bytes().to_vec(),
                head_seq: 0,
                created: false,
                writable: true,
                version: Vec::new(),
                peers: Vec::new(),
                ..Default::default()
            })))
            .unwrap();
        assert_eq!(pushes(&replies), 0);
        phone.mark_changed(*account.as_uuid());
        assert_eq!(pushes(&phone.sync_outgoing().unwrap()), 0);
    }

    /// Someone who can edit a shared tree can send a change to what the tree says it is. The
    /// device refuses it every time it comes, saves nothing of it, and opens again.
    #[test]
    fn a_tree_made_out_to_be_another_is_refused_each_time_and_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let key = StoreKey::generate().unwrap();
        let open = || Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
        let entry = |seq, data| Entry {
            seq,
            data,
            ..Entry::default()
        };
        let mut other = drusite_crdt::Workspace::create().unwrap();
        let plan = other.create_page(None, "Plan").unwrap().id();
        let tree = other.create_tree().unwrap();
        other.move_to_tree(plan, Some(tree)).unwrap();
        let whole = other.tree_export_snapshot(tree).unwrap();
        let bad = {
            let doc = loro::LoroDoc::new();
            doc.import(&whole).unwrap();
            let before = doc.oplog_vv();
            doc.get_map("meta")
                .insert("workspace", "not an ID")
                .unwrap();
            doc.commit();
            doc.export(loro::ExportMode::updates(&before)).unwrap()
        };

        let mut device = open();
        device.wanted_trees.insert(tree);
        let doc = *tree.as_uuid();
        device.import_entries(doc, &[entry(1, whole)]).unwrap();
        for _ in 0..3 {
            assert!(device.import_all(doc, &[entry(2, bad.clone())]).is_err());
            device.save_trees().unwrap();
        }
        drop(device);
        let mut device = open();
        assert_eq!(device.workspace.tree_ids(), [tree]);
        assert_eq!(device.workspace.title(plan).unwrap(), "Plan");
        // What others write goes on arriving.
        let before = other.tree_version(tree).unwrap();
        other.set_title(plan, "Plan B").unwrap();
        let good = other.tree_export_updates(tree, &before).unwrap();
        device.import_entries(doc, &[entry(3, good)]).unwrap();
        assert_eq!(device.workspace.title(plan).unwrap(), "Plan B");
    }

    /// The server refusing the workspace ends sync, rather than leaving a dead connection.
    #[test]
    fn a_refused_workspace_ends_sync() {
        let (mut phone, _d) = core();
        let account = WorkspaceId::new();
        phone.sync_start_join(account).unwrap();
        let refused = phone.sync_receive(ServerMessage::new(Body::Error(drusite_proto::Error {
            code: ErrorCode::Forbidden as i32,
            message: "no".into(),
            doc: account.as_uuid().as_bytes().to_vec(),
            push_id: 0,
            version: Vec::new(),
        })));
        assert!(matches!(refused, Err(SyncError::Forbidden(_))));
    }

    fn push_ids(messages: &[ClientMessage]) -> Vec<u64> {
        messages
            .iter()
            .filter_map(|m| match &m.body {
                Some(client_message::Body::Push(p)) => Some(p.push_id),
                _ => None,
            })
            .collect()
    }

    /// A refused push takes every later in-flight push of the same document with it: they
    /// built on it, so an `Ack` for one of them mustn't mark the refused changes as stored.
    #[test]
    fn a_refused_push_voids_the_pushes_built_on_it() {
        let (mut mac, _d) = core();
        let ws = mac.workspace_id();
        let doc = ws.as_uuid().as_bytes().to_vec();
        mac.sync_start().unwrap();
        let subscribed = |version: Vec<u8>| {
            ServerMessage::new(Body::Subscribed(Subscribed {
                doc: doc.clone(),
                head_seq: 1,
                created: true,
                writable: true,
                version,
                peers: Vec::new(),
                ..Default::default()
            }))
        };
        mac.sync_receive(subscribed(VersionVector::default().encode()))
            .unwrap();
        mac.handle(Command::CreatePage {
            parent: None,
            title: "one".into(),
            placed: false,
        })
        .unwrap();
        let first = push_ids(&mac.sync_outgoing().unwrap());
        mac.handle(Command::CreatePage {
            parent: None,
            title: "two".into(),
            placed: false,
        })
        .unwrap();
        let second = push_ids(&mac.sync_outgoing().unwrap());
        assert_eq!((first.len(), second.len()), (1, 1));

        // The first fails on the server; the second, built on it, is stored and acknowledged.
        mac.sync_receive(ServerMessage::new(Body::Error(drusite_proto::Error {
            code: ErrorCode::Internal as i32,
            message: "database hiccup".into(),
            doc: doc.clone(),
            push_id: first[0],
            version: Vec::new(),
        })))
        .unwrap();
        mac.sync_receive(ServerMessage::new(Body::Ack(drusite_proto::Ack {
            doc: doc.clone(),
            push_id: second[0],
            seq: 2,
            ..Default::default()
        })))
        .unwrap();
        // So the server isn't known to have either page yet: the next push carries both.
        let state = mac.store.sync_state(&ws.to_string()).unwrap();
        assert!(!state.server_vv.includes_vv(&mac.workspace.version()));
        mac.mark_changed(*ws.as_uuid());
        let third = push_ids(&mac.sync_outgoing().unwrap());
        assert_eq!(third.len(), 1);

        // "Missing dependencies" says what the server has, and pushes again from there at once.
        let again = mac
            .sync_receive(ServerMessage::new(Body::Error(drusite_proto::Error {
                code: ErrorCode::MissingDependencies as i32,
                message: "gap".into(),
                doc: doc.clone(),
                push_id: third[0],
                version: VersionVector::default().encode(),
            })))
            .unwrap();
        assert_eq!(push_ids(&again).len(), 1);
    }

    /// An update that needs another writer's change this device hasn't got yet is kept on disk
    /// until that change arrives, page closed or not.
    #[test]
    fn an_update_waiting_for_its_dependencies_is_kept_until_it_applies() {
        let dir = tempfile::tempdir().unwrap();
        let key = StoreKey::generate().unwrap();
        let open =
            |dir: &tempfile::TempDir| Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
        let mut device = open(&dir);
        let crate::api::Response::PageCreated { page: info } = device
            .handle(Command::CreatePage {
                parent: None,
                title: "p".into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        let id = info.id;
        let snapshot = device.page_snapshot(id).unwrap().unwrap().0;
        // Two other writers: B's edit builds on A's.
        let mut a = Page::load(&snapshot).unwrap();
        let mut b = Page::load(&snapshot).unwrap();
        let block = a.order()[0];
        let start = a.version();
        a.insert_text(block, 0, "alpha").unwrap();
        let from_a = a.export_updates(&start).unwrap();
        b.import(&from_a).unwrap();
        let before_b = b.version();
        b.insert_text(block, 0, "beta ").unwrap();
        let from_b = b.export_updates(&before_b).unwrap();

        let doc = id.as_uuid().as_bytes().to_vec();
        let deliver = |device: &mut Core, seq: u64, data: Vec<u8>| {
            device
                .sync_receive(ServerMessage::new(Body::Updates(drusite_proto::Updates {
                    doc: doc.clone(),
                    entries: vec![Entry {
                        seq,
                        data,
                        snapshot: false,
                    }],
                    peers: Vec::new(),
                    ..Default::default()
                })))
                .unwrap();
        };
        let seq = |device: &Core| {
            device
                .sync_status()
                .unwrap()
                .into_iter()
                .find(|d| d.doc == id.to_string())
                .unwrap()
                .server_seq
        };
        device.sync_start().unwrap();
        // B's arrives first: it can't apply yet, but it's kept on disk.
        deliver(&mut device, 3, from_b.clone());
        assert_eq!(seq(&device), 3);
        let text =
            |device: &Core| device.store.load_page(id).unwrap().0.blocks().unwrap()[0].text();
        assert_eq!(text(&device), "");
        // The device restarts while it waits; then A's arrives, and both apply.
        drop(device);
        let mut device = open(&dir);
        device.sync_start().unwrap();
        deliver(&mut device, 2, from_a);
        assert_eq!(text(&device), "beta alpha");
    }

    /// A device with notes of its own can't take another workspace.
    #[test]
    fn only_a_blank_device_joins() {
        let (mut mac, _d) = core();
        mac.handle(Command::CreatePage {
            parent: None,
            title: "Mine".into(),
            placed: false,
        })
        .unwrap();
        assert!(!mac.is_blank().unwrap());
        assert!(mac.sync_start_join(WorkspaceId::new()).is_err());
    }

    /// A new workspace made on a device that has others is its own, though it's empty: it goes
    /// to the server as another of the account's, rather than the device taking one it has.
    #[test]
    fn a_new_workspace_on_a_device_with_others_is_its_own() {
        let (mut mac, _d) = core();
        let first = mac.workspace.id();
        mac.handle(Command::CreateWorkspace {
            name: "Garden".into(),
            icon: String::new(),
            encrypted: false,
        })
        .unwrap();
        assert_ne!(mac.workspace.id(), first);
        assert!(!mac.is_blank().unwrap());
        assert_eq!(mac.workspace_to_join(&[(first, true)]).unwrap(), Join::Own);
    }

    /// The empty, untitled page a new install opens on isn't notes of its own; typing in it is.
    #[test]
    fn an_empty_first_page_is_still_blank() {
        let (mut phone, _d) = core();
        let crate::api::Response::PageCreated { page } = phone
            .handle(Command::CreatePage {
                parent: None,
                title: String::new(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        assert!(phone.is_blank().unwrap());
        let crate::api::Response::Opened { view } =
            phone.handle(Command::OpenPage { page: page.id }).unwrap()
        else {
            panic!()
        };
        phone
            .handle(Command::Edit {
                page: page.id,
                edits: vec![crate::api::Edit::InsertText {
                    block: view.blocks[0].id,
                    pos: 0,
                    text: "x".into(),
                }],
            })
            .unwrap();
        assert!(!phone.is_blank().unwrap());
    }
}
