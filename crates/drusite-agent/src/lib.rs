// SPDX-License-Identifier: AGPL-3.0-or-later

//! The agent device (docs/phase11.md §6.4): a headless Drusite, `drusite agent`, that runs
//! wherever an agent runs (a container beside an agent in a cluster, a home server, a laptop),
//! holds keys for what its person gave it, and serves the same MCP tools as the server's `/mcp`
//! for their end-to-end encrypted workspaces.
//!
//! - `drusite agent enroll <server> --code ABCDE-FGHJK`: spends the one-time code from
//!   Settings → Agents, then waits for its person to approve it by comparing six digits.
//! - `drusite agent run --address https://agents.example.com`: syncs what it was given and
//!   serves MCP at `<address>/mcp`, for agents that sign in through the Drusite server.
//!
//! Its stores are encrypted like any device's, with a key from `--store-key-file` or
//! `DRUSITE_AGENT_STORE_KEY` (64 hex digits). `enroll` makes one in the data folder if neither is
//! given.

pub mod cli;
pub mod enroll;
mod http;
mod notes;
pub mod run;
mod serve;

use std::path::Path;

use drusite_core::StoreKey;
use serde::{Deserialize, Serialize};
use url::Url;

/// What an enrolled agent device knows about itself, in its data folder (nothing secret: its
/// keys and its sign-in are in its encrypted store).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Enrolled {
    pub server: Url,
    pub agent_device: uuid::Uuid,
    pub user: uuid::Uuid,
    pub name: String,
    pub workspaces: Vec<drusite_model::WorkspaceId>,
    pub write: bool,
}

pub const ENROLLED: &str = "agent.json";
const KEY_FILE: &str = "store.key";

pub fn enrolled(data: &Path) -> Result<Enrolled, String> {
    let text = std::fs::read_to_string(data.join(ENROLLED)).map_err(|_| {
        format!(
            "{} isn't an enrolled agent device: run `drusite agent enroll` first",
            data.display()
        )
    })?;
    serde_json::from_str(&text).map_err(|e| format!("{ENROLLED} doesn't read: {e}"))
}

/// The stores' key: from the environment, a file named, or (when `make`) one made in the data
/// folder.
pub fn store_key(data: &Path, file: Option<&Path>, make: bool) -> Result<StoreKey, String> {
    if let Ok(hex) = std::env::var("DRUSITE_AGENT_STORE_KEY") {
        return StoreKey::from_hex(&hex).map_err(|e| e.to_string());
    }
    let path = file.map_or_else(|| data.join(KEY_FILE), Path::to_path_buf);
    match std::fs::read_to_string(&path) {
        Ok(hex) => StoreKey::from_hex(&hex).map_err(|e| e.to_string()),
        Err(_) if make && file.is_none() => {
            let key = StoreKey::generate().map_err(|e| e.to_string())?;
            std::fs::create_dir_all(data).map_err(|e| e.to_string())?;
            write_private(&path, key.to_hex().as_bytes())?;
            eprintln!(
                "Made a store key in {}. Keep it safe, or give it in DRUSITE_AGENT_STORE_KEY \
                 instead.",
                path.display()
            );
            Ok(key)
        }
        Err(e) => Err(format!("can't read the store key {}: {e}", path.display())),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}
