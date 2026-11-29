// SPDX-License-Identifier: AGPL-3.0-or-later

//! One authenticated call to the server's API, for the screens that only show what the server
//! says (members, invites, page access, analytics): the UI names the path, the supervisor signs
//! the request as it signs every other.

use super::Supervisor;

impl Supervisor {
    /// Sends `method` to `path` with `body` (JSON), as this device, and returns the server's
    /// JSON answer. `path` is under `api/v1/`; `ws/…` is the open workspace's
    /// `api/v1/workspaces/<id>/…`.
    pub async fn api(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let method: &'static str = match method {
            "GET" => "GET",
            "POST" => "POST",
            "PUT" => "PUT",
            "PATCH" => "PATCH",
            "DELETE" => "DELETE",
            other => return Err(format!("not a method: {other}")),
        };
        let full = match path.strip_prefix("ws/") {
            Some(rest) => self.ws_path(rest)?,
            None if path == "ws" => self.ws_path("")?.trim_end_matches('/').to_owned(),
            None if path.starts_with("api/v1/") => path.to_owned(),
            None => return Err("only the server's API can be called".to_owned()),
        };
        if full.contains("..") {
            return Err("not a path".to_owned());
        }
        let body = match body {
            Some(b) => Some(serde_json::from_str(b).map_err(|e| format!("not JSON: {e}"))?),
            None => None,
        };
        self.call::<serde_json::Value>(method, &full, body)
            .await
            .map_err(|f| f.message)
    }
}
