// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Welcome page: what a new install's first workspace opens on, once.
//!
//! It's an ordinary page, made on the device like any other (so an encrypted workspace seals it
//! like any other), and nothing about it is special afterwards. What makes it once and only once
//! is two marks:
//!
//! - **On the device**: when [`Core::open`] makes a brand-new store, and with it the device's
//!   first workspace, it notes that workspace as *due* a Welcome page (`welcomeDue` in the
//!   store's `device` table). [`Core::welcome`] makes the page only while the open workspace is
//!   that one, and forgets the note whatever it does, so it's asked once. A store that already
//!   existed (any install before this one, any upgrade) has no note and never gets one; nor does
//!   a workspace made later, or one taken from the account.
//! - **In the workspace**: the page's ID goes in the workspace document's settings
//!   (`welcomePage`), in the same change that adds the page, and syncs with it. A workspace that
//!   has it never gets another, whichever device holds it.
//!
//! A second device signing in to the account made its own Welcome page in its own first
//! workspace, before it knew of the account. Untouched, that page doesn't count as notes of the
//! device's own ([`Core::is_blank`]), so the device takes the account's workspace in place of
//! its own, Welcome page and all: the account ends up with the first device's page only.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use drusite_crdt::merge::{self, Wanted};
use drusite_crdt::{Page, SettingValue, VersionVector};
use drusite_markdown::Resolver;
use drusite_model::PageId;

use crate::api::ApiError;
use crate::engine::Core;

/// The page's title.
pub const TITLE: &str = "Welcome to Drusite";
/// The page's blocks, as Markdown.
pub const MARKDOWN: &str = include_str!("welcome.md");

/// The `device` table's note of the workspace a new store made, until it's been welcomed.
pub(crate) const DUE: &str = "welcomeDue";
/// The `device` table's note of the Welcome page made here and its version then:
/// `<page ID> <version, base64>`.
const MADE: &str = "welcomeMade";
/// The workspace setting naming its Welcome page.
pub const SETTING: &str = "welcomePage";

struct Links;
impl Resolver for Links {}

/// The page's blocks.
fn blocks() -> Vec<Wanted> {
    drusite_markdown::read(MARKDOWN, &Links)
        .blocks
        .into_iter()
        .map(|b| Wanted {
            style: None,
            id: None,
            kind: b.kind,
            indent: b.indent,
            spans: b.spans,
        })
        .collect()
}

impl Core {
    /// Makes the Welcome page if this is a new store's first workspace and it hasn't had one,
    /// and answers whether it did. See the module's notes.
    pub(crate) fn welcome(&mut self) -> Result<Option<PageId>, ApiError> {
        let mine = self.workspace.id().to_string();
        let Some(due) = self.store.device_value(DUE)? else {
            return Ok(None);
        };
        self.store.set_device_value(DUE, None)?;
        let welcomed = self
            .workspace
            .settings()?
            .into_iter()
            .any(|(key, _)| key == SETTING);
        // Only an empty workspace: nothing typed into it before the app first asked.
        if due != mine
            || welcomed
            || !self.workspace.pages()?.is_empty()
            || !self.workspace.trash()?.is_empty()
        {
            return Ok(None);
        }
        let page = self.workspace.create_page(None, TITLE)?;
        self.workspace
            .set_setting(SETTING, Some(SettingValue::Text(page.id().to_string())))?;
        let mut at = self.store.create_page(&page)?;
        let mut page = page;
        merge::apply(&mut page, &blocks())?;
        self.store.save_page(&page, &mut at)?;
        let made = format!(
            "{} {}",
            page.id(),
            STANDARD_NO_PAD.encode(page.version().encode())
        );
        self.store.set_device_value(MADE, Some(&made))?;
        self.changed(*page.id().as_uuid());
        self.save_workspace()?;
        Ok(Some(page.id()))
    }

    /// Whether `page` is the Welcome page made on this device, as it was made: no notes of the
    /// person's own.
    pub(crate) fn untouched_welcome(&self, id: PageId, title: &str, page: &Page) -> bool {
        let Ok(Some(made)) = self.store.device_value(MADE) else {
            return false;
        };
        let Some((made_id, version)) = made.split_once(' ') else {
            return false;
        };
        let version = STANDARD_NO_PAD
            .decode(version)
            .ok()
            .and_then(|v| VersionVector::decode(&v).ok());
        made_id == id.to_string() && title == TITLE && version.is_some_and(|v| v == page.version())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use drusite_model::BlockKind;

    use super::*;
    use crate::StoreKey;
    use crate::api::{Command, Response};

    fn core(dir: &std::path::Path) -> Core {
        Core::open(dir, &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap()
    }

    fn welcome(core: &mut Core) -> Vec<crate::api::PageInfo> {
        let Response::Pages { pages } = core.handle(Command::Welcome).unwrap() else {
            panic!()
        };
        pages
    }

    #[test]
    fn a_new_store_gets_one_welcome_page_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        let pages = welcome(&mut core);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].title, TITLE);
        // Asked again (the app started again): nothing more.
        assert_eq!(welcome(&mut core).len(), 1);

        let id = pages[0].id;
        let Response::Opened { view } = core.handle(Command::OpenPage { page: id }).unwrap() else {
            panic!()
        };
        // Headings, a list, and links to the docs and the repository.
        assert!(
            view.blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Heading { .. }))
        );
        let items = view
            .blocks
            .iter()
            .filter(|b| b.kind == BlockKind::Bulleted)
            .count();
        assert_eq!(items, 9);
        let links: Vec<String> = view
            .blocks
            .iter()
            .flat_map(|b| b.spans.iter())
            .filter_map(|s| s.marks.link.clone())
            .collect();
        assert_eq!(links.len(), 9);
        assert!(links.iter().all(|l| l.starts_with("https://")));
        assert!(links.contains(&"https://github.com/drusitehq/drusite".to_owned()));
    }

    /// Every link to the docs site is to one of its pages.
    #[test]
    fn its_docs_links_are_pages_of_the_docs() {
        let summary = include_str!("../../../docs/SUMMARY.md");
        let site = "https://docs.drusite.dev/";
        let links: Vec<String> = drusite_markdown::read(MARKDOWN, &Links)
            .blocks
            .iter()
            .flat_map(|b| b.spans.iter())
            .filter_map(|s| s.marks.link.clone())
            .filter(|l| l.starts_with(site))
            .collect();
        assert_eq!(links.len(), 8);
        for link in links {
            let page = link[site.len()..].replace(".html", ".md");
            assert!(
                summary.contains(&format!("]({page})")),
                "{link} isn't in docs/SUMMARY.md"
            );
        }
    }

    #[test]
    fn deleting_it_never_brings_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        let id = welcome(&mut core)[0].id;
        core.handle(Command::DeletePage { page: id }).unwrap();
        core.handle(Command::EmptyTrash).unwrap();
        assert!(welcome(&mut core).is_empty());
    }

    #[test]
    fn it_is_an_ordinary_page() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        let id = welcome(&mut core)[0].id;
        core.handle(Command::RenamePage {
            page: id,
            title: "Mine now".into(),
        })
        .unwrap();
        let child = core
            .handle(Command::CreatePage {
                parent: None,
                title: "Other".into(),
                placed: false,
            })
            .unwrap();
        let Response::PageCreated { page: other } = child else {
            panic!()
        };
        core.handle(Command::MovePage {
            page: id,
            parent: Some(other.id),
            index: 0,
        })
        .unwrap();
        core.handle(Command::DeletePage { page: id }).unwrap();
        core.handle(Command::RestorePage { page: id }).unwrap();
        let Response::Pages { pages } = core.handle(Command::ListPages).unwrap() else {
            panic!()
        };
        assert!(pages.iter().any(|p| p.id == id && p.title == "Mine now"));
    }

    #[test]
    fn a_later_workspace_gets_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        assert_eq!(welcome(&mut core).len(), 1);
        core.handle(Command::CreateWorkspace {
            name: "Work".into(),
            icon: String::new(),
            encrypted: false,
        })
        .unwrap();
        assert!(welcome(&mut core).is_empty());
    }

    #[test]
    fn a_later_workspace_opened_before_the_first_ask_gets_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        core.handle(Command::CreateWorkspace {
            name: "Work".into(),
            icon: String::new(),
            encrypted: false,
        })
        .unwrap();
        assert!(welcome(&mut core).is_empty());
    }

    #[test]
    fn a_workspace_typed_in_first_gets_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        core.handle(Command::CreatePage {
            parent: None,
            title: "Mine".into(),
            placed: false,
        })
        .unwrap();
        assert_eq!(welcome(&mut core).len(), 1);
        assert_eq!(welcome(&mut core)[0].title, "Mine");
    }

    #[test]
    fn an_existing_store_gets_none() {
        let dir = tempfile::tempdir().unwrap();
        let key = StoreKey::generate().unwrap();
        {
            // A store from before the Welcome page: no note, whatever it holds.
            let mut core = Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
            core.store.set_device_value(DUE, None).unwrap();
        }
        let mut core = Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
        assert!(welcome(&mut core).is_empty());
    }

    #[test]
    fn opening_it_leaves_it_untouched_and_editing_it_doesnt() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        let id = welcome(&mut core)[0].id;
        assert!(core.is_blank().unwrap());
        let Response::Opened { view } = core.handle(Command::OpenPage { page: id }).unwrap() else {
            panic!()
        };
        core.handle(Command::ClosePage { page: id }).unwrap();
        assert!(core.is_blank().unwrap());
        core.handle(Command::OpenPage { page: id }).unwrap();
        assert!(core.is_blank().unwrap());
        core.handle(Command::Edit {
            page: id,
            edits: vec![crate::api::Edit::InsertText {
                block: view.blocks[0].id,
                pos: 0,
                text: "Mine: ".into(),
            }],
        })
        .unwrap();
        assert!(!core.is_blank().unwrap());
    }

    #[test]
    fn renaming_it_makes_it_the_devices_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path());
        let id = welcome(&mut core)[0].id;
        core.handle(Command::RenamePage {
            page: id,
            title: "Plans".into(),
        })
        .unwrap();
        assert!(!core.is_blank().unwrap());
    }
}
