// SPDX-License-Identifier: AGPL-3.0-or-later

//! Publishing a page of an end-to-end encrypted workspace (docs/phase11.md §6). The server can't
//! read the workspace, so this device sends a readable copy of what the link shows, and its files,
//! and sends it again a minute after an edit here. It also writes the share state into the
//! workspace document, which the server does itself for a standard workspace.

use std::collections::HashSet;

use drusite_crdt::ShareMirror;
use drusite_model::published::{CopyNode, CopyPage, PublishedCopy};
use drusite_model::{BlockKind, PageId};

use crate::api::{ApiError, ShareInfo};
use crate::engine::Core;

/// How long after an edit a published page's copy is sent again, so a burst of typing is one send.
pub(crate) const SEND_AFTER_MS: i64 = 60_000;

impl Core {
    /// Whether the open workspace is end-to-end encrypted.
    /// This agent device's identity (docs/phase11.md §6.4), for its other stores; None on any
    /// other device.
    pub fn agent_identity(&self) -> Result<Option<zeroize::Zeroizing<String>>, ApiError> {
        crate::e2ee::agent_identity(&self.store)
    }

    /// Takes this agent device's identity from another of its stores.
    pub fn adopt_agent_identity(&mut self, json: &str) -> Result<(), ApiError> {
        crate::e2ee::adopt_agent_identity(&mut self.store, json)
    }

    /// A secret an agent device keeps in its encrypted store (its sign-in key, its refresh
    /// token): names start with `agent.`.
    pub fn agent_secret(&self, name: &str) -> Result<Option<zeroize::Zeroizing<String>>, ApiError> {
        if !name.starts_with("agent.") {
            return Err(ApiError::new(
                crate::api::ErrorCode::Invalid,
                "not an agent secret",
            ));
        }
        Ok(self.store.secret(name)?)
    }

    pub fn set_agent_secret(&mut self, name: &str, value: Option<&str>) -> Result<(), ApiError> {
        if !name.starts_with("agent.") {
            return Err(ApiError::new(
                crate::api::ErrorCode::Invalid,
                "not an agent secret",
            ));
        }
        Ok(self.store.set_secret(name, value)?)
    }

    pub(crate) fn encrypted_here(&self) -> bool {
        crate::e2ee::is_encrypted(&self.store, self.workspace.id().as_uuid()).unwrap_or(false)
    }

    /// Writes the server's answer about a page's link into the workspace document, as the server
    /// does itself for a standard workspace, and sends the page's copy at once when it's
    /// published. Does nothing in a standard workspace.
    pub fn mirror_share(&mut self, page: PageId, share: &ShareInfo) -> Result<(), ApiError> {
        if !self.encrypted_here() {
            return Ok(());
        }
        let wanted = share
            .url
            .as_ref()
            .filter(|_| share.published)
            .map(|url| ShareMirror {
                url: url.clone(),
                include_subpages: share.include_subpages,
                allow_indexing: share.allow_indexing,
                expires_at: share.expires_at,
                has_password: share.has_password,
            });
        if self.workspace.share(page)? != wanted {
            self.workspace.set_share(page, wanted.as_ref())?;
            self.store
                .save_workspace(&self.workspace, &mut self.workspace_at)?;
            let ws = *self.workspace.id().as_uuid();
            self.changed(ws);
        }
        if wanted.is_some() {
            // At once, not a minute from now.
            self.published_due.insert(page, 0);
        } else {
            self.published_due.remove(&page);
        }
        Ok(())
    }

    /// A document changed here: the published pages that show it are to be sent again.
    pub(crate) fn note_published_change(&mut self, doc: uuid::Uuid) {
        if !self.encrypted_here() {
            return;
        }
        let Ok(nodes) = self.workspace.pages() else {
            return;
        };
        let now = crate::trash::now_ms();
        let published: Vec<(PageId, bool)> = nodes
            .iter()
            .filter_map(|n| {
                let s = self.workspace.share(n.id).ok()??;
                Some((n.id, s.include_subpages))
            })
            .collect();
        if published.is_empty() {
            return;
        }
        let mut hit = Vec::new();
        if doc == *self.workspace.id().as_uuid() {
            // Titles and the tree are in the workspace document: every link may show a change.
            hit.extend(published.iter().map(|(p, _)| *p));
        } else {
            let page = PageId::from_uuid(doc);
            let parent_of = |id: PageId| nodes.iter().find(|n| n.id == id).and_then(|n| n.parent);
            let mut at = Some(page);
            let mut first = true;
            while let Some(id) = at {
                if let Some((_, subpages)) = published.iter().find(|(p, _)| *p == id)
                    && (first || *subpages)
                {
                    hit.push(id);
                }
                first = false;
                at = parent_of(id);
            }
        }
        for p in hit {
            self.published_due.entry(p).or_insert(now);
        }
    }

    /// Published pages whose copies are due to be sent: changed here at least a minute ago (or
    /// just published).
    pub fn published_due(&self) -> Vec<PageId> {
        let now = crate::trash::now_ms();
        self.published_due
            .iter()
            .filter(|(_, at)| now - **at >= SEND_AFTER_MS || **at == 0)
            .map(|(p, _)| *p)
            .collect()
    }

    /// The copy was sent.
    pub fn published_sent(&mut self, page: PageId) {
        self.published_due.remove(&page);
    }

    /// What `page`'s link shows, as the copy the server renders, and the files it shows (by
    /// content ID) to send with it.
    pub fn published_copy(&self, page: PageId) -> Result<(PublishedCopy, Vec<String>), ApiError> {
        let share = self.workspace.share(page)?;
        let include_subpages = share.as_ref().is_some_and(|s| s.include_subpages);
        if self.workspace.is_trashed(page).unwrap_or(true) {
            return Ok((
                PublishedCopy {
                    trashed: true,
                    ..PublishedCopy::default()
                },
                Vec::new(),
            ));
        }
        let all = self.workspace.pages()?;
        let mut copy = PublishedCopy::default();
        let mut files: HashSet<String> = HashSet::new();
        let mut stack = vec![page];
        while let Some(id) = stack.pop() {
            let Some(n) = all.iter().find(|n| n.id == id) else {
                continue;
            };
            if self.workspace.is_trashed(id).unwrap_or(true) {
                continue;
            }
            if include_subpages {
                stack.extend(n.children.iter().copied());
            }
            copy.nodes.push(CopyNode {
                id: n.id,
                parent: n.parent,
                title: n.title.clone(),
                children: n.children.clone(),
                kind: n.kind,
                properties: n.properties.clone(),
            });
            let loaded;
            let p = match self.open.get(&id) {
                Some(o) => &o.page,
                None => match self.store.load_page(id) {
                    Ok((p, _)) => {
                        loaded = p;
                        &loaded
                    }
                    Err(_) => continue,
                },
            };
            let (blocks, shapes) = if p.is_canvas() {
                (Vec::new(), p.shapes()?)
            } else {
                (p.blocks()?, Vec::new())
            };
            for b in &blocks {
                if let BlockKind::Attachment { blob, .. } = &b.kind {
                    files.insert(blob.clone());
                }
            }
            copy.pages.push(CopyPage { id, blocks, shapes });
            if copy.nodes.len() > 10_000 {
                break;
            }
        }
        let mut files: Vec<String> = files.into_iter().collect();
        files.sort();
        Ok((copy, files))
    }
}
