// SPDX-License-Identifier: AGPL-3.0-or-later

//! History: every change a document holds, when it was made, and the document as it was after
//! any of them.
//!
//! Loro keeps every change in a document's log, and Drusite saves and syncs the whole log, so a
//! page's history is already on every device that has the page. What this adds:
//!
//! - **time**: every document records the time of each change (in seconds, from the clock of
//!   the device that made it). Loro merges a writer's consecutive changes made within
//!   [`MERGE_SECONDS`] of each other into one, so a change is at most a few seconds of typing;
//! - **kind**: an edit that isn't typing (a restore, an import, an agent's edit) names itself
//!   in the change's commit message, with [`Page::label_next`] or [`Workspace::label_next`];
//! - **order**: changes sorted by Lamport time, which puts every change after the ones it
//!   depends on. So every prefix of the list is a state the document really passed through (or
//!   could have, for edits made concurrently), and [`version_after`] gives its version.
//!
//! Who made a change isn't in the change: Loro knows only the writer's peer ID, which is
//! random each time a document is loaded. The server records which person and device each peer
//! belongs to as it receives their changes.

use std::collections::{BTreeMap, HashSet};

use loro::{ContainerID, ID, LoroDoc, VersionVector};

/// Changes a writer makes within this many seconds of each other merge into one.
pub const MERGE_SECONDS: i64 = 10;

/// One change in a document's log: a run of operations by one writer, made at one time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The Loro peer that wrote it.
    pub peer: u64,
    /// Its first operation's counter.
    pub start: i32,
    /// How many operations it holds.
    pub len: u32,
    pub lamport: u32,
    /// When it was made, in Unix seconds; 0 for changes made before Drusite recorded time.
    pub time: i64,
    /// What kind of edit it was, when it wasn't typing (see [`Kind`]).
    pub message: Option<String>,
}

impl Change {
    /// The counter after its last operation.
    pub fn end(&self) -> i32 {
        self.start + self.len as i32
    }

    /// The kind of edit its commit message names.
    pub fn kind(&self) -> Kind {
        Kind::parse(self.message.as_deref())
    }
}

/// What kind of edit a change was. Stored in the change's commit message, so it syncs with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Typed, or anything else in the app.
    Edit,
    /// A version put back; its value is when that version was made (Unix seconds).
    Restore(i64),
    /// An import: `notion`, `markdown`.
    Import(String),
    /// Written from the Markdown folder.
    Folder,
    /// An agent's edit, through MCP; its value is the agent's grant (server) or `local`.
    Agent(String),
    /// A meeting's transcript or summary.
    Meeting,
}

impl Kind {
    pub fn parse(message: Option<&str>) -> Self {
        let Some(m) = message else { return Self::Edit };
        if let Some(t) = m.strip_prefix("restore:") {
            return Self::Restore(t.parse().unwrap_or(0));
        }
        if let Some(s) = m.strip_prefix("import:") {
            return Self::Import(s.to_owned());
        }
        if let Some(g) = m.strip_prefix("agent:") {
            return Self::Agent(g.to_owned());
        }
        match m {
            "folder" => Self::Folder,
            "meeting" => Self::Meeting,
            _ => Self::Edit,
        }
    }

    /// The commit message that names this kind; `None` for an ordinary edit.
    pub fn message(&self) -> Option<String> {
        match self {
            Self::Edit => None,
            Self::Restore(t) => Some(format!("restore:{t}")),
            Self::Import(s) => Some(format!("import:{s}")),
            Self::Folder => Some("folder".to_owned()),
            Self::Agent(g) => Some(format!("agent:{g}")),
            Self::Meeting => Some("meeting".to_owned()),
        }
    }
}

/// Sets a new document up to record history: the time of each change, merged as above.
pub(crate) fn configure(doc: &LoroDoc) {
    doc.set_record_timestamp(true);
    doc.set_change_merge_interval(MERGE_SECONDS);
}

/// Sets a new workspace document up to record history. Its changes never merge: one change
/// to the workspace (a rename, a property) is one change in history, and a change can't span
/// two pages' entries or a page's entry and something beside it, such as a named version.
pub(crate) fn configure_workspace(doc: &LoroDoc) {
    doc.set_record_timestamp(true);
    doc.set_change_merge_interval(-1);
}

/// Every change in `doc`'s log, oldest first (by Lamport time, then peer).
pub(crate) fn changes(doc: &LoroDoc) -> Vec<Change> {
    let mut out = Vec::new();
    let shallow = doc.shallow_since_vv();
    for (&peer, &end) in doc.oplog_vv().iter() {
        let mut counter = shallow.get(&peer).copied().unwrap_or(0);
        while counter < end {
            let Some(meta) = doc.get_change(ID::new(peer, counter)) else {
                break;
            };
            let len = u32::try_from(meta.len).unwrap_or(u32::MAX);
            out.push(Change {
                peer,
                start: meta.id.counter,
                len,
                lamport: meta.lamport,
                time: meta.timestamp,
                message: meta.message.as_deref().map(str::to_owned),
            });
            let next = meta.id.counter + len as i32;
            if next <= counter {
                break;
            }
            counter = next;
        }
    }
    out.sort_by_key(|c| (c.lamport, c.peer, c.start));
    out
}

/// The containers a change wrote to.
pub(crate) fn touched(doc: &LoroDoc, change: &Change) -> HashSet<ContainerID> {
    doc.get_changed_containers_in(ID::new(change.peer, change.start), change.len as usize)
        .into_iter()
        .collect()
}

/// The version after the first `count` changes of `changes` (sorted as [`changes`] sorts
/// them): every change up to there, and nothing after.
pub fn version_after(changes: &[Change], count: usize) -> VersionVector {
    let mut ends: BTreeMap<u64, i32> = BTreeMap::new();
    for c in &changes[..count.min(changes.len())] {
        let e = ends.entry(c.peer).or_insert(0);
        *e = (*e).max(c.end());
    }
    let mut vv = VersionVector::new();
    for (peer, end) in ends {
        vv.insert(peer, end);
    }
    vv
}

/// Whether `change` is in `version`.
pub fn includes(version: &VersionVector, change: &Change) -> bool {
    version.get(&change.peer).copied().unwrap_or(0) >= change.end()
}
