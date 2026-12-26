// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sync end to end: real cores with their own encrypted stores, syncing through a real server
//! (or two) and real PostgreSQL over WebSockets, with DPoP-bound tokens.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use drusite_core::api::{Command, Edit, Event, Response};
use drusite_core::database::{Clock, Template};
use drusite_core::sync::net::{self, NetError};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::database::{PropertyDef, PropertyKind};
use drusite_model::{PageId, UserId, WorkspaceId};
use drusite_server::app::AppState;
use drusite_server::auth::session::Method;
use drusite_server::auth::tokens::{self, NewGrant};
use url::Url;

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// An account, made directly in the database.
async fn account(state: &AppState, email: &str) -> UserId {
    let id = UserId::new();
    sqlx::query("INSERT INTO users (id, email) VALUES ($1, $2)")
        .bind(id.as_uuid())
        .bind(email)
        .execute(state.db().pool())
        .await
        .unwrap();
    id
}

/// One device: its own store, its own DPoP key, and a signed-in grant for `user`.
struct Device {
    core: Arc<Mutex<Core>>,
    key: SoftwareKey,
    access: String,
    events: Arc<Mutex<Vec<Event>>>,
    task: Option<tokio::task::JoinHandle<Result<(), NetError>>>,
    _dir: tempfile::TempDir,
}

impl Device {
    async fn new(state: &AppState, user: UserId, scope: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let core = Core::open(
            dir.path(),
            &StoreKey::generate().unwrap(),
            Box::new(move |e| sink.lock().unwrap().push(e)),
        )
        .unwrap();
        let key = SoftwareKey::generate().unwrap();
        let mut tx = state.db().pool().begin().await.unwrap();
        let (_, tokens) = tokens::create_grant(
            state,
            &mut tx,
            &NewGrant {
                user,
                client_id: "drusite-app",
                scope: scope.to_owned(),
                dpop_jkt: Some(&key.jwk().thumbprint()),
                method: Method::Password,
                device_name: "test",
                resource: None,
                access: None,
                client_name: "",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Self {
            core: Arc::new(Mutex::new(core)),
            key,
            access: tokens.access_token,
            events,
            task: None,
            _dir: dir,
        }
    }

    fn handle(&self, command: Command) -> Response {
        self.core.lock().unwrap().handle(command).unwrap()
    }

    fn workspace(&self) -> WorkspaceId {
        self.core.lock().unwrap().workspace_id()
    }

    fn connect(&mut self, server: &Url, join: Option<WorkspaceId>) {
        let core = Arc::clone(&self.core);
        let server = server.clone();
        let key = self.key.clone();
        let access = self.access.clone();
        self.task = Some(tokio::spawn(async move {
            net::run(core, &server, &access, &key, join, now()).await
        }));
    }

    /// Drops the connection, as if the network went away.
    fn disconnect(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    fn create_page(&self, title: &str) -> PageId {
        match self.handle(Command::CreatePage {
            parent: None,
            title: title.to_owned(),
            placed: false,
        }) {
            Response::PageCreated { page } => page.id,
            other => panic!("{other:?}"),
        }
    }

    /// Types `text` at the end of the page's first block.
    fn type_text(&self, page: PageId, text: &str) {
        let Response::Opened { view } = self.handle(Command::OpenPage { page }) else {
            panic!()
        };
        let block = &view.blocks[0];
        let pos = u32::try_from(block.text().encode_utf16().count()).unwrap();
        self.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: block.id,
                pos,
                text: text.to_owned(),
            }],
        });
        self.handle(Command::ClosePage { page });
    }

    fn titles(&self) -> Vec<String> {
        let Response::Pages { pages } = self.handle(Command::ListPages) else {
            panic!()
        };
        let mut titles: Vec<String> = pages.into_iter().map(|p| p.title).collect();
        titles.sort();
        titles
    }

    /// The text of a page, or `None` if the device doesn't have it (yet).
    fn text(&self, page: PageId) -> Option<String> {
        let mut core = self.core.lock().unwrap();
        let Ok(Response::Opened { view }) = core.handle(Command::OpenPage { page }) else {
            return None;
        };
        core.handle(Command::ClosePage { page }).unwrap();
        Some(
            view.blocks
                .iter()
                .map(drusite_model::Block::text)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}

/// Waits until `check` holds, for up to ten seconds.
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

fn password_server() -> Vec<(&'static str, &'static str)> {
    vec![("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_stay_in_sync_and_merge_offline_edits() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "ada@example.com").await;

    // The Mac has notes before it ever syncs.
    let mut mac = Device::new(&server.state, user, "read write").await;
    let notes = mac.create_page("Notes");
    mac.type_text(notes, "written offline on the Mac");
    mac.connect(&server.url, None);

    // The phone is new: it takes the account's workspace instead of its own empty one.
    let mut phone = Device::new(&server.state, user, "read write").await;
    assert!(phone.core.lock().unwrap().is_blank().unwrap());
    let ws = mac.workspace();
    eventually("the Mac's workspace is on the server", || {
        server_has_doc(&server, *ws.as_uuid())
    })
    .await;
    phone.connect(&server.url, Some(ws));
    eventually("the phone has the Mac's page", || {
        phone.text(notes).as_deref() == Some("written offline on the Mac")
    })
    .await;
    assert_eq!(phone.workspace(), ws);
    assert_eq!(phone.titles(), ["Notes"]);
    assert!(
        phone
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Event::PagesChanged { .. })),
        "the phone's UI heard about the new tree"
    );

    // Live, both ways, including a page made on the phone.
    phone.type_text(notes, ", and on the phone");
    eventually("the Mac sees the phone's typing", || {
        mac.text(notes).as_deref() == Some("written offline on the Mac, and on the phone")
    })
    .await;
    let todo = phone.create_page("To do");
    phone.type_text(todo, "milk");
    eventually("the Mac sees the phone's new page", || {
        mac.text(todo).as_deref() == Some("milk")
    })
    .await;
    assert_eq!(mac.titles(), ["Notes", "To do"]);

    // Both go offline and edit the same page; nothing is lost when they come back.
    mac.disconnect();
    phone.disconnect();
    mac.type_text(todo, " eggs");
    phone.type_text(todo, " bread");
    let away = mac.create_page("Written on a plane");
    mac.connect(&server.url, None);
    phone.connect(&server.url, None);
    // Written at the same place of a line, it's two lines, each as its device had it.
    let merged = |t: &str| t == "milk eggs\nmilk bread" || t == "milk bread\nmilk eggs";
    eventually("both have both offline edits", || {
        mac.text(todo).is_some_and(|t| merged(&t)) && phone.text(todo).is_some_and(|t| merged(&t))
    })
    .await;
    assert_eq!(mac.text(todo), phone.text(todo), "they agree on the order");
    eventually("the plane page reached the phone", || {
        phone.text(away).is_some()
    })
    .await;

    // A restarted device asks only for what's new: its store remembers how far it got.
    mac.disconnect();
    let seq_before: i64 = doc_head(&server, *todo.as_uuid()).await;
    phone.type_text(todo, "!");
    for _ in 0..200 {
        if doc_head(&server, *todo.as_uuid()).await > seq_before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    mac.connect(&server.url, None);
    eventually("the Mac catches up after reconnecting", || {
        mac.text(todo)
            .is_some_and(|t| t.contains('!') && t == phone.text(todo).unwrap())
    })
    .await;
    assert!(doc_head(&server, *todo.as_uuid()).await > seq_before);
}

fn server_has_doc(server: &common::Server, doc: uuid::Uuid) -> bool {
    let pool = server.db.admin.pool().clone();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(doc)
                .fetch_one(&pool)
                .await
                .unwrap()
        })
    })
}

async fn doc_head(server: &common::Server, doc: uuid::Uuid) -> i64 {
    sqlx::query_scalar("SELECT head_seq FROM documents WHERE id = $1")
        .bind(doc)
        .fetch_one(server.db.admin.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn other_accounts_and_read_only_tokens_are_refused() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let eve = account(&server.state, "eve@example.com").await;

    let mut mac = Device::new(&server.state, ada, "read write").await;
    let page = mac.create_page("Private");
    mac.type_text(page, "secret plans");
    mac.connect(&server.url, None);
    let ws = mac.workspace();
    eventually("the page is on the server", || {
        server_has_doc(&server, *page.as_uuid())
    })
    .await;

    // Another account can't join it.
    let mut eve_phone = Device::new(&server.state, eve, "read write").await;
    eve_phone.connect(&server.url, Some(ws));
    let result = eve_phone.task.take().unwrap().await.unwrap();
    assert!(matches!(result, Err(NetError::Sync(_))), "{result:?}");
    assert_eq!(eve_phone.text(page), None);

    // A token with only `read` can sync down but its pushes go nowhere.
    let mut reader = Device::new(&server.state, ada, "read").await;
    reader.connect(&server.url, Some(ws));
    eventually("the reader has the page", || {
        reader.text(page).as_deref() == Some("secret plans")
    })
    .await;
    let head = doc_head(&server, *page.as_uuid()).await;
    reader.type_text(page, " (edited by the reader)");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(doc_head(&server, *page.as_uuid()).await, head);
    assert_eq!(mac.text(page).as_deref(), Some("secret plans"));

    // A device that has been signed out can't connect.
    let mut again = Device::new(&server.state, ada, "read write").await;
    sqlx::query("UPDATE oauth_grants SET revoked_at = now()")
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    again.connect(&server.url, None);
    let result = again.task.take().unwrap().await.unwrap();
    assert!(matches!(result, Err(NetError::Unauthorized)), "{result:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_stores_is_sealed_and_compacted() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server.state, user, "read write").await;
    let page = mac.create_page("Diary");
    mac.connect(&server.url, None);
    eventually("the page is on the server", || {
        server_has_doc(&server, *page.as_uuid())
    })
    .await;

    // Past the compaction threshold, one stored push per keystroke: pushes made while one is
    // in flight are batched, so each keystroke waits for the last to be stored.
    let mut expected = String::new();
    let mut head = doc_head(&server, *page.as_uuid()).await;
    let Response::Opened { view } = mac.handle(Command::OpenPage { page }) else {
        panic!()
    };
    let block = view.blocks[0].id;
    for i in 0..(drusite_server::sync::store::COMPACT_AFTER + 20) {
        let c = char::from(b'a' + u8::try_from(i % 26).unwrap());
        mac.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block,
                pos: u32::try_from(expected.len()).unwrap(),
                text: c.to_string(),
            }],
        });
        expected.push(c);
        for _ in 0..200 {
            let now = doc_head(&server, *page.as_uuid()).await;
            if now > head {
                head = now;
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
    mac.handle(Command::ClosePage { page });
    eventually("compacted", || {
        let pool = server.db.admin.pool().clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_scalar::<_, i64>("SELECT snapshot_seq FROM documents WHERE id = $1")
                    .bind(page.as_uuid())
                    .fetch_one(&pool)
                    .await
                    .unwrap()
                    > 0
            })
        })
    })
    .await;

    // Nothing stored reads as the text.
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT data FROM document_updates UNION ALL SELECT data FROM document_snapshots",
    )
    .fetch_all(server.db.admin.pool())
    .await
    .unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert!(
            !row.windows(6).any(|w| w == b"abcdef"),
            "plaintext in the database"
        );
    }

    // A new device gets the snapshot plus what came after, and the whole text.
    let mut phone = Device::new(&server.state, user, "read write").await;
    phone.connect(&server.url, Some(mac.workspace()));
    eventually("the phone has everything", || {
        phone.text(page).as_deref() == Some(expected.as_str())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_on_different_server_nodes_see_each_other() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let (node2, _) = server.second_node().await;
    let user = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server.state, user, "read write").await;
    let page = mac.create_page("Shared");
    mac.connect(&server.url, None);
    eventually("on the server", || server_has_doc(&server, *page.as_uuid())).await;
    let mut phone = Device::new(&server.state, user, "read write").await;
    phone.connect(&node2, Some(mac.workspace()));
    eventually("the phone, on node 2, has the page", || {
        phone.text(page).is_some()
    })
    .await;
    mac.type_text(page, "from node 1");
    eventually("node 2 passes it on", || {
        phone.text(page).as_deref() == Some("from node 1")
    })
    .await;
    phone.type_text(page, " and back");
    eventually("node 1 passes it on", || {
        mac.text(page).as_deref() == Some("from node 1 and back")
    })
    .await;
}

/// What the simulation found, on the real server and Postgres: a device may see a page in the
/// tree before the page's creator has put it on the server, and a push may build on one that
/// failed.
#[tokio::test(flavor = "multi_thread")]
async fn early_subscriptions_wait_and_pushes_with_gaps_are_refused() {
    use drusite_proto::DocKind;
    use drusite_server::sync::store::{self, DocError};

    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server.state, user, "read write").await;
    mac.connect(&server.url, None);
    let ws = *mac.workspace().as_uuid();
    eventually("the workspace is on the server", || {
        server_has_doc(&server, ws)
    })
    .await;

    // The phone subscribes to a page the Mac hasn't created on the server yet: it waits.
    let mut page = drusite_crdt::Page::create().unwrap();
    let id = *page.id().as_uuid();
    let phone = uuid::Uuid::now_v7();
    let waiting = store::open(
        &server.state,
        user,
        store::Writer::SERVER,
        id,
        ws,
        DocKind::Page,
        &[],
        phone,
        None,
    )
    .await
    .unwrap();
    assert!(!waiting.created && waiting.version.is_empty());
    let (entries, _) = store::entries_after(&server.state, user, id, ws, 0, Some(phone))
        .await
        .unwrap();
    assert!(entries.is_empty());

    // Then the Mac creates it, and the waiting phone gets it.
    let made = store::open(
        &server.state,
        user,
        store::Writer::SERVER,
        id,
        ws,
        DocKind::Page,
        &page.export_snapshot().unwrap(),
        uuid::Uuid::now_v7(),
        None,
    )
    .await
    .unwrap();
    assert!(made.created && !made.version.is_empty());
    let (entries, _) = store::entries_after(&server.state, user, id, ws, 0, Some(phone))
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);

    // Two edits; the first never reaches the server. Pushing only the second would leave a hole
    // the log couldn't be compacted past: refused, with what the server has.
    let block = page.order()[0];
    let before = page.version();
    page.insert_text(block, 0, "first").unwrap();
    let middle = page.version();
    page.insert_text(block, 5, " second").unwrap();
    let refused = store::append(
        &server.state,
        user,
        store::Writer::SERVER,
        id,
        ws,
        &page.export_updates(&middle).unwrap(),
        phone,
    )
    .await;
    let Err(DocError::Gap(version)) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(loro::VersionVector::decode(&version).unwrap(), before);
    store::append(
        &server.state,
        user,
        store::Writer::SERVER,
        id,
        ws,
        &page.export_updates(&before).unwrap(),
        phone,
    )
    .await
    .unwrap();
}

/// An editor's update that writes to what's written once, when a document is made, would be refused
/// by every other device, with all that builds on it: the server doesn't store it.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_to_what_made_a_document_is_refused() {
    use drusite_proto::DocKind;
    use drusite_server::sync::store::{self, DocError};

    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server.state, user, "read write").await;
    mac.connect(&server.url, None);
    let ws = *mac.workspace().as_uuid();
    eventually("the workspace is on the server", || {
        server_has_doc(&server, ws)
    })
    .await;
    let mut page = drusite_crdt::Page::create().unwrap();
    let id = *page.id().as_uuid();
    let origin = uuid::Uuid::now_v7();
    let snapshot = page.export_snapshot().unwrap();
    store::open(
        &server.state,
        user,
        store::Writer::SERVER,
        id,
        ws,
        DocKind::Page,
        &snapshot,
        origin,
        None,
    )
    .await
    .unwrap();
    let push = async |doc: uuid::Uuid, update: Vec<u8>| {
        store::append(
            &server.state,
            user,
            store::Writer::SERVER,
            doc,
            ws,
            &update,
            origin,
        )
        .await
    };

    // Another document's own beginning, as updates and as a snapshot.
    let other = drusite_crdt::Page::create().unwrap();
    let from_start = other
        .export_updates(&loro::VersionVector::default())
        .unwrap();
    // And a write straight to this one's.
    let raw = loro::LoroDoc::from_snapshot(&snapshot).unwrap();
    let before = raw.oplog_vv();
    raw.get_map("meta").insert("id", "someone else's").unwrap();
    raw.commit();
    let direct = raw.export(loro::ExportMode::updates(&before)).unwrap();
    for (doc, update) in [
        (id, from_start.clone()),
        (id, other.export_snapshot().unwrap()),
        (id, direct),
        (ws, from_start),
    ] {
        let refused = push(doc, update).await;
        assert!(matches!(refused, Err(DocError::Invalid(_))), "{refused:?}");
    }

    // A private or shared tree, which says which workspace it's of there.
    let mut doc = drusite_crdt::Workspace::create().unwrap();
    let tree = doc.create_tree().unwrap();
    let mut tx = server.state.db().as_system().await.unwrap();
    sqlx::query(
        "INSERT INTO documents (id, workspace_id, kind, created_by) VALUES ($1, $2, 'tree', $3)",
    )
    .bind(tree.as_uuid())
    .bind(ws)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role, added_by)
         VALUES ($1, $2, $3, 'editor', 'editor', $3)",
    )
    .bind(tree.as_uuid())
    .bind(ws)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let first = doc.tree_export_snapshot(tree).unwrap();
    push(*tree.as_uuid(), first.clone()).await.unwrap();
    let raw = loro::LoroDoc::from_snapshot(&first).unwrap();
    let before = raw.oplog_vv();
    raw.get_map("meta")
        .insert("workspace", uuid::Uuid::now_v7().to_string())
        .unwrap();
    raw.commit();
    let direct = raw.export(loro::ExportMode::updates(&before)).unwrap();
    let refused = push(*tree.as_uuid(), direct).await;
    assert!(matches!(refused, Err(DocError::Invalid(_))), "{refused:?}");

    // What merely says "meta" is text like any other, and everything sent again is fine.
    let block = page.order()[0];
    page.insert_text(block, 0, "metadata and metaphors")
        .unwrap();
    push(
        id,
        page.export_updates(&loro::VersionVector::default())
            .unwrap(),
    )
    .await
    .unwrap();
}

/// Changes made to look like someone else's are refused, and the device is told so. (It was told that
/// something went wrong on the server, and sent them again for ever.)
#[tokio::test(flavor = "multi_thread")]
async fn changes_as_someone_else_are_refused_as_such() {
    use common::people::Person;
    use drusite_server::sync::store::DocError;
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let ada = Person::new(&server, "ada@example.com").await;
    let bob = Person::new(&server, "bob@example.com").await;
    let ws = ada.workspace().await;
    bob.join(&server, ws, "editor").await;
    let page = ada.page(ws, "Plans", &[]).await;
    let mut hers = None;
    ada.edit(ws, page, |p| {
        let block = p.order()[0];
        p.insert_text(block, 0, "friday").unwrap();
        hers = Some((p.export_snapshot().unwrap(), p.peer()));
    })
    .await;
    let (snapshot, peer) = hers.unwrap();
    let raw = loro::LoroDoc::from_snapshot(&snapshot).unwrap();
    raw.set_peer_id(peer).unwrap();
    let before = raw.oplog_vv();
    raw.get_map("anything").insert("by", "ada").unwrap();
    raw.commit();
    let forged = raw.export(loro::ExportMode::updates(&before)).unwrap();
    let refused = bob.try_push(*page.as_uuid(), ws, &forged).await;
    assert!(matches!(refused, Err(DocError::Invalid(_))), "{refused:?}");
    // Hers are taken from her, and Bob's own from him.
    ada.try_push(*page.as_uuid(), ws, &forged).await.unwrap();
    bob.edit(ws, page, |p| {
        let block = p.order()[0];
        p.insert_text(block, 0, "on ").unwrap();
    })
    .await;
}

/// History: the server records who wrote each change as it arrives, keeps that past
/// compaction, and tells the account's other devices, so their history names the person and the
/// device.
#[tokio::test(flavor = "multi_thread")]
async fn devices_learn_who_wrote_each_change() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server.state, user, "read write").await;
    let notes = mac.create_page("Notes");
    mac.type_text(notes, "from the Mac");
    mac.connect(&server.url, None);
    let ws = mac.workspace();
    eventually("the Mac's page is on the server", || {
        server_has_doc(&server, *notes.as_uuid())
    })
    .await;

    // The server knows the Mac's writers, as ada's, through the Mac's sign-in.
    let rows: Vec<(String, Option<uuid::Uuid>)> =
        sqlx::query_as("SELECT kind, user_id FROM document_peers WHERE doc_id = $1")
            .bind(notes.as_uuid())
            .fetch_all(server.db.admin.pool())
            .await
            .unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|(k, u)| k == "app" && *u == Some(*user.as_uuid()))
    );

    // The phone joins, and its history names ada and the Mac's device for the Mac's typing.
    let mut phone = Device::new(&server.state, user, "read write").await;
    phone.connect(&server.url, Some(ws));
    eventually("the phone has the page", || phone.text(notes).is_some()).await;
    let history = || match phone.handle(Command::PageHistory {
        page: notes,
        window: 3600,
        before: None,
        limit: None,
        only_named: false,
    }) {
        Response::History { history } => history,
        other => panic!("{other:?}"),
    };
    eventually("the phone knows who wrote it", || {
        history().versions.iter().any(|v| {
            v.author
                .as_ref()
                .is_some_and(|a| a.name == "ada" && a.device.as_deref() == Some("test"))
        })
    })
    .await;

    // This one has no account in its store, as a browser's core. Only once the page says who's
    // signed in does it know that the Mac is theirs too.
    let mine = || {
        let versions = history().versions;
        let mac = versions.iter().filter_map(|v| v.author.as_ref());
        mac.filter(|a| a.name == "ada").all(|a| a.you)
    };
    let email = |email| phone.core.lock().unwrap().set_account_email(email).unwrap();
    assert!(!mine());
    email(Some("bo@example.com"));
    assert!(!mine());
    email(Some("ada@example.com"));
    assert!(mine());
    // And who makes a row.
    let ada_made = || {
        let Response::DatabaseCreated { page, .. } = phone.handle(Command::CreateDatabase {
            parent: None,
            title: "Tasks".into(),
            inline: false,
            template: Template::Empty,
            placed: true,
        }) else {
            panic!()
        };
        phone.handle(Command::PutProperty {
            database: page.id,
            property: PropertyDef {
                id: "by".into(),
                name: "Created by".into(),
                kind: PropertyKind::CreatedBy,
                options: Vec::new(),
                position: 9.0,
                description: None,
            },
            twin_name: None,
        });
        let Response::PageCreated { page: row } = phone.handle(Command::CreateRow {
            database: page.id,
            title: "Row".into(),
            after: None,
            values: Vec::new(),
        }) else {
            panic!()
        };
        let cells = phone.handle(Command::RowCells {
            row: row.id,
            clock: Clock::utc(),
        });
        format!("{cells:?}").contains("ada@example.com")
    };
    assert!(ada_made());
    // Signed out, nobody's.
    email(None);
    assert!(!mine());
    assert!(!ada_made());
}

impl Device {
    /// What the app asks once it starts: the Welcome page, if this is a new store's first
    /// workspace. Answers the pages' titles.
    fn welcome(&self) -> Vec<String> {
        let Response::Pages { pages } = self.handle(Command::Welcome) else {
            panic!()
        };
        pages.into_iter().map(|p| p.title).collect()
    }

    fn page_ids(&self) -> Vec<PageId> {
        let Response::Pages { pages } = self.handle(Command::ListPages) else {
            panic!()
        };
        pages.into_iter().map(|p| p.id).collect()
    }

    /// Which workspace the device would sync, given the account's (as the app's supervisor
    /// works it out on signing in).
    fn join_for(&self, account: &[(WorkspaceId, bool)]) -> drusite_core::sync::Join {
        self.core
            .lock()
            .unwrap()
            .workspace_to_join(account)
            .unwrap()
    }
}

const WELCOME: &str = drusite_core::welcome::TITLE;

#[tokio::test(flavor = "multi_thread")]
async fn a_new_account_has_one_welcome_page_whichever_devices_sign_in() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "new@example.test").await;

    // A new install opens on the Welcome page, and signs in to a new account: its workspace
    // becomes the account's first.
    let mut mac = Device::new(&server.state, user, "read write").await;
    assert_eq!(mac.welcome(), [WELCOME]);
    let welcome = mac.page_ids()[0];
    let ws = mac.workspace();
    assert_eq!(mac.join_for(&[]), drusite_core::sync::Join::Own);
    mac.connect(&server.url, None);
    eventually("the Welcome page on the server", || {
        server_has_doc(&server, *welcome.as_uuid())
    })
    .await;

    // The phone is a new install too, so it made a Welcome page of its own before it signed in.
    // Untouched, that isn't notes of its own: it takes the account's workspace instead, and
    // has the Mac's Welcome page, the only one.
    let mut phone = Device::new(&server.state, user, "read write").await;
    assert_eq!(phone.welcome(), [WELCOME]);
    assert_ne!(phone.page_ids(), [welcome]);
    assert!(phone.core.lock().unwrap().is_blank().unwrap());
    assert_eq!(
        phone.join_for(&[(ws, true)]),
        drusite_core::sync::Join::Take(ws)
    );
    phone.connect(&server.url, Some(ws));
    // The tree comes with the workspace; the page itself arrives after it.
    eventually("the phone has the Mac's Welcome page", || {
        phone.workspace() == ws
            && phone.page_ids() == [welcome]
            && phone
                .text(welcome)
                .is_some_and(|t| t.contains("Quick start"))
    })
    .await;
    // Asked again, as when the app starts again, neither makes another.
    assert_eq!(phone.welcome(), [WELCOME]);
    assert_eq!(mac.welcome(), [WELCOME]);

    // It's an ordinary page: the phone edits it, the Mac sees it.
    phone.type_text(welcome, " Read it on the phone.");
    eventually("the Mac sees the phone's edit", || {
        mac.text(welcome)
            .is_some_and(|t| t.contains("Read it on the phone."))
    })
    .await;

    // Deleted for good on the Mac, it's gone everywhere, and nothing brings it back: not the
    // app starting again, not a third device signing in.
    mac.handle(Command::DeletePage { page: welcome });
    mac.handle(Command::EmptyTrash);
    eventually("the phone has no pages", || phone.page_ids().is_empty()).await;
    assert!(mac.welcome().is_empty());
    assert!(phone.welcome().is_empty());
    let mut laptop = Device::new(&server.state, user, "read write").await;
    assert_eq!(laptop.welcome(), [WELCOME]);
    laptop.connect(&server.url, Some(ws));
    eventually("the laptop has the account's empty workspace", || {
        laptop.workspace() == ws
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(laptop.page_ids().is_empty());
    assert!(laptop.welcome().is_empty());

    // A second workspace starts empty.
    mac.handle(Command::CreateWorkspace {
        name: "Work".into(),
        icon: String::new(),
        encrypted: false,
    });
    assert_ne!(mac.workspace(), ws);
    assert!(mac.welcome().is_empty());
    assert!(mac.page_ids().is_empty());

    mac.disconnect();
    phone.disconnect();
    laptop.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_from_before_the_welcome_page_gets_none() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "old@example.test").await;

    // The account's notes, from an app that never asked for a Welcome page.
    let mut old = Device::new(&server.state, user, "read write").await;
    let notes = old.create_page("Notes");
    old.type_text(notes, "from before");
    let ws = old.workspace();
    old.connect(&server.url, None);
    eventually("the notes on the server", || {
        server_has_doc(&server, *notes.as_uuid())
    })
    .await;

    // The upgraded app on a new device made a Welcome page before signing in, and gives it up
    // with its own empty workspace: the account's notes are all it has.
    let mut new = Device::new(&server.state, user, "read write").await;
    assert_eq!(new.welcome(), [WELCOME]);
    assert_eq!(
        new.join_for(&[(ws, true)]),
        drusite_core::sync::Join::Take(ws)
    );
    new.connect(&server.url, Some(ws));
    eventually("the new device has the account's notes", || {
        new.workspace() == ws && new.titles() == ["Notes"]
    })
    .await;
    assert_eq!(new.welcome(), ["Notes"]);
    assert_eq!(old.titles(), ["Notes"]);

    // Nor does the device that wrote them, when it asks: its workspace has notes. (A store from
    // before the Welcome page has no note that it's due one at all: drusite-core's
    // `welcome::tests::an_existing_store_gets_none`.)
    assert_eq!(old.welcome(), ["Notes"]);

    old.disconnect();
    new.disconnect();
}

impl Device {
    /// A journal day as the app opens it: its entry, or `None` while it has none (nothing is
    /// stored for a day only looked at).
    fn peek_day(&self, date: &str) -> Option<PageId> {
        match self.handle(Command::PeekJournalDay {
            date: date.parse().unwrap(),
        }) {
            Response::JournalPeek { page, draft } => {
                assert_eq!(page.is_none(), draft.is_some());
                page.map(|p| p.id)
            }
            other => panic!("{other:?}"),
        }
    }

    /// The first change to a day: its entry, made if it has none. `true` if made here.
    fn write_day(&self, date: &str) -> (PageId, bool) {
        match self.handle(Command::OpenJournalDay {
            date: date.parse().unwrap(),
        }) {
            Response::JournalDay { page, created } => (page.id, created),
            other => panic!("{other:?}"),
        }
    }

    /// The journal entries for `date`.
    fn entries(&self, date: &str) -> Vec<PageId> {
        let Response::Pages { pages } = self.handle(Command::ListPages) else {
            panic!()
        };
        let day = drusite_model::PropertyValue::Date(date.parse().unwrap());
        pages
            .into_iter()
            .filter(|p| p.kind == drusite_model::PageKind::Journal)
            .filter(|p| {
                p.properties
                    .iter()
                    .any(|x| x.name == "Date" && x.value == day)
            })
            .map(|p| p.id)
            .collect()
    }
}

/// Two devices open the same day, which has no entry; both write in it. The first change makes
/// the entry, and the other device's first change finds it: one entry, with both devices'
/// writing in it.
#[tokio::test(flavor = "multi_thread")]
async fn two_devices_writing_a_new_day_make_one_entry() {
    let Some(server) = common::serve(&password_server()).await else {
        return;
    };
    let user = account(&server.state, "day@example.test").await;
    let mut mac = Device::new(&server.state, user, "read write").await;
    let notes = mac.create_page("Notes");
    let ws = mac.workspace();
    mac.connect(&server.url, None);
    eventually("the Mac's workspace is on the server", || {
        server_has_doc(&server, *ws.as_uuid())
    })
    .await;
    let mut phone = Device::new(&server.state, user, "read write").await;
    phone.connect(&server.url, Some(ws));
    eventually("the phone has the Mac's notes", || {
        phone.workspace() == ws && phone.text(notes).is_some()
    })
    .await;

    // Both open the day: neither stores anything.
    let date = "2026-11-30";
    assert_eq!(mac.peek_day(date), None);
    assert_eq!(phone.peek_day(date), None);
    assert!(mac.entries(date).is_empty() && phone.entries(date).is_empty());

    // The Mac's first keystroke makes the entry.
    let (entry, created) = mac.write_day(date);
    assert!(created);
    mac.type_text(entry, "Rain all morning.");
    // The entry and the writing in it go out as separate pushes, and on a busy machine the
    // phone can have the (empty) entry first. Wait for the writing too: typed into the empty
    // entry, the phone's words would be beside the Mac's at the same place, and which comes
    // first is down to the two devices' peer ids.
    eventually("the phone has the entry and the Mac's writing", || {
        phone.peek_day(date) == Some(entry)
            && phone.text(entry).as_deref() == Some("Rain all morning.")
    })
    .await;

    // The phone's first keystroke, in the day it had open, lands in that same entry.
    let (found, created) = phone.write_day(date);
    assert!(!created);
    assert_eq!(found, entry);
    phone.type_text(entry, " Sun after lunch.");
    let both = |t: Option<String>| t.as_deref() == Some("Rain all morning. Sun after lunch.");
    eventually("both have both devices' writing", || {
        both(mac.text(entry)) && both(phone.text(entry))
    })
    .await;
    assert_eq!(mac.entries(date), [entry]);
    assert_eq!(phone.entries(date), [entry]);

    mac.disconnect();
    phone.disconnect();
}
