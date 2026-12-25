// SPDX-License-Identifier: AGPL-3.0-or-later

//! Publish to web, through the server: the server keeps who may publish, the links and the
//! passwords, and writes the share state into the workspace document so every device shows it.

use drusite_model::{PageId, WorkspaceId};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::Supervisor;
use super::ask::Failure;
use crate::api::{ExpiryChange, PasswordChange, ShareChange, ShareInfo};
use crate::published::ShareAsked;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerShare {
    published: bool,
    url: Option<String>,
    include_subpages: bool,
    allow_indexing: bool,
    expires_at: Option<i64>,
    expired: bool,
    has_password: bool,
    can_publish: bool,
}

impl From<ServerShare> for ShareInfo {
    fn from(s: ServerShare) -> Self {
        Self {
            published: s.published,
            url: s.url,
            include_subpages: s.include_subpages,
            allow_indexing: s.allow_indexing,
            expires_at: s.expires_at,
            expired: s.expired,
            has_password: s.has_password,
            can_publish: s.can_publish,
            available: true,
            message: None,
        }
    }
}

/// The body of a change, as the server takes it: absent keeps, `null` removes.
fn body(change: &ShareChange) -> Value {
    let mut m = Map::new();
    if let Some(v) = change.include_subpages {
        m.insert("includeSubpages".into(), json!(v));
    }
    if let Some(v) = change.allow_indexing {
        m.insert("allowIndexing".into(), json!(v));
    }
    match &change.expiry {
        Some(ExpiryChange::Set { at }) => {
            m.insert("expiresAt".into(), json!(at));
        }
        Some(ExpiryChange::Clear) => {
            m.insert("expiresAt".into(), Value::Null);
        }
        None => {}
    }
    match &change.password {
        Some(PasswordChange::Set { password }) => {
            m.insert("password".into(), json!(password));
        }
        Some(PasswordChange::Clear) => {
            m.insert("password".into(), Value::Null);
        }
        None => {}
    }
    Value::Object(m)
}

/// Words for the person when a call fails.
fn words(f: Failure) -> String {
    match f.code.as_deref() {
        Some("404" | "not_found") => {
            "This server doesn't know this page, or is older than publishing; it may need updating."
                .to_owned()
        }
        _ => f.message,
    }
}

fn share_path(ws: WorkspaceId, page: PageId, rest: &str) -> String {
    format!("api/v1/workspaces/{ws}/pages/{page}/share{rest}")
}

impl Supervisor {
    /// How a page is shared, as the server says.
    pub async fn share(&self, page: PageId) -> Result<ShareInfo, String> {
        let path = share_path(self.open_workspace()?, page, "");
        let s: ServerShare = self.call("GET", &path, None).await.map_err(words)?;
        Ok(s.into())
    }

    pub async fn publish(&self, page: PageId, change: &ShareChange) -> Result<ShareInfo, String> {
        let ws = self.open_workspace()?;
        let s: ServerShare = self
            .call("PUT", &share_path(ws, page, ""), Some(body(change)))
            .await
            .map_err(words)?;
        let asked = ShareAsked::Publish {
            include_subpages: change.include_subpages,
        };
        self.mirrored(ws, page, &s.into(), asked)
    }

    pub async fn unpublish(&self, page: PageId) -> Result<ShareInfo, String> {
        let ws = self.open_workspace()?;
        let path = share_path(ws, page, "");
        let s: ServerShare = self.call("DELETE", &path, None).await.map_err(words)?;
        self.mirrored(ws, page, &s.into(), ShareAsked::Unpublish)
    }

    pub async fn regenerate_share_link(&self, page: PageId) -> Result<ShareInfo, String> {
        let ws = self.open_workspace()?;
        let path = share_path(ws, page, "/regenerate");
        let s: ServerShare = self.call("POST", &path, None).await.map_err(words)?;
        self.mirrored(ws, page, &s.into(), ShareAsked::NewLink)
    }

    /// Lets the server's AI read the open encrypted workspace's pages when asked, or stops it
    /// (docs/phase11.md §6). Owners only; the server says no to anyone else.
    pub async fn set_server_ai(&self, enabled: bool) -> Result<(), String> {
        let ws = self.open_workspace()?;
        let path = format!("api/v1/workspaces/{ws}/server-ai");
        let _: Value = self
            .call("PUT", &path, Some(json!({ "enabled": enabled })))
            .await
            .map_err(|f| f.message)?;
        let mut core = self
            .inner
            .core
            .lock()
            .map_err(|_| "the core crashed".to_owned())?;
        core.choose_server_ai(ws, enabled).map_err(|e| e.message)
    }

    /// An owner who turned the server's AI off with an app that kept the choice only on the
    /// server: kept in the workspace now, where the server can't turn it on again. The server is
    /// asked whose choice it was, since its own configuration can say no to every workspace.
    pub(super) async fn keep_server_ai_off(&self) {
        let to_keep = self
            .inner
            .core
            .lock()
            .ok()
            .and_then(|c| c.server_ai_off_to_keep());
        let Some(ws) = to_keep else {
            return;
        };
        let path = format!("api/v1/workspaces/{ws}/embed");
        let asked: Result<Value, Failure> =
            self.call("POST", &path, Some(json!({ "texts": [] }))).await;
        if matches!(asked, Err(f) if f.code.as_deref() == Some(super::NOT_OPTED_IN))
            && let Ok(mut core) = self.inner.core.lock()
            && core.server_ai_off_to_keep() == Some(ws)
        {
            let _ = core.choose_server_ai(ws, false);
        }
    }

    /// In an end-to-end encrypted workspace, this device writes the share state into the
    /// workspace document (the server can't), and sends the page's copy (docs/phase11.md §6).
    fn mirrored(
        &self,
        ws: WorkspaceId,
        page: PageId,
        share: &ShareInfo,
        asked: ShareAsked,
    ) -> Result<ShareInfo, String> {
        let mut core = self
            .inner
            .core
            .lock()
            .map_err(|_| "the core crashed".to_owned())?;
        core.still_open(ws).map_err(|e| e.message)?;
        core.mirror_share(page, share, asked).map_err(|e| e.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_says_only_what_changes() {
        assert_eq!(body(&ShareChange::default()), json!({}));
        let all = ShareChange {
            include_subpages: Some(true),
            allow_indexing: Some(false),
            expiry: Some(ExpiryChange::Clear),
            password: Some(PasswordChange::Set {
                password: "pw12".into(),
            }),
        };
        assert_eq!(
            body(&all),
            json!({"includeSubpages": true, "allowIndexing": false, "expiresAt": null, "password": "pw12"})
        );
    }
}
