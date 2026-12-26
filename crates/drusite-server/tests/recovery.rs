// SPDX-License-Identifier: AGPL-3.0-or-later

//! What devices do when their server loses its data (DRU-30): wiped, set up again somewhere else,
//! or restored from an older backup. The devices are the backup then, so everything on any of them
//! has to reach the new server, and nothing on them may be deleted because it doesn't know it.
//!
//! Each device runs the apps' own supervisor over real connections; `Front` is an address whose
//! server can be swapped, as a rebuilt one takes the old one's name.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
#[path = "common/devices.rs"]
mod devices;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use devices::{ADA, BOB, Device, Front, add_member, count, eventually, password_server, start};
use drusite_core::api::{Command, Response, SyncPhase};
use drusite_model::WorkspaceId;
use url::Url;

/// A second server on a copy of `s`'s database as it is now: a backup.
async fn backup(s: &common::Server) -> String {
    let db: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    let copy = format!("{db}_bak");
    let url = std::env::var("DRUSITE_TEST_DATABASE_URL").unwrap();
    let root = sqlx::PgPool::connect(&url).await.unwrap();
    for q in [
        format!("ALTER DATABASE {db} ALLOW_CONNECTIONS false"),
        format!("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname='{db}'"),
        format!("CREATE DATABASE {copy} TEMPLATE {db} OWNER drusite_test"),
        format!("ALTER DATABASE {db} ALLOW_CONNECTIONS true"),
    ] {
        for _ in 0..20 {
            if sqlx::query(sqlx::AssertSqlSafe(q.clone()))
                .execute(&root)
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    // The server listens for changes again: what's announced before that reaches nobody.
    let listening = "SELECT count(*) FROM pg_stat_activity WHERE query LIKE 'LISTEN %'
                     AND datname = current_database()";
    eventually!(count(s, listening).await > 0, "the server isn't listening");
    s.db.app_url.replace(&db, &copy)
}
async fn restore(f: &Front, s: &common::Server, url: &str) -> drusite_server::app::AppState {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let keys = s._keys.path().join("master-keys");
    let mut o = password_server();
    o.push(("DRUSITE__PUBLIC_URL", f.url.as_str()));
    o.push(("DRUSITE__KEYS__PATH", keys.to_str().unwrap()));
    let (config, dir) = common::config(url, &o);
    std::mem::forget(dir);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(url)
        .await
        .unwrap();
    let (state, _) = common::state(config, drusite_server::db::Db::from_pool(pool));
    let app = drusite_server::app::router(state.clone());
    drusite_server::sync::Hub::spawn_workers(&state);
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    f.point(Some(
        &Url::parse(&format!("http://localhost:{port}/")).unwrap(),
    ));
    state
}

async fn e2ee_setup(d: &Device) {
    let keys = d
        .api("GET", "api/v1/account/keys?since=0", None)
        .await
        .unwrap();
    let Response::E2eeSetUp { body, .. } = d.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().into(),
        device: keys["thisDevice"].as_str().unwrap().into(),
        reset_from: None,
    }) else {
        panic!()
    };
    d.api(
        "POST",
        "api/v1/account/keys",
        Some(serde_json::from_str(&body).unwrap()),
    )
    .await
    .unwrap();
    let keys = d
        .api("GET", "api/v1/account/keys?since=0", None)
        .await
        .unwrap()
        .to_string();
    d.handle(Command::E2eeSync { keys });
}
async fn readable(s: &common::Server, title: &str) -> bool {
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM workspaces")
        .fetch_all(s.db.admin.pool())
        .await
        .unwrap();
    for ws in ids {
        let mut tx = s.state.db().as_system().await.unwrap();
        if let Ok(Some(o)) = drusite_server::sync::store::load(&s.state, &mut tx, ws).await
            && let Ok(w) = drusite_crdt::Workspace::load_all(&o.parts())
            && w.pages().unwrap().iter().any(|p| p.title == title)
        {
            return true;
        }
    }
    false
}

/// Every kind of thing a device keeps goes up to a new server at another address, from a device
/// that was signed out of the old one, and a new device gets it all.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_server_gets_everything_from_one_device() {
    let old = Front::new().await;
    let Some(_s1) = old.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    let a = mac.page(None, "Alpha", "alpha text");
    let b = mac.page(Some(a), "Beta child", "beta text");
    mac.page(Some(b), "Gamma grandchild", "gamma text");
    let blob = mac.attach(a, &vec![7; 300_000]);
    let t = mac.page(None, "Trashed", "trash text");
    mac.handle(Command::DeletePage { page: t });
    mac.handle(Command::CreateDatabase {
        parent: None,
        title: "Tasks".into(),
        inline: false,
        template: drusite_core::database::Template::Tasks,
        placed: false,
    });
    mac.handle(Command::OpenJournalDay {
        date: "2026-12-20".parse().unwrap(),
    });
    mac.handle(Command::CreateCanvas {
        parent: None,
        title: "Board".into(),
        placed: false,
    });
    mac.sign_in(&old.url, ADA, true).await;
    mac.synced().await;

    old.point(None);
    mac.supervisor.sign_out().await.unwrap();
    mac.type_text(a, " and signed out");
    mac.page(None, "Made signed out", "x");
    assert!(mac.unsent() > 0);
    let before = mac.all();

    let new = Front::new().await;
    let Some(_s2) = new.fresh(&[]).await else {
        return;
    };
    mac.sign_in(&new.url, "other@example.org", true).await;
    mac.synced().await;
    assert_eq!(mac.all(), before);

    let phone = Device::new();
    phone.sign_in(&new.url, "other@example.org", false).await;
    phone.same_as(&mac).await;
    assert_eq!(phone.file(&blob).await.len(), 300_000);
    assert_eq!(phone.handle(Command::Trash), mac.handle(Command::Trash));
    let versions = |d: &Device| {
        let Response::History { history } = d.handle(Command::PageHistory {
            page: a,
            window: 0,
            before: None,
            limit: None,
            only_named: false,
        }) else {
            panic!()
        };
        history.versions.len()
    };
    assert_eq!(versions(&phone), versions(&mac));
}

/// Two devices, each with something the other never saw, meet again on a new server, whichever
/// signs in first and whether or not it has the old one's address; and go on in step.
async fn two_devices(same_address: bool, phone_first: bool) {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mut mac = Device::new();
    let a = mac.page(None, "Shared", "base");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    phone.synced().await;

    // The Mac is off. The phone goes on, with the server and then without.
    mac.supervisor.stop();
    phone.type_text(a, " phone");
    phone.page(None, "Phone page", "from the phone");
    phone.synced().await;
    f.point(None);
    phone.page(None, "Phone page, never synced", "too");

    let other = Front::new().await;
    let at = if same_address { &f } else { &other };
    let Some(_s2) = at.fresh(&[]).await else {
        return;
    };
    mac.restart();
    mac.page(None, "Mac page, never synced", "from the Mac");
    for d in [&mac, &phone] {
        if same_address {
            // It says why; an app just started is signed out, without a word, until it has tried.
            eventually!(
                d.status
                    .borrow()
                    .message
                    .as_deref()
                    .is_some_and(|m| m.contains("no longer accepts this device's sign-in")),
                "{:?}",
                *d.status.borrow()
            );
        } else {
            d.supervisor.sign_out().await.unwrap();
        }
    }
    let (first, second) = if phone_first {
        (&phone, &mac)
    } else {
        (&mac, &phone)
    };
    first.sign_in(&at.url, ADA, true).await;
    first.synced().await;
    second.sign_in(&at.url, ADA, false).await;
    second.synced().await;
    let want = [
        "Mac page, never synced",
        "Phone page",
        "Phone page, never synced",
        "Shared",
    ];
    eventually!(
        mac.all().keys().eq(want) && mac.all() == phone.all(),
        "{:?} and {:?}",
        mac.all(),
        phone.all()
    );
    assert_eq!(mac.text(a).unwrap(), "base phone");

    mac.type_text(a, " again");
    phone.same_as(&mac).await;
    phone.type_text(a, " and back");
    mac.same_as(&phone).await;
    let third = Device::new();
    third.sign_in(&at.url, ADA, false).await;
    third.same_as(&mac).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_the_same_address_older_first() {
    two_devices(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_the_same_address_newer_first() {
    two_devices(true, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_a_new_address_older_first() {
    two_devices(false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_a_new_address_newer_first() {
    two_devices(false, true).await;
}

/// Signed in with an account that isn't in the workspace, which someone else brought back first (or
/// which was never lost): the device keeps its copy, says so, and goes on when it's let in.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_that_isnt_in_the_workspace_costs_no_notes() {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    mac.page(None, "Alpha", "a");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    f.point(None);
    phone.page(None, "Never synced", "precious");
    let Some(s2) = f.fresh(&[]).await else {
        return;
    };
    for d in [&mac, &phone] {
        d.until(SyncPhase::SignedOut).await;
    }
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let before = phone.all();
    phone.sign_in(&f.url, BOB, true).await;
    let status = phone.until(SyncPhase::Failed).await;
    assert_eq!(
        status.message.as_deref(),
        Some(drusite_core::sync::NOT_YOURS)
    );
    assert_eq!(phone.all(), before);

    add_member(&s2, mac.ws(), BOB, "editor").await;
    phone.supervisor.kick();
    phone.synced().await;
    mac.same_as(&phone).await;
    assert!(mac.all().contains_key("Never synced"));
}

/// Someone taken out of a workspace, or whose workspace was deleted, still loses their copy: that
/// the server knows about.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_removed_still_loses_their_copy() {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    let ada = Device::new();
    ada.page(None, "Team page", "t");
    ada.sign_in(&f.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let own = bob.ws();
    let open = async |ws: WorkspaceId| {
        eventually!(
            bob.workspaces().iter().any(|w| w.id == ws),
            "{:?}",
            bob.workspaces()
        );
        bob.handle(Command::SwitchWorkspace { workspace: ws });
        eventually!(
            bob.ws() == ws && bob.all().contains_key("Team page"),
            "{:?}",
            bob.all()
        );
        bob.synced().await;
    };
    let gone = async |ws: WorkspaceId| {
        bob.supervisor.kick();
        eventually!(
            bob.workspaces().iter().all(|w| w.id != ws),
            "{:?}",
            bob.workspaces()
        );
    };

    // Removed.
    let ws = ada.ws();
    add_member(&s, ws, BOB, "editor").await;
    bob.supervisor.kick();
    open(ws).await;
    let bobs: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(BOB)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    ada.api("DELETE", &format!("ws/members/{bobs}"), None)
        .await
        .unwrap();
    gone(ws).await;
    assert_ne!(bob.ws(), ws);

    // Deleted for good while Bob was away: not lost, so his device doesn't bring it back.
    add_member(&s, ws, BOB, "editor").await;
    bob.supervisor.kick();
    open(ws).await;
    f.point(None);
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(ws.as_uuid())
        .execute(s.db.admin.pool())
        .await
        .unwrap();
    f.point(Some(&s.url));
    gone(ws).await;
    assert!(bob.workspaces().iter().any(|w| w.id == own));
    assert_eq!(
        count(&s, "SELECT count(*) FROM workspaces").await,
        1,
        "only Bob's own is left"
    );
}

/// Whoever signs in first brings a workspace back as its owner. Its old owner, second, isn't in it
/// and keeps their copy.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_to_come_back_owns_the_workspace() {
    let f = Front::new().await;
    let Some(s1) = f.fresh(&[]).await else {
        return;
    };
    let ada = Device::new();
    ada.page(None, "Team page", "t");
    ada.sign_in(&f.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let ws = ada.ws();
    add_member(&s1, ws, BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == ws),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace { workspace: ws });
    eventually!(bob.all() == ada.all(), "{:?}", bob.all());
    f.point(None);
    ada.page(None, "Ada offline", "never synced");
    let Some(s2) = f.fresh(&[]).await else {
        return;
    };
    for d in [&ada, &bob] {
        d.until(SyncPhase::SignedOut).await;
    }
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let members: Vec<(String, String)> = sqlx::query_as(
        "SELECT u.email, m.role FROM workspace_members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1",
    )
    .bind(ws.as_uuid())
    .fetch_all(s2.db.admin.pool())
    .await
    .unwrap();
    assert_eq!(members, [(BOB.to_owned(), "owner".to_owned())]);

    let before = ada.all();
    ada.sign_in(&f.url, ADA, true).await;
    ada.until(SyncPhase::Failed).await;
    assert_eq!(ada.all(), before);
}

/// Every workspace on the device goes up, not only the open one, each with its own files, and is
/// in the account's list without another connection.
#[tokio::test(flavor = "multi_thread")]
async fn every_workspace_goes_up_with_its_own_files() {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    let mut files = Vec::new();
    let mut add = |ws: WorkspaceId, n: u8| {
        let page = mac.page(None, &format!("Page {n}"), "text");
        files.push((
            ws.to_string(),
            mac.attach(page, &vec![n; 1000 + usize::from(n)]),
        ));
    };
    let personal = mac.ws();
    add(personal, 1);
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    add(mac.new_workspace("Work", false), 2);
    add(mac.new_workspace("Family", false), 3);
    mac.synced().await;
    mac.handle(Command::SwitchWorkspace {
        workspace: personal,
    });
    f.point(None);
    mac.supervisor.sign_out().await.unwrap();

    let g = Front::new().await;
    let Some(s2) = g.fresh(&[]).await else {
        return;
    };
    mac.sign_in(&g.url, ADA, true).await;
    mac.synced().await;
    assert_eq!(mac.ws(), personal);
    let mut there: Vec<(String, i64)> =
        sqlx::query_as("SELECT workspace_id::text, size FROM attachments")
            .fetch_all(s2.db.admin.pool())
            .await
            .unwrap();
    there.sort();
    let mut want: Vec<(String, i64)> = files
        .iter()
        .zip([1001, 1002, 1003])
        .map(|((ws, _), size)| (ws.clone(), size))
        .collect();
    want.sort();
    assert_eq!(there, want);
    let mine = mac.workspaces();
    assert_eq!(mine.len(), 3, "{mine:?}");
    assert!(
        mine.iter().all(|w| w.role.as_deref() == Some("owner")),
        "{mine:?}"
    );

    let phone = Device::new();
    phone.sign_in(&g.url, ADA, false).await;
    phone.synced().await;
    for (ws, blob) in &files {
        phone.handle(Command::SwitchWorkspace {
            workspace: ws.parse().unwrap(),
        });
        phone.file(blob).await;
    }
}

/// An end-to-end encrypted workspace never goes up readable. It waits, and says why, until the
/// account has keys on the new server, then goes up sealed.
async fn encrypted(same_address: bool, new_workspaces: &str) {
    let f = Front::new().await;
    let Some(s1) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    mac.sign_in(&f.url, ADA, true).await;
    mac.until(SyncPhase::Online).await;
    e2ee_setup(&mac).await;
    // A server that only has encrypted workspaces doesn't take one that isn't.
    let plain = new_workspaces != "encrypted";
    if plain {
        mac.page(None, "Not a secret", "plain");
        mac.synced().await;
    }
    let ws = mac.new_workspace("Secrets", true);
    let page = mac.page(None, "Rhubarb plans", "marmalade");
    mac.synced().await;
    let sealed = "SELECT count(*) FROM documents WHERE encrypted";
    assert_eq!(count(&s1, sealed).await, 2);

    f.point(None);
    let g = Front::new().await;
    let at = if same_address { &f } else { &g };
    let more = [("DRUSITE__E2EE__NEW_WORKSPACES", new_workspaces)];
    let Some(s2) = at.fresh(&more).await else {
        return;
    };
    if same_address {
        mac.until(SyncPhase::SignedOut).await;
    } else {
        mac.supervisor.sign_out().await.unwrap();
    }
    mac.sign_in(&at.url, ADA, true).await;
    eventually!(
        mac.status.borrow().message.as_deref() == Some(drusite_core::sync::NO_KEYS),
        "{:?}",
        *mac.status.borrow()
    );
    // The other one doesn't wait for it.
    if plain {
        eventually!(
            readable(&s2, "Not a secret").await,
            "the other workspace didn't go up"
        );
    }
    let there = count(&s2, "SELECT count(*) FROM workspaces").await;
    assert_eq!(there, i64::from(plain));
    assert!(!readable(&s2, "Rhubarb plans").await);
    assert_eq!(mac.text(page).unwrap(), "marmalade");
    assert!(mac.workspaces().iter().any(|w| w.id == ws && w.encrypted));

    e2ee_setup(&mac).await;
    mac.synced().await;
    assert_eq!(mac.status.borrow().message, None);
    assert_eq!(count(&s2, sealed).await, 2);
    assert!(!readable(&s2, "Rhubarb plans").await);
    assert_eq!(mac.text(page).unwrap(), "marmalade");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_waits_for_keys_at_a_new_address() {
    encrypted(false, "ask").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_waits_for_keys_at_the_same_address() {
    encrypted(true, "ask").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_waits_for_keys_on_an_encrypted_only_server() {
    encrypted(false, "encrypted").await;
}

/// Private pages come back private, their Markdown files stay, and nothing is lost over later
/// connections and restarts.
async fn private_pages(same_address: bool) {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mut mac = Device::new();
    let diary = mac.page(None, "Diary", "private text");
    mac.page(Some(diary), "Diary child", "child text");
    mac.page(None, "Public page", "pub");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    mac.make_private(diary).await;
    let folder = tempfile::tempdir().unwrap();
    mac.core
        .lock()
        .unwrap()
        .set_bridge_folder(Some(folder.path()))
        .unwrap();
    let before = mac.all();
    assert_eq!(before.len(), 3);

    f.point(None);
    let g = Front::new().await;
    let at = if same_address { &f } else { &g };
    let Some(s2) = at.fresh(&[]).await else {
        return;
    };
    if same_address {
        mac.until(SyncPhase::SignedOut).await;
    } else {
        mac.supervisor.sign_out().await.unwrap();
    }
    mac.sign_in(&at.url, ADA, true).await;
    mac.synced().await;
    for _ in 0..2 {
        mac.restart();
        mac.synced().await;
        assert_eq!(mac.all(), before);
    }
    assert_eq!(
        count(&s2, "SELECT count(*) FROM documents WHERE kind = 'tree'").await,
        1
    );
    let round = mac.core.lock().unwrap().bridge_sync().unwrap();
    assert_eq!(round.trashed, 0);
    assert!(folder.path().join("Diary/Diary child.md").is_file());

    let phone = Device::new();
    phone.sign_in(&at.url, ADA, false).await;
    phone.same_as(&mac).await;
    // Still nobody else's.
    let bob = Device::new();
    bob.sign_in(&at.url, BOB, true).await;
    bob.synced().await;
    add_member(&s2, mac.ws(), BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == mac.ws()),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace {
        workspace: mac.ws(),
    });
    eventually!(bob.all().contains_key("Public page"), "{:?}", bob.all());
    bob.synced().await;
    assert_eq!(bob.all().len(), 1, "{:?}", bob.all());
}

#[tokio::test(flavor = "multi_thread")]
async fn private_pages_come_back_at_a_new_address() {
    private_pages(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn private_pages_come_back_at_the_same_address() {
    private_pages(true).await;
}

/// The server is restored from a backup: what was made, changed or made private since is still on
/// a device, and goes up again.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_backup_gets_what_came_after_it() {
    let f = Front::new().await;
    let Some(s1) = f.fresh(&[]).await else {
        return;
    };
    let mut mac = Device::new();
    let a = mac.page(None, "Alpha", "a");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let copy = backup(&s1).await;
    mac.until(SyncPhase::Online).await;
    mac.type_text(a, " after");
    let made = mac.page(None, "Made after", "new");
    let blob = mac.attach(made, &[5; 5000]);
    let private = mac.page(None, "Private after", "p");
    mac.synced().await;
    mac.make_private(private).await;
    let before = mac.all();

    let restored = restore(&f, &s1, &copy).await;
    mac.supervisor.kick();
    // Its sign-in was refreshed since the backup, so the restored server may not know it.
    eventually!(
        {
            if mac.phase() != SyncPhase::Online {
                mac.supervisor.kick();
            }
            matches!(mac.phase(), SyncPhase::Online | SyncPhase::SignedOut)
        },
        "{:?}",
        *mac.status.borrow()
    );
    if mac.phase() == SyncPhase::SignedOut {
        mac.sign_in(&f.url, ADA, false).await;
    }
    eventually!(
        {
            let mut tx = restored.db().as_system().await.unwrap();
            let files: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            files == 1
        },
        "the file didn't go up again"
    );
    mac.synced().await;
    assert_eq!(mac.all(), before);

    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    assert_eq!(phone.file(&blob).await.len(), 5000);
    mac.restart();
    mac.type_text(a, " again");
    mac.synced().await;
    phone.same_as(&mac).await;
    assert_eq!(mac.text(a).unwrap(), "a after again");
}

/// A connection that keeps breaking, and an app that quits, in the middle of sending everything
/// to a new server: it all gets there.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_cut_off_again_and_again_finishes() {
    let f = Front::new().await;
    let mut mac = Device::new();
    for i in 0..150 {
        mac.page(None, &format!("Page {i:03}"), &"lorem ipsum ".repeat(40));
    }
    let big = mac.page(None, "Big file", "");
    let blob = mac.attach(big, &vec![9; 4_000_000]);
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    mac.sign_in(&f.url, ADA, true).await;
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        f.point(None);
        tokio::time::sleep(Duration::from_millis(100)).await;
        f.point(Some(&s.url));
        mac.supervisor.kick();
    }
    mac.restart();
    mac.synced().await;
    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    assert_eq!(phone.file(&blob).await.len(), 4_000_000);
}

/// Ends the connection `s` listens for changes on, and keeps it from listening again while `f` runs:
/// PostgreSQL restarted, as this server sees it. What's announced meanwhile is lost to it.
async fn while_not_listening(s: &common::Server, listener: i32, f: impl Future<Output = ()>) {
    let pool = s.state.db().pool();
    let mut held = Vec::new();
    while let Some(c) = pool.try_acquire() {
        held.push(c);
    }
    // First in line for the place the listener leaves.
    let last = tokio::spawn({
        let pool = pool.clone();
        async move { pool.acquire().await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    sqlx::query("SELECT pg_terminate_backend($1)")
        .bind(listener)
        .execute(s.db.admin.pool())
        .await
        .unwrap();
    held.push(last.await.unwrap());
    f.await;
    drop(held);
}

/// The database connections servers listen on.
async fn listeners(s: &common::Server) -> Vec<i32> {
    sqlx::query_scalar(
        "SELECT pid FROM pg_stat_activity WHERE query LIKE 'LISTEN %' AND datname = current_database()",
    )
    .fetch_all(s.db.admin.pool())
    .await
    .unwrap()
}

/// What changed while a server couldn't hear of it (PostgreSQL restarted) reaches its devices once it
/// listens again, without connecting again by hand: new writing, and a page made private. Those whose
/// access didn't change stay connected.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_missed_while_the_database_was_away() {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    eventually!(listeners(&s).await.len() == 1, "the server isn't listening");
    let first = listeners(&s).await[0];
    // Another node of the same deployment, with its own connections to the database: Ada's.
    let g = Front::new().await;
    restore(&g, &s, &s.db.app_url).await;
    eventually!(
        listeners(&s).await.len() == 2,
        "the other node isn't listening"
    );
    let adas = *listeners(&s).await.iter().find(|p| **p != first).unwrap();

    let ada = Device::new();
    let plan = ada.page(None, "Plan", "one");
    ada.page(None, "Team page", "t");
    ada.sign_in(&g.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    add_member(&s, ada.ws(), BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == ada.ws()),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace {
        workspace: ada.ws(),
    });
    bob.synced().await;
    bob.same_as(&ada).await;
    let phases = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn({
        let (mut status, phases) = (bob.status.clone(), Arc::clone(&phases));
        async move {
            while status.changed().await.is_ok() {
                phases.lock().unwrap().push(status.borrow().phase);
            }
        }
    });

    // New writing: Bob's device gets it, on the connection it has.
    while_not_listening(&s, first, async {
        ada.type_text(plan, " two");
        ada.synced().await;
    })
    .await;
    bob.same_as(&ada).await;
    assert!(
        phases
            .lock()
            .unwrap()
            .iter()
            .all(|p| *p == SyncPhase::Online),
        "connected again for nothing: {phases:?}"
    );

    // A page made private.
    eventually!(
        listeners(&s).await.len() == 2,
        "the server isn't listening again"
    );
    let first = *listeners(&s).await.iter().find(|p| **p != adas).unwrap();
    while_not_listening(&s, first, async {
        ada.make_private(plan).await;
        assert!(bob.all().contains_key("Plan"));
    })
    .await;
    eventually!(!bob.holds(plan), "Bob's device kept the page");
    bob.synced().await;
    assert_eq!(bob.all().len(), 1, "{:?}", bob.all());

    // Bob taken out: no document says so, only the notice that's lost.
    eventually!(
        listeners(&s).await.len() == 2,
        "the server isn't listening again"
    );
    let first = *listeners(&s).await.iter().find(|p| **p != adas).unwrap();
    let bobs: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(BOB)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    while_not_listening(&s, first, async {
        ada.api("DELETE", &format!("ws/members/{bobs}"), None)
            .await
            .unwrap();
        assert!(bob.workspaces().iter().any(|w| w.id == ada.ws()));
    })
    .await;
    eventually!(
        bob.workspaces().iter().all(|w| w.id != ada.ws()),
        "{:?}",
        bob.workspaces()
    );
}

/// A device that was away while a page it had was made private keeps nothing of it once it's back.
/// `another_open`: Bob wrote in it before that, and has his own workspace open when he's back.
async fn made_private_while_away(another_open: bool) {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    let ada = Device::new();
    let plan = ada.page(None, "Plan", "one");
    ada.page(None, "Team page", "t");
    ada.sign_in(&f.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.page(None, "Bob's page", "b");
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let own = bob.ws();
    add_member(&s, ada.ws(), BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == ada.ws()),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace {
        workspace: ada.ws(),
    });
    bob.synced().await;
    bob.same_as(&ada).await;

    bob.supervisor.stop();
    if another_open {
        bob.type_text(plan, " more");
        bob.handle(Command::SwitchWorkspace { workspace: own });
    }
    ada.make_private(plan).await;
    let (supervisor, status) = start(&bob.core, &bob.key);
    if another_open {
        eventually!(status.borrow().phase == SyncPhase::Online, "not online");
        // His edit is offered, and refused.
        tokio::time::sleep(Duration::from_secs(1)).await;
        bob.handle(Command::SwitchWorkspace {
            workspace: ada.ws(),
        });
        supervisor.kick();
    }
    eventually!(
        status.borrow().phase == SyncPhase::Online && !bob.holds(plan),
        "Bob's device kept the page: {:?}",
        bob.all()
    );
    eventually!(bob.unsent() == 0, "{} not sent", bob.unsent());
    assert_eq!(bob.all().len(), 1, "{:?}", bob.all());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_made_private_while_away_leaves_nothing() {
    made_private_while_away(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_made_private_while_away_leaves_nothing_in_a_workspace_that_isnt_open() {
    made_private_while_away(true).await;
}

/// Chats the server kept from before a workspace was encrypted move into this person's own sealed
/// document whenever a device of theirs next looks, even if it was away all the while it was
/// encrypted, or some of a chat came over before.
#[tokio::test(flavor = "multi_thread")]
async fn chats_left_on_the_server_still_move_after_a_workspace_is_encrypted() {
    use drusite_server::ask::conversations::{NewMessage, add_message, create};
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    e2ee_setup(&mac).await;
    let ws = mac.new_workspace("Secrets", true);
    mac.synced().await;
    let ada: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(ADA)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    let mut tx = s.state.db().as_system().await.unwrap();
    s.state.keys().create(&mut tx, ws).await.unwrap();
    let chat = create(&s.state, &mut tx, *ws.as_uuid(), ada, "Jam")
        .await
        .unwrap();
    for (role, text) in [("user", "How much sugar?"), ("assistant", "A kilo.")] {
        add_message(
            &s.state,
            &mut tx,
            &NewMessage {
                conversation: chat,
                ws: *ws.as_uuid(),
                user: ada,
                role,
                text,
                sources: &[],
                model: None,
                model_ref: None,
                error: None,
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let here = |id: &str| {
        let mut core = mac.core.lock().unwrap();
        core.local_conversation(id)
            .map(|c| c.messages.into_iter().map(|m| m.text).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let status = mac
        .api("GET", "ws/encryption?checks=files", None)
        .await
        .unwrap();
    assert_eq!(status["chatsLeft"], 1, "{status}");
    mac.supervisor.convert().await.unwrap();
    assert_eq!(here(&chat.to_string()), ["How much sugar?", "A kilo."]);
    assert_eq!(count(&s, "SELECT count(*) FROM ask_conversations").await, 0);
    let status = mac
        .api("GET", "ws/encryption?checks=files", None)
        .await
        .unwrap();
    assert_eq!(status["chatsLeft"], 0, "{status}");
}

/// Encryption is turned on and off again, over and over, while two people write and their apps sync
/// and convert in the background, as they do. Each time it ends the same for both: nothing is lost,
/// both go on syncing, and neither takes the workspace for what it was before.
#[tokio::test(flavor = "multi_thread")]
async fn encryption_goes_on_and_off_while_two_people_write() {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    // One they both write in, in turn, and one each that they write in as it's converted.
    let shared = mac.page(None, "Plans", "start");
    let hers = mac.page(None, "Ada's", "start");
    let his = mac.page(None, "Bob's", "start");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    e2ee_setup(&mac).await;
    let ws = mac.ws();
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    e2ee_setup(&bob).await;
    add_member(&s, ws, BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(bob.workspaces().iter().any(|w| w.id == ws), "not listed");
    bob.handle(Command::SwitchWorkspace { workspace: ws });
    // Each has a picture on the same page.
    let pictures = mac.page(None, "Pictures", "start");
    let hers_blob = mac.attach(pictures, b"PNG Ada's");
    eventually!(bob.holds(pictures), "no page of pictures");
    let his_blob = bob.attach(pictures, b"PNG Bob's");
    let both = [(&mac, "Ada"), (&bob, "Bob")];
    let encrypted = |d: &Device| {
        let all = d.workspaces();
        all.into_iter().find(|w| w.id == ws).unwrap().encrypted
    };
    let have = async |page, text: &str, at: &str| {
        for (d, name) in both {
            eventually!(
                d.phase() == SyncPhase::Online
                    && d.unsent() == 0
                    && d.text(page).as_deref() == Some(text),
                "{at}, {name}: {:?}, {} not sent, {:?}",
                d.status.borrow().clone(),
                d.unsent(),
                d.text(page)
            );
        }
    };
    let (mut plans, mut hers_now, mut his_now) =
        ("start".to_owned(), "start".to_owned(), "start".to_owned());
    for page in [shared, hers, his] {
        have(page, "start", "before").await;
    }

    for round in 0..2 {
        for on in [true, false] {
            let at = format!("round {round}, on: {on}");
            if on {
                mac.supervisor.start_encryption().await.unwrap();
            } else {
                mac.supervisor.stop_encryption().await.unwrap();
            }
            let text = format!(" {round}{on}");
            mac.type_text(hers, &text);
            bob.type_text(his, &text);
            let mut last = Vec::new();
            hers_now.push_str(&text);
            his_now.push_str(&text);
            eventually!(
                {
                    last.clear();
                    for (d, _) in both {
                        last.push(d.supervisor.convert().await);
                    }
                    let status = mac
                        .api("GET", "ws/encryption?checks=files", None)
                        .await
                        .unwrap();
                    status["converting"].is_null() && both.iter().all(|(d, _)| encrypted(d) == on)
                },
                "{at}: converting {last:?}, Ada {} {:?}, Bob {} {:?}",
                encrypted(&mac),
                mac.status.borrow().clone(),
                encrypted(&bob),
                bob.status.borrow().clone()
            );
            have(hers, &hers_now, &at).await;
            have(his, &his_now, &at).await;
            for (d, name) in both {
                let text = format!(" {name}{round}{on}");
                d.type_text(shared, &text);
                plans.push_str(&text);
                have(shared, &plans, &at).await;
            }
            for (d, name) in both {
                assert_eq!(encrypted(d), on, "{at}, {name}");
            }
        }
    }
    // The pictures came through every turn, for a device that never had them.
    let new = Device::new();
    new.sign_in(&f.url, BOB, false).await;
    new.supervisor.kick();
    eventually!(new.workspaces().iter().any(|w| w.id == ws), "not listed");
    new.handle(Command::SwitchWorkspace { workspace: ws });
    eventually!(new.holds(pictures), "no page of pictures");
    assert_eq!(new.file(&hers_blob).await, b"PNG Ada's");
    assert_eq!(new.file(&his_blob).await, b"PNG Bob's");
}
