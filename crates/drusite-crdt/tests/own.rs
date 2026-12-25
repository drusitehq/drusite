// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's own properties of a database's types: what two devices do to them apart comes out
//! right, their options are the same on every page, and those on private pages stay there.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::Workspace;
use drusite_model::database::{Color, Person, PropertyKind, SelectOption, StatusGroup, Value};
use drusite_model::own::Typed;
use drusite_model::{PageId, PropertyValue, WorkspaceId};

fn fork(ws: &Workspace) -> Workspace {
    Workspace::load(&ws.export_snapshot().unwrap()).unwrap()
}

fn sync(a: &mut Workspace, b: &mut Workspace) {
    b.import(&a.export_updates(&b.version()).unwrap()).unwrap();
    a.import(&b.export_updates(&a.version()).unwrap()).unwrap();
}

fn page(ws: &mut Workspace, title: &str) -> PageId {
    ws.create_page(None, title).unwrap().id()
}

fn all(_: Option<WorkspaceId>) -> bool {
    true
}

fn option(id: &str, name: &str, position: f64) -> SelectOption {
    SelectOption {
        id: id.into(),
        name: name.into(),
        color: Color::Blue,
        group: Some(StatusGroup::ToDo),
        position,
    }
}

fn typed(kind: PropertyKind, value: Option<Value>) -> PropertyValue {
    PropertyValue::Typed(Typed {
        kind,
        value,
        options: Vec::new(),
    })
}

fn text(ws: &Workspace, page: PageId, name: &str) -> Option<String> {
    ws.properties(page)
        .unwrap()
        .into_iter()
        .find(|p| p.name == name)
        .map(|p| p.value.text())
}

fn person(email: &str) -> Person {
    Person {
        id: email.into(),
        name: email.split('@').next().unwrap().into(),
        email: Some(email.into()),
        agent: false,
    }
}

/// A page with a Status of three options, "Doing" chosen.
fn with_status(ws: &mut Workspace, title: &str) -> PageId {
    let p = page(ws, title);
    ws.set_property(p, "Status", Some(&typed(PropertyKind::Status, None)))
        .unwrap();
    if ws.own_options(p, "Status").unwrap().is_empty() {
        let options = [
            option("todo", "To do", 0.0),
            option("doing", "Doing", 1.0),
            option("done", "Done", 2.0),
        ];
        ws.set_own_options(p, "Status", &options, &all).unwrap();
    }
    let doing = typed(PropertyKind::Status, Some(Value::Status("doing".into())));
    ws.set_property(p, "Status", Some(&doing)).unwrap();
    p
}

fn names(options: &[SelectOption]) -> Vec<&str> {
    options.iter().map(|o| o.name.as_str()).collect()
}

#[test]
fn each_type_is_kept_empty_or_not() {
    let mut ws = Workspace::create().unwrap();
    let p = page(&mut ws, "Plan");
    for (name, kind, value) in [
        (
            "Link",
            PropertyKind::Url,
            Value::Url("https://a.example".into()),
        ),
        (
            "Mail",
            PropertyKind::Email,
            Value::Email("a@b.example".into()),
        ),
        ("Call", PropertyKind::Phone, Value::Phone("+1 555".into())),
        (
            "Who",
            PropertyKind::People,
            Value::People(vec![person("ada@b.example")]),
        ),
    ] {
        ws.set_property(p, name, Some(&typed(kind.clone(), None)))
            .unwrap();
        assert_eq!(
            text(&ws, p, name).as_deref(),
            Some(""),
            "{name} is there, empty"
        );
        ws.set_property(p, name, Some(&typed(kind, Some(value))))
            .unwrap();
        assert!(!text(&ws, p, name).unwrap().is_empty(), "{name}");
    }
    let before = ws.version();
    for prop in ws.properties(p).unwrap() {
        ws.set_property(p, &prop.name, Some(&prop.value)).unwrap();
    }
    assert_eq!(ws.version(), before, "the same again changes nothing");
    // Another type takes the old one's place, and leaves nothing of it.
    ws.set_property(p, "Link", Some(&PropertyValue::Text("a".into())))
        .unwrap();
    assert_eq!(ws.properties(p).unwrap().len(), 4);
    ws.set_property(p, "Link", Some(&typed(PropertyKind::Url, None)))
        .unwrap();
    assert_eq!(text(&ws, p, "Link").as_deref(), Some(""));
    ws.set_property(p, "Link", None).unwrap();
    assert_eq!(text(&ws, p, "Link"), None);
    // One that needs a database, or a value of another type.
    let formula = PropertyKind::Formula {
        expression: "1".into(),
    };
    assert!(
        ws.set_property(p, "F", Some(&typed(formula, None)))
            .is_err()
    );
    let wrong = typed(PropertyKind::Email, Some(Value::Url("x".into())));
    assert!(ws.set_property(p, "F", Some(&wrong)).is_err());
    let unknown = typed(PropertyKind::Select, Some(Value::Select("nope".into())));
    assert!(ws.set_property(p, "F", Some(&unknown)).is_err());
}

#[test]
fn options_are_the_same_on_every_page() {
    let mut ws = Workspace::create().unwrap();
    let (a, b) = (with_status(&mut ws, "A"), with_status(&mut ws, "B"));
    assert_eq!(
        names(&ws.own_options(b, "status").unwrap()),
        ["To do", "Doing", "Done"]
    );
    // Renamed from one page, it's renamed on the other; taken off, nothing is chosen there.
    let mut options = ws.own_options(a, "Status").unwrap();
    options[1].name = "In progress".into();
    ws.set_own_options(a, "Status", &options, &all).unwrap();
    assert_eq!(text(&ws, b, "Status").as_deref(), Some("In progress"));
    options.remove(1);
    ws.set_own_options(a, "Status", &options, &all).unwrap();
    assert_eq!(text(&ws, b, "Status").as_deref(), Some(""));
    let known = ws.own_properties(Some(a)).unwrap();
    assert_eq!(known.len(), 1);
    assert_eq!((known[0].pages, &known[0].kind), (2, &PropertyKind::Status));
    // A new one gets an ID from its name, the same on another device.
    let mut other = fork(&ws);
    options.push(option("", "Later", 3.0));
    ws.set_own_options(a, "Status", &options, &all).unwrap();
    other.set_own_options(b, "Status", &options, &all).unwrap();
    sync(&mut ws, &mut other);
    assert_eq!(
        names(&ws.own_options(a, "Status").unwrap()),
        ["To do", "Done", "Later"]
    );
}

#[test]
fn devices_adding_apart_keep_both() {
    let mut a = Workspace::create().unwrap();
    let p = page(&mut a, "Plan");
    a.set_property(p, "Who", Some(&typed(PropertyKind::People, None)))
        .unwrap();
    let mut b = fork(&a);
    for (ws, who) in [(&mut a, "ada@b.example"), (&mut b, "sam@b.example")] {
        let v = typed(PropertyKind::People, Some(Value::People(vec![person(who)])));
        ws.set_property(p, "Who", Some(&v)).unwrap();
    }
    sync(&mut a, &mut b);
    let both = text(&a, p, "Who").unwrap();
    assert!(both.contains("ada@") && both.contains("sam@"), "{both}");
    assert_eq!(text(&b, p, "Who").unwrap(), both);
    // An option renamed on one while it's chosen on the other.
    let s = with_status(&mut a, "S");
    sync(&mut a, &mut b);
    let mut options = a.own_options(s, "Status").unwrap();
    options[2].name = "Finished".into();
    a.set_own_options(s, "Status", &options, &all).unwrap();
    let done = typed(PropertyKind::Status, Some(Value::Status("done".into())));
    b.set_property(s, "Status", Some(&done)).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(text(&a, s, "Status").as_deref(), Some("Finished"));
    assert_eq!(text(&b, s, "Status").as_deref(), Some("Finished"));
}

#[test]
fn a_private_pages_options_stay_private() {
    let mut ws = Workspace::create().unwrap();
    let open = with_status(&mut ws, "Open");
    let private = with_status(&mut ws, "Private");
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(private, Some(tree)).unwrap();
    assert_eq!(
        text(&ws, private, "Status").as_deref(),
        Some("Doing"),
        "it went along"
    );
    let mut options = ws.own_options(private, "Status").unwrap();
    assert_eq!(
        names(&options),
        ["To do", "Doing", "Done"],
        "all are offered, each once"
    );
    options.push(option("fire", "Let go of Bob", 3.0));
    ws.set_own_options(private, "Status", &options, &all)
        .unwrap();
    let fire = typed(PropertyKind::Status, Some(Value::Status("fire".into())));
    ws.set_property(private, "Status", Some(&fire)).unwrap();
    // Colours changed from the open page: the private option is offered there, not given away.
    let mut seen = ws.own_options(open, "Status").unwrap();
    assert_eq!(seen.len(), 4);
    seen[0].color = Color::Red;
    ws.set_own_options(open, "Status", &seen, &all).unwrap();
    let member = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    assert_eq!(
        names(&member.own_options(open, "Status").unwrap()),
        ["To do", "Doing", "Done"]
    );
    let bytes = ws.export_snapshot().unwrap();
    assert!(!bytes.windows(3).any(|w| w == b"Bob"));
    // Someone it's shared with sees what's chosen, and not the workspace's other options.
    let mut guest = Workspace::guest(ws.id()).unwrap();
    guest
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(
        text(&guest, private, "Status").as_deref(),
        Some("Let go of Bob")
    );
    // Back among the workspace's pages, its option goes with it.
    ws.move_to_tree(private, None).unwrap();
    assert_eq!(
        text(&ws, private, "Status").as_deref(),
        Some("Let go of Bob")
    );
}

#[test]
fn a_renamed_property_keeps_its_value_and_options() {
    let mut ws = Workspace::create().unwrap();
    let (a, b) = (with_status(&mut ws, "A"), with_status(&mut ws, "B"));
    ws.rename_property(a, "Status", "Stage").unwrap();
    assert_eq!(text(&ws, a, "Stage").as_deref(), Some("Doing"));
    assert_eq!(text(&ws, a, "Status"), None);
    assert_eq!(
        names(&ws.own_options(a, "Stage").unwrap()),
        ["To do", "Doing", "Done"]
    );
    assert_eq!(
        text(&ws, b, "Status").as_deref(),
        Some("Doing"),
        "the other page's stays"
    );
    ws.set_property(a, "Status", Some(&PropertyValue::Number(1.0)))
        .unwrap();
    assert!(
        ws.rename_property(a, "Status", "Stage").is_err(),
        "never over another"
    );
}

#[test]
fn when_and_by_whom_is_filled_in() {
    let mut ws = Workspace::create().unwrap();
    let (p, plain) = (page(&mut ws, "Plan"), page(&mut ws, "Plain"));
    for (name, kind) in [
        ("Made", PropertyKind::CreatedTime),
        ("By", PropertyKind::CreatedBy),
        ("Edited", PropertyKind::EditedTime),
        ("Editor", PropertyKind::EditedBy),
    ] {
        ws.set_property(p, name, Some(&typed(kind, None))).unwrap();
    }
    assert!(
        text(&ws, p, "Made").unwrap().starts_with("20"),
        "from the page's ID"
    );
    // Nobody recorded who: it says nothing rather than guess.
    assert_eq!(text(&ws, p, "By").as_deref(), Some(""));
    let sam = person("sam@b.example");
    ws.note_edit(p, 1_798_150_659_251, Some(&sam)).unwrap();
    assert_eq!(text(&ws, p, "Edited").as_deref(), Some("2026-12-24T22:17"));
    assert_eq!(text(&ws, p, "Editor").as_deref(), Some("sam@b.example"));
    assert_eq!(
        text(&ws, p, "By").as_deref(),
        Some(""),
        "an editor isn't its author"
    );
    ws.note_author(p, Some(&person("ada@b.example"))).unwrap();
    ws.note_author(p, Some(&sam)).unwrap();
    assert_eq!(text(&ws, p, "By").as_deref(), Some("ada@b.example"));
    // A page that doesn't show it isn't written to with every edit.
    let before = ws.version();
    ws.note_edit(plain, 1_798_150_659_251, Some(&sam)).unwrap();
    assert_eq!(ws.version(), before);
}
