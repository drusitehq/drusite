// SPDX-License-Identifier: AGPL-3.0-or-later

//! Several workspaces on one device: the list (this device's and the account's), making one,
//! switching between them, renaming, and removing one from this device.
//!
//! Every workspace's documents live in the device's one encrypted store, each tagged with its
//! workspace (see [`crate::store::Store::set_current`]). One is open at a time: its pages are the
//! tree, search and the Markdown folder cover it, and sync runs for it. Switching saves nothing
//! extra (every edit is saved as it's made), loads the other workspace, and reconnects sync.
//! A workspace of the account's that this device doesn't have yet comes from the server the
//! first time it's opened.

use drusite_crdt::{SettingValue, Workspace};
use drusite_model::WorkspaceId;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::api::{ApiError, ErrorCode, Event};
use crate::engine::Core;

/// What to say when another workspace was opened while a request for the last one was out.
pub(crate) const SWITCHED: &str =
    "Another workspace was opened before this was done. Open the first one again, and try again.";

/// The workspace document's settings that name it.
const NAME: &str = "workspaceName";
const ICON: &str = "workspaceIcon";
/// Whether an owner turned the server's AI off for this (encrypted) workspace. The server can't
/// read or change it, so what it says can only restrict further.
const SERVER_AI_OFF: &str = "serverAiOff";

/// A workspace, as the switcher lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    pub id: WorkspaceId,
    pub name: String,
    /// An emoji, or empty for the name's first letter.
    pub icon: String,
    /// `owner`, `editor` or `viewer`, as the server last said; `None` for a workspace only on
    /// this device.
    pub role: Option<String>,
    /// This device has it.
    pub here: bool,
    /// It's the one open.
    pub current: bool,
    /// End-to-end encrypted (docs/phase11.md §2): the switcher shows a lock.
    pub encrypted: bool,
    /// An encrypted workspace whose owner lets the server's AI read pages when asked (§6): the
    /// lock shows a dot.
    pub server_ai: bool,
}

fn setting_text(ws: &Workspace, key: &str) -> String {
    ws.settings()
        .ok()
        .and_then(|all| {
            all.into_iter().find_map(|(k, v)| match v {
                SettingValue::Text(t) if k == key => Some(t),
                _ => None,
            })
        })
        .unwrap_or_default()
}

/// Whether a workspace was never named: the one a new install starts with. One somebody made has
/// a name.
pub(crate) fn is_unnamed(ws: &Workspace) -> bool {
    setting_text(ws, NAME).trim().is_empty()
}

/// What an owner chose about the server's AI, as the workspace itself keeps it: `true` for off.
fn server_ai_off(ws: &Workspace) -> Option<bool> {
    ws.settings().ok()?.into_iter().find_map(|(k, v)| match v {
        SettingValue::Bool(off) if k == SERVER_AI_OFF => Some(off),
        _ => None,
    })
}

fn turned_off() -> ApiError {
    ApiError::new(
        ErrorCode::Invalid,
        "An owner of this end-to-end encrypted workspace turned off your server's AI for it. Turn \
         it back on in Settings → AI, or choose a model on this device.",
    )
}

/// A workspace's name, or "Personal" for one that was never named (the one every account had
/// before there could be several).
pub(crate) fn name_of(ws: &Workspace) -> String {
    let name = setting_text(ws, NAME);
    if name.trim().is_empty() {
        "Personal".to_owned()
    } else {
        name
    }
}

/// A workspace of this device that isn't open, loaded for work beside the open one.
pub(crate) struct Elsewhere {
    workspace: Workspace,
    at: crate::store::SavePoint,
    tree_at: std::collections::HashMap<WorkspaceId, crate::store::SavePoint>,
}

impl std::fmt::Debug for Elsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Elsewhere")
            .field(&self.workspace.id())
            .finish()
    }
}

impl Core {
    /// Loads workspace `id`, which isn't the open one, with its restricted trees.
    pub(crate) fn elsewhere(&mut self, id: WorkspaceId) -> Result<Elsewhere, ApiError> {
        let (workspace, at) = self.store.load_workspace(id)?;
        let mut there = Elsewhere {
            workspace,
            at,
            tree_at: std::collections::HashMap::new(),
        };
        self.visit(&mut there, |core| Ok(core.attach_trees()?))?;
        Ok(there)
    }

    /// Runs `f` with the workspace `there` in place of the open one: everything that works on
    /// "the workspace" (sealing, snapshots, where a page is) then works on it. Nothing shows: no
    /// events, and the open workspace is back afterwards, whatever `f` answers. Only for reading
    /// and sending; `f` mustn't open another workspace.
    pub(crate) fn visit<T>(
        &mut self,
        there: &mut Elsewhere,
        f: impl FnOnce(&mut Self) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        fn swap(core: &mut Core, there: &mut Elsewhere) {
            std::mem::swap(&mut core.workspace, &mut there.workspace);
            std::mem::swap(&mut core.workspace_at, &mut there.at);
            std::mem::swap(&mut core.tree_at, &mut there.tree_at);
        }
        let id = there.workspace.id().to_string();
        swap(self, there);
        let current = self.store.swap_current(Some(id));
        let open = std::mem::take(&mut self.open);
        let wanted_trees = std::mem::take(&mut self.wanted_trees);
        let events = std::mem::replace(&mut self.events, Box::new(|_| {}));
        let on_change = self.on_change.take();
        let result = f(self);
        self.on_change = on_change;
        self.events = events;
        self.wanted_trees = wanted_trees;
        self.open = open;
        self.store.swap_current(current);
        swap(self, there);
        result
    }

    /// Runs `f` in workspace `id`, open or not, for work that began there and has something to
    /// write. In one that isn't open it's saved, and goes up as any workspace's unsent changes do.
    pub(crate) fn in_workspace<T>(
        &mut self,
        id: WorkspaceId,
        f: impl FnOnce(&mut Self) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        if id == self.workspace.id() {
            return f(self);
        }
        let mut there = self.elsewhere(id)?;
        // The connection is the open workspace's: it isn't told of another's documents.
        let session = self.sync.take();
        let result = self.visit(&mut there, f);
        self.sync = session;
        if let Some(notify) = &self.on_change {
            notify();
        }
        result
    }

    /// Documents that say no workspace go to the one whose tree lists them, if exactly one does.
    /// The rest stay as they are: kept, and no workspace's to show, send or delete.
    pub(crate) fn place_docs(&mut self) -> crate::Result<()> {
        let loose = self.store.unplaced_docs()?;
        if loose.is_empty() {
            return Ok(());
        }
        let mut listed: Vec<(String, std::collections::HashSet<String>)> = Vec::new();
        for ws in self.store.workspaces()? {
            let pages = if ws == self.workspace.id() {
                self.workspace.all_pages()
            } else {
                match self.elsewhere(ws) {
                    Ok(there) => there.workspace.all_pages(),
                    Err(_) => continue,
                }
            };
            listed.push((
                ws.to_string(),
                pages.iter().map(ToString::to_string).collect(),
            ));
        }
        for doc in loose {
            let mut of = listed.iter().filter(|(_, pages)| pages.contains(&doc));
            if let (Some((ws, _)), None) = (of.next(), of.next()) {
                self.store.place_doc(&doc, ws)?;
            }
        }
        Ok(())
    }

    /// Every workspace this device has, and the account's that it doesn't, by name.
    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceInfo>, ApiError> {
        let current = self.workspace.id();
        let account = self.store.account_workspaces()?;
        let role_of = |id: &WorkspaceId| {
            account
                .iter()
                .find(|(a, _, _)| *a == id.to_string())
                .map(|(_, _, r)| r.clone())
        };
        let mut out = Vec::new();
        for id in self.store.workspaces()? {
            let (name, icon, ai_off) = if id == current {
                (
                    name_of(&self.workspace),
                    setting_text(&self.workspace, ICON),
                    server_ai_off(&self.workspace),
                )
            } else {
                match self.store.load_workspace(id) {
                    Ok((ws, _)) => (name_of(&ws), setting_text(&ws, ICON), server_ai_off(&ws)),
                    Err(_) => continue,
                }
            };
            out.push(WorkspaceInfo {
                role: role_of(&id),
                encrypted: crate::e2ee::is_encrypted(&self.store, id.as_uuid())?,
                server_ai: ai_off != Some(true)
                    && crate::e2ee::server_ai(&self.store, id.as_uuid())?,
                id,
                name,
                icon,
                here: true,
                current: id == current,
            });
        }
        for (id, name, role) in account {
            let Ok(id) = id.parse::<WorkspaceId>() else {
                continue;
            };
            if out.iter().any(|w| w.id == id) {
                continue;
            }
            let encrypted = crate::e2ee::is_encrypted(&self.store, id.as_uuid())?;
            out.push(WorkspaceInfo {
                id,
                // An encrypted workspace's name is in its own document: the server can't say it.
                name: if !name.is_empty() {
                    name
                } else if encrypted {
                    "Encrypted workspace".to_owned()
                } else {
                    "Untitled workspace".to_owned()
                },
                encrypted,
                server_ai: crate::e2ee::server_ai(&self.store, id.as_uuid())?,
                icon: String::new(),
                role: Some(role),
                here: false,
                current: false,
            });
        }
        Ok(out)
    }

    /// Makes a new, empty workspace on this device and opens it. It goes to the server the next
    /// time this device syncs, as the account's.
    pub(crate) fn create_workspace(
        &mut self,
        name: &str,
        icon: &str,
    ) -> Result<WorkspaceId, ApiError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "A workspace needs a name.",
            ));
        }
        let mut ws = Workspace::create()?;
        ws.set_setting(
            NAME,
            Some(SettingValue::Text(name.chars().take(80).collect())),
        )?;
        if !icon.trim().is_empty() {
            ws.set_setting(ICON, Some(SettingValue::Text(icon.trim().to_owned())))?;
        }
        let id = ws.id();
        self.store.set_current(&id.to_string())?;
        let at = self.store.create_workspace(&ws)?;
        self.open_workspace(ws, at)?;
        Ok(id)
    }

    /// Opens workspace `id`. One this device doesn't have yet is fetched from the server: the
    /// switch finishes when it arrives ([`Event::WorkspaceChanged`]).
    pub(crate) fn switch_workspace(&mut self, id: WorkspaceId) -> Result<(), ApiError> {
        if id == self.workspace.id() {
            return Ok(());
        }
        if self.store.workspaces()?.contains(&id) {
            self.store.set_current(&id.to_string())?;
            let (ws, at) = self.store.load_workspace(id)?;
            return self.open_workspace(ws, at);
        }
        let role = self
            .store
            .account_workspaces()?
            .into_iter()
            .find(|(a, _, _)| *a == id.to_string())
            .map(|(_, _, r)| r);
        // A guest can't have the workspace document: a stand-in holds the pages shared with
        // them, which come as their trees.
        if role.as_deref() == Some("guest") {
            let ws = Workspace::guest(id)?;
            self.store.set_current(&id.to_string())?;
            let at = self.store.create_workspace(&ws)?;
            return self.open_workspace(ws, at);
        }
        if role.is_none() {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "That workspace isn't on this device or in your account.",
            ));
        }
        self.wanted_workspace = Some(id);
        self.reconnect();
        Ok(())
    }

    /// Makes `ws` the open workspace: the tree, search, the bridge and sync are its from now.
    pub(crate) fn open_workspace(
        &mut self,
        ws: Workspace,
        at: crate::store::SavePoint,
    ) -> Result<(), ApiError> {
        self.open.clear();
        let peer = ws.peer();
        self.workspace = ws;
        self.workspace_at = at;
        self.wanted_trees.clear();
        self.attach_trees()
            .map_err(|e| ApiError::new(ErrorCode::Storage, e.to_string()))?;
        self.search.reset();
        self.bridge_dirty.clear();
        self.clashes_seen = None;
        self.bridge_last = None;
        self.wanted_workspace = None;
        let doc = self.workspace.id().to_string();
        self.own_peer(&doc, peer);
        self.reconnect();
        (self.events)(Event::WorkspaceChanged {
            workspace: self.workspace.id(),
        });
        self.announce_workspace()?;
        self.settle_workspace()?;
        (self.events)(Event::WorkspacesChanged {
            workspaces: self.list_workspaces()?,
        });
        Ok(())
    }

    /// Renames the open workspace, or changes its icon. It's a setting of the workspace
    /// document, so it syncs to every device and member.
    pub(crate) fn update_workspace(
        &mut self,
        name: Option<&str>,
        icon: Option<&str>,
    ) -> Result<(), ApiError> {
        if let Some(name) = name {
            let name = name.trim();
            if name.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::Invalid,
                    "A workspace needs a name.",
                ));
            }
            self.workspace.set_setting(
                NAME,
                Some(SettingValue::Text(name.chars().take(80).collect())),
            )?;
        }
        if let Some(icon) = icon {
            let icon = icon.trim();
            self.workspace.set_setting(
                ICON,
                (!icon.is_empty()).then(|| SettingValue::Text(icon.to_owned())),
            )?;
        }
        self.save_workspace()?;
        (self.events)(Event::WorkspacesChanged {
            workspaces: self.list_workspaces()?,
        });
        Ok(())
    }

    /// Deletes this device's copy of workspace `id` (not the open one). Refused while it has
    /// changes the server doesn't have, unless `force`.
    pub(crate) fn remove_workspace(
        &mut self,
        id: WorkspaceId,
        force: bool,
    ) -> Result<(), ApiError> {
        if id == self.workspace.id() {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "Open another workspace first: the open one can't be removed.",
            ));
        }
        if !force {
            let unsynced = self.unsynced_in(id)?;
            if unsynced > 0 {
                return Err(ApiError::new(
                    ErrorCode::Invalid,
                    format!(
                        "{unsynced} {} haven't synced yet. Connect to your server first, or remove \
                         anyway and lose them.",
                        if unsynced == 1 {
                            "page's changes"
                        } else {
                            "pages' changes"
                        }
                    ),
                ));
            }
        }
        let current = self.store.swap_current(Some(id.to_string()));
        let trees = self.store.docs(crate::store::DocKind::Tree);
        self.store.swap_current(current);
        self.store.remove_workspace(&id.to_string())?;
        crate::e2ee::forget_copy(&mut self.store, id.as_uuid(), &trees?)?;
        (self.events)(Event::WorkspacesChanged {
            workspaces: self.list_workspaces()?,
        });
        Ok(())
    }

    /// How many of workspace `id`'s documents have changes the server may not have: never
    /// synced, or beyond what it's known to hold.
    fn unsynced_in(&mut self, id: WorkspaceId) -> Result<usize, ApiError> {
        let signed_in = self
            .store
            .account()?
            .is_some_and(|a| a.refresh_token.is_some());
        if !signed_in {
            // Nowhere to sync to: everything on this device is all there is.
            return Ok(1);
        }
        self.unsent_in(id)
    }

    /// How many documents and files on this device its server may not have, in every workspace. A
    /// workspace nobody used doesn't count.
    pub fn unsent(&mut self) -> Result<usize, ApiError> {
        let mut count = 0;
        for id in self.store.workspaces()? {
            let on_server = self.store.sync_state(&id.to_string())?.on_server;
            let unused = |core: &mut Self| {
                Ok::<_, ApiError>(
                    core.workspace.is_guest()
                        || (is_unnamed(&core.workspace) && core.is_untouched()?),
                )
            };
            let skip = !on_server
                && if id == self.workspace.id() {
                    unused(self)?
                } else {
                    let mut there = self.elsewhere(id)?;
                    self.visit(&mut there, unused)?
                };
            if !skip {
                count += self.unsent_in(id)?;
            }
        }
        Ok(count)
    }

    /// How many of workspace `id`'s documents and files the server may lack something of.
    fn unsent_in(&mut self, id: WorkspaceId) -> Result<usize, ApiError> {
        let ws = id.to_string();
        let current = self.store.swap_current(Some(ws.clone()));
        let docs = self.store.docs(crate::store::DocKind::Page);
        let files = self.store.blobs_to_upload();
        let count = docs.and_then(|docs| Ok(self.unsent_docs_of(docs, ws)? + files?.len()));
        self.store.swap_current(current);
        Ok(count?)
    }

    /// How many of `docs`, the visited workspace's, and its own document the server may lack
    /// something of.
    fn unsent_docs_of(&self, mut docs: Vec<String>, ws: String) -> crate::Result<usize> {
        docs.push(ws);
        let mut count = 0;
        for doc in docs {
            let state = self.store.sync_state(&doc)?;
            let Some(stored) = self.store.load(&doc)? else {
                continue;
            };
            let mut version = drusite_crdt::VersionVector::default();
            for part in std::iter::once(&stored.snapshot).chain(stored.updates.iter()) {
                if let Ok(v) = drusite_crdt::blob_version(part) {
                    version.merge(&v);
                }
            }
            if !state.on_server || !state.server_vv.includes_vv(&version) {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Whether the open workspace has been on the server (so not being in the account's list
    /// means something happened to it there).
    pub fn current_on_server(&self) -> bool {
        self.store
            .sync_state(&self.workspace.id().to_string())
            .is_ok_and(|s| s.on_server)
    }

    /// Workspace `gone`, the open one when the server was asked about it, isn't this person's any
    /// more (`why`: `removed` or `deleted`): this device deletes its copy and opens another
    /// workspace, or a new empty one. Nothing goes if another has been opened since: the server
    /// is asked again when `gone` is.
    pub fn lose_workspace(&mut self, gone: WorkspaceId, why: &str) -> crate::Result<()> {
        if gone != self.workspace.id() {
            return Ok(());
        }
        let name = name_of(&self.workspace);
        let next = self.store.workspaces()?.into_iter().find(|w| *w != gone);
        match next {
            Some(id) => {
                self.store.set_current(&id.to_string())?;
                let (ws, at) = self.store.load_workspace(id)?;
                self.store.remove_workspace(&gone.to_string())?;
                self.open_workspace(ws, at)
                    .map_err(|e| crate::Error::Corrupt(e.message))?;
            }
            None => {
                let ws = Workspace::create()?;
                self.store.set_current(&ws.id().to_string())?;
                let at = self.store.create_workspace(&ws)?;
                self.store.remove_workspace(&gone.to_string())?;
                self.open_workspace(ws, at)
                    .map_err(|e| crate::Error::Corrupt(e.message))?;
            }
        }
        (self.events)(Event::WorkspaceLost {
            name,
            reason: why.to_owned(),
        });
        Ok(())
    }

    /// Asks the sync driver to reconnect: the open workspace changed.
    pub(crate) fn reconnect(&mut self) {
        self.sync = None;
        if let Some(f) = &self.on_switch {
            f();
        }
    }

    /// Lets the account supervisor know when the open workspace changes, so it reconnects.
    pub fn set_switch_listener(&mut self, listener: Option<Box<dyn Fn() + Send>>) {
        self.on_switch = listener;
    }

    /// Notes that the account's workspace `id` is end-to-end encrypted, as the server listed it.
    pub fn mark_workspace_encrypted(&mut self, id: WorkspaceId) -> Result<(), ApiError> {
        crate::e2ee::mark_encrypted(&mut self.store, id.as_uuid())
    }

    /// Notes how the server listed workspace `id`. That it's encrypted, this device takes the
    /// server's word for; that one it has here isn't any more, only once it's been shown that
    /// someone with the key turned encryption off.
    pub fn workspace_listed(&mut self, id: WorkspaceId, encrypted: bool) -> Result<(), ApiError> {
        if encrypted {
            self.mark_workspace_encrypted(id)
        } else if id == self.workspace.id() && self.encrypted_here() {
            self.conversion_finished(false)
        } else {
            crate::e2ee::listed_standard(&mut self.store, id.as_uuid())
        }
    }

    /// Keeps whether encrypted workspace `id` lets the server's AI read pages when asked, as the
    /// server says. It can't turn on what an owner turned off
    /// ([`Self::choose_server_ai`]).
    pub fn set_workspace_server_ai(&mut self, id: WorkspaceId, on: bool) -> Result<(), ApiError> {
        crate::e2ee::set_server_ai(&mut self.store, id.as_uuid(), on)
    }

    /// An owner lets the server's AI read encrypted workspace `id`'s pages when asked, or stops
    /// it. Kept in the workspace itself, so every device goes by it as soon as it syncs.
    pub fn choose_server_ai(&mut self, id: WorkspaceId, on: bool) -> Result<(), ApiError> {
        // Another may have been opened while the server was told.
        self.in_workspace(id, |core| {
            core.workspace
                .set_setting(SERVER_AI_OFF, Some(SettingValue::Bool(!on)))?;
            core.save_workspace()
        })?;
        self.set_workspace_server_ai(id, on)
    }

    /// Whether the open workspace lets the server's AI read pages when asked: the server says so,
    /// and no owner turned it off.
    pub fn server_ai_here(&self) -> bool {
        server_ai_off(&self.workspace) != Some(true)
            && crate::e2ee::server_ai(&self.store, self.workspace.id().as_uuid()).unwrap_or(false)
    }

    /// Whether encrypted workspace `id`, open or not, lets the server's AI read pages still: for
    /// text taken from it a while ago (a recording takes time to go up).
    pub fn server_ai_still_on(&self, id: WorkspaceId) -> Result<(), ApiError> {
        let on = if id == self.workspace.id() {
            self.server_ai_here()
        } else {
            server_ai_off(&self.store.load_workspace(id)?.0) != Some(true)
                && crate::e2ee::server_ai(&self.store, id.as_uuid())?
        };
        if on { Ok(()) } else { Err(turned_off()) }
    }

    /// Whether text of workspace `id` may go to the server now. Asked under the lock that takes
    /// the text: while a request was out, another workspace may have been opened, or an owner may
    /// have turned the server's AI off.
    pub fn may_send_text(&self, id: WorkspaceId) -> Result<(), ApiError> {
        self.still_open(id)?;
        if self.asks_here() && !self.server_ai_here() {
            return Err(turned_off());
        }
        Ok(())
    }

    /// Whether workspace `id` is the open one still, for what began with it.
    pub fn still_open(&self, id: WorkspaceId) -> Result<(), ApiError> {
        if id == self.workspace.id() {
            return Ok(());
        }
        Err(ApiError::new(ErrorCode::Invalid, SWITCHED))
    }

    /// The open workspace, if this person owns it and the server says its AI is off there, but the
    /// workspace itself doesn't say either way: turned off by an app that didn't keep it there, or
    /// by the server's own configuration. If the server says it was an owner,
    /// [`Self::choose_server_ai`] keeps it.
    pub fn server_ai_off_to_keep(&self) -> Option<WorkspaceId> {
        let id = self.workspace.id();
        let owner = || {
            self.store.account_workspaces().is_ok_and(|list| {
                list.iter()
                    .any(|(w, _, role)| *w == id.to_string() && role == "owner")
            })
        };
        (self.asks_here()
            && server_ai_off(&self.workspace).is_none()
            && crate::e2ee::server_ai(&self.store, id.as_uuid()).is_ok_and(|on| !on)
            && owner())
        .then_some(id)
    }

    /// The workspace the person asked to open that has to come from the server first.
    pub fn wanted_workspace(&self) -> Option<WorkspaceId> {
        self.wanted_workspace
    }

    /// Workspace `id` just went up to the server, which made it this account's: it's in its list
    /// from now, not only from the next connection.
    pub(crate) fn now_the_accounts(&mut self, id: WorkspaceId) -> crate::Result<()> {
        let mut list = self.store.account_workspaces()?;
        let key = id.to_string();
        if list.iter().any(|(a, _, _)| *a == key) {
            return Ok(());
        }
        let name = if id == self.workspace.id() {
            name_of(&self.workspace)
        } else {
            name_of(&self.store.load_workspace(id)?.0)
        };
        list.push((key, name, "owner".to_owned()));
        self.set_account_workspaces(&list)
    }

    /// Keeps the account's workspaces as the server listed them: `(id, name, role)`.
    pub fn set_account_workspaces(
        &mut self,
        list: &[(String, String, String)],
    ) -> crate::Result<()> {
        let before = self.store.account_workspaces()?;
        self.store.set_account_workspaces(list)?;
        if before != list
            && let Ok(workspaces) = self.list_workspaces()
        {
            (self.events)(Event::WorkspacesChanged { workspaces });
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use drusite_crdt::Page;
    use drusite_model::{PageId, PageKind};

    use super::*;
    use crate::StoreKey;
    use crate::api::{Command, Edit, Response};

    fn core() -> (Core, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        (core, dir)
    }

    fn page(core: &mut Core, title: &str, text: &str) -> PageId {
        let Response::PageCreated { page } = core
            .handle(Command::CreatePage {
                parent: None,
                title: title.into(),
                placed: true,
            })
            .unwrap()
        else {
            panic!()
        };
        let Response::Opened { view } = core.handle(Command::OpenPage { page: page.id }).unwrap()
        else {
            panic!()
        };
        core.handle(Command::Edit {
            page: page.id,
            edits: vec![Edit::InsertText {
                block: view.blocks[0].id,
                pos: 0,
                text: text.into(),
            }],
        })
        .unwrap();
        core.handle(Command::ClosePage { page: page.id }).unwrap();
        page.id
    }

    /// Lists `page` in the open workspace's tree, as anyone who can edit it could.
    fn list(core: &mut Core, page: PageId) {
        let entry = Page::create_same(page, &[]).unwrap();
        core.workspace
            .place_page(&entry, None, "Listed", PageKind::Page, &[])
            .unwrap();
        core.save_workspace().unwrap();
    }

    fn text(core: &Core, page: PageId) -> String {
        core.store.load_page(page).unwrap().0.blocks().unwrap()[0].text()
    }

    /// A tree that lists another workspace's page gets nothing of it: it isn't read, offered to
    /// the server, or deleted.
    #[test]
    fn a_page_listed_in_another_workspace_stays_its_own_workspaces() {
        let (mut core, _dir) = core();
        let home = core.workspace_id();
        let page = page(&mut core, "Diary", "not synced yet");
        let other = core.create_workspace("Other", "").unwrap();
        list(&mut core, page);

        assert!(core.store.load_page(page).is_err());
        assert!(core.handle(Command::OpenPage { page }).is_err());
        assert!(core.page_snapshot(page).unwrap().is_none());
        let offered = core.sync_start().unwrap();
        let id = page.as_uuid().as_bytes().to_vec();
        assert!(offered.iter().all(|m| !matches!(
            &m.body,
            Some(drusite_proto::client_message::Body::Subscribe(s)) if s.doc == id
        )));
        core.sync_stop();

        // Deleted there long ago, or for good now.
        core.workspace.trash_page(page, 1).unwrap();
        core.save_workspace().unwrap();
        core.purge_trash(crate::trash::now_ms()).unwrap();
        assert!(!core.workspace.has_page(page));
        list(&mut core, page);
        core.workspace.trash_page(page, 1).unwrap();
        core.handle(Command::DeleteForever { page }).unwrap();

        core.switch_workspace(home).unwrap();
        assert_eq!(text(&core, page), "not synced yet");
        // Removing the workspace that listed it leaves it too.
        core.remove_workspace(other, true).unwrap();
        assert_eq!(text(&core, page), "not synced yet");
    }

    /// A private page someone else listed in the workspace's own tree, as deleted long ago, is
    /// still in its own.
    #[test]
    fn a_private_page_listed_as_deleted_by_someone_else_is_kept() {
        let (mut core, _dir) = core();
        let page = page(&mut core, "Mine", "private words");
        let tree = core.workspace.create_tree().unwrap();
        core.workspace.move_to_tree(page, Some(tree)).unwrap();
        core.save_workspace().unwrap();
        list(&mut core, page);
        // To someone without the tree, the workspace's entry is all there is.
        let mut theirs = Workspace::load(&core.workspace.export_snapshot().unwrap()).unwrap();
        let before = theirs.version();
        theirs.trash_page(page, 1).unwrap();
        let update = theirs.export_updates(&before).unwrap();
        core.workspace.import(&update).unwrap();
        core.purge_trash(crate::trash::now_ms()).unwrap();
        assert_eq!(core.workspace.tree_of(page), Some(tree));
        assert_eq!(text(&core, page), "private words");
    }

    /// Documents from before each said its workspace go to the one that lists them; one that
    /// several list, or none does, is kept and is nobody's.
    #[test]
    fn documents_without_a_workspace_are_placed_by_the_tree_that_lists_them() {
        let (mut core, _dir) = core();
        let home = core.workspace_id();
        let known = page(&mut core, "Known", "a");
        let doubted = page(&mut core, "Doubted", "b");
        core.create_workspace("Other", "").unwrap();
        list(&mut core, doubted);
        core.switch_workspace(home).unwrap();
        for p in [known, doubted] {
            core.store.lose_place(&p.to_string());
        }
        assert!(core.store.load_page(known).is_err());
        core.place_docs().unwrap();
        assert_eq!(text(&core, known), "a");
        assert!(core.store.load_page(doubted).is_err());
        assert!(core.store.has_doc(&doubted.to_string()).unwrap());
    }

    /// An answer about a workspace deletes that one, never the one opened since it was asked.
    #[test]
    fn losing_a_workspace_that_was_left_deletes_nothing() {
        let (mut core, _dir) = core();
        let left = core.workspace_id();
        let open = core.create_workspace("Other", "").unwrap();
        let page = page(&mut core, "Here", "unsent");
        core.lose_workspace(left, "removed").unwrap();
        assert_eq!(core.workspace_id(), open);
        assert_eq!(text(&core, page), "unsent");
        assert!(core.store.workspaces().unwrap().contains(&left));
        core.lose_workspace(open, "removed").unwrap();
        assert_eq!(core.workspace_id(), left);
        assert!(!core.store.has_doc(&page.to_string()).unwrap());
    }

    /// Once an owner turns the server's AI off, the server saying it's on changes nothing, on
    /// this device or on another that has the workspace.
    #[test]
    fn the_server_cannot_turn_its_ai_back_on() {
        let (mut core, _dir) = core();
        let ws = core.workspace_id();
        core.mark_workspace_encrypted(ws).unwrap();
        assert!(core.server_ai_here() && core.may_send_text(ws).is_ok());
        core.choose_server_ai(ws, false).unwrap();
        core.set_workspace_server_ai(ws, true).unwrap();
        assert!(!core.server_ai_here());
        assert!(core.may_send_text(ws).is_err());
        assert!(!core.list_workspaces().unwrap()[0].server_ai);
        // Another device hears it from the workspace itself, not from the server.
        let copy = Workspace::load(&core.workspace.export_snapshot().unwrap()).unwrap();
        assert_eq!(server_ai_off(&copy), Some(true));

        // The server alone can still say no.
        core.choose_server_ai(ws, true).unwrap();
        assert!(core.server_ai_here());
        core.set_workspace_server_ai(ws, false).unwrap();
        assert!(!core.server_ai_here());

        // Chosen for one workspace while another was opened: it's the first one's.
        let other = core.create_workspace("Other", "").unwrap();
        core.mark_workspace_encrypted(other).unwrap();
        core.choose_server_ai(ws, false).unwrap();
        assert!(core.server_ai_here());
        assert!(core.may_send_text(ws).is_err(), "not the open one");
        assert!(core.server_ai_still_on(ws).is_err());
        assert!(core.server_ai_still_on(other).is_ok());
        core.switch_workspace(ws).unwrap();
        core.set_workspace_server_ai(ws, true).unwrap();
        assert!(!core.server_ai_here());
    }

    /// An owner's choice from before the workspace kept it is found, once the server says it's
    /// off; a member's isn't theirs to keep.
    #[test]
    fn an_earlier_choice_is_kept_in_the_workspace_by_an_owner() {
        let (mut core, _dir) = core();
        let ws = core.workspace_id();
        core.mark_workspace_encrypted(ws).unwrap();
        let as_role = |core: &mut Core, role: &str| {
            core.set_account_workspaces(&[(ws.to_string(), String::new(), role.to_owned())])
                .unwrap();
        };
        as_role(&mut core, "owner");
        assert_eq!(core.server_ai_off_to_keep(), None);
        core.set_workspace_server_ai(ws, false).unwrap();
        assert_eq!(core.server_ai_off_to_keep(), Some(ws));
        as_role(&mut core, "editor");
        assert_eq!(core.server_ai_off_to_keep(), None);
        as_role(&mut core, "owner");
        core.choose_server_ai(ws, false).unwrap();
        assert_eq!(core.server_ai_off_to_keep(), None);
    }

    /// Work that began in a workspace and ends once another is open (a recording transcribed on
    /// this device) is written where it began.
    #[test]
    fn work_ends_in_the_workspace_it_began_in() {
        let (mut core, _dir) = core();
        let home = core.workspace_id();
        let page = page(&mut core, "Standup", "notes");
        let other = core.create_workspace("Other", "").unwrap();
        core.in_workspace(home, |c| {
            c.workspace.set_title(page, "Standup, 9 am")?;
            c.save_workspace()?;
            c.change_page(page, |p| {
                let first = p.order()[0];
                p.insert_text(first, 0, "heard: ")?;
                Ok(())
            })
        })
        .unwrap();
        assert_eq!(core.workspace_id(), other);
        assert!(!core.workspace.has_page(page));
        core.switch_workspace(home).unwrap();
        assert_eq!(core.workspace.title(page).unwrap(), "Standup, 9 am");
        assert_eq!(text(&core, page), "heard: notes");
    }

    /// A workspace that isn't open counts its own documents that haven't been sent.
    #[test]
    fn a_workspace_that_is_not_open_still_counts_what_is_unsent() {
        let (mut core, _dir) = core();
        page(&mut core, "One", "a");
        let before = core.unsent().unwrap();
        core.create_workspace("Other", "").unwrap();
        assert!(before >= 2 && core.unsent().unwrap() > before);
    }
}
