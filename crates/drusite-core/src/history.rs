// SPDX-License-Identifier: AGPL-3.0-or-later

//! Version history of a page: its versions, who made them and when, what changed, and putting
//! one back.
//!
//! A page's history is its page document's changes plus the changes to its entry in the
//! workspace document (its title, properties, row values, or a database's columns and views),
//! merged into one timeline by time. A **version** is a run of that timeline by one person, of
//! one kind, with no gap longer than the window chosen ("Group by"). Its state is everything up
//! to its last change: the page document's prefix and the workspace document's.
//!
//! A version's ID is those two states, as encoded Loro version vectors, so it stays meaningful
//! however history grows around it.

use std::collections::{BTreeMap, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_crdt::history::{Change, Kind};
use drusite_crdt::{Entry, NamedVersion, Page, VersionVector, Workspace, own_key, own_value_key};
use drusite_model::{Block, BlockId, BlockKind, PageId};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::api::{ApiError, ErrorCode, Event};
use crate::engine::Core;

/// Who made a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Author {
    pub name: String,
    pub email: Option<String>,
    /// The device, when known ("MacBook", "This device").
    pub device: Option<String>,
    /// This account.
    pub you: bool,
    /// An agent acting for the person: its name.
    pub agent: Option<String>,
}

impl Author {
    /// Who this device acts as.
    fn this_device(core: &Core) -> Self {
        let me = core.me();
        Self {
            name: me
                .as_ref()
                .map_or_else(|| "You".to_owned(), |p| p.name.clone()),
            email: me.and_then(|p| p.email),
            device: Some("This device".to_owned()),
            you: true,
            agent: None,
        }
    }

    fn someone_else() -> Self {
        Self {
            name: "Someone on another device".to_owned(),
            email: None,
            device: None,
            you: false,
            agent: None,
        }
    }

    /// What two changes must share to be one version: the same person, and the same agent.
    fn key(&self) -> (String, Option<String>) {
        (
            self.email.clone().unwrap_or_else(|| self.name.clone()),
            self.agent.clone(),
        )
    }
}

/// What kind of version it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum VersionKind {
    Edit,
    /// The page's first version.
    Created,
    /// A version put back: when that version was made, in Unix seconds.
    Restore {
        #[specta(type = u32)]
        from: f64,
    },
    /// Imported: `notion`, `markdown`.
    Import {
        source: String,
    },
    /// Edited in the Markdown folder.
    Folder,
    /// An agent's edit.
    Agent,
    /// A meeting's transcript or summary.
    Meeting,
    /// Changes made before Drusite recorded history: no time, no person.
    Earlier,
}

/// A version someone named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VersionName {
    pub name: String,
    pub by: String,
}

/// One version in the list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HistoryVersion {
    pub id: String,
    /// When its last change was made, in Unix seconds; 0 when that isn't known.
    #[specta(type = u32)]
    pub at: f64,
    pub author: Option<Author>,
    /// The devices its changes came from, when more than one or not this one.
    pub devices: Vec<String>,
    pub kind: VersionKind,
    pub named: Option<VersionName>,
    /// The page as it is now.
    pub current: bool,
    /// How many changes it holds.
    pub changes: u32,
}

/// How a block differs from the version before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BlockStatus {
    Same,
    Added,
    Removed,
    Changed,
    Moved,
}

/// A run of a block's text, and whether it was inserted or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffSpan {
    pub text: String,
    /// `same`, `ins` or `del`.
    pub op: String,
}

/// A block of a version, as shown with its changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VersionBlock {
    pub id: BlockId,
    pub kind: BlockKind,
    pub indent: u8,
    pub status: BlockStatus,
    /// What kind it was before, if that changed.
    pub was_kind: Option<BlockKind>,
    pub spans: Vec<DiffSpan>,
}

/// A property (or a database's column, view or row value) that changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FieldChange {
    /// What changed, in words ("Status", "The column Priority").
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// A version as it looked, with what changed highlighted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VersionView {
    pub id: String,
    pub title: String,
    /// The title before, when it changed.
    pub old_title: Option<String>,
    pub fields: Vec<FieldChange>,
    pub blocks: Vec<VersionBlock>,
    /// On a canvas: its shapes at this version, and those that were there before and aren't
    /// now (`removed`), each marked with how it changed.
    pub shapes: Vec<VersionShape>,
    /// How many changes are highlighted: changed blocks or shapes, the title and fields.
    pub changes: u32,
}

/// A canvas's shape in a version, and how it differs from the version before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VersionShape {
    pub shape: drusite_model::canvas::Shape,
    /// `same`, `added`, `changed` or `removed`.
    pub status: BlockStatus,
}

/// The list of versions, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub versions: Vec<HistoryVersion>,
}

/// One change of the timeline, and the state after it.
struct Step {
    change: Change,
    /// It's a change to the page's entry, in the document that lists the page.
    of_entry: bool,
    /// After it: how many of the page's changes, and of the workspace's.
    page_n: usize,
    ws_n: usize,
}

/// A page's history, read once for the list, a version, or a restore.
struct Timeline {
    page_changes: Vec<Change>,
    ws_changes: Vec<Change>,
    steps: Vec<Step>,
}

impl Timeline {
    fn read(page: &Page, ws: &Workspace, id: PageId) -> Result<Self, ApiError> {
        let page_changes = page.changes()?;
        // The document that lists the page: the workspace's, or its restricted tree's.
        let ws_changes = ws.entry_changes(id)?;
        let mine = ws.entry_containers(id)?;
        let entry: Vec<usize> = ws_changes
            .iter()
            .enumerate()
            .filter(|(_, c)| ws.entry_change_touches(Some(id), c, &mine))
            .map(|(i, _)| i)
            .collect();
        // Merge the two by time, keeping each one's own order.
        let first_ws = entry.first().map_or(ws_changes.len(), |i| i + 1);
        let mut steps = Vec::with_capacity(page_changes.len() + entry.len());
        let (mut p, mut w) = (0, 0);
        let mut ws_n = first_ws;
        while p < page_changes.len() || w < entry.len() {
            let take_page = match (page_changes.get(p), entry.get(w)) {
                (Some(pc), Some(&wi)) => pc.time <= ws_changes[wi].time,
                (Some(_), None) => true,
                _ => false,
            };
            if take_page {
                p += 1;
                steps.push(Step {
                    change: page_changes[p - 1].clone(),
                    of_entry: false,
                    page_n: p,
                    ws_n,
                });
            } else {
                let wi = entry[w];
                w += 1;
                ws_n = ws_n.max(wi + 1);
                steps.push(Step {
                    change: ws_changes[wi].clone(),
                    of_entry: true,
                    page_n: p,
                    ws_n,
                });
            }
        }
        Ok(Self {
            page_changes,
            ws_changes,
            steps,
        })
    }
}

/// The versions after more and more of a document's changes, each made from the one before: a long
/// history isn't gone over again for every version in it.
struct Running<'a> {
    changes: &'a [Change],
    count: usize,
    version: VersionVector,
}

impl<'a> Running<'a> {
    fn new(changes: &'a [Change]) -> Self {
        Self {
            changes,
            count: 0,
            version: VersionVector::new(),
        }
    }

    /// The version after the first `count` changes, which is at least as many as last time.
    fn after(&mut self, count: usize) -> VersionVector {
        let count = count.min(self.changes.len());
        for c in self.changes.get(self.count..count).unwrap_or_default() {
            let end = self.version.get(&c.peer).copied().unwrap_or(0);
            self.version.insert(c.peer, end.max(c.end()));
        }
        self.count = self.count.max(count);
        self.version.clone()
    }
}

pub(crate) fn encode_id(page: &VersionVector, ws: &VersionVector) -> String {
    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(page.encode()),
        URL_SAFE_NO_PAD.encode(ws.encode())
    )
}

pub(crate) fn decode_id(id: &str) -> Result<(VersionVector, VersionVector), ApiError> {
    let bad = || ApiError::new(ErrorCode::Invalid, "That isn't a version of this page.");
    let (p, w) = id.split_once('.').ok_or_else(bad)?;
    let p = URL_SAFE_NO_PAD.decode(p).map_err(|_| bad())?;
    let w = URL_SAFE_NO_PAD.decode(w).map_err(|_| bad())?;
    Ok((
        VersionVector::decode(&p).map_err(|_| bad())?,
        VersionVector::decode(&w).map_err(|_| bad())?,
    ))
}

/// A Kind as the list shows it.
fn version_kind(kind: &Kind) -> VersionKind {
    match kind {
        Kind::Edit => VersionKind::Edit,
        Kind::Restore(t) => VersionKind::Restore { from: *t as f64 },
        Kind::Import(s) => VersionKind::Import { source: s.clone() },
        Kind::Folder => VersionKind::Folder,
        Kind::Agent(_) => VersionKind::Agent,
        Kind::Meeting => VersionKind::Meeting,
    }
}

impl Core {
    /// Runs `f` with page `id`'s document, loading it if it isn't open.
    pub(crate) fn with_page<T>(
        &mut self,
        id: PageId,
        f: impl FnOnce(&mut Self, &Page) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        self.workspace.title(id)?;
        if let Some(open) = self.open.remove(&id) {
            let out = f(self, &open.page);
            self.open.insert(id, open);
            return out;
        }
        let (page, _) = self.store.load_page(id)?;
        f(self, &page)
    }

    /// Records the writers this device's copies of `doc` write as, so history says "you".
    pub(crate) fn own_peer(&mut self, doc: &str, peer: u64) {
        let _ = self.store.set_peers(doc, &[(peer, "own".to_owned())]);
    }

    /// Who each writer of these documents is, as far as this device knows. A writer's number is
    /// theirs in one document only: where two have it, the first document's counts.
    pub(crate) fn authors(&self, docs: &[String]) -> HashMap<u64, Author> {
        let mine = Author::this_device(self);
        let mut out = HashMap::new();
        for doc in docs {
            for (peer, json) in self.store.peers(doc).unwrap_or_default() {
                let author = if json == "own" {
                    mine.clone()
                } else {
                    match serde_json::from_str::<Author>(&json) {
                        Ok(mut a) => {
                            a.you = a.you
                                || (a.email.is_some()
                                    && a.email == mine.email
                                    && a.agent.is_none());
                            a
                        }
                        Err(_) => continue,
                    }
                };
                out.entry(peer).or_insert(author);
            }
        }
        out
    }

    /// The page's versions, newest first, grouped by `window` seconds (0: every change).
    pub(crate) fn page_history(&mut self, id: PageId, window: u32) -> Result<History, ApiError> {
        // The document that lists the page: the workspace's, or its restricted tree's.
        let entry_doc = self
            .workspace
            .tree_of(id)
            .unwrap_or_else(|| self.workspace.id())
            .to_string();
        let signed_out = self.store.account().ok().flatten().is_none() && self.me().is_none();
        let of_page = self.authors(&[id.to_string()]);
        let of_entry = self.authors(&[entry_doc]);
        let named = self.workspace.named_versions(id)?;
        let this = Author::this_device(self);
        self.with_page(id, |core, page| {
            let timeline = Timeline::read(page, &core.workspace, id)?;
            let author_of = |s: &Step| -> Author {
                let authors = if s.of_entry { &of_entry } else { &of_page };
                match authors.get(&s.change.peer) {
                    Some(a) => a.clone(),
                    None if signed_out => this.clone(),
                    None => Author::someone_else(),
                }
            };
            // Group the steps into versions.
            struct Group {
                last: usize,
                author: Option<Author>,
                devices: Vec<String>,
                kind: VersionKind,
                changes: u32,
                time: i64,
            }
            let mut groups: Vec<Group> = Vec::new();
            for (i, step) in timeline.steps.iter().enumerate() {
                let c = &step.change;
                let earlier = c.time == 0;
                let mut author = (!earlier).then(|| author_of(step));
                let mut kind = if earlier {
                    VersionKind::Earlier
                } else {
                    version_kind(&c.kind())
                };
                if let (Some(a), Kind::Agent(name)) = (author.as_mut(), c.kind()) {
                    if a.agent.is_none() {
                        a.agent = Some(if name == "local" {
                            "An agent on this device".to_owned()
                        } else {
                            "An agent".to_owned()
                        });
                    }
                    kind = VersionKind::Agent;
                }
                let device = author.as_ref().and_then(|a| a.device.clone());
                // A step that leaves the state as it was (its change was merged into one before
                // it) belongs to the version before.
                let unchanged = i > 0
                    && timeline.steps[i - 1].page_n == step.page_n
                    && timeline.steps[i - 1].ws_n == step.ws_n;
                if unchanged && let Some(g) = groups.last_mut() {
                    g.last = i;
                    continue;
                }
                if let Some(g) = groups.last_mut() {
                    let same_who =
                        g.author.as_ref().map(Author::key) == author.as_ref().map(Author::key);
                    let same_kind =
                        std::mem::discriminant(&g.kind) == std::mem::discriminant(&kind);
                    let close = earlier || (window > 0 && c.time - g.time <= i64::from(window));
                    if same_who && same_kind && close {
                        g.last = i;
                        g.changes += 1;
                        g.time = g.time.max(c.time);
                        if let Some(d) = device
                            && !g.devices.contains(&d)
                        {
                            g.devices.push(d);
                        }
                        continue;
                    }
                }
                groups.push(Group {
                    last: i,
                    author,
                    devices: device.into_iter().collect(),
                    kind,
                    changes: 1,
                    time: c.time,
                });
            }
            // A named version goes on the first version that holds all of it. (Loro can merge
            // a writer's changes made in the same second, so a boundary may move by that much.)
            let mut page_at = Running::new(&timeline.page_changes);
            let mut ws_at = Running::new(&timeline.ws_changes);
            let states: Vec<(VersionVector, VersionVector)> = groups
                .iter()
                .map(|g| {
                    let step = &timeline.steps[g.last];
                    (page_at.after(step.page_n), ws_at.after(step.ws_n))
                })
                .collect();
            let mut names: HashMap<usize, VersionName> = HashMap::new();
            for v in named.iter().rev() {
                let Ok((p, w)) = decode_id(&v.version) else {
                    continue;
                };
                // Each holds all of the one before it.
                let n =
                    states.partition_point(|(sp, sw)| !(sp.includes_vv(&p) && sw.includes_vv(&w)));
                if n < states.len() {
                    names.insert(
                        n,
                        VersionName {
                            name: v.name.clone(),
                            by: v.by.clone(),
                        },
                    );
                }
            }
            let total = groups.len();
            let mut versions: Vec<HistoryVersion> = groups
                .into_iter()
                .enumerate()
                .map(|(n, g)| {
                    let id = encode_id(&states[n].0, &states[n].1);
                    let kind = if n == 0 && matches!(g.kind, VersionKind::Edit) {
                        VersionKind::Created
                    } else {
                        g.kind
                    };
                    let devices =
                        if g.devices.len() > 1 || g.devices.iter().any(|d| d != "This device") {
                            g.devices
                        } else {
                            Vec::new()
                        };
                    HistoryVersion {
                        named: names.remove(&n),
                        id,
                        at: g.time as f64,
                        author: g.author,
                        devices,
                        kind,
                        current: n + 1 == total,
                        changes: g.changes,
                    }
                })
                .collect();
            versions.reverse();
            Ok(History { versions })
        })
    }

    /// Version `version` of the page, compared with `compare` (by default, the version before
    /// it in `window`'s grouping; the page's first version is compared with nothing).
    pub(crate) fn page_version(
        &mut self,
        id: PageId,
        version: &str,
        compare: Option<&str>,
    ) -> Result<VersionView, ApiError> {
        let (pv, wv) = decode_id(version)?;
        let base = match compare {
            Some(c) => Some(decode_id(c)?),
            None => None,
        };
        let names = self.field_names(id);
        self.with_page(id, |core, page| {
            let at_page = page.fork_at(&pv)?;
            let canvas = at_page.is_canvas();
            let blocks = at_page.blocks()?;
            let shapes_now = if canvas {
                at_page.shapes()?
            } else {
                Vec::new()
            };
            let entry = core.workspace.entry_at(id, &wv)?.unwrap_or_else(|| Entry {
                title: String::new(),
                keys: BTreeMap::new(),
            });
            let (old_blocks, old_shapes, old_entry) = match &base {
                Some((bp, bw)) => {
                    let old = page.fork_at(bp)?;
                    let shapes = if canvas { old.shapes()? } else { Vec::new() };
                    (old.blocks()?, shapes, core.workspace.entry_at(id, bw)?)
                }
                None => (Vec::new(), Vec::new(), None),
            };
            // A canvas's text is shown in its shapes, not as blocks.
            let blocks = if canvas {
                Vec::new()
            } else {
                diff_blocks(&old_blocks, &blocks, base.is_some())
            };
            let shapes = diff_shapes(&old_shapes, shapes_now, base.is_some());
            let old_title = old_entry
                .as_ref()
                .map(|e| e.title.clone())
                .filter(|t| *t != entry.title);
            let fields = old_entry
                .as_ref()
                .map(|old| diff_fields(old, &entry, &names))
                .unwrap_or_default();
            let changes = blocks
                .iter()
                .filter(|b| b.status != BlockStatus::Same)
                .count()
                + shapes
                    .iter()
                    .filter(|s| s.status != BlockStatus::Same)
                    .count()
                + fields.len()
                + usize::from(old_title.is_some());
            Ok(VersionView {
                id: version.to_owned(),
                title: entry.title,
                old_title,
                fields,
                blocks,
                shapes,
                changes: u32::try_from(changes).unwrap_or(u32::MAX),
            })
        })
    }

    /// Puts the page back to `version`, as a new edit, and saves it.
    pub(crate) fn restore_version(
        &mut self,
        id: PageId,
        version: &str,
        made: i64,
    ) -> Result<(), ApiError> {
        let (pv, wv) = decode_id(version)?;
        let kind = Kind::Restore(made);
        let old = self.workspace.entry_at(id, &wv)?;
        // The page's text.
        let doc = id.to_string();
        if let Some(open) = self.open.get_mut(&id) {
            let patch = open.page.restore(&pv, &kind)?;
            self.store.save_page(&open.page, &mut open.at)?;
            let peer = open.page.changes()?.last().map(|c| c.peer);
            if !patch.is_empty() {
                let view = self.view_of(id)?;
                (self.events)(Event::PageReloaded {
                    view,
                    reason: "restored".to_owned(),
                });
            }
            if let Some(p) = peer {
                self.own_peer(&doc, p);
            }
        } else {
            let (mut page, mut at) = self.store.load_page(id)?;
            page.restore(&pv, &kind)?;
            self.store.save_page(&page, &mut at)?;
            if let Some(p) = page.changes()?.last().map(|c| c.peer) {
                self.own_peer(&doc, p);
            }
        }
        self.changed(*id.as_uuid());
        // Its title and properties.
        if let Some(old) = old {
            self.workspace.restore_entry(id, &old, &kind)?;
            self.save_workspace()?;
        }
        Ok(())
    }

    /// Names version `version` of the page, or takes its name away.
    pub(crate) fn name_version(
        &mut self,
        id: PageId,
        version: &str,
        name: Option<String>,
    ) -> Result<(), ApiError> {
        decode_id(version)?;
        // The key is short and stable: a hash of the version's ID.
        let key = format!("{:016x}", fnv(version.as_bytes()));
        let named = match name.map(|n| n.trim().chars().take(80).collect::<String>()) {
            Some(n) if !n.is_empty() => Some(NamedVersion {
                id: key.clone(),
                name: n,
                version: version.to_owned(),
                by: self
                    .me()
                    .and_then(|p| p.email)
                    .unwrap_or_else(|| "You".to_owned()),
                at: crate::trash::now_ms() / 1000,
            }),
            _ => None,
        };
        self.workspace.name_version(id, &key, named.as_ref())?;
        self.save_workspace()
    }

    /// Names for an entry's keys: its properties and their options, and a database's columns and
    /// views.
    fn field_names(&self, id: PageId) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for p in self.workspace.properties(id).unwrap_or_default() {
            for o in self.workspace.own_options(id, &p.name).unwrap_or_default() {
                out.insert(format!("option:{}", o.id), o.name);
            }
        }
        let db = if self.workspace.is_database(id) {
            Some(id)
        } else {
            self.workspace.database_of(id)
        };
        if let Some(db) = db
            && let Ok(schema) = self.workspace.schema(db)
        {
            for p in &schema.properties {
                out.insert(format!("prop:{}", p.id), p.name.clone());
                for o in &p.options {
                    out.insert(format!("option:{}", o.id), o.name.clone());
                }
            }
            for v in &schema.views {
                out.insert(format!("view:{}", v.id), v.name.clone());
            }
        }
        out
    }

    fn view_of(&self, id: PageId) -> Result<crate::api::PageView, ApiError> {
        let open = self
            .open
            .get(&id)
            .ok_or_else(|| ApiError::new(ErrorCode::PageNotOpen, "That page isn't open."))?;
        Ok(crate::api::PageView {
            id,
            title: self.workspace.title(id)?,
            blocks: open.page.blocks()?,
            shapes: open.page.shapes()?,
        })
    }
}

/// A canvas's shapes at a version against the version before: each marked, and the ones that
/// went added as `removed`. With nothing to compare to (the first version), nothing is marked.
fn diff_shapes(
    old: &[drusite_model::canvas::Shape],
    new: Vec<drusite_model::canvas::Shape>,
    compared: bool,
) -> Vec<VersionShape> {
    let before: HashMap<_, _> = old.iter().map(|s| (s.id, s)).collect();
    let mut out: Vec<VersionShape> = new
        .into_iter()
        .map(|s| {
            let status = match before.get(&s.id) {
                _ if !compared => BlockStatus::Same,
                None => BlockStatus::Added,
                Some(o) if **o == s => BlockStatus::Same,
                Some(_) => BlockStatus::Changed,
            };
            VersionShape { shape: s, status }
        })
        .collect();
    if compared {
        let now: std::collections::HashSet<_> = out.iter().map(|v| v.shape.id).collect();
        out.extend(
            old.iter()
                .filter(|s| !now.contains(&s.id))
                .map(|s| VersionShape {
                    shape: s.clone(),
                    status: BlockStatus::Removed,
                }),
        );
    }
    out
}

/// A small, stable hash (FNV-1a) for short keys.
fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Compares two versions' blocks. With no base (`compared` false), nothing is highlighted.
pub(crate) fn diff_blocks(old: &[Block], new: &[Block], compared: bool) -> Vec<VersionBlock> {
    let same = |b: &Block| VersionBlock {
        id: b.id,
        kind: b.kind.clone(),
        indent: b.indent,
        status: BlockStatus::Same,
        was_kind: None,
        spans: vec![DiffSpan {
            text: shown(b),
            op: "same".to_owned(),
        }],
    };
    if !compared {
        return new.iter().map(same).collect();
    }
    let olds: HashMap<BlockId, &Block> = old.iter().map(|b| (b.id, b)).collect();
    let news: std::collections::HashSet<BlockId> = new.iter().map(|b| b.id).collect();
    // Blocks kept in the same order are those on the longest common run of IDs; the rest moved.
    let old_ids: Vec<BlockId> = old
        .iter()
        .map(|b| b.id)
        .filter(|i| news.contains(i))
        .collect();
    let new_ids: Vec<BlockId> = new
        .iter()
        .map(|b| b.id)
        .filter(|i| olds.contains_key(i))
        .collect();
    let stayed: std::collections::HashSet<BlockId> =
        similar::capture_diff_slices(similar::Algorithm::Myers, &old_ids, &new_ids)
            .iter()
            .filter_map(|op| match op {
                similar::DiffOp::Equal { new_index, len, .. } => {
                    Some(*new_index..*new_index + *len)
                }
                _ => None,
            })
            .flatten()
            .map(|i| new_ids[i])
            .collect();

    let mut out = Vec::new();
    // Removed blocks go after the block that was before them, where they were.
    let mut removed_after: HashMap<Option<BlockId>, Vec<&Block>> = HashMap::new();
    let mut prev: Option<BlockId> = None;
    for b in old {
        if !news.contains(&b.id) {
            removed_after.entry(prev).or_default().push(b);
        } else {
            prev = Some(b.id);
        }
    }
    let push_removed = |out: &mut Vec<VersionBlock>, after: Option<BlockId>| {
        for b in removed_after.get(&after).into_iter().flatten() {
            out.push(VersionBlock {
                id: b.id,
                kind: b.kind.clone(),
                indent: b.indent,
                status: BlockStatus::Removed,
                was_kind: None,
                spans: vec![DiffSpan {
                    text: shown(b),
                    op: "del".to_owned(),
                }],
            });
        }
    };
    push_removed(&mut out, None);
    for b in new {
        match olds.get(&b.id) {
            None => out.push(VersionBlock {
                id: b.id,
                kind: b.kind.clone(),
                indent: b.indent,
                status: BlockStatus::Added,
                was_kind: None,
                spans: vec![DiffSpan {
                    text: shown(b),
                    op: "ins".to_owned(),
                }],
            }),
            Some(o) => {
                let spans = diff_text(&shown(o), &shown(b));
                let text_changed = spans.iter().any(|s| s.op != "same");
                let kind_changed = o.kind != b.kind;
                let status = if text_changed || kind_changed || o.indent != b.indent {
                    BlockStatus::Changed
                } else if !stayed.contains(&b.id) {
                    BlockStatus::Moved
                } else {
                    BlockStatus::Same
                };
                out.push(VersionBlock {
                    id: b.id,
                    kind: b.kind.clone(),
                    indent: b.indent,
                    status,
                    was_kind: kind_changed.then(|| o.kind.clone()),
                    spans,
                });
            }
        }
        if olds.contains_key(&b.id) {
            push_removed(&mut out, Some(b.id));
        }
    }
    out
}

/// A block's text, old against new, as runs kept, inserted and deleted (by word where it can,
/// so a changed word reads as one).
/// A block's text as the history shows it: a table's cells separated by ` | `, a row a line.
pub(crate) fn shown(b: &Block) -> String {
    match b.kind {
        BlockKind::Table { .. } => drusite_model::table::readable(&b.text()),
        _ => b.text(),
    }
}

/// `text` with what `other` doesn't have marked `ins`, by word.
pub(crate) fn highlight(text: &str, other: &str) -> Vec<DiffSpan> {
    let diff = similar::TextDiff::from_words(other, text);
    let mut out: Vec<DiffSpan> = Vec::new();
    for change in diff.iter_all_changes() {
        let op = match change.tag() {
            similar::ChangeTag::Equal => "same",
            similar::ChangeTag::Insert => "ins",
            similar::ChangeTag::Delete => continue,
        };
        match out.last_mut() {
            Some(last) if last.op == op => last.text.push_str(change.value()),
            _ => out.push(DiffSpan {
                text: change.value().to_owned(),
                op: op.to_owned(),
            }),
        }
    }
    out
}

fn diff_text(old: &str, new: &str) -> Vec<DiffSpan> {
    if old == new {
        return vec![DiffSpan {
            text: new.to_owned(),
            op: "same".to_owned(),
        }];
    }
    let diff = similar::TextDiff::configure()
        .algorithm(similar::Algorithm::Myers)
        .diff_chars(old, new);
    let mut out: Vec<DiffSpan> = Vec::new();
    for change in diff.iter_all_changes() {
        let op = match change.tag() {
            similar::ChangeTag::Equal => "same",
            similar::ChangeTag::Insert => "ins",
            similar::ChangeTag::Delete => "del",
        };
        let text = change.value();
        match out.last_mut() {
            Some(last) if last.op == op => last.text.push_str(text),
            _ => out.push(DiffSpan {
                text: text.to_owned(),
                op: op.to_owned(),
            }),
        }
    }
    out
}

/// What changed in an entry's keys, in words.
fn diff_fields(old: &Entry, new: &Entry, names: &HashMap<String, String>) -> Vec<FieldChange> {
    let mut keys: Vec<&String> = old.keys.keys().chain(new.keys.keys()).collect();
    keys.sort();
    keys.dedup();
    // A page's own typed properties are named by a key of their own, there or in the version
    // before, and their values are kept under another.
    let own: Vec<(&str, String)> = keys
        .iter()
        .filter_map(|k| own_key(k))
        .map(|name| (name, own_value_key(name)))
        .collect();
    let is_value = |key: &str, value: &str| {
        key.strip_prefix(value)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('#'))
    };
    let changed: Vec<&String> = keys
        .into_iter()
        .filter(|k| old.keys.get(*k) != new.keys.get(*k))
        .collect();
    let mut out = Vec::new();
    for key in &changed {
        let (a, b) = (old.keys.get(*key), new.keys.get(*key));
        let mut name = field_name(key, names);
        if let Some(prop) = own_key(key) {
            // Its value says it better, when that changed too.
            let value = own_value_key(prop);
            if changed.iter().any(|k| is_value(k, &value)) {
                continue;
            }
            name = prop.to_owned();
        } else if let Some((prop, _)) = own.iter().find(|(_, value)| is_value(key, value)) {
            name = (*prop).to_owned();
        }
        let item = key.strip_prefix("v:").and_then(|k| k.split_once('#'));
        let show = |v: &serde_json::Value| match item {
            Some((_, item)) => show_item(item, v, names),
            None => show_value(v, names),
        };
        out.push(FieldChange {
            name,
            old: a.map(show),
            new: b.map(show),
        });
    }
    out
}

/// A key of a page's entry, in words.
fn field_name(key: &str, names: &HashMap<String, String>) -> String {
    let named = |prefix: &str, id: &str| names.get(&format!("{prefix}:{id}")).cloned();
    if let Some(name) = key.strip_prefix("prop:") {
        return name.to_owned();
    }
    if key.starts_with("tag:") {
        return "Tag".to_owned();
    }
    if let Some(rest) = key.strip_prefix("v:") {
        let prop = rest.split('#').next().unwrap_or(rest);
        return named("prop", prop).unwrap_or_else(|| prop.to_owned());
    }
    if let Some(rest) = key.strip_prefix("db:p:") {
        let mut parts = rest.splitn(2, ':');
        let prop = parts.next().unwrap_or_default();
        let field = parts.next().unwrap_or_default();
        let name = named("prop", prop).unwrap_or_else(|| prop.to_owned());
        return match field {
            "name" => format!("The column {name}'s name"),
            "kind" => format!("The column {name}'s type"),
            "pos" => format!("The column {name}'s place"),
            _ => format!("The column {name}"),
        };
    }
    if let Some(rest) = key.strip_prefix("db:o:") {
        let prop = rest.split(':').next().unwrap_or_default();
        let name = named("prop", prop).unwrap_or_else(|| prop.to_owned());
        return format!("An option of {name}");
    }
    if let Some(rest) = key.strip_prefix("db:v:") {
        let view = rest.split(':').next().unwrap_or_default();
        let name = named("view", view).unwrap_or_else(|| "a view".to_owned());
        return format!("The view {name}");
    }
    key.to_owned()
}

/// One of several things a property holds: an option or a page by its key, a person or a file as
/// it's kept.
fn show_item(item: &str, v: &serde_json::Value, names: &HashMap<String, String>) -> String {
    if let Some(name) = names.get(&format!("option:{item}")) {
        return name.clone();
    }
    let kept = v
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    match kept
        .as_ref()
        .and_then(|k| k.get("v")?.get("name")?.as_str())
    {
        Some(name) => name.chars().take(120).collect(),
        None => show_value(v, names),
    }
}

/// A stored value, shortly, for showing.
fn show_value(v: &serde_json::Value, names: &HashMap<String, String>) -> String {
    let typed = v
        .as_str()
        .and_then(|s| serde_json::from_str::<drusite_model::database::Value>(s).ok());
    if let Some(value) = typed {
        use drusite_model::database::Value;
        let text = match &value {
            Value::Select(id) | Value::Status(id) => names
                .get(&format!("option:{id}"))
                .cloned()
                .unwrap_or_default(),
            Value::Checkbox(b) => (if *b { "Yes" } else { "No" }).to_owned(),
            Value::UniqueId(n) => n.to_string(),
            _ => drusite_model::own::Typed {
                kind: drusite_model::database::PropertyKind::Text,
                value: Some(value.clone()),
                options: Vec::new(),
            }
            .parts()
            .join(", "),
        };
        return text.chars().take(120).collect();
    }
    let inner = match v {
        serde_json::Value::Object(m) if m.contains_key("v") => {
            m.get("v").cloned().unwrap_or_default()
        }
        serde_json::Value::String(s) => {
            // Values stored as JSON text.
            serde_json::from_str(s).unwrap_or_else(|_| serde_json::Value::String(s.clone()))
        }
        other => other.clone(),
    };
    let text = match &inner {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(true) => "Yes".to_owned(),
        serde_json::Value::Bool(false) => "No".to_owned(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    };
    text.chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use drusite_model::Span;

    fn block(id: BlockId, text: &str) -> Block {
        Block {
            style: Default::default(),
            id,
            kind: BlockKind::Paragraph,
            indent: 0,
            spans: vec![Span::plain(text)],
        }
    }

    /// Going on from the version before gives the same as counting from the start.
    #[test]
    fn running_versions_are_the_versions_after_each_change() {
        let changes: Vec<Change> = (0_i32..60)
            .map(|i| Change {
                peer: u64::from((i % 3).unsigned_abs()),
                start: i / 3 * 5,
                len: 5,
                lamport: 0,
                time: 0,
                message: None,
            })
            .collect();
        let mut running = Running::new(&changes);
        for n in [0, 1, 1, 4, 30, 59, 60, 90] {
            assert_eq!(
                running.after(n),
                drusite_crdt::history::version_after(&changes, n)
            );
        }
    }

    /// A writer's number belongs to a person in one document only: someone who takes it in a page
    /// doesn't pass for whoever has it in the workspace, nor the other way round.
    #[test]
    fn a_writers_number_in_one_document_names_nobody_in_another() {
        use crate::api::{Command, Response};
        let dir = tempfile::tempdir().unwrap();
        let mut core = crate::Core::open(
            dir.path(),
            &crate::StoreKey::generate().unwrap(),
            Box::new(|_| {}),
        )
        .unwrap();
        let Response::PageCreated { page } = core
            .handle(Command::CreatePage {
                parent: None,
                title: "Plans".into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        // Mallory edits the page as the number Vic writes the workspace as.
        let (mut theirs, mut at) = core.store.load_page(page.id).unwrap();
        let peer = theirs.peer();
        let block = theirs.order()[0];
        theirs.insert_text(block, 0, "hello").unwrap();
        core.store.save_page(&theirs, &mut at).unwrap();
        let ws = core.workspace.id().to_string();
        let doc = page.id.to_string();
        let author = |name: &str| {
            format!(r#"{{"name":"{name}","email":null,"device":null,"you":false,"agent":null}}"#)
        };
        core.store
            .set_peers(&doc, &[(peer, author("Mallory"))])
            .unwrap();
        core.store.set_peers(&ws, &[(peer, author("Vic"))]).unwrap();
        let names: Vec<String> = core
            .page_history(page.id, 0)
            .unwrap()
            .versions
            .into_iter()
            .filter_map(|v| v.author.map(|a| a.name))
            .collect();
        assert!(names.iter().any(|n| n == "Mallory"), "{names:?}");
        assert!(!names.iter().any(|n| n == "Vic"), "{names:?}");
        let both = core.authors(&[doc, ws]);
        assert_eq!(both[&peer].name, "Mallory");
    }

    #[test]
    fn blocks_added_removed_changed_and_moved() {
        let (a, b, c, d) = (
            BlockId::new(),
            BlockId::new(),
            BlockId::new(),
            BlockId::new(),
        );
        let old = vec![block(a, "one"), block(b, "two"), block(c, "three")];
        let new = vec![block(c, "three"), block(a, "one!"), block(d, "four")];
        let out = diff_blocks(&old, &new, true);
        let status: Vec<(BlockId, BlockStatus)> = out.iter().map(|b| (b.id, b.status)).collect();
        assert_eq!(
            status,
            vec![
                (c, BlockStatus::Moved),
                (a, BlockStatus::Changed),
                (b, BlockStatus::Removed),
                (d, BlockStatus::Added),
            ]
        );
        assert_eq!(
            out[1].spans,
            vec![
                DiffSpan {
                    text: "one".into(),
                    op: "same".into()
                },
                DiffSpan {
                    text: "!".into(),
                    op: "ins".into()
                },
            ]
        );
    }

    #[test]
    fn fields_are_named_in_words() {
        let mut names = HashMap::new();
        names.insert("prop:p1".to_owned(), "Priority".to_owned());
        assert_eq!(
            field_name("db:p:p1:name", &names),
            "The column Priority's name"
        );
        assert_eq!(field_name("v:p1", &names), "Priority");
        assert_eq!(field_name("prop:Status", &names), "Status");
    }
}
