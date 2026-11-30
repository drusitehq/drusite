// SPDX-License-Identifier: AGPL-3.0-or-later

//! What agents did through the server, as this device shows it and undoes it.
//!
//! In a standard workspace the server lists each call with its summary and undoes it itself. In
//! an end-to-end encrypted workspace (docs/security/e2ee.md §6.9) it can do neither outside the
//! agent's own request: each summary is sealed with the workspace's key and opened here, and a
//! call is undone here, as an edit of this device's that syncs sealed like any other. Every
//! build of the app has this (the browser's and the phones' too), so it doesn't lean on the
//! desktop's MCP crate: the undo is the same few steps as `drusite_mcp::undo`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_crdt::VersionVector;
use drusite_model::PageId;
use serde::Deserialize;

use crate::api::{AgentCall, AgentSource, ApiError, ErrorCode, Event};
use crate::engine::{Core, patch_for};

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Invalid, message.into())
}

/// One recorded effect of a call, as the server lists it (`drusite_mcp::Effect`'s JSON).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
enum Effect {
    Page {
        page: PageId,
        before: String,
        after: String,
    },
    Workspace {
        before: String,
        after: String,
    },
    Created {
        page: PageId,
    },
}

fn version(b64: &str) -> Result<VersionVector, ApiError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| bad("a recorded version isn't base64"))?;
    VersionVector::decode(&bytes).map_err(|e| bad(format!("a recorded version: {e}")))
}

impl Core {
    /// What agents did through the server (the JSON of `GET ws/agent-activity`), as the list
    /// shows it, with an encrypted workspace's summaries opened here.
    pub fn open_server_agent_calls(&self, items: &str) -> Result<Vec<AgentCall>, ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Item {
            id: String,
            agent: String,
            tool: String,
            summary: String,
            at: i64,
            undone_at: Option<i64>,
            pages: Vec<PageId>,
            #[serde(default)]
            sealed_summary: Option<String>,
        }
        let items: Vec<Item> = serde_json::from_str(items).map_err(|e| bad(e.to_string()))?;
        Ok(items
            .into_iter()
            .map(|i| {
                let summary = match &i.sealed_summary {
                    Some(sealed) => URL_SAFE_NO_PAD
                        .decode(sealed.trim_end_matches('='))
                        .ok()
                        .zip(i.id.parse::<uuid::Uuid>().ok())
                        .and_then(|(s, id)| crate::e2ee::open_agent_summary(&self.store, &id, &s))
                        .unwrap_or_else(|| {
                            "Changed this encrypted workspace (this device can't read what yet)"
                                .to_owned()
                        }),
                    None => i.summary,
                };
                AgentCall {
                    id: i.id,
                    source: AgentSource::Server,
                    agent: i.agent,
                    tool: i.tool,
                    summary,
                    at: i.at,
                    undone_at: i.undone_at,
                    pages: i.pages,
                }
            })
            .collect())
    }

    /// Undoes an agent's call through the server in an encrypted workspace, here: the server
    /// can't open the workspace outside the agent's own request. Whatever changed since stays.
    /// `effects` is the call's, as the server lists them.
    pub fn undo_sealed_agent_call(&mut self, _tool: String, effects: &str) -> Result<(), ApiError> {
        let effects: Vec<Effect> = serde_json::from_str(effects).map_err(|e| bad(e.to_string()))?;
        let ws_before = self.workspace.version();
        for effect in &effects {
            match effect {
                Effect::Page {
                    page,
                    before,
                    after,
                } => {
                    let (before, after) = (version(before)?, version(after)?);
                    // Reverted on a copy; the update it makes goes in as an edit from elsewhere.
                    let mut copy = match self.open.get(page) {
                        Some(open) => drusite_crdt::Page::load(&open.page.export_snapshot()?)?,
                        None => self.store.load_page(*page)?.0,
                    };
                    let at = copy.version();
                    copy.revert_change(&before, &after)?;
                    let update = copy.export_updates(&at)?;
                    if let Some(open) = self.open.get_mut(page) {
                        let patch = open.page.import(&update)?;
                        self.store.save_page(&open.page, &mut open.at)?;
                        let view = patch_for(&open.page, &patch.updated, &patch.removed)?;
                        if !view.is_empty() {
                            (self.events)(Event::PageChanged {
                                page: *page,
                                patch: view,
                            });
                        }
                    } else {
                        let (mut doc, mut at) = self.store.load_page(*page)?;
                        doc.import(&update)?;
                        self.store.save_page(&doc, &mut at)?;
                    }
                    self.changed(*page.as_uuid());
                }
                Effect::Workspace { before, after } => {
                    self.workspace
                        .revert_change(&version(before)?, &version(after)?)?;
                }
                Effect::Created { page } => {
                    if !self.workspace.is_trashed(*page)? {
                        self.workspace.trash_page(*page, crate::trash::now_ms())?;
                    }
                }
            }
        }
        if self.workspace.version() != ws_before {
            self.save_workspace()?;
        }
        (self.events)(Event::AgentsChanged);
        Ok(())
    }
}
