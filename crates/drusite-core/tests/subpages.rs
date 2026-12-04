// SPDX-License-Identifier: AGPL-3.0-or-later

//! Subpages in their parents' text, as in Notion (`drusite_core::children`): made, moved,
//! opened and trashed; turning a block into a page; mentions; backlinks; previews.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use drusite_core::api::{Backlink, Command, Edit, Event, Response, Setting};
use drusite_core::database::Template;
use drusite_core::{Core, StoreKey};
use drusite_model::{Block, BlockKind, MENTION_STR, Mark, PAGE_LINK, PageId};

fn core(dir: &std::path::Path) -> (Core, Arc<Mutex<Vec<Event>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let core = Core::open(
        dir,
        &StoreKey::from_bytes([7; 32]),
        Box::new(move |e| sink.lock().unwrap().push(e)),
    )
    .unwrap();
    (core, events)
}

fn page(core: &mut Core, parent: Option<PageId>, title: &str, placed: bool) -> PageId {
    match core
        .handle(Command::CreatePage {
            parent,
            title: title.into(),
            placed,
        })
        .unwrap()
    {
        Response::PageCreated { page } => page.id,
        other => panic!("{other:?}"),
    }
}

fn open(core: &mut Core, page: PageId) -> Vec<Block> {
    match core.handle(Command::OpenPage { page }).unwrap() {
        Response::Opened { view } => view.blocks,
        other => panic!("{other:?}"),
    }
}

fn close(core: &mut Core, page: PageId) {
    core.handle(Command::ClosePage { page }).unwrap();
}

/// A page's blocks, opened and closed again.
fn blocks(core: &mut Core, page: PageId) -> Vec<Block> {
    let b = open(core, page);
    close(core, page);
    b
}

fn shown(blocks: &[Block]) -> Vec<BlockKind> {
    blocks
        .iter()
        .filter(|b| b.kind.shown_page().is_some())
        .map(|b| b.kind.clone())
        .collect()
}

fn type_in(core: &mut Core, page: PageId, block: drusite_model::BlockId, text: &str) {
    core.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertText {
            block,
            pos: 0,
            text: text.into(),
        }],
    })
    .unwrap();
}

fn backlinks(core: &mut Core, page: PageId) -> Vec<Backlink> {
    match core.handle(Command::Backlinks { page }).unwrap() {
        Response::Backlinks { links } => links,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_subpage_made_anywhere_shows_in_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let home = page(&mut core, None, "AI OS", false);
    let a = page(&mut core, Some(home), "New page", false);
    let b = page(&mut core, Some(home), "Testing 2", false);
    // The slash menu places its own block: none is added for it.
    let placed = page(&mut core, Some(home), "Placed", true);
    let Response::DatabaseCreated { page: test, .. } = core
        .handle(Command::CreateDatabase {
            parent: Some(home),
            title: "Test".into(),
            inline: false,
            template: Template::Empty,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let Response::DatabaseCreated { page: skills, .. } = core
        .handle(Command::CreateDatabase {
            parent: Some(home),
            title: "Skills".into(),
            inline: true,
            template: Template::Empty,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };

    let blocks = blocks(&mut core, home);
    // In the order they were made; the one made as placed gets its block when the page is
    // opened, since nothing placed it in this test.
    assert_eq!(
        shown(&blocks),
        [
            BlockKind::Page { page: a },
            BlockKind::Page { page: b },
            BlockKind::Page { page: test.id },
            BlockKind::Database {
                database: skills.id,
                view: None
            },
            BlockKind::Page { page: placed },
        ]
    );
    // The empty line the page started with stays last, to type on.
    let last = blocks.last().unwrap();
    assert_eq!(last.kind, BlockKind::Paragraph);
    assert!(last.text().is_empty());
    // Opening again adds nothing.
    assert_eq!(shown(&self::blocks(&mut core, home)).len(), 5);
}

#[test]
fn an_open_parent_hears_of_its_new_subpage() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, events) = core(dir.path());
    let home = page(&mut core, None, "Home", false);
    open(&mut core, home);
    events.lock().unwrap().clear();
    let child = page(&mut core, Some(home), "Child", false);
    let got = events.lock().unwrap();
    let patch = got
        .iter()
        .find_map(|e| match e {
            Event::PageChanged { page, patch } if *page == home => Some(patch),
            _ => None,
        })
        .expect("the editor showing the parent hears of it");
    assert!(
        patch
            .upserted
            .iter()
            .any(|p| p.block.kind == BlockKind::Page { page: child })
    );
}

#[test]
fn moving_a_subpage_moves_its_block() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let a = page(&mut core, None, "A", false);
    let b = page(&mut core, None, "B", false);
    let child = page(&mut core, Some(a), "Child", false);
    let sibling = page(&mut core, Some(a), "Sibling", false);
    // Among its siblings: the text stays as it is.
    core.handle(Command::MovePage {
        page: sibling,
        parent: Some(a),
        index: 0,
    })
    .unwrap();
    assert_eq!(
        shown(&blocks(&mut core, a)),
        [
            BlockKind::Page { page: child },
            BlockKind::Page { page: sibling }
        ]
    );
    core.handle(Command::MovePage {
        page: child,
        parent: Some(b),
        index: 0,
    })
    .unwrap();
    assert_eq!(
        shown(&blocks(&mut core, a)),
        [BlockKind::Page { page: sibling }]
    );
    assert_eq!(
        shown(&blocks(&mut core, b)),
        [BlockKind::Page { page: child }]
    );
    // To the top level: out of B, into nothing.
    core.handle(Command::MovePage {
        page: child,
        parent: None,
        index: 0,
    })
    .unwrap();
    assert!(shown(&blocks(&mut core, b)).is_empty());
}

#[test]
fn trashing_keeps_the_block_and_restoring_needs_none_new() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let home = page(&mut core, None, "Home", false);
    let child = page(&mut core, Some(home), "Child", false);
    core.handle(Command::DeletePage { page: child }).unwrap();
    // The block stays (the app shows it as in the trash).
    assert_eq!(
        shown(&blocks(&mut core, home)),
        [BlockKind::Page { page: child }]
    );
    core.handle(Command::RestorePage { page: child }).unwrap();
    assert_eq!(
        shown(&blocks(&mut core, home)),
        [BlockKind::Page { page: child }]
    );
}

#[test]
fn journal_and_meeting_containers_get_no_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let journal = page(&mut core, None, "Journal", false);
    core.handle(Command::SetSetting {
        setting: Setting::JournalParent(Some(journal)),
    })
    .unwrap();
    page(&mut core, Some(journal), "Notes under the journal", false);
    assert!(shown(&blocks(&mut core, journal)).is_empty());
    // Nor does a database get blocks for its rows.
    let Response::DatabaseCreated { page: db, .. } = core
        .handle(Command::CreateDatabase {
            parent: None,
            title: "Tasks".into(),
            inline: false,
            template: Template::Empty,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    core.handle(Command::CreateRow {
        database: db.id,
        title: "A row".into(),
        values: Vec::new(),
        after: None,
    })
    .unwrap();
}

#[test]
fn a_block_turns_into_a_page_with_what_is_nested_under_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, events) = core(dir.path());
    let home = page(&mut core, None, "Home", false);
    let first = open(&mut core, home)[0].id;
    type_in(&mut core, home, first, "Groceries");
    let Response::Edited { outcome } = core
        .handle(Command::Edit {
            page: home,
            edits: vec![Edit::InsertBlock {
                after: Some(first),
                kind: BlockKind::Bulleted,
            }],
        })
        .unwrap()
    else {
        panic!()
    };
    let item = outcome.created[0];
    type_in(&mut core, home, item, "Milk");
    core.handle(Command::Edit {
        page: home,
        edits: vec![Edit::SetIndent {
            block: item,
            indent: 1,
        }],
    })
    .unwrap();
    events.lock().unwrap().clear();

    let Response::PageCreated { page: made } = core
        .handle(Command::TurnIntoPage {
            page: home,
            block: first,
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(made.title, "Groceries");
    assert_eq!(made.parent, Some(home));
    // The editor showing the page hears of it.
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Event::PageChanged { page, .. } if *page == home))
    );
    let home_blocks = open(&mut core, home);
    assert_eq!(home_blocks.len(), 1, "{home_blocks:?}");
    assert_eq!(home_blocks[0].id, first);
    assert_eq!(home_blocks[0].kind, BlockKind::Page { page: made.id });
    assert!(home_blocks[0].text().is_empty());
    let inside = blocks(&mut core, made.id);
    assert_eq!(inside.len(), 1);
    assert_eq!(inside[0].kind, BlockKind::Bulleted);
    assert_eq!(inside[0].indent, 0);
    assert_eq!(inside[0].text(), "Milk");

    // A block without text of its own can't.
    let err = core
        .handle(Command::TurnIntoPage {
            page: home,
            block: first,
        })
        .unwrap_err();
    assert_eq!(err.code, drusite_core::api::ErrorCode::Invalid);
}

#[test]
fn mentions_and_links_are_backlinks_and_previews_name_them() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let lab = page(&mut core, None, "Home Lab", false);
    let notes = page(&mut core, None, "Notes", false);
    let other = page(&mut core, None, "Other", false);
    let child = page(&mut core, Some(lab), "Rack", false);

    // "This is in the page @Home Lab" in Notes.
    let line = open(&mut core, notes)[0].id;
    type_in(
        &mut core,
        notes,
        line,
        &format!("This is in the page {MENTION_STR}"),
    );
    core.handle(Command::Edit {
        page: notes,
        edits: vec![Edit::Format {
            block: line,
            start: 20,
            end: 21,
            mark: Mark::Link {
                href: format!("{PAGE_LINK}{lab}"),
            },
            on: true,
        }],
    })
    .unwrap();
    close(&mut core, notes);
    // A link to the page in Other's text, as a block of its own.
    let first = open(&mut core, other)[0].id;
    core.handle(Command::Edit {
        page: other,
        edits: vec![Edit::SetKind {
            block: first,
            kind: BlockKind::Page { page: lab },
        }],
    })
    .unwrap();
    close(&mut core, other);

    let links = backlinks(&mut core, lab);
    let from: Vec<PageId> = links.iter().map(|l| l.page).collect();
    assert_eq!(from, [notes, other]);
    assert_eq!(links[0].text, "This is in the page Home Lab");
    assert_eq!(links[1].text, "");
    // A subpage's place in its parent isn't a backlink.
    assert!(backlinks(&mut core, child).is_empty());

    // Renamed, the mention says the new name.
    core.handle(Command::RenamePage {
        page: lab,
        title: "The Lab".into(),
    })
    .unwrap();
    let Response::PagePeek { blocks } = core.handle(Command::PeekPage { page: notes }).unwrap()
    else {
        panic!()
    };
    assert_eq!(blocks[0].text(), "This is in the page The Lab");
    // Search finds a mention by the page's title.
    let Response::SearchResults { hits } = core
        .handle(Command::Search {
            query: "The Lab".into(),
            limit: 10,
        })
        .unwrap()
    else {
        panic!()
    };
    assert!(hits.iter().any(|h| h.page == lab));
}
