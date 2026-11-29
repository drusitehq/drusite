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

    /// The trees the server lists for this person in the open workspace. Trees no longer
    /// listed are dropped here, with their pages; listed ones not here yet are synced.
    pub fn set_trees(&mut self, list: &[TreeAccess]) -> crate::Result<()> {
        self.store.set_tree_access(list)?;
        let listed: HashSet<WorkspaceId> = list.iter().map(|t| t.id).collect();
        let mut dropped = false;
        for tree in self.workspace.tree_ids() {
            if listed.contains(&tree) {
                continue;
            }
            for page in self.workspace.detach_tree(tree) {
                self.open.remove(&page);
                self.store.delete_doc(&page.to_string())?;
            }
            self.store.delete_doc(&tree.to_string())?;
            self.tree_at.remove(&tree);
            dropped = true;
        }
        let here: HashSet<WorkspaceId> = self.workspace.tree_ids().into_iter().collect();
        self.wanted_trees = listed.difference(&here).copied().collect();
        // Pages the server has stopped listing anywhere this person can see (moved to someone's
        // Private, or shared with fewer people): this device's copy goes.
        if self.wanted_trees.is_empty() {
            let listed: HashSet<PageId> = self.workspace.all_pages().into_iter().collect();
            for doc in self.store.docs(DocKind::Page)? {
                let Ok(page) = doc.parse::<PageId>() else {
                    continue;
                };
                if listed.contains(&page) || self.open.contains_key(&page) {
                    continue;
                }
                if self.store.sync_state(&doc)?.on_server {
                    self.store.delete_doc(&doc)?;
                    dropped = true;
                }
            }
        }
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

    /// A tree the server sent that this device didn't have: attached, and stored.
    pub(crate) fn adopt_tree(&mut self, parts: &[&[u8]]) -> crate::Result<WorkspaceId> {
        let id = self.workspace.attach_tree(parts)?;
        let at = self.store.create_tree(&self.workspace, id)?;
        self.tree_at.insert(id, at);
        self.wanted_trees.remove(&id);
        Ok(id)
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
