// SPDX-License-Identifier: AGPL-3.0-or-later

//! Subpages and their parents' text (`drusite_core::children`): no line is added for one made,
//! moved or opened; inline databases' blocks; turning a block into a page; mentions;
//! backlinks; previews.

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
fn no_line_is_added_for_a_subpage_made_anywhere() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let home = page(&mut core, None, "AI OS", false);
    let a = page(&mut core, Some(home), "New page", false);
    page(&mut core, Some(home), "Placed", true);
    let Response::DatabaseCreated { page: full, .. } = core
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
    let Response::PageCreated { page: canvas } = core
        .handle(Command::CreateCanvas {
            parent: Some(home),
            title: "Board".into(),
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    // An inline database is part of the text: made without its block, it gets one.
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
    assert_eq!(
        shown(&blocks),
        [BlockKind::Database {
            database: skills.id,
            view: None
        }]
    );
    // They're all in the sidebar under it.
    let Response::Pages { pages } = core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    for child in [a, full.id, canvas.id] {
        assert_eq!(
            pages.iter().find(|p| p.id == child).unwrap().parent,
            Some(home)
        );
    }
    // The empty line the page started with stays last, to type on.
    let last = blocks.last().unwrap();
    assert_eq!(last.kind, BlockKind::Paragraph);
    assert!(last.text().is_empty());
}

#[test]
fn opening_a_page_adds_nothing_and_old_lines_stay_as_links() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, events) = core(dir.path());
    let home = page(&mut core, None, "Home", false);
    let other = page(&mut core, None, "Other", false);
    let child = page(&mut core, Some(home), "Child", false);
    page(&mut core, Some(home), "Sibling", false);
    // A line an earlier version added.
    let first = open(&mut core, home)[0].id;
    core.handle(Command::Edit {
        page: home,
        edits: vec![Edit::SetKind {
            block: first,
            kind: BlockKind::Page { page: child },
        }],
    })
    .unwrap();
    close(&mut core, home);
    events.lock().unwrap().clear();
    // Opened again: only that line, nothing added for the sibling.
    assert_eq!(
        shown(&blocks(&mut core, home)),
        [BlockKind::Page { page: child }]
    );
    // Moved away, the page keeps its line: it's a link, and still opens it.
    core.handle(Command::MovePage {
        page: child,
        parent: Some(other),
        index: 0,
    })
    .unwrap();
    assert_eq!(
        shown(&blocks(&mut core, home)),
        [BlockKind::Page { page: child }]
    );
    assert!(shown(&blocks(&mut core, other)).is_empty());
    // Trashed and restored, the line stays (the app shows it as in the trash meanwhile).
    core.handle(Command::DeletePage { page: child }).unwrap();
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
fn an_inline_database_block_moves_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let a = page(&mut core, None, "A", false);
    let b = page(&mut core, None, "B", false);
    let Response::DatabaseCreated { page: db, .. } = core
        .handle(Command::CreateDatabase {
            parent: Some(a),
            title: "Inline".into(),
            inline: true,
            template: Template::Empty,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let block = BlockKind::Database {
        database: db.id,
        view: None,
    };
    assert_eq!(shown(&blocks(&mut core, a)), std::slice::from_ref(&block));
    core.handle(Command::MovePage {
        page: db.id,
        parent: Some(b),
        index: 0,
    })
    .unwrap();
    assert!(shown(&blocks(&mut core, a)).is_empty());
    assert_eq!(shown(&blocks(&mut core, b)), [block]);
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
    // The block stays, as a mention of the new page.
    let home_blocks = open(&mut core, home);
    assert_eq!(home_blocks.len(), 1, "{home_blocks:?}");
    assert_eq!(home_blocks[0].id, first);
    assert_eq!(home_blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(home_blocks[0].text(), MENTION_STR);
    assert_eq!(
        home_blocks[0].spans[0].marks.link.as_deref(),
        Some(format!("{PAGE_LINK}{}", made.id).as_str())
    );
    let inside = blocks(&mut core, made.id);
    assert_eq!(inside.len(), 1);
    assert_eq!(inside[0].kind, BlockKind::Bulleted);
    assert_eq!(inside[0].indent, 0);
    assert_eq!(inside[0].text(), "Milk");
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
    let Response::PagePeek { blocks } = core
        .handle(Command::PeekPage {
            page: notes,
            from: None,
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(blocks[0].text(), "This is in the page The Lab");
    // Search finds a mention by the page's title.
    let Response::SearchResults { hits } = core
        .handle(Command::Search {
            query: "The Lab".into(),
            tags: Vec::new(),
            limit: 10,
        })
        .unwrap()
    else {
        panic!()
    };
    assert!(hits.iter().any(|h| h.page == lab));
}

/// The preview of a link to one block of a page (`drusite:page/<page>#<block>`) starts at that
/// block, open or closed; a block that's gone shows the page from the top.
#[test]
fn a_block_link_previews_from_its_block() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = core(dir.path());
    let day = page(&mut core, None, "Friday", false);
    let first = open(&mut core, day)[0].id;
    type_in(&mut core, day, first, "What happened");
    let Response::Edited { outcome } = core
        .handle(Command::Edit {
            page: day,
            edits: vec![Edit::InsertBlock {
                after: Some(first),
                kind: BlockKind::Paragraph,
            }],
        })
        .unwrap()
    else {
        panic!()
    };
    let linked = outcome.created[0];
    type_in(&mut core, day, linked, "Only 10 days left");

    let peek =
        |core: &mut Core, from| match core.handle(Command::PeekPage { page: day, from }).unwrap() {
            Response::PagePeek { blocks } => blocks.iter().map(Block::text).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
    assert_eq!(peek(&mut core, Some(linked)), ["Only 10 days left"]);
    close(&mut core, day);
    assert_eq!(peek(&mut core, Some(linked)), ["Only 10 days left"]);
    assert_eq!(
        peek(&mut core, None),
        ["What happened", "Only 10 days left"]
    );
    let gone = drusite_model::BlockId::new();
    assert_eq!(
        peek(&mut core, Some(gone)),
        ["What happened", "Only 10 days left"]
    );
}
