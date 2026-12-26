// SPDX-License-Identifier: AGPL-3.0-or-later

//! People with an account, a sign-in and a hand on the documents themselves: what a modified app
//! could push, without an app in between.

use drusite_crdt::{Page, Workspace};
use drusite_dpop::SoftwareKey;
use drusite_model::{BlockKind, PageId, UserId, WorkspaceId};
use drusite_proto::DocKind;
use drusite_server::app::AppState;
use drusite_server::auth::session::Method;
use drusite_server::auth::tokens::{self, NewGrant};
use drusite_server::sync::store::{self, Writer};
use serde_json::Value;
use url::Url;
use uuid::Uuid;

use super::Server;

pub fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub fn attachment(blob: &str) -> BlockKind {
    BlockKind::Attachment {
        blob: blob.to_owned(),
        name: "plan.png".to_owned(),
        mime: "image/png".to_owned(),
        size: 5,
        sealed: None,
    }
}

fn slices(parts: &[Vec<u8>]) -> Vec<&[u8]> {
    parts.iter().map(Vec::as_slice).collect()
}

pub struct Person {
    pub user: UserId,
    pub email: String,
    state: AppState,
    url: Url,
    key: SoftwareKey,
    access: String,
    writer: Writer,
}

impl Person {
    pub async fn new(server: &Server, email: &str) -> Self {
        let state = server.state.clone();
        let user = UserId::new();
        sqlx::query("INSERT INTO users (id, email) VALUES ($1, $2)")
            .bind(user.as_uuid())
            .bind(email)
            .execute(state.db().pool())
            .await
            .unwrap();
        let key = SoftwareKey::generate().unwrap();
        let mut tx = state.db().pool().begin().await.unwrap();
        let (grant, tokens) = tokens::create_grant(
            &state,
            &mut tx,
            &NewGrant {
                user,
                client_id: "drusite-app",
                scope: "read write".to_owned(),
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
            user,
            email: email.to_owned(),
            state,
            url: server.url.clone(),
            key,
            access: tokens.access_token,
            writer: Writer::app(grant.0),
        }
    }

    /// Makes them a member of `ws`, or changes their role.
    pub async fn join(&self, server: &Server, ws: WorkspaceId, role: &str) {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, $3)
             ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = excluded.role",
        )
        .bind(ws.as_uuid())
        .bind(self.user.as_uuid())
        .bind(role)
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    }

    pub async fn send(&self, method: &str, path: &str, body: Option<Vec<u8>>) -> (u16, Vec<u8>) {
        let url = self.url.join(path).unwrap();
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let proof =
            drusite_core::auth::proof(&self.key, method, &url, Some(&self.access), now).unwrap();
        let mut request = reqwest::Client::new()
            .request(method.parse().unwrap(), url)
            .header("authorization", format!("DPoP {}", self.access))
            .header("dpop", proof)
            .header("content-type", "application/json");
        if let Some(b) = body {
            request = request.body(b);
        }
        let r = request.send().await.unwrap();
        let status = r.status().as_u16();
        (status, r.bytes().await.unwrap().to_vec())
    }

    pub async fn json(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let (status, body) = self
            .send(method, path, Some(body.to_string().into_bytes()))
            .await;
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    /// Sends a file; the status.
    pub async fn put(&self, ws: WorkspaceId, bytes: &[u8]) -> u16 {
        let path = format!("api/v1/workspaces/{ws}/attachments/{}", hash(bytes));
        self.send("PUT", &path, Some(bytes.to_vec())).await.0
    }

    /// Asks for a file; the status.
    pub async fn get(&self, ws: WorkspaceId, blob: &str) -> u16 {
        let path = format!("api/v1/workspaces/{ws}/attachments/{blob}");
        self.send("GET", &path, None).await.0
    }

    /// A new workspace of theirs.
    pub async fn workspace(&self) -> WorkspaceId {
        let ws = Workspace::create().unwrap();
        let id = ws.id();
        self.open(
            *id.as_uuid(),
            id,
            DocKind::Workspace,
            &ws.export_snapshot().unwrap(),
            None,
        )
        .await;
        id
    }

    async fn open(
        &self,
        doc: Uuid,
        ws: WorkspaceId,
        kind: DocKind,
        create: &[u8],
        tree: Option<Uuid>,
    ) {
        store::open(
            &self.state,
            self.user,
            self.writer,
            doc,
            *ws.as_uuid(),
            kind,
            create,
            Uuid::now_v7(),
            tree,
        )
        .await
        .unwrap();
    }

    /// Changes the workspace document.
    pub async fn edit_workspace<T>(
        &self,
        ws: WorkspaceId,
        change: impl FnOnce(&mut Workspace) -> T,
    ) -> T {
        let mut doc = Workspace::load_all(&slices(&self.parts(*ws.as_uuid()).await)).unwrap();
        let before = doc.version();
        let out = change(&mut doc);
        let update = doc.export_updates(&before).unwrap();
        self.push(*ws.as_uuid(), ws, &update).await;
        out
    }

    async fn parts(&self, doc: Uuid) -> Vec<Vec<u8>> {
        let mut tx = self.state.db().as_user(self.user).await.unwrap();
        let opened = store::load(&self.state, &mut tx, doc).await.unwrap();
        tx.commit().await.unwrap();
        opened.expect("they can read it").parts
    }

    async fn push(&self, doc: Uuid, ws: WorkspaceId, update: &[u8]) {
        self.try_push(doc, ws, update).await.unwrap();
    }

    pub async fn try_push(
        &self,
        doc: Uuid,
        ws: WorkspaceId,
        update: &[u8],
    ) -> Result<(), store::DocError> {
        store::append(
            &self.state,
            self.user,
            self.writer,
            doc,
            *ws.as_uuid(),
            update,
            Uuid::now_v7(),
        )
        .await
        .map(|_| ())
    }

    /// A page of the workspace everyone in it sees, showing these files.
    pub async fn page(&self, ws: WorkspaceId, title: &str, blobs: &[&str]) -> PageId {
        let mut page = self
            .edit_workspace(ws, |w| w.create_page(None, title).unwrap())
            .await;
        for b in blobs {
            page.insert_block_after(None, attachment(b)).unwrap();
        }
        let id = page.id();
        let snapshot = page.export_snapshot().unwrap();
        self.open(*id.as_uuid(), ws, DocKind::Page, &snapshot, None)
            .await;
        id
    }

    /// Changes a page.
    pub async fn edit(&self, ws: WorkspaceId, page: PageId, change: impl FnOnce(&mut Page)) {
        let mut doc = Page::load_all(&slices(&self.parts(*page.as_uuid()).await)).unwrap();
        let before = doc.version();
        change(&mut doc);
        let update = doc.export_updates(&before).unwrap();
        self.push(*page.as_uuid(), ws, &update).await;
    }

    /// Puts a file on a page.
    pub async fn show(&self, ws: WorkspaceId, page: PageId, blob: &str) {
        self.edit(ws, page, |p| {
            p.insert_block_after(None, attachment(blob)).unwrap();
        })
        .await;
    }

    /// Moves a page: to their private pages, or back to the workspace's.
    pub async fn move_page(&self, ws: WorkspaceId, page: PageId, to: &str) {
        let path = format!("api/v1/workspaces/{ws}/pages/{page}/move");
        let (status, body) = self
            .json("POST", &path, serde_json::json!({ "to": to }))
            .await;
        assert_eq!(status, 200, "{body}");
    }

    /// Shares a private page with someone.
    pub async fn share(&self, server: &Server, page: PageId, with: &Self, role: &str) {
        sqlx::query(
            "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role, added_by)
             SELECT tree_id, workspace_id, $2, $3, $3, $4 FROM documents WHERE id = $1",
        )
        .bind(page.as_uuid())
        .bind(with.user.as_uuid())
        .bind(role)
        .bind(self.user.as_uuid())
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    }
}
