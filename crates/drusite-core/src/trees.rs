// SPDX-License-Identifier: AGPL-3.0-or-later

//! Restricted trees on this device: private pages, and pages shared with some people.
//!
//! A page that isn't for everyone in the workspace is listed in a tree document of its own,
//! which only the people it's shared with receive (see `drusite_crdt::Workspace::attach_tree`).
//! The server decides who has which tree and moves pages between the workspace and a tree; this
//! device keeps the trees the server lists for it, attached to the open workspace, and drops
//! those it lists no longer (with their pages).

use std::collections::HashSet;

use drusite_model::{PageId, WorkspaceId};
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::api::{ApiError, Event};
use crate::engine::Core;
use crate::store::DocKind;

/// A restricted tree this person can reach, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TreeAccess {
    pub id: WorkspaceId,
    /// `editor` or `viewer`.
    pub role: String,
    /// Only this person has it: their Private section.
    pub private: bool,
    /// Every member of the workspace has it (a workspace page also shared with guests).
    pub everyone: bool,
}

/// Where a page shows in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum Section {
    /// Every member sees it.
    Workspace,
    /// Only this person.
    Private,
    /// Some people: given to this person, or by them.
    Shared,
}

impl Core {
    /// Attaches every restricted tree this device holds of the open workspace.
    pub(crate) fn attach_trees(&mut self) -> crate::Result<()> {
        self.tree_at.clear();
        for id in self.store.docs(DocKind::Tree)? {
            if let Some(at) = self.store.load_tree_into(&mut self.workspace, &id)?
                && let Ok(tree) = id.parse::<WorkspaceId>()
            {
                self.tree_at.insert(tree, at);
                if let Ok(peer) = self.workspace.tree_peer(tree) {
                    self.own_peer(&id, peer);
                }
            }
        }
        Ok(())
    }

    /// Saves what changed in each restricted tree.
    pub(crate) fn save_trees(&mut self) -> crate::Result<()> {
        for tree in self.workspace.tree_ids() {
            match self.tree_at.get_mut(&tree) {
                Some(at) => self.store.save_tree(&self.workspace, tree, at)?,
                None => {
                    let at = self.store.create_tree(&self.workspace, tree)?;
                    self.tree_at.insert(tree, at);
                }
            }
        }
        Ok(())
    }

    /// The documents here that `list` gives this person no longer: what [`Self::set_trees`] would
    /// drop. The server is asked first whether it has them at all
    /// (`POST api/v1/workspaces/<ws>/unknown-documents`): one that lost them says nothing about
    /// who may have them.
    pub fn trees_in_doubt(&self, list: &[TreeAccess]) -> crate::Result<Vec<Uuid>> {
        let listed: HashSet<WorkspaceId> = list.iter().map(|t| t.id).collect();
        let on_server = |id: &str| Ok::<_, crate::Error>(self.store.sync_state(id)?.on_server);
        let mut out = Vec::new();
        let mut gone = HashSet::new();
        for tree in self.workspace.tree_ids() {
            if !listed.contains(&tree) && on_server(&tree.to_string())? {
                gone.insert(tree);
                out.push(*tree.as_uuid());
            }
        }
        let shown: HashSet<PageId> = self.workspace.all_pages().into_iter().collect();
        for doc in self.store.docs(DocKind::Page)? {
            let Ok(page) = doc.parse::<PageId>() else {
                continue;
            };
            let doubtful = match self.workspace.tree_of(page) {
                Some(t) => gone.contains(&t),
                None => !shown.contains(&page) && !self.open.contains_key(&page),
            };
            // Also one this device thinks was never there: offered again to a server that seemed to
            // have lost it, and refused.
            if doubtful && (on_server(&doc)? || !self.is_account_document(*page.as_uuid())) {
                out.push(*page.as_uuid());
            }
        }
        Ok(out)
    }

    /// The trees the server lists for this person in the open workspace. Listed ones not here yet
    /// are synced. Ones no longer listed are dropped here, with their pages, if the server has
    /// them: they were taken away. `lost` is which of [`Self::trees_in_doubt`] it doesn't have at
    /// all (`None` when it couldn't say): those stay, and go back up, as does whatever the
    /// server never had.
    pub fn set_trees(&mut self, list: &[TreeAccess], lost: Option<&[Uuid]>) -> crate::Result<()> {
        let listed: HashSet<WorkspaceId> = list.iter().map(|t| t.id).collect();
        let lost: Option<HashSet<Uuid>> = lost.map(|l| l.iter().copied().collect());
        // What this person had a kept tree as, for making it again and for the sidebar.
        let mut access: Vec<TreeAccess> = list.to_vec();
        let before = self.store.tree_access()?;
        let mut again: Vec<Uuid> = Vec::new();
        let mut dropped = false;
        for tree in self.workspace.tree_ids() {
            if listed.contains(&tree) {
                continue;
            }
            let taken_away = self.store.sync_state(&tree.to_string())?.on_server
                && lost.as_ref().is_some_and(|l| !l.contains(tree.as_uuid()));
            if !taken_away {
                access.extend(before.iter().find(|t| t.id == tree).cloned());
                if lost.as_ref().is_some_and(|l| l.contains(tree.as_uuid())) {
                    again.push(*tree.as_uuid());
                }
                continue;
            }
            for page in self.workspace.detach_tree(tree) {
                // Another tree this person has lists it too: it isn't gone.
                if self.workspace.has_page(page) {
                    continue;
                }
                self.open.remove(&page);
                self.store.delete_doc(&page.to_string())?;
            }
            self.store.delete_doc(&tree.to_string())?;
            self.tree_at.remove(&tree);
            dropped = true;
        }
        self.store.set_tree_access(&access)?;
        let here: HashSet<WorkspaceId> = self.workspace.tree_ids().into_iter().collect();
        self.wanted_trees = listed.difference(&here).copied().collect();
        // Pages the server has stopped listing anywhere this person can see (moved to someone's
        // Private, or shared with fewer people): this device's copy goes.
        let shown: HashSet<PageId> = self.workspace.all_pages().into_iter().collect();
        for doc in self.store.docs(DocKind::Page)? {
            let Ok(page) = doc.parse::<PageId>() else {
                continue;
            };
            let on_server = self.store.sync_state(&doc)?.on_server;
            if lost.as_ref().is_some_and(|l| l.contains(page.as_uuid())) {
                if on_server {
                    again.push(*page.as_uuid());
                }
            } else if lost.is_some()
                && (on_server || !self.is_account_document(*page.as_uuid()))
                && self.wanted_trees.is_empty()
                && !shown.contains(&page)
                && !self.open.contains_key(&page)
            {
                self.store.delete_doc(&doc)?;
                dropped = true;
            }
        }
        self.server_lost(&again)?;
        if dropped {
            self.announce_workspace()
                .map_err(|e| crate::Error::Corrupt(e.message))?;
        } else if let Ok(pages) = self.pages() {
            // Sections may have changed (a tree shared with more people).
            (self.events)(Event::PagesChanged { pages });
        }
        if let Some(notify) = &self.on_change {
            notify();
        }
        Ok(())
    }

    /// Tree `id`, which the server sent and this device didn't have: attached, and stored.
    pub(crate) fn adopt_tree(&mut self, id: WorkspaceId, parts: &[&[u8]]) -> crate::Result<()> {
        self.workspace.attach_tree(id, parts)?;
        let at = self.store.create_tree(&self.workspace, id)?;
        self.tree_at.insert(id, at);
        self.wanted_trees.remove(&id);
        Ok(())
    }

    /// Where a page shows in the sidebar.
    pub(crate) fn section_of(&self, page: PageId, access: &[TreeAccess]) -> Section {
        match self.workspace.tree_of(page) {
            None => Section::Workspace,
            Some(tree) => match access.iter().find(|t| t.id == tree) {
                Some(t) if t.everyone => Section::Workspace,
                Some(t) if t.private => Section::Private,
                _ => Section::Shared,
            },
        }
    }

    /// The restricted tree page `id` is in, if any.
    pub fn tree_of(&self, id: PageId) -> Option<WorkspaceId> {
        self.workspace.tree_of(id)
    }

    /// Restricted trees the server listed that this device hasn't received yet.
    pub(crate) fn wanted_trees(&self) -> Vec<WorkspaceId> {
        self.wanted_trees.iter().copied().collect()
    }

    /// Asks the sync driver to look again: what this person can reach changed.
    pub fn access_changed(&self) -> Result<(), ApiError> {
        if let Some(notify) = &self.on_switch {
            notify();
        }
        Ok(())
    }
}

/// Where a page moves in an end-to-end encrypted workspace (docs/phase11.md §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MoveTarget {
    /// Every member's: the workspace's own tree.
    Workspace,
    /// A new tree of this person's own.
    Private,
    /// A new tree every member has too, so it can be shared with guests.
    Shared,
}

impl Core {
    /// Makes a move in an encrypted workspace, for the server to apply: the device does what the
    /// server would for a standard workspace, on a copy, so nothing here changes until the result
    /// comes back through sync. Answers the body for
    /// `POST api/v1/workspaces/<ws>/pages/<page>/move-sealed`.
    pub(crate) fn e2ee_move(
        &mut self,
        page: PageId,
        to: MoveTarget,
        everyone: Option<&str>,
    ) -> Result<serde_json::Value, ApiError> {
        use base64::Engine as _;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use drusite_proto::DocKind as Wire;
        let invalid = |m: &str| ApiError::new(crate::api::ErrorCode::Invalid, m);
        let ws = *self.workspace.id().as_uuid();
        if !crate::e2ee::is_encrypted(&self.store, &ws)? {
            return Err(invalid("this workspace isn't end-to-end encrypted"));
        }
        let from = self.workspace.tree_of(page);
        if (to == MoveTarget::Workspace) == from.is_none() {
            return Err(invalid("the page is there already"));
        }

        // A copy of the workspace document with its trees: the move happens there.
        let snapshot = self.workspace.export_snapshot()?;
        let mut copy = drusite_crdt::Workspace::load_all(&[&snapshot])?;
        for t in self.workspace.tree_ids() {
            copy.attach_tree(t, &[&self.workspace.tree_export_snapshot(t)?])?;
        }
        let main_before = copy.version();
        let from_before = match from {
            Some(t) => Some(copy.tree_version(t)?),
            None => None,
        };
        let new_tree = match to {
            MoveTarget::Workspace => None,
            MoveTarget::Private | MoveTarget::Shared => Some(copy.create_tree()?),
        };
        let moved = copy.move_to_tree(page, new_tree)?;
        if moved.is_empty() {
            return Err(invalid("nothing to move"));
        }
        let main_update = copy.export_updates(&main_before)?;
        let from_update = match (from, &from_before) {
            (Some(t), Some(before)) => Some(copy.tree_export_updates(t, before)?),
            _ => None,
        };
        let tree_create = match new_tree {
            Some(t) => Some(copy.tree_export_snapshot(t)?),
            None => None,
        };

        // A new tree's first key: kept here, and wrapped to this person for the server.
        let tree_key = match new_tree {
            Some(t) => Some(crate::e2ee::new_container_key(
                &mut self.store,
                t.as_uuid(),
            )?),
            None => None,
        };
        let sealer = crate::e2ee::Sealer::load(&self.store)?
            .ok_or_else(|| invalid("this device doesn't hold your keys"))?;
        let b64 = |b: &[u8]| URL_SAFE_NO_PAD.encode(b);
        let to_container = new_tree.map_or(ws, |t| *t.as_uuid());

        let mut pages = Vec::new();
        for p in &moved {
            let Some((snap, version)) = self.page_snapshot(*p)? else {
                return Err(invalid(
                    "a page in the move isn't on this device yet; open it once, then move it",
                ));
            };
            let through = self.store.sync_state(&p.to_string())?.server_seq;
            if through == 0 {
                return Err(invalid(
                    "a page in the move hasn't synced yet; try again in a moment",
                ));
            }
            let sealed = sealer.seal(
                &ws,
                &to_container,
                p.as_uuid(),
                Wire::Page,
                &snap,
                Some((through, &version.encode())),
            )?;
            pages.push(serde_json::json!({ "page": p.to_string(), "snapshot": b64(&sealed) }));
        }
        let workspace_update = sealer.seal(&ws, &ws, &ws, Wire::Workspace, &main_update, None)?;
        let from_tree_update = match (from, from_update) {
            (Some(t), Some(u)) => Some(b64(&sealer.seal(
                &ws,
                t.as_uuid(),
                t.as_uuid(),
                Wire::Tree,
                &u,
                None,
            )?)),
            _ => None,
        };
        let tree_create = match (new_tree, tree_create) {
            (Some(t), Some(c)) => Some(b64(&sealer.seal(
                &ws,
                t.as_uuid(),
                t.as_uuid(),
                Wire::Tree,
                &c,
                None,
            )?)),
            _ => None,
        };
        Ok(serde_json::json!({
            "to": match to {
                MoveTarget::Workspace => "workspace",
                MoveTarget::Private => "private",
                MoveTarget::Shared => "shared",
            },
            "everyone": everyone,
            "tree": new_tree.map(|t| t.to_string()),
            "workspaceUpdate": b64(&workspace_update),
            "fromTreeUpdate": from_tree_update,
            "treeCreate": tree_create,
            "treeKey": tree_key,
            "pages": pages,
        }))
    }
}
