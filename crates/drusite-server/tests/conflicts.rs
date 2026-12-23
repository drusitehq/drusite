// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two devices (or three) that change the same things while the server is away, and what each has
//! once it's back: the same as the other, with nothing anyone wrote missing.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
#[path = "common/devices.rs"]
mod devices;

use std::time::Duration;

use devices::{ADA, BOB, Device, Front, add_member, eventually};
use drusite_core::api::{Command, Edit, Event, PageInfo, Response, Setting, SyncPhase};
use drusite_core::trees::Section;
use drusite_model::{BlockKind, Day, PageId, PageKind, PropertyValue};

const DAY: &str = "2026-12-20";

fn day() -> Day {
    DAY.parse().unwrap()
}

/// Writes in the entry of [`DAY`] on `d`, as opening Today and typing does.
fn write_day(d: &Device, text: &str) -> PageId {
    let Response::JournalDay { page, .. } = d.handle(Command::OpenJournalDay { date: day() })
    else {
        panic!()
    };
    d.type_text(page.id, text);
    page.id
}

/// What Today shows: the entry's text, a block to a line.
fn today(d: &Device) -> String {
    let Response::JournalPeek { page, .. } = d.handle(Command::PeekJournalDay { date: day() })
    else {
        panic!()
    };
    page.and_then(|p| d.text(p.id)).unwrap_or_default()
}

fn pages(d: &Device) -> Vec<PageInfo> {
    let Response::Pages { pages } = d.handle(Command::ListPages) else {
        panic!()
    };
    pages
}

fn of_kind(d: &Device, kind: PageKind) -> Vec<PageId> {
    let of = pages(d).into_iter().filter(|p| p.kind == kind);
    of.map(|p| p.id).collect()
}

fn trash(d: &Device) -> Vec<String> {
    let Response::Trash { pages } = d.handle(Command::Trash) else {
        panic!()
    };
    pages.into_iter().map(|p| p.title).collect()
}

/// The titles of the pages a device said it kept.
fn kept(d: &Device) -> Vec<String> {
    let events = d.events.lock().unwrap();
    let kept = events.iter().filter_map(|e| match e {
        Event::PagesKept { pages } => Some(pages.iter().map(|p| p.title.clone())),
        _ => None,
    });
    kept.flatten().collect()
}

struct Meeting {
    front: Front,
    server: common::Server,
}

impl Meeting {
    /// A server, and `n` devices of one account, the first with what `start` makes.
    async fn new(n: usize, start: impl FnOnce(&Device)) -> Option<(Self, Vec<Device>)> {
        let front = Front::new().await;
        let server = front.fresh(&[]).await?;
        let mac = Device::new();
        mac.page(None, "Notes", "x");
        start(&mac);
        mac.sign_in(&front.url, ADA, true).await;
        mac.synced().await;
        let mut devices = vec![mac];
        for _ in 1..n {
            let d = Device::new();
            d.sign_in(&front.url, ADA, false).await;
            d.synced().await;
            d.same_as(&devices[0]).await;
            devices.push(d);
        }
        Some((Self { front, server }, devices))
    }

    async fn away(&self, devices: &[Device]) {
        self.front.point(None);
        for d in devices {
            eventually!(d.phase() != SyncPhase::Online, "still online");
        }
    }

    /// The server's back, and the devices connect all at once; or the apps were quit, and are opened
    /// in this order, each once the one before has sent everything.
    async fn back(&self, devices: &mut [Device], order: Option<&[usize]>) {
        match order {
            None => {
                self.front.point(Some(&self.server.url));
                for d in devices.iter() {
                    d.supervisor.kick();
                }
            }
            Some(order) => {
                for d in devices.iter() {
                    d.supervisor.stop();
                }
                self.front.point(Some(&self.server.url));
                for &i in order {
                    devices[i].restart();
                    devices[i].synced().await;
                }
            }
        }
        for d in devices.iter() {
            d.synced().await;
        }
        for d in &devices[1..] {
            d.same_as(&devices[0]).await;
        }
    }
}

/// Whichever comes back first, or all at once.
const ORDERS: [Option<&[usize]>; 3] = [None, Some(&[0, 1]), Some(&[1, 0])];

/// The day's entry written on both: one entry, in one journal, with both texts, each in a
/// paragraph of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_day_written_on_two_devices_is_one_entry() {
    for order in ORDERS {
        for journal_first in [false, true] {
            let Some((m, mut d)) = Meeting::new(2, |mac| {
                if journal_first {
                    let Response::JournalDay { page, .. } = mac.handle(Command::OpenJournalDay {
                        date: "2026-12-19".parse().unwrap(),
                    }) else {
                        panic!()
                    };
                    mac.type_text(page.id, "yesterday");
                }
            })
            .await
            else {
                return;
            };
            m.away(&d).await;
            let a = write_day(&d[0], "Rain all morning.");
            let b = write_day(&d[1], "Dinner with Sam.");
            assert_eq!(a, b, "the same page on both");
            let mood = Some(PropertyValue::Number(4.0));
            d[1].handle(Command::SetProperty {
                page: b,
                name: "Mood".into(),
                value: mood.clone(),
            });
            m.back(&mut d, order).await;
            for d in &d {
                let mut lines: Vec<String> = today(d).split('|').map(str::to_owned).collect();
                lines.sort();
                assert_eq!(lines, ["Dinner with Sam.", "Rain all morning."]);
                assert_eq!(of_kind(d, PageKind::Database).len(), 1, "one journal");
                let entries = of_kind(d, PageKind::Journal).len();
                assert_eq!(entries, 1 + usize::from(journal_first));
                let entry = pages(d).into_iter().find(|p| p.id == a).unwrap();
                let has = entry.properties.iter().find(|p| p.name == "Mood");
                assert_eq!(has.map(|p| p.value.clone()), mood);
                assert_eq!(entry.title, "Sunday, 20 December 2026");
                assert!(trash(d).is_empty());
            }
            // And it goes on as any page does.
            write_day(&d[0], " Later.");
            d[1].same_as(&d[0]).await;
            assert!(today(&d[1]).contains(" Later."));
        }
    }
}

/// Makes `lines` the journal's template.
fn use_template(d: &Device, lines: &[(BlockKind, &str)]) -> PageId {
    let template = d.page(None, "Daily", "");
    write_lines(d, template, lines);
    d.handle(Command::SetPageTemplate {
        page: template,
        template: true,
    });
    d.handle(Command::SetSetting {
        setting: Setting::JournalTemplate(Some(template)),
    });
    template
}

/// Adds lines at the end of a page.
fn write_lines(d: &Device, page: PageId, lines: &[(BlockKind, &str)]) {
    for (kind, text) in lines {
        let Response::Opened { view } = d.handle(Command::OpenPage { page }) else {
            panic!()
        };
        d.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertBlock {
                after: view.blocks.last().map(|b| b.id),
                kind: kind.clone(),
            }],
        });
        d.handle(Command::ClosePage { page });
        if !text.is_empty() {
            d.type_text(page, text);
        }
    }
}

/// Types at the end of the first line that starts with `line`.
fn answer(d: &Device, page: PageId, line: &str, text: &str) {
    let Response::Opened { view } = d.handle(Command::OpenPage { page }) else {
        panic!()
    };
    let block = view
        .blocks
        .iter()
        .find(|b| b.text().starts_with(line))
        .unwrap();
    d.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertText {
            block: block.id,
            pos: u32::try_from(block.text().encode_utf16().count()).unwrap(),
            text: text.into(),
        }],
    });
    d.handle(Command::ClosePage { page });
}

fn h2() -> BlockKind {
    BlockKind::Heading {
        level: drusite_model::HeadingLevel::H2,
    }
}

const TODO: BlockKind = BlockKind::Todo { checked: false };

/// Three devices, with a template: what it says is there once, and all three writings. Where all
/// three wrote on in the same line, each has its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_day_from_a_template_has_it_once() {
    for order in [None, Some(&[0, 1, 2][..]), Some(&[2, 0, 1][..])] {
        let Some((m, mut d)) = Meeting::new(3, |mac| {
            use_template(
                mac,
                &[
                    (h2(), "It's {{weekday}}"),
                    (BlockKind::Paragraph, "Slept: "),
                    (BlockKind::Paragraph, "Energy (1-5): "),
                    (h2(), "To do"),
                    (TODO, ""),
                ],
            );
        })
        .await
        else {
            return;
        };
        m.away(&d).await;
        let wrote = [
            ("7 hours", "Ship it"),
            ("6.5 hours", "Fix the tap"),
            ("8 hours", "Buy leeks"),
        ];
        for (d, (slept, todo)) in d.iter().zip(wrote) {
            let page = write_day(d, todo);
            answer(d, page, "Slept", slept);
            answer(d, page, "Energy", "4");
        }
        m.back(&mut d, order).await;
        let text = today(&d[2]);
        let mut lines: Vec<&str> = text.split('|').filter(|l| !l.is_empty()).collect();
        lines.sort_unstable();
        assert_eq!(
            lines,
            [
                "Buy leeks",
                "Energy (1-5): 4",
                "Fix the tap",
                "It's Sunday",
                "Ship it",
                "Slept: 6.5 hours",
                "Slept: 7 hours",
                "Slept: 8 hours",
                "To do",
            ]
        );
        assert_eq!(of_kind(&d[2], PageKind::Journal).len(), 1);
    }
}

/// The template was changed on one, and the other hadn't heard: two entries, each as it was
/// written, in one journal. Brought together, they're one.
#[tokio::test(flavor = "multi_thread")]
async fn a_day_from_two_templates_is_two_entries() {
    for order in ORDERS {
        let mut template = None;
        let Some((m, mut d)) = Meeting::new(2, |mac| {
            template = Some(use_template(
                mac,
                &[(h2(), "Morning"), (BlockKind::Paragraph, "Energy: ")],
            ));
        })
        .await
        else {
            return;
        };
        m.away(&d).await;
        write_lines(
            &d[1],
            template.unwrap(),
            &[(h2(), "Gratitude"), (BlockKind::Bulleted, "")],
        );
        let a = write_day(&d[0], "4");
        let b = write_day(&d[1], "Sun");
        assert_ne!(a, b, "a page from each template");
        answer(&d[1], b, "Energy", "3");
        m.back(&mut d, order).await;
        for d in &d {
            assert_eq!(of_kind(d, PageKind::Database).len(), 1, "one journal");
            assert_eq!(of_kind(d, PageKind::Journal).len(), 2);
            assert_eq!(d.text(a).unwrap(), "|Morning|Energy: 4");
            assert_eq!(d.text(b).unwrap(), "|Morning|Energy: 3|Gratitude|Sun");
        }
        d[0].handle(Command::JoinJournalEntries { into: b, from: a });
        d[0].synced().await;
        d[1].same_as(&d[0]).await;
        assert_eq!(of_kind(&d[1], PageKind::Journal), [b]);
        assert!(d[1].text(b).unwrap().ends_with("Energy: 4"));
    }
}

/// A journal in Private: its pages are in a tree of their own.
#[tokio::test(flavor = "multi_thread")]
async fn a_day_in_a_private_journal_is_one_entry() {
    let Some((m, mut d)) = Meeting::new(2, |_| {}).await else {
        return;
    };
    write_day(&d[0], "x");
    d[0].synced().await;
    let journal = of_kind(&d[0], PageKind::Database)[0];
    d[0].make_private(journal).await;
    eventually!(
        pages(&d[1])
            .iter()
            .any(|p| p.id == journal && p.section == Section::Private),
        "the journal isn't private there"
    );
    d[1].same_as(&d[0]).await;
    m.away(&d).await;
    let other: Day = "2026-12-21".parse().unwrap();
    for (d, text) in d.iter().zip(["Mac", "Phone"]) {
        let Response::JournalDay { page, .. } = d.handle(Command::OpenJournalDay { date: other })
        else {
            panic!()
        };
        d.type_text(page.id, text);
    }
    m.back(&mut d, None).await;
    for d in &d {
        assert_eq!(of_kind(d, PageKind::Journal).len(), 2);
        let all = d.all();
        let mut lines: Vec<&str> = all["Monday, 21 December 2026"].split('|').collect();
        lines.sort_unstable();
        assert_eq!(lines, ["Mac", "Phone"]);
        assert!(
            pages(d)
                .iter()
                .filter(|p| p.kind == PageKind::Journal)
                .all(|p| p.section == Section::Private)
        );
    }
}

/// Two people who share a journal, each writing in the same day: one entry with both texts, and
/// each text is its writer's.
#[tokio::test(flavor = "multi_thread")]
async fn a_day_in_a_journal_two_people_share_is_one_entry() {
    for order in ORDERS {
        let Some((m, d)) = Meeting::new(1, |mac| {
            let template = mac.page(None, "Daily", "Good morning");
            mac.handle(Command::SetPageTemplate {
                page: template,
                template: true,
            });
            mac.handle(Command::SetSetting {
                setting: Setting::JournalTemplate(Some(template)),
            });
            let date = "2026-12-19".parse().unwrap();
            mac.handle(Command::OpenJournalDay { date });
        })
        .await
        else {
            return;
        };
        let [ada] = <[Device; 1]>::try_from(d).unwrap_or_else(|_| panic!());
        let bob = Device::new();
        bob.sign_in(&m.front.url, BOB, true).await;
        bob.synced().await;
        add_member(&m.server, ada.ws(), BOB, "editor").await;
        bob.supervisor.kick();
        eventually!(
            bob.workspaces().iter().any(|w| w.id == ada.ws()),
            "Bob isn't in it"
        );
        bob.handle(Command::SwitchWorkspace {
            workspace: ada.ws(),
        });
        bob.synced().await;
        bob.same_as(&ada).await;
        let mut d = [ada, bob];
        m.away(&d).await;
        write_day(&d[0], ", says Ada");
        write_day(&d[1], ", says Bob");
        m.back(&mut d, order).await;
        for d in &d {
            let text = today(d);
            let mut lines: Vec<&str> = text.split('|').collect();
            lines.sort_unstable();
            assert_eq!(lines, ["Good morning, says Ada", "Good morning, says Bob"]);
            assert_eq!(of_kind(d, PageKind::Journal).len(), 2);
        }
        // Everything Bob wrote got there, though Ada's device may have made the page.
        for d in &d {
            d.synced().await;
        }
    }
}

/// Two entries for a day, as an app from before made them: both stay until they're joined.
#[tokio::test(flavor = "multi_thread")]
async fn two_entries_for_a_day_can_be_joined() {
    let Some((_m, d)) = Meeting::new(2, |_| {}).await else {
        return;
    };
    let first = write_day(&d[0], "Rain all morning.");
    let Response::JournalDay { page: other, .. } = d[0].handle(Command::OpenJournalDay {
        date: "2026-12-22".parse().unwrap(),
    }) else {
        panic!()
    };
    d[0].type_text(other.id, "Dinner with Sam.");
    d[0].page(Some(other.id), "Recipe", "Leeks");
    d[0].handle(Command::SetProperty {
        page: other.id,
        name: "Mood".into(),
        value: Some(PropertyValue::Number(5.0)),
    });
    let join = |into, from| Command::JoinJournalEntries { into, from };
    // Not for the same day.
    let refused = d[0].core.lock().unwrap().handle(join(first, other.id));
    assert!(refused.is_err());
    d[0].handle(Command::SetProperty {
        page: other.id,
        name: "Date".into(),
        value: Some(PropertyValue::Date(day())),
    });
    d[0].handle(join(first, other.id));
    d[0].synced().await;
    d[1].same_as(&d[0]).await;
    for d in &d {
        assert_eq!(d.text(first).unwrap(), "Rain all morning.|Dinner with Sam.");
        assert_eq!(of_kind(d, PageKind::Journal), [first]);
        assert_eq!(trash(d), ["Sunday, 20 December 2026"]);
        let all = pages(d);
        let recipe = all.iter().find(|p| p.title == "Recipe").unwrap();
        assert_eq!(recipe.parent, Some(first));
        let entry = all.iter().find(|p| p.id == first).unwrap();
        assert!(entry.properties.iter().any(|p| p.name == "Mood"));
    }
}

/// Deleted on one, written in on the other: it stays, whichever comes back first, and the one who
/// wrote is told. A page nobody wrote in stays deleted, and so does one deleted afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_written_in_while_it_was_deleted_stays() {
    for order in ORDERS {
        let mut made = Vec::new();
        let Some((m, mut d)) = Meeting::new(2, |mac| {
            for title in ["Written in", "Left alone", "Parent"] {
                made.push(mac.page(None, title, "start"));
            }
        })
        .await
        else {
            return;
        };
        m.away(&d).await;
        for &page in &made {
            d[0].handle(Command::DeletePage { page });
        }
        d[1].type_text(made[0], " and more");
        d[1].page(Some(made[2]), "Child", "new");
        m.back(&mut d, order).await;
        for d in &d {
            assert_eq!(d.text(made[0]).unwrap(), "start and more", "{order:?}");
            assert!(d.all().contains_key("Child"), "{order:?} {:?}", d.all());
            let mut gone = trash(d);
            gone.sort();
            assert_eq!(gone, ["Left alone", "Parent"], "{order:?}");
        }
        assert_eq!(kept(&d[0]), Vec::<String>::new());
        let mut told = kept(&d[1]);
        told.sort();
        assert_eq!(told, ["Child", "Written in"], "{order:?}");

        d[0].handle(Command::DeletePage { page: made[0] });
        eventually!(trash(&d[1]).len() == 3, "{:?}", trash(&d[1]));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(trash(&d[0]).len(), 3);
    }
}

/// Renamed on both, a page has one of the names.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_renamed_on_two_devices_has_one_name() {
    let Some((m, mut d)) = Meeting::new(2, |_| {}).await else {
        return;
    };
    m.away(&d).await;
    let page = pages(&d[0])[0].id;
    for (d, title) in d.iter().zip(["Garden", "Kitchen"]) {
        d.handle(Command::RenamePage {
            page,
            title: title.into(),
        });
    }
    m.back(&mut d, None).await;
    let title = pages(&d[1])[0].title.clone();
    assert!(title == "Garden" || title == "Kitchen", "{title}");
    assert_eq!(pages(&d[0])[0].title, title);
}

/// The same page changed in different places, and at the same place: all of it is there, and a
/// line written on in stays one line. A paragraph deleted on one keeps what the other typed in it.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_edited_on_two_devices_has_every_edit() {
    let mut made = Vec::new();
    let Some((m, mut d)) = Meeting::new(2, |mac| {
        made.push(mac.page(None, "Plan", "one two three"));
        made.push(mac.page(None, "Line", "Hello"));
        made.push(mac.page(None, "Paragraphs", "first"));
        let page = made[2];
        let Response::Opened { view } = mac.handle(Command::OpenPage { page }) else {
            panic!()
        };
        mac.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertBlock {
                after: Some(view.blocks[0].id),
                kind: BlockKind::Paragraph,
            }],
        });
        mac.handle(Command::ClosePage { page });
        mac.type_text(page, "second");
    })
    .await
    else {
        return;
    };
    m.away(&d).await;
    let blocks = |d: &Device, page| {
        let Response::Opened { view } = d.handle(Command::OpenPage { page }) else {
            panic!()
        };
        d.handle(Command::ClosePage { page });
        view.blocks
    };
    let edit = |d: &Device, page, edits| {
        d.handle(Command::OpenPage { page });
        d.handle(Command::Edit { page, edits });
        d.handle(Command::ClosePage { page });
    };
    d[0].type_text(made[0], " MAC");
    let first = blocks(&d[1], made[0])[0].id;
    let start = Edit::InsertText {
        block: first,
        pos: 0,
        text: "PHONE ".into(),
    };
    edit(&d[1], made[0], vec![start]);
    d[0].type_text(made[1], " from the Mac");
    d[1].type_text(made[1], " from the phone");
    let block = blocks(&d[0], made[2])[1].id;
    edit(&d[0], made[2], vec![Edit::DeleteBlock { block }]);
    d[1].type_text(made[2], " PHONE");
    m.back(&mut d, None).await;
    assert_eq!(d[0].text(made[0]).unwrap(), "PHONE one two three MAC");
    // Written at the same place of a line, it's two lines, each as its device had it.
    let line = d[0].text(made[1]).unwrap();
    let mut lines: Vec<&str> = line.split('|').collect();
    lines.sort_unstable();
    assert_eq!(lines, ["Hello from the Mac", "Hello from the phone"]);
    assert!(d[0].text(made[2]).unwrap().contains(" PHONE"));
}
