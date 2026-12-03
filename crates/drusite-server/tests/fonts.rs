// SPDX-License-Identifier: AGPL-3.0-or-later

//! Fonts of a person's own against a real server: installing one (checked, and refused when it
//! isn't a font), seeing it and the choices from a second device, fetching its file, keeping it
//! to its account, and removing it, which sends choices of its family back to the default.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use drusite_dpop::SoftwareKey;
use drusite_model::UserId;
use drusite_server::app::AppState;
use drusite_server::auth::session::Method;
use drusite_server::auth::tokens::{self, NewGrant};
use drusite_server::fonts::testing::{tiny_ttf, to_woff};
use serde_json::{Value, json};
use url::Url;

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

async fn account(state: &AppState, email: &str) -> UserId {
    let id = UserId::new();
    sqlx::query("INSERT INTO users (id, email, email_verified) VALUES ($1, $2, true)")
        .bind(id.as_uuid())
        .bind(email)
        .execute(state.db().pool())
        .await
        .unwrap();
    id
}

/// A signed-in device.
struct App {
    key: SoftwareKey,
    access: String,
    server: Url,
}

impl App {
    async fn new(server: &common::Server, user: UserId, scope: &str) -> Self {
        let key = SoftwareKey::generate().unwrap();
        let mut tx = server.state.db().pool().begin().await.unwrap();
        let (_, tokens) = tokens::create_grant(
            &server.state,
            &mut tx,
            &NewGrant {
                user,
                client_id: "drusite-app",
                scope: scope.to_owned(),
                dpop_jkt: Some(&key.jwk().thumbprint()),
                method: Method::Password,
                device_name: "Mac",
                resource: None,
                access: None,
                client_name: "",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Self {
            key,
            access: tokens.access_token,
            server: server.url.clone(),
        }
    }

    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = self.server.join(path).unwrap();
        let proof =
            drusite_core::auth::proof(&self.key, method, &url, Some(&self.access), now()).unwrap();
        let mut request = reqwest::Client::new()
            .request(method.parse().unwrap(), url)
            .header("authorization", format!("DPoP {}", self.access))
            .header("dpop", proof);
        if let Some(b) = body {
            request = request.json(&b);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.api(method, path, body).await;
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {v}"
        );
        v
    }

    async fn install(&self, file_name: &str, bytes: &[u8]) -> (u16, Value) {
        self.api(
            "POST",
            "api/v1/fonts",
            Some(json!({ "fileName": file_name, "data": STANDARD.encode(bytes) })),
        )
        .await
    }
}

#[tokio::test]
async fn fonts_install_sync_and_go() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let grace = account(&server.state, "grace@example.com").await;
    let laptop = App::new(&server, ada, "read write").await;
    let phone = App::new(&server, ada, "read write").await;
    let other = App::new(&server, grace, "read write").await;

    // Nothing yet: every choice the default.
    let start = laptop.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(
        start["choices"],
        json!({ "interface": "default", "pages": "default", "code": "default", "body": "default", "heading": "default" })
    );
    assert_eq!(start["fonts"], json!([]));
    assert!(start["limits"]["maxBytes"].as_u64().unwrap() >= 1024 * 1024);

    // Installing: the family comes from the font's own name table, not the file's name.
    let ttf = tiny_ttf("Ada Serif");
    let (status, font) = laptop.install("ada-serif-regular.ttf", &ttf).await;
    assert_eq!(status, 201, "{font}");
    assert_eq!(font["family"], "Ada Serif");
    assert_eq!(font["format"], "ttf");
    assert_eq!(font["weight"], 400);
    assert_eq!(font["fileName"], "ada-serif-regular.ttf");
    let hash = blake3::hash(&ttf).to_hex().to_string();
    assert_eq!(font["hash"], hash);
    let id = font["id"].as_str().unwrap().to_owned();

    // The same file again is the same font.
    let (status, again) = phone.install("copy.ttf", &ttf).await;
    assert_eq!(status, 200);
    assert_eq!(again["id"], id.as_str());

    // The same family as WOFF is a second file of it.
    let (status, woff) = laptop.install("ada-serif.woff", &to_woff(&ttf)).await;
    assert_eq!(status, 201, "{woff}");
    assert_eq!(woff["family"], "Ada Serif");
    assert_eq!(woff["format"], "woff");

    // What isn't a font is refused, and nothing is kept.
    for (name, bytes) in [
        ("notes.ttf", b"just some text, not a font".to_vec()),
        ("image.woff2", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec()),
        ("broken.ttf", ttf[..ttf.len() / 2].to_vec()),
        (
            "collection.ttc",
            b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x0c".to_vec(),
        ),
    ] {
        let (status, body) = laptop.install(name, &bytes).await;
        assert_eq!(status, 400, "{name}: {body}");
        assert!(
            body["message"].as_str().is_some_and(|m| !m.is_empty()),
            "{body}"
        );
    }
    let (status, _) = laptop
        .api(
            "POST",
            "api/v1/fonts",
            Some(json!({ "fileName": "x.ttf", "data": "not base64!" })),
        )
        .await;
    assert_eq!(status, 400);
    // Too large, even before it's checked.
    let big = vec![0u8; drusite_server::fonts::MAX_BYTES + 1];
    let (status, body) = laptop.install("big.ttf", &big).await;
    assert_eq!(status, 400, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("too large"),
        "{body}"
    );

    // Choosing: built in, or an installed family; anything else is refused.
    let chosen = json!({ "interface": "serif", "pages": "font:Ada Serif", "code": "mono" });
    let chosen_view = json!({ "interface": "serif", "pages": "font:Ada Serif", "code": "mono", "body": "font:Ada Serif", "heading": "default" });
    laptop
        .ok("PUT", "api/v1/fonts/choices", Some(chosen.clone()))
        .await;
    for bad in [
        json!({ "interface": "default", "pages": "font:Comic Sans", "code": "default" }),
        json!({ "interface": "Ada Serif", "pages": "default", "code": "default" }),
        json!({ "interface": "default", "pages": "default", "code": "font:ada serif" }),
        json!({ "interface": "default", "code": "default" }),
    ] {
        let (status, _) = laptop.api("PUT", "api/v1/fonts/choices", Some(bad)).await;
        assert_eq!(status, 400);
    }

    // The phone sees what the laptop chose and installed, and fetches the same bytes.
    let seen = phone.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(seen["choices"], chosen_view);
    assert_eq!(seen["fonts"].as_array().unwrap().len(), 2);
    let file = phone
        .ok("GET", &format!("api/v1/fonts/{id}/file"), None)
        .await;
    assert_eq!(file["hash"], hash);
    assert_eq!(
        STANDARD.decode(file["data"].as_str().unwrap()).unwrap(),
        ttf
    );

    // The file is sealed in the store: its name isn't readable there.
    let family_utf16: Vec<u8> = "Ada Serif"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    for object in server.state.blobs().every_object().await.unwrap() {
        assert!(
            !object
                .windows(family_utf16.len())
                .any(|w| w == family_utf16.as_slice()),
            "a font is stored readable"
        );
    }

    // Another account sees none of it and can't reach it.
    let theirs = other.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(theirs["fonts"], json!([]));
    assert_eq!(theirs["choices"]["pages"], "default");
    let (status, _) = other
        .api("GET", &format!("api/v1/fonts/{id}/file"), None)
        .await;
    assert_eq!(status, 404);
    let (status, _) = other
        .api("DELETE", &format!("api/v1/fonts/{id}"), None)
        .await;
    assert_eq!(status, 404);
    // Nor choose it.
    let (status, _) = other
        .api("PUT", "api/v1/fonts/choices", Some(chosen.clone()))
        .await;
    assert_eq!(status, 400);

    // A read-only sign-in can look but not change.
    let reader = App::new(&server, ada, "read").await;
    reader.ok("GET", "api/v1/fonts", None).await;
    let (status, _) = reader.install("x.ttf", &tiny_ttf("Other")).await;
    assert_eq!(status, 403);
    let (status, _) = reader
        .api("DELETE", &format!("api/v1/fonts/{id}"), None)
        .await;
    assert_eq!(status, 403);

    // Removing one file of the family keeps the choice; removing the last sends it back.
    laptop
        .ok("DELETE", &format!("api/v1/fonts/{id}"), None)
        .await;
    let after = phone.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(after["choices"]["pages"], "font:Ada Serif");
    let (status, _) = phone
        .api("GET", &format!("api/v1/fonts/{id}/file"), None)
        .await;
    assert_eq!(status, 404);
    let woff_id = woff["id"].as_str().unwrap();
    phone
        .ok("DELETE", &format!("api/v1/fonts/{woff_id}"), None)
        .await;
    let after = laptop.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(
        after["choices"],
        json!({ "interface": "serif", "pages": "default", "code": "mono", "body": "default", "heading": "default" })
    );
    assert_eq!(after["fonts"], json!([]));
    let (status, _) = laptop
        .api("DELETE", &format!("api/v1/fonts/{woff_id}"), None)
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn an_account_keeps_a_bounded_number_of_fonts() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let app = App::new(&server, ada, "read write").await;
    let most = usize::try_from(drusite_server::fonts::MAX_FONTS).unwrap();
    for i in 0..most {
        let (status, body) = app.install("f.ttf", &tiny_ttf(&format!("Font {i}"))).await;
        assert_eq!(status, 201, "{body}");
    }
    let (status, body) = app.install("f.ttf", &tiny_ttf("One more")).await;
    assert_eq!(status, 429, "{body}");
}

/// An app of 1.3.3 knows body text, headings and code: it still reads and sets its choices, its
/// body text is the page's font, and it leaves the interface's font alone.
#[tokio::test]
async fn an_app_of_1_3_3_still_chooses_fonts() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let new = App::new(&server, ada, "read write").await;
    let old = App::new(&server, ada, "read write").await;

    new.ok(
        "PUT",
        "api/v1/fonts/choices",
        Some(json!({ "interface": "system", "pages": "serif", "code": "default" })),
    )
    .await;
    // The old app reads body, heading and code.
    let seen = old.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(seen["choices"]["body"], "serif");
    assert_eq!(seen["choices"]["heading"], "default");
    assert_eq!(seen["choices"]["code"], "default");

    // It sets them as it always did; its heading is ignored and the interface kept.
    let back = old
        .ok(
            "PUT",
            "api/v1/fonts/choices",
            Some(json!({ "body": "mono", "heading": "serif", "code": "system" })),
        )
        .await;
    assert_eq!(back["body"], "mono");
    let now = new.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(
        now["choices"],
        json!({ "interface": "system", "pages": "mono", "code": "system", "body": "mono", "heading": "default" })
    );
}

/// Choices saved before fonts were by area: the body text's font becomes the page's, headings
/// follow it, and the interface starts at the default.
#[tokio::test]
async fn choices_from_1_3_3_move_to_areas() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let app = App::new(&server, ada, "read write").await;
    // As 0030 left a row; the migration under test is 0031.
    let admin = server.db.admin.pool();
    sqlx::query("ALTER TABLE account_font_choices DROP COLUMN interface")
        .execute(admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO account_font_choices (user_id, body, heading, code) VALUES ($1, 'serif', 'mono', 'system')",
    )
    .bind(ada.as_uuid())
    .execute(admin)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!("../migrations/0031_fonts_by_area.sql"))
        .execute(admin)
        .await
        .unwrap();
    let seen = app.ok("GET", "api/v1/fonts", None).await;
    assert_eq!(
        seen["choices"],
        json!({ "interface": "default", "pages": "serif", "code": "system", "body": "serif", "heading": "default" })
    );
}
