// SPDX-License-Identifier: AGPL-3.0-or-later

//! What agents did through the server, as this device shows it and undoes it.
//!
//! In a standard workspace the server lists each call with its summary and undoes it itself. In
//! an end-to-end encrypted workspace (docs/security/e2ee.md §6.9) it can do neither outside the
//! agent's own request: each summary, and what the call changed, is sealed with the workspace's key
//! and opened here, and a call is undone here, as an edit of this device's that syncs sealed like
//! any other. Every
//! build of the app has this (the browser's and the phones' too), so it doesn't lean on the
//! desktop's MCP crate: the undo is the same few steps as `drusite_mcp::undo`.

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_crdt::VersionVector;
use drusite_crdt::history::Change;
use drusite_model::PageId;
use serde::Deserialize;

use crate::api::{AgentCall, AgentSource, ApiError, ErrorCode, Event};
use crate::engine::{Core, patch_for};

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Invalid, message.into())
}

/// One recorded effect of a call (`drusite_mcp::Effect`'s JSON).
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

/// How far from a call's own time (in its ID) what it changed may have been made. The server makes
/// both with one clock, moments apart.
const AROUND_SECONDS: i64 = 120;

/// When the call `id` was made, in Unix seconds: its ID says, and its sealed summary only opens
/// with that ID.
fn made_at(id: &uuid::Uuid) -> Option<i64> {
    let (seconds, _) = id.get_timestamp()?.to_unix();
    i64::try_from(seconds).ok()
}

/// Whether every change after `before` and up to `after` was made around `at`, by a writer other
/// than this device (`own`).
fn made_around(
    changes: &[Change],
    before: &VersionVector,
    after: &VersionVector,
    at: i64,
    own: &HashSet<u64>,
) -> bool {
    let counter = |v: &VersionVector, peer: u64| v.get(&peer).copied().unwrap_or(0);
    changes
        .iter()
        .filter(|c| c.end() > counter(before, c.peer) && c.start < counter(after, c.peer))
        .all(|c| (c.time - at).abs() <= AROUND_SECONDS && !own.contains(&c.peer))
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
                    Some(sealed) => {
                        i.id.parse()
                            .ok()
                            .and_then(|id| self.open_summary(&id, sealed))
                            .unwrap_or_else(|| {
                                "Changed this encrypted workspace (this device can't read what yet)"
                                    .to_owned()
                            })
                    }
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

    /// The summary of call `id` in the open encrypted workspace, if it was sealed with that
    /// workspace's key for that call.
    fn open_summary(&self, id: &uuid::Uuid, sealed: &str) -> Option<String> {
        crate::e2ee::open_agent_summary(&self.store, id, &self.sealed_here(sealed)?)
    }

    /// The bytes of something sealed about an agent's call, if it's with the open workspace's key.
    fn sealed_here(&self, sealed: &str) -> Option<Vec<u8>> {
        let sealed = URL_SAFE_NO_PAD.decode(sealed.trim_end_matches('=')).ok()?;
        let (container, _) = drusite_e2ee::token::summary_key_of(&sealed).ok()?;
        (container == *self.workspace.id().as_uuid().as_bytes()).then_some(sealed)
    }

    /// The writers of `doc` that were this device.
    fn own_writers(&self, doc: &str) -> HashSet<u64> {
        let peers = self.store.peers(doc).unwrap_or_default();
        let own = peers.into_iter().filter(|(_, author)| author == "own");
        own.map(|(peer, _)| peer).collect()
    }

    /// The change that listed `page`, and whether this device made it.
    fn listed_by(&self, page: PageId) -> Result<Option<(Change, bool)>, ApiError> {
        let entry = self.workspace.entry_containers(page)?;
        let first = self
            .workspace
            .entry_changes(page)?
            .into_iter()
            .find(|c| self.workspace.entry_change_touches(Some(page), c, &entry));
        let doc = self
            .workspace
            .tree_of(page)
            .unwrap_or_else(|| self.workspace.id());
        let own = self.own_writers(&doc.to_string());
        Ok(first.map(|c| {
            let here = own.contains(&c.peer);
            (c, here)
        }))
    }

    /// Whether what `effect` names is something an agent's call made `at` could have changed: made
    /// then, and not by this device.
    fn could_be_of_call(&self, effect: &Effect, at: i64) -> Result<bool, ApiError> {
        Ok(match effect {
            Effect::Page {
                page,
                before,
                after,
            } => {
                let changes = match self.open.get(page) {
                    Some(open) => open.page.changes()?,
                    None => self.store.load_page(*page)?.0.changes()?,
                };
                let mut own = self.own_writers(&page.to_string());
                // What a page made here started with was written here.
                if self.listed_by(*page)?.is_some_and(|(_, here)| here) {
                    own.extend(changes.first().map(|c| c.peer));
                }
                made_around(&changes, &version(before)?, &version(after)?, at, &own)
            }
            Effect::Workspace { before, after } => made_around(
                &self.workspace.changes()?,
                &version(before)?,
                &version(after)?,
                at,
                &self.own_writers(&self.workspace.id().to_string()),
            ),
            Effect::Created { page } => self
                .listed_by(*page)?
                .is_some_and(|(c, here)| !here && (c.time - at).abs() <= AROUND_SECONDS),
        })
    }

    /// What call `id` changed in the open encrypted workspace, if it was sealed with that
    /// workspace's key for that call.
    fn open_effects(&self, id: &uuid::Uuid, sealed: &str) -> Option<Vec<Effect>> {
        let sealed = self.sealed_here(sealed)?;
        serde_json::from_str(&crate::e2ee::open_agent_effects(&self.store, id, &sealed)?).ok()
    }

    /// Undoes an agent's call through the server in an encrypted workspace, here: the server
    /// can't open the workspace outside the agent's own request. Whatever changed since stays.
    /// The server isn't trusted with what to undo: that was sealed with the workspace's key while
    /// the agent's request ran (`sealed_effects`), and is only taken for that call. A server that
    /// kept the key from such a request still gains nothing much: what's named must have been made
    /// at that call's time, and not here.
    pub fn undo_sealed_agent_call(
        &mut self,
        id: &str,
        sealed_effects: Option<&str>,
    ) -> Result<(), ApiError> {
        let refused = || {
            bad(
                "This device can't confirm what the agent changed, so it won't undo it. Restore \
                 the page from its version history instead.",
            )
        };
        let id = id.parse::<uuid::Uuid>().map_err(|_| refused())?;
        let effects = sealed_effects
            .and_then(|s| self.open_effects(&id, s))
            .ok_or_else(refused)?;
        let at = made_at(&id).ok_or_else(refused)?;
        for effect in &effects {
            if !self.could_be_of_call(effect, at)? {
                return Err(refused());
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_changed_only_what_was_made_when_it_was() {
        let change = |peer, start, time| Change {
            peer,
            start,
            len: 10,
            lamport: 0,
            time,
            message: None,
        };
        // Someone typed long ago (1), the agent wrote (2), then this device did (3).
        let changes = [
            change(1, 0, 1_000),
            change(2, 0, 9_000),
            change(3, 0, 9_010),
        ];
        let at = |ends: &[(u64, i32)]| {
            let mut v = VersionVector::default();
            for (peer, end) in ends {
                v.insert(*peer, *end);
            }
            v
        };
        let own = HashSet::from([3]);
        let around = |before: &[(u64, i32)], after: &[(u64, i32)], when| {
            made_around(&changes, &at(before), &at(after), when, &own)
        };
        assert!(around(&[(1, 10)], &[(1, 10), (2, 10)], 9_001));
        // What was typed before, a part of it, or what this device wrote since.
        assert!(!around(&[], &[(1, 10), (2, 10)], 9_001));
        assert!(!around(&[(1, 4)], &[(1, 10), (2, 10)], 9_001));
        assert!(!around(&[(1, 10)], &[(1, 10), (2, 10), (3, 10)], 9_001));
        // Another call's.
        assert!(!around(&[(1, 10)], &[(1, 10), (2, 10)], 20_000));
    }
}
