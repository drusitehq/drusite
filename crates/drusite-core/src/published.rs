// SPDX-License-Identifier: AGPL-3.0-or-later

//! Publishing a page of an end-to-end encrypted workspace (docs/phase11.md §6). The server can't
//! read the workspace, so this device sends a readable copy of what the link shows, and its files,
//! and sends it again a minute after an edit here. It also writes the share state into the
//! workspace document, which the server does itself for a standard workspace.

use std::collections::{HashMap, HashSet};

use drusite_crdt::ShareMirror;
use drusite_model::published::{CopyNode, CopyPage, PublishedCopy};
use drusite_model::{BlockKind, PageId, WorkspaceId};

use crate::api::{ApiError, ShareInfo};
use crate::engine::Core;

/// How long after an edit a published page's copy is sent again, so a burst of typing is one send.
pub(crate) const SEND_AFTER_MS: i64 = 60_000;

/// What the person asked of a page's link, which the server's answer is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ShareAsked {
    /// Publish it, or change how it's published; with its subpages or without, if they said.
    Publish {
        #[serde(default)]
        include_subpages: Option<bool>,
    },
    /// Give it a new link.
    NewLink,
    /// Take it off the web.
    Unpublish,
}

/// Which pages a published page's link may show with it: those of its own tree. A private page, or
/// one for some people only, can show under a page everyone has, and isn't published with it.
struct Shown {
    /// The published page's tree; `None` for the workspace's own.
    home: Option<WorkspaceId>,
}

impl Shown {
    fn with(core: &Core, published: PageId) -> Self {
        Self {
            home: core.workspace.tree_of(published),
        }
    }

    /// Whether `page` is in that tree and no other: one listed in two isn't shown until it's in
    /// one again.
    fn allows(
        &self,
        core: &Core,
        restricted: &HashMap<PageId, HashSet<WorkspaceId>>,
        page: PageId,
    ) -> bool {
        core.workspace.tree_of(page) == self.home
            && match (restricted.get(&page), self.home) {
                (None, None) => true,
                (Some(trees), Some(home)) => trees.len() == 1 && trees.contains(&home),
                _ => false,
            }
    }
}

impl Core {
    /// Whether the open workspace is end-to-end encrypted.
    pub(crate) fn encrypted_here(&self) -> bool {
        crate::e2ee::is_encrypted(&self.store, self.workspace.id().as_uuid()).unwrap_or(false)
    }

    /// Writes the server's answer about a page's link into the workspace document, as the server
    /// does itself for a standard workspace, and sends the page's copy at once when it's
    /// published. Does nothing in a standard workspace. The answer can't widen what was `asked`:
    /// subpages go out only if the person said so, now or before. Answers how the page is shared.
    pub fn mirror_share(
        &mut self,
        page: PageId,
        share: &ShareInfo,
        asked: ShareAsked,
    ) -> Result<ShareInfo, ApiError> {
        let mut share = share.clone();
        if !self.encrypted_here() {
            return Ok(share);
        }
        let before = self.workspace.share(page)?;
        let chosen = match asked {
            ShareAsked::Publish { include_subpages } => include_subpages,
            ShareAsked::NewLink | ShareAsked::Unpublish => None,
        }
        .unwrap_or_else(|| before.as_ref().is_some_and(|s| s.include_subpages));
        share.include_subpages &= chosen;
        let wanted = share
            .url
            .as_ref()
            .filter(|_| share.published && asked != ShareAsked::Unpublish)
            .map(|url| ShareMirror {
                url: url.clone(),
                include_subpages: share.include_subpages,
                allow_indexing: share.allow_indexing,
                expires_at: share.expires_at,
                has_password: share.has_password,
            });
        if before != wanted {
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
        Ok(share)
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
            let restricted = self.workspace.restricted_pages();
            let parent_of = |id: PageId| nodes.iter().find(|n| n.id == id).and_then(|n| n.parent);
            let mut at = Some(page);
            let mut first = true;
            while let Some(id) = at {
                if let Some((_, subpages)) = published.iter().find(|(p, _)| *p == id)
                    && (first || *subpages)
                    && Shown::with(self, id).allows(self, &restricted, page)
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
            // A file the last copy had to leave out has come.
            .chain(
                self.published_waiting
                    .iter()
                    .filter(|(p, files)| {
                        !self.published_due.contains_key(p)
                            && files
                                .iter()
                                .any(|f| self.store.blob_here(f).unwrap_or(false))
                    })
                    .map(|(p, _)| *p),
            )
            .collect()
    }

    /// The copy was sent. Files it shows that this device doesn't have for this workspace are
    /// asked of the server, and it goes again with them.
    pub fn published_sent(&mut self, page: PageId) {
        self.published_due.remove(&page);
        self.published_waiting.remove(&page);
        let missing = match self.copy_of(page) {
            Ok((_, _, missing)) if !missing.is_empty() => missing,
            _ => return,
        };
        self.wanted_blobs.extend(missing.iter().cloned());
        self.published_waiting.insert(page, missing);
        if let Some(notify) = &self.on_change {
            notify();
        }
    }

    /// What `page`'s link shows, as the copy the server renders, and the files it shows (by
    /// content ID) to send with it.
    pub fn published_copy(&self, page: PageId) -> Result<(PublishedCopy, Vec<String>), ApiError> {
        let (copy, files, _) = self.copy_of(page)?;
        let mut files: Vec<String> = files.into_iter().collect();
        files.sort();
        Ok((copy, files))
    }

    /// See [`Self::published_copy`]; and the files it shows that aren't here for this workspace.
    #[allow(clippy::type_complexity)]
    fn copy_of(
        &self,
        page: PageId,
    ) -> Result<(PublishedCopy, HashSet<String>, HashSet<String>), ApiError> {
        let invalid = |m: &str| ApiError::new(crate::api::ErrorCode::Invalid, m);
        let share = self
            .workspace
            .share(page)?
            .ok_or_else(|| invalid("that page isn't published"))?;
        let include_subpages = share.include_subpages;
        if self.workspace.is_trashed(page).unwrap_or(true) {
            return Ok((
                PublishedCopy {
                    trashed: true,
                    ..PublishedCopy::default()
                },
                HashSet::new(),
                HashSet::new(),
            ));
        }
        let restricted = self.workspace.restricted_pages();
        let shown = Shown::with(self, page);
        if !shown.allows(self, &restricted, page) {
            return Err(invalid("that page is in two places at once"));
        }
        let all = self.workspace.pages()?;
        let mut copy = PublishedCopy::default();
        let mut files: HashSet<String> = HashSet::new();
        let mut missing: HashSet<String> = HashSet::new();
        let mut stack = vec![page];
        while let Some(id) = stack.pop() {
            let Some(n) = all.iter().find(|n| n.id == id) else {
                continue;
            };
            if self.workspace.is_trashed(id).unwrap_or(true) {
                continue;
            }
            let children: Vec<PageId> = n
                .children
                .iter()
                .copied()
                .filter(|c| shown.allows(self, &restricted, *c))
                .collect();
            if include_subpages {
                stack.extend(children.iter().copied());
            }
            copy.nodes.push(CopyNode {
                id: n.id,
                parent: n.parent,
                title: n.title.clone(),
                children,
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
                // Only this workspace's files: a block can name one of another's. And only where the
                // block has the file's own key, as whoever has the file writes it: a block can name
                // one whoever wrote it hasn't got, too, and this would put it on the web for them.
                if let BlockKind::Attachment {
                    blob,
                    sealed: Some(key),
                    ..
                } = &b.kind
                    && crate::attachments::is_blob_id(blob)
                {
                    if self.store.blob_here(blob)? {
                        if self.is_files_key(blob, key) {
                            files.insert(blob.clone());
                        }
                    } else {
                        missing.insert(blob.clone());
                    }
                }
            }
            copy.pages.push(CopyPage { id, blocks, shapes });
            if copy.nodes.len() > 10_000 {
                break;
            }
        }
        Ok((copy, files, missing))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use drusite_crdt::Page;
    use drusite_model::{PageId, PageKind};

    use super::*;
    use crate::api::{Command, Edit, Response};
    use crate::{Core, StoreKey};

    fn encrypted() -> (Core, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let ws = core.workspace_id();
        core.mark_workspace_encrypted(ws).unwrap();
        (core, dir)
    }

    fn page(core: &mut Core, parent: Option<PageId>, title: &str, text: &str) -> PageId {
        let Response::PageCreated { page } = core
            .handle(Command::CreatePage {
                parent,
                title: title.into(),
                placed: true,
            })
            .unwrap()
        else {
            panic!()
        };
        write(core, page.id, text);
        page.id
    }

    fn write(core: &mut Core, page: PageId, text: &str) {
        let Response::Opened { view } = core.handle(Command::OpenPage { page }).unwrap() else {
            panic!()
        };
        core.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: view.blocks[0].id,
                pos: 0,
                text: text.into(),
            }],
        })
        .unwrap();
        core.handle(Command::ClosePage { page }).unwrap();
    }

    fn answer(include_subpages: bool) -> ShareInfo {
        ShareInfo {
            published: true,
            url: Some("https://notes.example/p/x".into()),
            include_subpages,
            allow_indexing: false,
            expires_at: None,
            expired: false,
            has_password: false,
            can_publish: true,
            available: true,
            message: None,
        }
    }

    const WITH_SUBPAGES: ShareAsked = ShareAsked::Publish {
        include_subpages: Some(true),
    };

    fn copied(core: &Core, page: PageId) -> Vec<PageId> {
        let (copy, _) = core.published_copy(page).unwrap();
        let mut ids: Vec<PageId> = copy.pages.iter().map(|p| p.id).collect();
        ids.sort();
        ids
    }

    fn sorted(mut ids: Vec<PageId>) -> Vec<PageId> {
        ids.sort();
        ids
    }

    /// A private page that shows under a published one stays private: it isn't in the copy, the
    /// copy doesn't name it, and writing in it sends nothing.
    #[test]
    fn a_private_page_under_a_published_one_is_not_published() {
        let (mut core, _dir) = encrypted();
        let site = page(&mut core, None, "Site", "for everyone");
        let open = page(&mut core, Some(site), "Open", "also for everyone");
        let private = page(&mut core, Some(site), "Private", "only mine");
        let tree = core.workspace.create_tree().unwrap();
        core.workspace.move_to_tree(private, Some(tree)).unwrap();
        core.save_workspace().unwrap();
        assert_eq!(core.workspace.parent(private).unwrap(), Some(site));

        core.mirror_share(site, &answer(true), WITH_SUBPAGES)
            .unwrap();
        assert_eq!(copied(&core, site), sorted(vec![site, open]));
        let (copy, _) = core.published_copy(site).unwrap();
        assert!(
            !serde_json::to_string(&copy)
                .unwrap()
                .contains(&private.to_string())
        );

        core.published_due.clear();
        write(&mut core, private, "more of mine: ");
        assert!(core.published_due.is_empty());
        write(&mut core, open, "more: ");
        assert!(core.published_due.contains_key(&site));

        // Listed in the workspace's own tree too, by someone who knows its ID: still private.
        let stand_in = Page::create_same(private, &[]).unwrap();
        core.workspace
            .place_page(&stand_in, Some(site), "Private", PageKind::Page, &[])
            .unwrap();
        assert_eq!(copied(&core, site), sorted(vec![site, open]));
        core.workspace
            .set_share(private, core.workspace.share(site).unwrap().as_ref())
            .unwrap();
        assert!(core.published_copy(private).is_err());
    }

    /// A page published from a restricted tree goes with the subpages of that tree.
    #[test]
    fn a_page_of_a_restricted_tree_goes_with_that_trees_pages() {
        let (mut core, _dir) = encrypted();
        let top = page(&mut core, None, "Top", "a");
        let under = page(&mut core, Some(top), "Under", "b");
        let tree = core.workspace.create_tree().unwrap();
        core.workspace.move_to_tree(top, Some(tree)).unwrap();
        core.save_workspace().unwrap();
        core.mirror_share(top, &answer(true), WITH_SUBPAGES)
            .unwrap();
        assert_eq!(copied(&core, top), sorted(vec![top, under]));
    }

    /// The server's answer can't add subpages nobody asked to publish, or publish a page that
    /// was taken off the web.
    #[test]
    fn an_answer_publishes_no_more_than_was_asked() {
        let (mut core, _dir) = encrypted();
        let site = page(&mut core, None, "Site", "a");
        let under = page(&mut core, Some(site), "Under", "b");
        let plain = ShareAsked::Publish {
            include_subpages: None,
        };
        let kept = core.mirror_share(site, &answer(true), plain).unwrap();
        assert!(!kept.include_subpages);
        assert_eq!(copied(&core, site), [site]);

        // Asked for: they go, and stay while something else is changed.
        core.mirror_share(site, &answer(true), WITH_SUBPAGES)
            .unwrap();
        core.mirror_share(site, &answer(true), ShareAsked::NewLink)
            .unwrap();
        assert_eq!(copied(&core, site), sorted(vec![site, under]));

        core.mirror_share(site, &answer(true), ShareAsked::Unpublish)
            .unwrap();
        assert!(core.published_due().is_empty());
        assert!(core.published_copy(site).is_err());
    }

    /// A block of an encrypted workspace's page can name a file whoever wrote it hasn't got, known by
    /// its hash. The page's copy on the web takes only the files whose own keys its blocks have.
    #[test]
    fn a_file_goes_on_the_web_only_with_its_own_key() {
        let (mut core, _dir) = encrypted();
        let site = page(&mut core, None, "Site", "for everyone");
        let BlockKind::Attachment {
            blob,
            name,
            mime,
            size,
            sealed: Some(key),
        } = core.attach("plan.png", "image/png", b"the plan").unwrap()
        else {
            panic!()
        };
        core.mirror_share(site, &answer(true), WITH_SUBPAGES)
            .unwrap();
        let mut shows = |sealed| {
            let kind = BlockKind::Attachment {
                blob: blob.clone(),
                name: name.clone(),
                mime: mime.clone(),
                size,
                sealed,
            };
            core.handle(Command::OpenPage { page: site }).unwrap();
            core.handle(Command::Edit {
                page: site,
                edits: vec![Edit::InsertBlock { after: None, kind }],
            })
            .unwrap();
            core.handle(Command::ClosePage { page: site }).unwrap();
            core.published_copy(site).unwrap().1
        };
        assert!(shows(None).is_empty());
        let made_up = drusite_model::SealedFile {
            id: "0".repeat(64),
            key: key.key.clone(),
        };
        assert!(shows(Some(made_up)).is_empty());
        assert_eq!(shows(Some(key)), [blob]);
    }
}
