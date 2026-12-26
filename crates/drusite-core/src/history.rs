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
//!
//! The list comes in parts, the newest first ([`Core::page_history`]). A page can have a great many
//! changes by a great many writers, and an ID has a number for each writer, so all of them at once
//! would be more than any page is worth waiting for.

use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_crdt::history::{Change, Kind, version_after};
use drusite_crdt::{
    Entry, NamedVersion, Page, Past, PastEntry, VersionVector, Workspace, own_key, own_value_key,
};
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

    /// A writer as the store has them; `mine` is who this device acts as.
    fn read(json: &str, mine: &Self) -> Option<Self> {
        if json == "own" {
            return Some(mine.clone());
        }
        let mut a: Self = serde_json::from_str(json).ok()?;
        a.you = a.you || (a.email.is_some() && a.email == mine.email && a.agent.is_none());
        Some(a)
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

/// Part of the list of versions, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub versions: Vec<HistoryVersion>,
    /// There are more, before the last of these.
    pub earlier: bool,
}

/// How many versions are listed at once, unless asked otherwise, and at most.
const LISTED: u32 = 50;
const MOST_LISTED: u32 = 200;
/// The list stops sooner once its IDs are this long together, in bytes.
const MOST_IDS: usize = 1 << 20;

/// One change of the timeline, and the state after it.
#[derive(Clone, Copy)]
struct Step {
    /// It's a change to the page's entry, in the document that lists the page.
    of_entry: bool,
    /// After it: how many of the page's changes, and of the workspace's. The last of the one or the
    /// other is the change.
    page_n: usize,
    ws_n: usize,
}

/// A page's history, read once for the list, a version, or a restore.
struct Timeline {
    page_changes: Vec<Change>,
    ws_changes: Vec<Change>,
    /// Those of the workspace's changes that are the page's entry's, in order.
    entry: Vec<usize>,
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
            let of_entry = match (page_changes.get(p), entry.get(w)) {
                (Some(pc), Some(&wi)) => pc.time > ws_changes[wi].time,
                (Some(_), None) => false,
                _ => true,
            };
            if of_entry {
                ws_n = ws_n.max(entry[w] + 1);
                w += 1;
            } else {
                p += 1;
            }
            steps.push(Step {
                of_entry,
                page_n: p,
                ws_n,
            });
        }
        Ok(Self {
            page_changes,
            ws_changes,
            entry,
            steps,
        })
    }

    fn change(&self, step: usize) -> &Change {
        let s = self.steps[step];
        if s.of_entry {
            // Every step is one or the other's next.
            &self.ws_changes[self.entry[step - s.page_n]]
        } else {
            &self.page_changes[s.page_n - 1]
        }
    }

    /// Whether a step leaves the state as it was: its change was merged into one before it, and
    /// belongs to that one's version.
    fn unchanged(&self, step: usize) -> bool {
        let state = |s: Step| (s.page_n, s.ws_n);
        step > 0 && state(self.steps[step - 1]) == state(self.steps[step])
    }

    /// The first step whose state has all of a version, if any does. (Loro can merge a writer's
    /// changes made in the same second, so a version may end within one.)
    fn first_with(
        &self,
        places: &Places,
        version: &(VersionVector, VersionVector),
    ) -> Option<usize> {
        let page_n = reach(&places.page, &self.page_changes, &version.0)?;
        let ws_n = reach(&places.ws, &self.ws_changes, &version.1)?;
        // Each has all of the one before it.
        let step = self
            .steps
            .partition_point(|s| s.page_n < page_n || s.ws_n < ws_n);
        (step < self.steps.len()).then_some(step)
    }
}

/// Where each writer's changes are among a page's, and among the workspace's: in their own order.
struct Places {
    page: HashMap<u64, Vec<usize>>,
    ws: HashMap<u64, Vec<usize>>,
}

impl Places {
    fn of(timeline: &Timeline) -> Self {
        let by_writer = |changes: &[Change]| {
            let mut out: HashMap<u64, Vec<usize>> = HashMap::new();
            for (i, c) in changes.iter().enumerate() {
                out.entry(c.peer).or_default().push(i);
            }
            out
        };
        Self {
            page: by_writer(&timeline.page_changes),
            ws: by_writer(&timeline.ws_changes),
        }
    }
}

/// How many of `changes`, from the first, it takes to have all of a version. `None` if it has what
/// they don't.
fn reach(
    places: &HashMap<u64, Vec<usize>>,
    changes: &[Change],
    version: &VersionVector,
) -> Option<usize> {
    let mut n = 0;
    for (peer, &end) in version.iter().filter(|(_, end)| **end > 0) {
        let theirs = places.get(peer)?;
        let at = theirs.partition_point(|&i| changes[i].end() < end);
        n = n.max(theirs.get(at)? + 1);
    }
    Some(n)
}

/// Who made the changes, each kept once.
struct Cast {
    of_page: HashMap<u64, Author>,
    of_entry: HashMap<u64, Author>,
    /// Who someone is that nothing is known of.
    unknown: Author,
    all: Vec<Author>,
    /// For each of `all`, a number that those who make one version together share.
    who: Vec<usize>,
    known: HashMap<(bool, u64, Option<bool>), usize>,
    #[allow(clippy::type_complexity)]
    keys: HashMap<(String, Option<String>), usize>,
}

impl Cast {
    /// The author of a change, as their place in `all`.
    fn of(&mut self, change: &Change, of_entry: bool) -> usize {
        let local = match change.kind() {
            Kind::Agent(name) => Some(name == "local"),
            _ => None,
        };
        let key = (of_entry, change.peer, local);
        if let Some(&n) = self.known.get(&key) {
            return n;
        }
        let authors = if of_entry {
            &self.of_entry
        } else {
            &self.of_page
        };
        let mut a = authors.get(&change.peer).unwrap_or(&self.unknown).clone();
        if let (Some(local), None) = (local, &a.agent) {
            let name = if local {
                "An agent on this device"
            } else {
                "An agent"
            };
            a.agent = Some(name.to_owned());
        }
        let next = self.keys.len();
        self.who.push(*self.keys.entry(a.key()).or_insert(next));
        self.all.push(a);
        self.known.insert(key, self.all.len() - 1);
        self.all.len() - 1
    }
}

/// A version as it's put together, step by step.
struct Run {
    /// Its first change's author, as in [`Cast`]; none for changes before history was recorded.
    author: Option<usize>,
    kind: VersionKind,
    time: i64,
    changes: u32,
}

impl Run {
    fn of(timeline: &Timeline, cast: &mut Cast, step: usize) -> Self {
        let change = timeline.change(step);
        let earlier = change.time == 0;
        Self {
            author: (!earlier).then(|| cast.of(change, timeline.steps[step].of_entry)),
            kind: if earlier {
                VersionKind::Earlier
            } else {
                version_kind(&change.kind())
            },
            time: change.time,
            changes: 1,
        }
    }

    /// Takes in the change that's `next` as part of the version, if it is.
    fn take(&mut self, next: &Self, cast: &Cast, window: u32) -> bool {
        let who = |r: &Self| r.author.map(|a| cast.who[a]);
        let same_kind = std::mem::discriminant(&self.kind) == std::mem::discriminant(&next.kind);
        let close = next.kind == VersionKind::Earlier
            || (window > 0 && next.time.saturating_sub(self.time) <= i64::from(window));
        let takes = who(self) == who(next) && same_kind && close;
        if takes {
            self.changes += 1;
            self.time = self.time.max(next.time);
        }
        takes
    }
}

/// A page's versions, grouped, of which parts are listed: kept while someone goes through them, so
/// that a long history isn't gone over again for each part.
pub(crate) struct Listing {
    page: PageId,
    window: u32,
    timeline: Timeline,
    cast: Cast,
    /// The last step of each version.
    last: Vec<usize>,
    /// The named ones.
    names: BTreeMap<usize, VersionName>,
    /// The version last looked at, and its state: those before it are found by going back.
    at: usize,
    state: (VersionVector, VersionVector),
    /// The state after the last.
    full: (VersionVector, VersionVector),
    /// The last version listed, by its ID.
    listed: Option<(String, usize)>,
}

impl Listing {
    fn group(page: PageId, window: u32, timeline: Timeline, mut cast: Cast) -> Self {
        let mut last: Vec<usize> = Vec::new();
        let mut run: Option<Run> = None;
        for step in 0..timeline.steps.len() {
            if let (Some(run), Some(end)) = (&mut run, last.last_mut())
                && (timeline.unchanged(step)
                    || run.take(&Run::of(&timeline, &mut cast, step), &cast, window))
            {
                *end = step;
                continue;
            }
            run = Some(Run::of(&timeline, &mut cast, step));
            last.push(step);
        }
        let all = timeline.steps.last().map_or((0, 0), |s| (s.page_n, s.ws_n));
        let state = (
            version_after(&timeline.page_changes, all.0),
            version_after(&timeline.ws_changes, all.1),
        );
        Self {
            page,
            window,
            cast,
            at: last.len().saturating_sub(1),
            last,
            names: BTreeMap::new(),
            full: state.clone(),
            state,
            listed: None,
            timeline,
        }
    }

    /// Puts each name on the first version that holds all of what was named; of two on one, the
    /// first given.
    fn name(&mut self, named: Vec<NamedVersion>) {
        if named.is_empty() {
            return;
        }
        let places = Places::of(&self.timeline);
        for v in named.into_iter().rev() {
            let version = decode_id(&v.version).ok();
            if let Some(n) = version.and_then(|v| self.version_with(&places, &v)) {
                let (name, by) = (v.name, v.by);
                self.names.insert(n, VersionName { name, by });
            }
        }
    }

    /// The first version that holds all of a state.
    fn version_with(
        &self,
        places: &Places,
        state: &(VersionVector, VersionVector),
    ) -> Option<usize> {
        let step = self.timeline.first_with(places, state)?;
        Some(self.last.partition_point(|&last| last < step))
    }

    /// Where the version with this ID is.
    fn find(&self, id: &str) -> Result<usize, ApiError> {
        if let Some((listed, n)) = &self.listed
            && listed == id
        {
            return Ok(*n);
        }
        let state = decode_id(id)?;
        self.version_with(&Places::of(&self.timeline), &state)
            .ok_or_else(not_a_version)
    }

    /// The state after version `n`.
    fn state(&mut self, n: usize) -> &(VersionVector, VersionVector) {
        if n > self.at {
            self.at = self.last.len() - 1;
            self.state = self.full.clone();
        }
        let steps = &self.timeline.steps;
        let (from, to) = (steps[self.last[self.at]], steps[self.last[n]]);
        let back = |version: &mut VersionVector, changes: &[Change]| {
            for c in changes.iter().rev() {
                if c.start == 0 {
                    version.remove(&c.peer);
                } else {
                    version.insert(c.peer, c.start);
                }
            }
        };
        let (page, ws) = &mut self.state;
        back(page, &self.timeline.page_changes[to.page_n..from.page_n]);
        back(ws, &self.timeline.ws_changes[to.ws_n..from.ws_n]);
        self.at = n;
        &self.state
    }

    /// Version `n` as the list shows it.
    fn version(&mut self, n: usize) -> HistoryVersion {
        let first = n.checked_sub(1).map_or(0, |before| self.last[before] + 1);
        let mut run = Run::of(&self.timeline, &mut self.cast, first);
        let mut devices: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for step in first..=self.last[n] {
            let next = Run::of(&self.timeline, &mut self.cast, step);
            if step > first {
                if self.timeline.unchanged(step) {
                    continue;
                }
                run.take(&next, &self.cast, self.window);
            }
            if let Some(a) = next.author.filter(|a| seen.insert(*a))
                && let Some(d) = &self.cast.all[a].device
                && !devices.contains(d)
            {
                devices.push(d.clone());
            }
        }
        if devices.len() < 2 && devices.iter().all(|d| d == "This device") {
            devices.clear();
        }
        let (page, ws) = self.state(n);
        HistoryVersion {
            id: encode_id(page, ws),
            at: run.time as f64,
            author: run.author.map(|a| self.cast.all[a].clone()),
            devices,
            kind: if n == 0 && run.kind == VersionKind::Edit {
                VersionKind::Created
            } else {
                run.kind
            },
            named: self.names.get(&n).cloned(),
            current: n + 1 == self.last.len(),
            changes: run.changes,
        }
    }

    /// The next versions before `n`, newest first, and whether there are more.
    fn before(&mut self, mut n: usize, limit: u32, only_named: bool) -> History {
        let mut versions = Vec::new();
        let mut long = 0;
        let next = |names: &BTreeMap<usize, VersionName>, n: usize| {
            if only_named {
                names.range(..n).next_back().map(|(&n, _)| n)
            } else {
                n.checked_sub(1)
            }
        };
        while versions.len() < limit as usize
            && long < MOST_IDS
            && let Some(before) = next(&self.names, n)
        {
            n = before;
            let version = self.version(n);
            long += version.id.len();
            self.listed = Some((version.id.clone(), n));
            versions.push(version);
        }
        History {
            versions,
            earlier: next(&self.names, n).is_some(),
        }
    }
}

fn not_a_version() -> ApiError {
    ApiError::new(ErrorCode::Invalid, "That isn't a version of this page.")
}

/// A version vector's bytes, as Loro writes them but with the writers in order, so that a version
/// has the same ID however it was arrived at.
fn encode_version(version: &VersionVector) -> Vec<u8> {
    fn number(out: &mut Vec<u8>, mut n: u64) {
        while n >= 0x80 {
            out.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }
    let writers: BTreeMap<u64, i32> = version.iter().map(|(&peer, &end)| (peer, end)).collect();
    let mut out = Vec::with_capacity(writers.len() * 12 + 4);
    number(&mut out, writers.len() as u64);
    for (peer, end) in writers {
        number(&mut out, peer);
        // Signed numbers are written with the sign last.
        number(
            &mut out,
            u64::from(((end << 1) ^ (end >> 31)).cast_unsigned()),
        );
    }
    out
}

pub(crate) fn encode_id(page: &VersionVector, ws: &VersionVector) -> String {
    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(encode_version(page)),
        URL_SAFE_NO_PAD.encode(encode_version(ws))
    )
}

pub(crate) fn decode_id(id: &str) -> Result<(VersionVector, VersionVector), ApiError> {
    let bad = not_a_version;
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

    /// Who each writer of a document is, as far as this device knows. A writer's number is theirs
    /// in that document only.
    pub(crate) fn authors(&self, doc: &str) -> HashMap<u64, Author> {
        let mine = Author::this_device(self);
        let peers = self.store.peers(doc).unwrap_or_default().into_iter();
        peers
            .filter_map(|(peer, json)| Some((peer, Author::read(&json, &mine)?)))
            .collect()
    }

    /// Who one writer of a document is, if this device knows.
    pub(crate) fn author(&self, doc: &str, peer: u64) -> Option<Author> {
        let json = self.store.peer(doc, peer).ok()??;
        Author::read(&json, &Author::this_device(self))
    }

    /// The page's versions, newest first, grouped by `window` seconds (0: every change): the
    /// newest, or those before the version `before`, up to `limit`, and only the named ones if
    /// asked. [`History::earlier`] says whether there are more.
    pub(crate) fn page_history(
        &mut self,
        id: PageId,
        window: u32,
        before: Option<&str>,
        limit: Option<u32>,
        only_named: bool,
    ) -> Result<History, ApiError> {
        let limit = limit.unwrap_or(LISTED).clamp(1, MOST_LISTED);
        let (mut listing, from) = match before {
            Some(version) => self.listed_at(id, window, version)?,
            None => {
                let listing = self.read_listing(id, window)?;
                let all = listing.last.len();
                (listing, all)
            }
        };
        let history = listing.before(from, limit, only_named);
        self.listing = Some(listing);
        Ok(history)
    }

    /// The page's versions, and where the one with this ID is among them: as they were last read,
    /// if it's one of those, since whoever asks is going through that list.
    fn listed_at(
        &mut self,
        id: PageId,
        window: u32,
        version: &str,
    ) -> Result<(Listing, usize), ApiError> {
        if let Some(l) = self.listing.take()
            && l.page == id
            && l.window == window
            && let Ok(n) = l.find(version)
        {
            return Ok((l, n));
        }
        let listing = self.read_listing(id, window)?;
        let n = listing.find(version)?;
        Ok((listing, n))
    }

    fn read_listing(&mut self, id: PageId, window: u32) -> Result<Listing, ApiError> {
        // The document that lists the page: the workspace's, or its restricted tree's.
        let entry_doc = self
            .workspace
            .tree_of(id)
            .unwrap_or_else(|| self.workspace.id())
            .to_string();
        let signed_out = self.store.account().ok().flatten().is_none() && self.me().is_none();
        let cast = Cast {
            of_page: self.authors(&id.to_string()),
            of_entry: self.authors(&entry_doc),
            unknown: if signed_out {
                Author::this_device(self)
            } else {
                Author::someone_else()
            },
            all: Vec::new(),
            who: Vec::new(),
            known: HashMap::new(),
            keys: HashMap::new(),
        };
        let named = self.workspace.named_versions(id)?;
        self.with_page(id, |core, page| {
            let timeline = Timeline::read(page, &core.workspace, id)?;
            let mut listing = Listing::group(id, window, timeline, cast);
            listing.name(named);
            Ok(listing)
        })
    }

    /// Version `version` of the page, compared with `compare`, or with the one before it in the
    /// list grouped by `window`. With neither, or as the page's first version, it's compared with
    /// nothing. What this gives still has to be read ([`PastVersion::read`]).
    pub fn page_version(
        &mut self,
        id: PageId,
        version: &str,
        compare: Option<&str>,
        window: Option<u32>,
    ) -> Result<PastVersion, ApiError> {
        let (pv, wv) = decode_id(version)?;
        let base = match (compare, window) {
            (Some(c), _) => Some(decode_id(c)?),
            (None, Some(window)) => {
                let (mut listing, n) = self.listed_at(id, window, version)?;
                let before = n.checked_sub(1).map(|n| listing.state(n).clone());
                self.listing = Some(listing);
                before
            }
            (None, None) => None,
        };
        let names = self.field_names(id);
        let entry = self.workspace.past_entry(id)?;
        Ok(PastVersion {
            id: version.to_owned(),
            page: self.with_page(id, |_, page| Ok(page.past()?))?,
            entry,
            names,
            state: (pv, wv),
            base,
        })
    }

    /// Puts the page back to `version`, as a new edit, and saves it.
    pub(crate) fn restore_version(&mut self, id: PageId, version: &str) -> Result<(), ApiError> {
        let (pv, wv) = decode_id(version)?;
        let old = self.workspace.past_entry(id)?.at(&wv)?;
        let state = (pv, wv);
        // When it was made: with the last of its changes.
        let made = self.with_page(id, |core, page| {
            let timeline = Timeline::read(page, &core.workspace, id)?;
            let last = timeline.first_with(&Places::of(&timeline), &state);
            Ok(last.map_or(0, |step| timeline.change(step).time))
        })?;
        let kind = Kind::Restore(made);
        let pv = state.0;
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
        let of = decode_id(version)?;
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
        // An ID from before 0.14.1 can have another order, and so another key, for the same version.
        for v in self.workspace.named_versions(id)? {
            if v.id != key && decode_id(&v.version).is_ok_and(|v| v == of) {
                self.workspace.name_version(id, &v.id, None)?;
            }
        }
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

/// A version that's to be read: copies of the page and of the document that lists it, so that going
/// back in a long history holds up nothing else in the core.
#[derive(Debug)]
pub struct PastVersion {
    id: String,
    page: Past,
    entry: PastEntry,
    names: HashMap<String, String>,
    state: (VersionVector, VersionVector),
    base: Option<(VersionVector, VersionVector)>,
}

impl PastVersion {
    /// The version as it looked, with its changes.
    pub fn read(mut self) -> Result<VersionView, ApiError> {
        let mut at = |(page, ws): &(VersionVector, VersionVector)| {
            self.page.go_to(page)?;
            let then = self.page.page();
            let shapes = then.is_canvas().then(|| then.shapes()).transpose()?;
            Ok::<_, ApiError>((then.blocks()?, shapes, self.entry.at(ws)?))
        };
        let (blocks, shapes, entry) = at(&self.state)?;
        let entry = entry.unwrap_or_else(|| Entry {
            title: String::new(),
            keys: BTreeMap::new(),
        });
        let compared = self.base.is_some();
        let (old_blocks, old_shapes, old_entry) = match &self.base {
            Some(base) => at(base)?,
            None => (Vec::new(), None, None),
        };
        // A canvas's text is shown in its shapes, not as blocks.
        let (blocks, shapes) = match shapes {
            Some(shapes) => {
                let old = old_shapes.unwrap_or_default();
                (Vec::new(), diff_shapes(&old, shapes, compared))
            }
            None => (diff_blocks(&old_blocks, &blocks, compared), Vec::new()),
        };
        let old_title = old_entry
            .as_ref()
            .map(|e| e.title.clone())
            .filter(|t| *t != entry.title);
        let fields = old_entry
            .as_ref()
            .map(|old| diff_fields(old, &entry, &self.names))
            .unwrap_or_default();
        let changed = |s: BlockStatus| s != BlockStatus::Same;
        let changes = blocks.iter().filter(|b| changed(b.status)).count()
            + shapes.iter().filter(|s| changed(s.status)).count()
            + fields.len()
            + usize::from(old_title.is_some());
        Ok(VersionView {
            id: self.id,
            title: entry.title,
            old_title,
            fields,
            blocks,
            shapes,
            changes: u32::try_from(changes).unwrap_or(u32::MAX),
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

    /// A writer's number belongs to a person in one document only: someone who takes it in a page
    /// doesn't pass for whoever has it in the workspace, nor the other way round.
    #[test]
    fn a_writers_number_in_one_document_names_nobody_in_another() {
        use crate::api::{Command, Response};
        let dir = tempfile::tempdir().unwrap();
        let mut core = empty_core(&dir);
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
        let (mut theirs, _) = core.store.load_page(page.id).unwrap();
        let peer = theirs.peer();
        let (block, before) = (theirs.order()[0], theirs.version());
        theirs.insert_text(block, 0, "hello").unwrap();
        // It comes here as any change of someone else's does.
        let (mut here, mut at) = core.store.load_page(page.id).unwrap();
        here.import(&theirs.export_updates(&before).unwrap())
            .unwrap();
        core.store.save_page(&here, &mut at).unwrap();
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
            .page_history(page.id, 0, None, None, false)
            .unwrap()
            .versions
            .into_iter()
            .filter_map(|v| v.author.map(|a| a.name))
            .collect();
        assert!(names.iter().any(|n| n == "Mallory"), "{names:?}");
        assert!(!names.iter().any(|n| n == "Vic"), "{names:?}");
        assert_eq!(core.author(&doc, peer).unwrap().name, "Mallory");
        assert_eq!(core.author(&ws, peer).unwrap().name, "Vic");
    }

    /// A page with `n` changes, each by a writer of its own if `apart`, as someone could send it.
    fn crafted(core: &mut crate::Core, n: usize, apart: bool) -> PageId {
        use crate::api::{Command, Response};
        let command = Command::CreatePage {
            parent: None,
            title: "Plans".into(),
            placed: false,
        };
        let Response::PageCreated { page } = core.handle(command).unwrap() else {
            panic!()
        };
        let (mut theirs, mut at) = core.store.load_page(page.id).unwrap();
        let doc = loro::LoroDoc::new();
        doc.set_change_merge_interval(-1);
        doc.import(&theirs.export_snapshot().unwrap()).unwrap();
        let before = doc.oplog_vv();
        let text = doc.get_text("body");
        for i in 0..n {
            if apart {
                doc.set_peer_id(1000 + i as u64 * 7919).unwrap();
            }
            text.insert(1, "x").unwrap();
            doc.set_next_commit_timestamp(1_900_000_000 + i as i64 * 1000);
            doc.commit();
        }
        let updates = doc.export(loro::ExportMode::updates(&before)).unwrap();
        theirs.import(&updates).unwrap();
        core.store.save_page(&theirs, &mut at).unwrap();
        page.id
    }

    fn empty_core(dir: &tempfile::TempDir) -> crate::Core {
        let key = crate::StoreKey::generate().unwrap();
        crate::Core::open(dir.path(), &key, Box::new(|_| {})).unwrap()
    }

    /// The versions before one are the prefixes of the changes, whichever way the list is gone
    /// through, and an ID is the same each time.
    #[test]
    fn going_back_gives_the_version_after_each_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = empty_core(&dir);
        let page = crafted(&mut core, 60, true);
        let mut listing = core.read_listing(page, 0).unwrap();
        let all = listing.last.len();
        assert!(all > 60);
        for n in (0..all).rev().chain([5, 40, 12, all - 1, 0]) {
            let step = listing.timeline.steps[listing.last[n]];
            let want = (
                version_after(&listing.timeline.page_changes, step.page_n),
                version_after(&listing.timeline.ws_changes, step.ws_n),
            );
            assert_eq!(*listing.state(n), want, "{n}");
            let id = encode_id(&want.0, &want.1);
            assert_eq!(listing.version(n).id, id);
            assert_eq!(decode_id(&id).unwrap(), want);
            assert_eq!(listing.find(&id).unwrap(), n);
        }
    }

    /// An ID with its writers in another order, as apps before 0.14.1 made them, is the same version.
    #[test]
    fn a_name_given_by_an_earlier_app_can_be_changed_and_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = empty_core(&dir);
        let page = crafted(&mut core, 3, true);
        let id = core
            .page_history(page, 0, None, None, false)
            .unwrap()
            .versions[0]
            .id
            .clone();
        let (p, w) = decode_id(&id).unwrap();
        let mut writers: Vec<(u64, i32)> = p.iter().map(|(&p, &n)| (p, n)).collect();
        writers.sort_unstable();
        writers.reverse();
        let mut bytes = vec![u8::try_from(writers.len()).unwrap()];
        for (peer, n) in writers {
            let one = encode_version(&std::iter::once((peer, n)).collect());
            bytes.extend(&one[1..]);
        }
        let old = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(bytes),
            URL_SAFE_NO_PAD.encode(encode_version(&w))
        );
        assert_ne!(old, id);
        assert_eq!(decode_id(&old).unwrap(), (p, w));
        let named = |core: &mut crate::Core| {
            let all = core.page_history(page, 0, None, None, true).unwrap();
            let names = all.versions.into_iter().filter_map(|v| v.named);
            names.map(|n| n.name).collect::<Vec<_>>()
        };
        let entry = "first";
        let given = NamedVersion {
            id: entry.into(),
            name: "First".into(),
            version: old,
            by: "You".into(),
            at: 10,
        };
        core.workspace
            .name_version(page, entry, Some(&given))
            .unwrap();
        assert_eq!(named(&mut core), ["First"]);
        core.name_version(page, &id, Some("Second".into())).unwrap();
        assert_eq!(named(&mut core), ["Second"]);
        core.name_version(page, &id, None).unwrap();
        assert!(named(&mut core).is_empty());
    }

    /// Someone can send a page any number of changes, by any number of writers. Its history is read
    /// once, and only the part that's asked for is written out.
    #[test]
    fn a_crafted_history_doesnt_hold_up_the_app() {
        for (n, apart) in [(60_000, false), (3_000, true)] {
            let dir = tempfile::tempdir().unwrap();
            let mut core = empty_core(&dir);
            let page = crafted(&mut core, n, apart);
            let start = std::time::Instant::now();
            let mut all = 0;
            let mut before: Option<String> = None;
            for _ in 0..40 {
                let part = core
                    .page_history(page, 0, before.as_deref(), None, false)
                    .unwrap();
                let bytes: usize = part.versions.iter().map(|v| v.id.len()).sum();
                assert!(bytes < 2 * MOST_IDS, "{bytes}");
                assert!(part.earlier);
                all += part.versions.len();
                before = part.versions.last().map(|v| v.id.clone());
            }
            assert!(all > 40, "{all}");
            assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
        }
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
