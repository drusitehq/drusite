// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who a file is given to: whoever can read a page that has it, and nobody else, however well they
//! know its hash and whatever they write with it.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use common::Server;
use common::people::{Person, hash};
use drusite_model::{BlockKind, CoverImage, PageCover, PageFile, PageIcon, PageId, WorkspaceId};
use serde_json::{Value, json};

const SECRET: &[u8] = b"\x89PNG\r\n\x1a\nthe plan nobody else is to see";

async fn serve() -> Option<Server> {
    common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AI__PROVIDERS__LAB__KIND", "openai-compatible"),
        (
            "DRUSITE__AI__PROVIDERS__LAB__BASE_URL",
            "http://127.0.0.1:9/v1",
        ),
        ("DRUSITE__AI__PROVIDERS__LAB__MODELS", r#"["whisper-1"]"#),
    ])
    .await
}

struct Team {
    server: Server,
    ws: WorkspaceId,
    /// Its owner.
    alice: Person,
    /// Editors.
    bob: Person,
    mallory: Person,
}

async fn team() -> Option<Team> {
    let server = serve().await?;
    let alice = Person::new(&server, "alice@example.com").await;
    let bob = Person::new(&server, "bob@example.com").await;
    let mallory = Person::new(&server, "mallory@example.com").await;
    let ws = alice.workspace().await;
    bob.join(&server, ws, "editor").await;
    mallory.join(&server, ws, "editor").await;
    Some(Team {
        server,
        ws,
        alice,
        bob,
        mallory,
    })
}

impl Team {
    /// A private page of Alice's with a file on it; the page, and the file's hash.
    async fn secret(&self) -> (PageId, String) {
        let blob = hash(SECRET);
        let page = self.alice.page(self.ws, "Offer", &[]).await;
        self.alice.move_page(self.ws, page, "private").await;
        assert_eq!(self.alice.put(self.ws, SECRET).await, 201);
        self.alice.show(self.ws, page, &blob).await;
        assert_eq!(self.alice.get(self.ws, &blob).await, 200);
        (page, blob)
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self.server.db.admin.pool())
            .await
            .unwrap();
    }

    /// Publishes a page as `person`; the address of a file on it, if the page shows one.
    async fn published_file(&self, person: &Person, page: PageId) -> String {
        let path = format!("api/v1/workspaces/{}/pages/{page}/share", self.ws);
        let (status, share) = person.json("PUT", &path, json!({})).await;
        assert_eq!(status, 200, "{share}");
        let html = reqwest::get(share["url"].as_str().unwrap())
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let at = html.find("/file/").expect("the page shows its file");
        let from = html[..at].rfind('"').unwrap() + 1;
        let to = at + html[at..].find('"').unwrap();
        self.server.url.join(&html[from..to]).unwrap().to_string()
    }

    /// Asks an agent of `person`'s to read a file on a page.
    async fn agent_reads(&self, person: &Person, page: PageId, blob: &str) -> Value {
        use drusite_server::auth::session::Method;
        use drusite_server::auth::tokens::{self, NewGrant};
        let state = &self.server.state;
        let resource = self.server.url.join("mcp").unwrap().to_string();
        let mut tx = state.db().pool().begin().await.unwrap();
        let (_, tokens) = tokens::create_grant(
            state,
            &mut tx,
            &NewGrant {
                user: person.user,
                client_id: "agent",
                scope: "read write".to_owned(),
                dpop_jkt: None,
                method: Method::Password,
                device_name: "agent",
                resource: Some(&resource),
                access: Some(json!({ "write": true, "journal": true, "workspaces": null })),
                client_name: "Agent",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let text = reqwest::Client::new()
            .post(resource)
            .header("authorization", format!("Bearer {}", tokens.access_token))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "read_file", "arguments": {
                    "file": format!("drusite:file/{blob}"), "page": page.to_string(),
                }},
            }))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["result"].clone()
    }

    /// Asks the server to transcribe a recording; the status and the error.
    async fn transcribe(&self, person: &Person, page: PageId, blob: &str) -> (u16, Value) {
        let path = format!("api/v1/workspaces/{}/meetings/{page}/transcribe", self.ws);
        let body = json!({
            "blob": blob, "name": "a.wav", "mime": "audio/wav",
            "transcription": "server:lab/whisper-1",
        });
        person.json("POST", &path, body).await
    }
}

/// What asking for a file comes to, once the server has gone through the pages it has to.
async fn settled(person: &Person, ws: WorkspaceId, blob: &str) -> u16 {
    for _ in 0..200 {
        match person.get(ws, blob).await {
            503 => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            status => return status,
        }
    }
    503
}

async fn status_of(url: &str) -> u16 {
    reqwest::get(url).await.unwrap().status().as_u16()
}

/// Someone who may write in the workspace knows the hash of a file on a private page. They can't
/// have the file, by any way the server gives files out, nor once they put it on a page of theirs,
/// everyone's or the web's; and aren't told whether the server has it.
#[tokio::test(flavor = "multi_thread")]
async fn knowing_a_files_hash_doesnt_give_the_file() {
    let Some(t) = team().await else { return };
    let (_, blob) = t.secret().await;
    let nothing = hash(b"no such file");
    for hash in [&blob, &nothing] {
        assert_eq!(t.mallory.get(t.ws, hash).await, 404);
    }

    // On a page of their own.
    let page = t.mallory.page(t.ws, "Mine", &[&blob, &nothing]).await;
    for hash in [&blob, &nothing] {
        assert_eq!(t.mallory.get(t.ws, hash).await, 404);
        let (status, body) = t.transcribe(&t.mallory, page, hash).await;
        assert_eq!(
            (status, &body["error"]),
            (503, &json!("not_synced")),
            "{body}"
        );
    }
    let read = t.agent_reads(&t.mallory, page, &blob).await;
    assert_eq!(read["isError"], true, "{read}");
    assert_eq!(
        status_of(&t.published_file(&t.mallory, page).await).await,
        404
    );
    // As everything else that names a file.
    let file = PageFile {
        blob: blob.clone(),
        mime: "image/png".to_owned(),
        sealed: None,
    };
    t.mallory
        .edit_workspace(t.ws, |w| {
            w.set_icon(page, Some(&PageIcon::Image { file: file.clone() }))
                .unwrap();
            let cover = PageCover {
                image: CoverImage::Image { file: file.clone() },
                position: 50,
            };
            w.set_cover(page, Some(&cover)).unwrap();
        })
        .await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);
    let read = t.agent_reads(&t.mallory, page, &blob).await;
    assert_eq!(read["isError"], true, "{read}");

    // Not to Bob either, who can read that page; nor through an agent of Alice's, which can't see
    // her private pages. Alice's own app has it from her own page.
    assert_eq!(t.bob.get(t.ws, &blob).await, 404);
    let read = t.agent_reads(&t.alice, page, &blob).await;
    assert_eq!(read["isError"], true, "{read}");
    assert_eq!(t.alice.get(t.ws, &blob).await, 200);

    // Someone who has a file and sends it isn't told that someone else had it here already.
    assert_eq!(t.bob.put(t.ws, SECRET).await, 201);
    assert_eq!(t.bob.put(t.ws, SECRET).await, 204);
    // And having it, may show it to others.
    let bobs = t.bob.page(t.ws, "Bob's", &[&blob]).await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 200);
    let read = t.agent_reads(&t.mallory, bobs, &blob).await;
    assert_ne!(read["isError"], true, "{read}");
    assert_eq!(status_of(&t.published_file(&t.bob, bobs).await).await, 200);
    // On the page Bob put it on: Mallory's shows it no more than before.
    assert_eq!(
        status_of(&t.published_file(&t.mallory, page).await).await,
        404
    );
}

/// A file opens on every page an honest person puts it on, whichever of the two arrives first, for
/// everyone who can read the page, viewers too; and through copies of copies.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_opens_wherever_someone_who_has_it_put_it() {
    let Some(t) = team().await else { return };
    let vera = Person::new(&t.server, "vera@example.com").await;
    vera.join(&t.server, t.ws, "viewer").await;

    // The file first, then its page; the page first, then its file.
    let first = hash(b"first");
    assert_eq!(t.alice.put(t.ws, b"first").await, 201);
    assert_eq!(t.bob.get(t.ws, &first).await, 404, "on no page yet");
    t.alice.page(t.ws, "One", &[&first]).await;
    let second = hash(b"second");
    let two = t.alice.page(t.ws, "Two", &[&second]).await;
    // Copied before it's here, and copied again.
    let copy = t.bob.page(t.ws, "Copy", &[&second]).await;
    t.bob.move_page(t.ws, copy, "private").await;
    t.bob.share(&t.server, copy, &t.mallory, "editor").await;
    let again = t.mallory.page(t.ws, "Copy of the copy", &[]).await;
    t.mallory.move_page(t.ws, again, "private").await;
    t.mallory.show(t.ws, again, &second).await;
    assert_eq!(t.bob.get(t.ws, &second).await, 404, "not here yet");
    assert_eq!(t.alice.put(t.ws, b"second").await, 201);
    for person in [&t.alice, &t.bob, &t.mallory, &vera] {
        for blob in [&first, &second] {
            assert_eq!(person.get(t.ws, blob).await, 200, "{}", person.email);
        }
    }
    // Each copy stands on its own: with the page it came from gone from them, theirs has it.
    t.alice.move_page(t.ws, two, "private").await;
    assert_eq!(vera.get(t.ws, &second).await, 404);
    assert_eq!(t.bob.get(t.ws, &second).await, 200);
    assert_eq!(t.mallory.get(t.ws, &second).await, 200);

    // A version of the page from before the file was taken off still shows it.
    let page = t.alice.page(t.ws, "Three", &[&first]).await;
    t.sql(
        "DELETE FROM file_places p USING documents d
           WHERE d.id = p.doc_id AND p.id < (SELECT max(id) FROM file_places)",
    )
    .await;
    t.alice
        .edit(t.ws, page, |p| {
            let id = p.blocks().unwrap()[0].id;
            p.delete_block(id).unwrap();
        })
        .await;
    assert_eq!(vera.get(t.ws, &first).await, 200);
    // In the trash too, which can be put back.
    t.alice
        .edit_workspace(t.ws, |w| w.trash_page(page, 0).unwrap())
        .await;
    assert_eq!(vera.get(t.ws, &first).await, 200);
}

/// Everything that names a file counts: icons, covers, the icon library, callouts, canvases and
/// files in a database.
#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_picture_opens() {
    let Some(t) = team().await else { return };
    let file = |bytes: &[u8]| PageFile {
        blob: hash(bytes),
        mime: "image/png".to_owned(),
        sealed: None,
    };
    let page = t.alice.page(t.ws, "Page", &[]).await;
    t.alice
        .edit_workspace(t.ws, |w| {
            let icon = PageIcon::Image {
                file: file(b"icon"),
            };
            w.set_icon(page, Some(&icon)).unwrap();
            let cover = PageCover {
                image: CoverImage::Image {
                    file: file(b"cover"),
                },
                position: 50,
            };
            w.set_cover(page, Some(&cover)).unwrap();
            let library = drusite_model::WorkspaceIcon {
                id: "one".to_owned(),
                name: "one".to_owned(),
                file: file(b"library"),
            };
            w.set_library_icon("one", Some(&library)).unwrap();
        })
        .await;
    t.alice
        .edit(t.ws, page, |p| {
            let callout = BlockKind::Callout {
                icon: String::new(),
                image: Some(file(b"callout")),
                variant: None,
            };
            p.insert_block_after(None, callout).unwrap();
        })
        .await;
    let all: [&[u8]; 4] = [b"icon", b"cover", b"library", b"callout"];
    for bytes in all {
        assert_eq!(t.alice.put(t.ws, bytes).await, 201);
        let name = String::from_utf8_lossy(bytes);
        assert_eq!(t.bob.get(t.ws, &hash(bytes)).await, 200, "{name}");
    }
    // The page's icon and cover go with it when it's moved, and nobody else has them then.
    t.alice.move_page(t.ws, page, "private").await;
    t.sql("DELETE FROM file_places p USING documents d WHERE d.id = p.doc_id AND d.kind <> 'tree'")
        .await;
    for bytes in [&b"icon"[..], b"cover"] {
        assert_eq!(t.alice.get(t.ws, &hash(bytes)).await, 200);
        assert_eq!(t.bob.get(t.ws, &hash(bytes)).await, 404);
    }
}

/// Access goes with the page, at once: shared, taken away, moved, left.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_goes_with_access_to_its_page() {
    let Some(t) = team().await else { return };
    let (page, blob) = t.secret().await;
    let gus = Person::new(&t.server, "gus@elsewhere.test").await;
    assert_eq!(gus.get(t.ws, &blob).await, 404);

    // Shared with a member, and with a guest, who has nothing else here.
    t.alice.page(t.ws, "Open", &[&hash(b"open")]).await;
    assert_eq!(t.alice.put(t.ws, b"open").await, 201);
    t.alice.share(&t.server, page, &t.bob, "viewer").await;
    t.alice.share(&t.server, page, &gus, "viewer").await;
    sqlx::query("INSERT INTO workspace_guests (workspace_id, user_id) VALUES ($1, $2)")
        .bind(t.ws.as_uuid())
        .bind(gus.user.as_uuid())
        .execute(t.server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(t.bob.get(t.ws, &blob).await, 200);
    assert_eq!(gus.get(t.ws, &blob).await, 200);
    assert_eq!(gus.get(t.ws, &hash(b"open")).await, 404);
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);
    // Bob transcribes it: only as long as he has the page.
    let meeting = t.bob.page(t.ws, "Meeting", &[]).await;
    assert_eq!(t.transcribe(&t.bob, meeting, &blob).await.0, 202);

    t.sql("DELETE FROM page_access WHERE direct_role = 'viewer'")
        .await;
    assert_eq!(t.bob.get(t.ws, &blob).await, 404);
    assert_eq!(gus.get(t.ws, &blob).await, 404);
    // The job was asked for in time; its recording isn't Bob's any more when it's read.
    let worker = drusite_server::meetings::spawn_worker(t.server.state.clone());
    let mut error = None;
    for _ in 0..100 {
        error = sqlx::query_scalar::<_, Option<String>>(
            "SELECT error FROM meeting_jobs WHERE state = 'failed'",
        )
        .fetch_optional(t.server.db.admin.pool())
        .await
        .unwrap()
        .flatten();
        if error.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        error
            .as_ref()
            .is_some_and(|e| e.contains("isn't on the server")),
        "{error:?}"
    );
    worker.abort();

    // Everyone's again, then not.
    t.alice.move_page(t.ws, page, "workspace").await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 200);
    t.alice.move_page(t.ws, page, "private").await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);
    // Having had it doesn't bring it back; a page of theirs that names it now is no better.
    t.mallory.page(t.ws, "Mine", &[&blob]).await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);

    // Out of the workspace, or the workspace deleted.
    let blob = hash(b"open");
    assert_eq!(t.bob.get(t.ws, &blob).await, 200);
    sqlx::query("DELETE FROM workspace_members WHERE user_id = $1")
        .bind(t.bob.user.as_uuid())
        .execute(t.server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(t.bob.get(t.ws, &blob).await, 404);
    t.sql("UPDATE workspaces SET deleting_at = now()").await;
    assert_eq!(t.alice.get(t.ws, &blob).await, 404);
}

/// Someone who has a file copies, unknowing, a block that names it from a page where someone who
/// hasn't put it. The copy doesn't vouch for the file, until they send it themselves.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_of_a_planted_reference_doesnt_vouch_for_it() {
    let Some(t) = team().await else { return };
    let (_, blob) = t.secret().await;
    let trap = t.mallory.page(t.ws, "Look at this", &[&blob]).await;
    t.alice.page(t.ws, "Copied from there", &[&blob]).await;
    t.alice.show(t.ws, trap, &blob).await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);
    // Nor when the page it was copied from is out of Alice's sight, or gone.
    t.mallory.move_page(t.ws, trap, "private").await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);
    sqlx::query("DELETE FROM documents WHERE id = $1")
        .bind(trap.as_uuid())
        .execute(t.server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);
    // Nor when who planted it is.
    t.mallory.page(t.ws, "Again", &[&blob]).await;
    sqlx::query("UPDATE file_places SET writer = NULL WHERE writer = $1")
        .bind(t.mallory.user.as_uuid())
        .execute(t.server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(t.mallory.get(t.ws, &blob).await, 404);

    // Alice adds the file itself to a page for everyone: her app sends it.
    assert_eq!(t.alice.put(t.ws, SECRET).await, 204);
    t.alice.page(t.ws, "For everyone", &[&blob]).await;
    assert_eq!(t.mallory.get(t.ws, &blob).await, 200);

    // Nobody can spoil a file by naming it before its owner brings it.
    let logo = hash(b"logo");
    t.mallory.page(t.ws, "Early", &[&logo]).await;
    let page = t.alice.page(t.ws, "Brand", &[&logo]).await;
    assert_eq!(t.bob.get(t.ws, &logo).await, 404);
    assert_eq!(t.alice.put(t.ws, b"logo").await, 201);
    assert_eq!(t.bob.get(t.ws, &logo).await, 200);
    t.alice.show(t.ws, page, &logo).await;
    assert_eq!(t.bob.get(t.ws, &logo).await, 200);
}

/// The person who added a file deletes their account: those they shared it with keep it.
#[tokio::test(flavor = "multi_thread")]
async fn files_outlive_the_account_that_added_them() {
    let Some(t) = team().await else { return };
    let kept = hash(b"kept");
    t.bob.page(t.ws, "Minutes", &[&kept]).await;
    assert_eq!(t.bob.put(t.ws, b"kept").await, 201);
    // One nobody has asked for yet, whose page came as its file did.
    let quiet = hash(b"quiet");
    t.bob.page(t.ws, "Quiet", &[&quiet]).await;
    assert_eq!(t.bob.put(t.ws, b"quiet").await, 201);
    t.sql(
        "UPDATE file_places SET proven = false, writer = (SELECT id FROM users
             WHERE email = 'bob@example.com')",
    )
    .await;
    let (status, body) = t
        .bob
        .json(
            "DELETE",
            "api/v1/account/deletion",
            json!({ "email": t.bob.email }),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(t.alice.get(t.ws, &kept).await, 200);
    assert_eq!(t.alice.get(t.ws, &quiet).await, 200);
}

/// Takes back migration 46 and those after it.
const BEFORE_46: &str = "
    ALTER TABLE e2ee_device_keys DROP COLUMN statement;
    ALTER TABLE e2ee_token_certificates DROP COLUMN scope;
    ALTER TABLE agent_activity DROP COLUMN sealed_effects;

    DROP TABLE file_places, file_holders;
    DROP TRIGGER documents_files ON documents;
    DROP FUNCTION drusite_files_due();
    ALTER TABLE documents DROP COLUMN files_seq, DROP COLUMN files_due, DROP COLUMN files_before;
    DROP INDEX meeting_jobs_running;
    ALTER TABLE meeting_jobs DROP COLUMN runner, DROP COLUMN turns;

    DELETE FROM _sqlx_migrations WHERE version >= 46;";
/// The last migration [`BEFORE_46`] takes back.
const TAKEN_BACK: i64 = 47;

/// The database as the version before 46 left it, then the migrations since.
async fn upgrade(t: &Team) {
    let last = drusite_server::db::MIGRATOR
        .iter()
        .map(|m| m.version)
        .max()
        .unwrap();
    assert_eq!(
        last, TAKEN_BACK,
        "there's a newer migration: put what takes it back at the top of BEFORE_46, and raise \
         TAKEN_BACK"
    );
    t.sql(BEFORE_46).await;
    t.server.db.db.migrate().await.unwrap();
}

/// Files on pages from before the server kept this open as they did. Until those pages have been
/// looked through the answer is "later"; and what's written after the upgrade is held to the rule.
#[tokio::test(flavor = "multi_thread")]
async fn files_from_before_the_upgrade_open() {
    let Some(t) = team().await else { return };
    let old = hash(b"old");
    let (_, secret) = t.secret().await;
    let page = t.alice.page(t.ws, "Old", &[&old]).await;
    assert_eq!(t.alice.put(t.ws, b"old").await, 201);
    // Compacted since, and typed in after.
    drusite_server::sync::store::compact(&t.server.state, *page.as_uuid())
        .await
        .unwrap();
    let title = drusite_model::BlockKind::Paragraph;
    t.bob
        .edit(t.ws, page, |p| {
            p.insert_block_after(None, title).unwrap();
        })
        .await;

    // Held back, so that nothing is looked through yet.
    t.sql(
        "CREATE FUNCTION held() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
             IF to_jsonb(NEW) ->> 'files_due' IS NOT NULL THEN
                 NEW := jsonb_populate_record(NEW, '{\"files_due\": \"infinity\"}');
             END IF;
             RETURN NEW; END $$;
         CREATE TRIGGER held BEFORE UPDATE ON documents FOR EACH ROW EXECUTE FUNCTION held();",
    )
    .await;
    upgrade(&t).await;
    t.sql("DROP TRIGGER held ON documents").await;
    assert_eq!(t.bob.get(t.ws, &old).await, 503);
    // Someone else's file, or none at all, is no different.
    assert_eq!(t.bob.get(t.ws, &secret).await, 503);
    assert_eq!(t.bob.get(t.ws, &hash(b"none")).await, 503);
    let (status, body) = t.transcribe(&t.bob, page, &old).await;
    assert_eq!(
        (status, &body["error"]),
        (503, &json!("not_ready")),
        "{body}"
    );
    // A copy made meanwhile has it once the old one is looked through.
    t.bob.page(t.ws, "Copy", &[&old]).await;
    let planted = t.mallory.page(t.ws, "Mine", &[&secret]).await;
    t.mallory.show(t.ws, page, &secret).await;
    t.sql("UPDATE documents SET files_due = now() WHERE files_due IS NOT NULL")
        .await;
    // Whoever asks has the pages looked through that they can read.
    assert_eq!(settled(&t.bob, t.ws, &old).await, 200);
    assert_eq!(t.mallory.get(t.ws, &old).await, 200);
    assert_eq!(settled(&t.mallory, t.ws, &secret).await, 404);
    assert_eq!(
        status_of(&t.published_file(&t.mallory, planted).await).await,
        404
    );
    assert_eq!(t.alice.get(t.ws, &secret).await, 200);
    let proven: bool = sqlx::query_scalar(
        "SELECT bool_and(p.proven) FROM file_places p JOIN documents d ON d.id = p.doc_id
         JOIN document_peers w ON w.doc_id = d.id AND w.user_id = $1 WHERE d.created_by = $1",
    )
    .bind(t.bob.user.as_uuid())
    .fetch_one(t.server.db.admin.pool())
    .await
    .unwrap();
    assert!(proven, "Bob's copy");
}

/// While servers are upgraded one at a time, one from before adds to a document without looking for
/// files in it: this one does, when it's next asked, or by itself.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_older_server_took_is_looked_through() {
    let Some(t) = team().await else { return };
    let blob = hash(b"via the other one");
    t.alice.page(t.ws, "Page", &[&blob]).await;
    assert_eq!(t.alice.put(t.ws, b"via the other one").await, 201);
    t.mallory.page(t.ws, "Mine", &[&hash(SECRET)]).await;
    t.secret().await;
    sqlx::raw_sql(
        "UPDATE documents SET head_seq = head_seq - 1, files_seq = head_seq - 1;
         DELETE FROM file_places;
         UPDATE documents SET head_seq = head_seq + 1;",
    )
    .execute(t.server.db.admin.pool())
    .await
    .unwrap();
    assert_eq!(settled(&t.bob, t.ws, &blob).await, 200);
    assert_eq!(settled(&t.mallory, t.ws, &hash(SECRET)).await, 404);
}
