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

/// The workspace document's settings that name it.
const NAME: &str = "workspaceName";
const ICON: &str = "workspaceIcon";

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
            let (name, icon) = if id == current {
                (
                    name_of(&self.workspace),
                    setting_text(&self.workspace, ICON),
                )
            } else {
                match self.store.load_workspace(id) {
                    Ok((ws, _)) => (name_of(&ws), setting_text(&ws, ICON)),
                    Err(_) => continue,
                }
            };
            out.push(WorkspaceInfo {
                role: role_of(&id),
                encrypted: crate::e2ee::is_encrypted(&self.store, id.as_uuid())?,
                server_ai: crate::e2ee::server_ai(&self.store, id.as_uuid())?,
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
        self.store.remove_workspace(&id.to_string())?;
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
        self.store.swap_current(current);
        let mut docs = docs?;
        docs.push(ws);
        let mut count = files?.len();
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

    /// The open workspace isn't this person's any more (`why`: `removed` or `deleted`): this
    /// device deletes its copy and opens another workspace, or a new empty one.
    pub fn lose_workspace(&mut self, why: &str) -> crate::Result<()> {
        let gone = self.workspace.id();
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

    /// Keeps whether encrypted workspace `id` lets the server's AI read pages when asked.
    pub fn set_workspace_server_ai(&mut self, id: WorkspaceId, on: bool) -> Result<(), ApiError> {
        crate::e2ee::set_server_ai(&mut self.store, id.as_uuid(), on)
    }

    /// Whether the open workspace lets the server's AI read pages when asked.
    pub fn server_ai_here(&self) -> bool {
        crate::e2ee::server_ai(&self.store, self.workspace.id().as_uuid()).unwrap_or(false)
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
