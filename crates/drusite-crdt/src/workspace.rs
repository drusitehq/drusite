// SPDX-License-Identifier: AGPL-3.0-or-later

//! The workspace document: the page tree and each page's title.
//!
//! The tree is a Loro movable tree, so moving pages never conflicts, and a move that would make
//! a cycle is refused. Titles live here rather than in the page documents, so the sidebar can
//! show the whole tree without loading any page.

use std::collections::{BTreeMap, HashMap, HashSet};

use drusite_model::database::Color;
use drusite_model::tag::Tag;
use drusite_model::{
    MAX_DESCRIPTION, PageCover, PageFile, PageIcon, PageId, PageKind, Property, PropertyValue,
    SCHEMA_VERSION, WorkspaceIcon, WorkspaceId,
};
use loro::{
    ContainerTrait, ExportMode, LoroDoc, LoroMap, LoroText, LoroTree, LoroValue, TreeID,
    TreeParentId, ValueOrContainer, VersionVector,
};

use crate::guard::Guard;
use crate::page::Page;
use crate::{Error, MARKER, Result, attrs};

mod database;
mod entries;
mod flags;
mod names;
pub(crate) mod own;
mod tags;
mod templates;
mod twins;
pub use database::RowData;

/// A page's place in the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct PageNode {
    pub id: PageId,
    pub parent: Option<PageId>,
    pub title: String,
    pub children: Vec<PageId>,
    pub kind: PageKind,
    /// In name order.
    pub properties: Vec<Property>,
    /// Its icon, before its title wherever it's named.
    pub icon: Option<PageIcon>,
    /// Its cover, a banner above its title.
    pub cover: Option<PageCover>,
    /// A line or two under its title; empty for none.
    pub description: String,
    /// Marked as a template ("Use as template"), as stored. Whether it counts as one depends on
    /// what the page is: see [`Workspace::is_template`].
    pub template: bool,
    /// Locked against changes ("Lock page"); see `flags`.
    pub locked: bool,
    /// Its own "Expand in sidebar" choice, if it made one; see [`Workspace::expands`].
    pub expand: Option<bool>,
    /// Its tags, in alphabetical order; see `tags`.
    pub tags: Vec<Tag>,
}

/// The tree entry keys of a page's icon and cover (each as JSON), and its description.
const ICON: &str = "icon";
const COVER: &str = "cover";
const DESCRIPTION: &str = "desc";
/// The tree entry key marking a page as a template: `true`, or absent. An app from before
/// templates ignores it.
const TEMPLATE: &str = "template";

/// The workspace document's map of its icon library: an icon's ID to its [`IconEntry`] as JSON.
/// An app from before the library ignores it.
const ICONS: &str = "icons";

/// An icon in the library, as the workspace document keeps it under its ID.
#[derive(serde::Serialize, serde::Deserialize)]
struct IconEntry {
    name: String,
    file: PageFile,
}

/// A page in the trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashedPage {
    pub id: PageId,
    pub title: String,
    /// The page it was under, which it goes back to when restored.
    pub parent: Option<PageId>,
    /// When it was put in the trash, in Unix milliseconds.
    pub trashed_at: i64,
    /// How many pages went with it.
    pub subpages: usize,
}

/// The tree entry key that marks a page as in the trash; its value is when, in Unix
/// milliseconds.
const TRASHED: &str = "trashed";

/// The tree entry key that holds a page's share-to-web state, as the server last wrote it.
const SHARE: &str = "share";

/// How a page is shared to the web, as the workspace document mirrors it so every device shows
/// it. The server's own record is what counts: it writes this after every change, and a link
/// works only while the server says so. The password itself is never here, only whether there
/// is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareMirror {
    /// The public link.
    pub url: String,
    pub include_subpages: bool,
    pub allow_indexing: bool,
    /// When the link stops working, in Unix milliseconds.
    pub expires_at: Option<i64>,
    pub has_password: bool,
}

/// A page's entry as history sees it: its title, and its plain keys as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub title: String,
    pub keys: BTreeMap<String, serde_json::Value>,
}

impl Entry {
    /// Whether history covers `key`. Not: the page's ID and kind, the trash, publishing, who
    /// made and last edited a row (which a restore sets anew), or its lock and sidebar switch
    /// (restoring a version doesn't unlock a page).
    pub fn covers(key: &str) -> bool {
        !matches!(
            key,
            "page"
                | "kind"
                | "title"
                | names::NAME
                | twins::STANDS_FOR
                | TRASHED
                | SHARE
                | "created"
                | "createdBy"
                | "edited"
                | "editedBy"
                | flags::LOCKED
                | flags::EXPAND
        )
    }
}

/// A version of a page someone gave a name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NamedVersion {
    /// Its key (short, from the version's ID); filled in when read.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    /// The version itself: its page and workspace versions, as history encodes them.
    pub version: String,
    /// Who named it: an email or a name, as the core knows them.
    pub by: String,
    /// When it was named, in Unix seconds.
    pub at: i64,
}

/// The root map that holds named versions, by `<page>/<version key>`, in the document that lists
/// the page: a private page's names are only for who has the page. (Up to 0.13.1 they were all in
/// the workspace document, and are still read there.)
const NAMED: &str = "named";

/// A setting's value, as the workspace document stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Text(String),
    Int(i64),
    Bool(bool),
}

#[derive(Debug)]
pub struct Workspace {
    guard: Guard,
    doc: LoroDoc,
    id: WorkspaceId,
    nodes: HashMap<PageId, TreeID>,
    /// Which document each page is listed in: 0 for this one, `n` for `trees[n - 1]`.
    slots: HashMap<PageId, usize>,
    /// Restricted trees attached to it: pages that aren't for everyone in the workspace (private
    /// ones, or shared with some people), each tree a document of its own that only the people
    /// it's shared with receive. See [`Self::attach_tree`].
    trees: Vec<Tree>,
    /// Second entries of pages listed twice in one tree, by its slot, and those that were put
    /// aside (`twins`).
    twins: Vec<(usize, TreeID, PageId)>,
    stand_ins: Vec<(usize, TreeID, PageId)>,
    /// Pages an app from before `names` renamed, to be given the name it wrote.
    renamed: HashSet<PageId>,
}

/// A restricted tree: a document laid out as a workspace document, with only pages in it.
#[derive(Debug)]
struct Tree {
    id: WorkspaceId,
    doc: LoroDoc,
}

/// The tree entry key, on a restricted tree's top page, of the page it shows under (in the
/// workspace or another tree), when the person can see that page.
const UNDER: &str = "under";

/// See [`Workspace::past_entry`].
#[derive(Debug)]
pub struct PastEntry {
    ws: Workspace,
    page: PageId,
}

impl PastEntry {
    /// The page's entry as it was at `version`; `None` if there was none.
    pub fn at(&mut self, version: &VersionVector) -> Result<Option<Entry>> {
        let doc = &self.ws.doc;
        if !doc.oplog_vv().includes_vv(version) {
            return Err(Error::Invalid(
                "that version isn't in this page's history".into(),
            ));
        }
        self.ws
            .guard
            .run(|| Ok(doc.checkout(&doc.vv_to_frontiers(version))?))?;
        self.ws.reindex();
        self.ws.entry(self.page)
    }
}

impl Workspace {
    /// Creates a new, empty workspace. Like a page, a workspace is created once.
    pub fn create() -> Result<Self> {
        let doc = LoroDoc::new();
        crate::history::configure_workspace(&doc);
        let id = WorkspaceId::new();
        let meta = doc.get_map("meta");
        meta.insert("schema", i64::from(SCHEMA_VERSION))?;
        meta.insert("workspace", id.to_string())?;
        doc.get_tree("pages").enable_fractional_index(0);
        doc.commit();
        Ok(Self {
            guard: Guard::default(),
            doc,
            id,
            nodes: HashMap::new(),
            slots: HashMap::new(),
            trees: Vec::new(),
            twins: Vec::new(),
            stand_ins: Vec::new(),
            renamed: HashSet::new(),
        })
    }

    /// A local stand-in for a workspace this person is only a guest of: they can't have its
    /// workspace document, only the restricted trees shared with them, which attach to this.
    /// It's never synced.
    pub fn guest(id: WorkspaceId) -> Result<Self> {
        let doc = LoroDoc::new();
        crate::history::configure_workspace(&doc);
        let meta = doc.get_map("meta");
        meta.insert("schema", i64::from(SCHEMA_VERSION))?;
        meta.insert("workspace", id.to_string())?;
        meta.insert("guest", true)?;
        doc.get_tree("pages").enable_fractional_index(0);
        doc.commit();
        Ok(Self {
            guard: Guard::default(),
            doc,
            id,
            nodes: HashMap::new(),
            slots: HashMap::new(),
            trees: Vec::new(),
            twins: Vec::new(),
            stand_ins: Vec::new(),
            renamed: HashSet::new(),
        })
    }

    /// Whether this is a guest's stand-in ([`Self::guest`]).
    pub fn is_guest(&self) -> bool {
        matches!(
            self.doc.get_map("meta").get("guest"),
            Some(ValueOrContainer::Value(LoroValue::Bool(true)))
        )
    }

    pub fn load(bytes: &[u8]) -> Result<Self> {
        Self::load_all(&[bytes])
    }

    pub fn load_all(parts: &[&[u8]]) -> Result<Self> {
        let guard = Guard::default();
        let (doc, id) = guard.run(|| {
            let doc = LoroDoc::new();
            crate::history::configure_workspace(&doc);
            for part in parts {
                doc.import(part)?;
            }
            let meta = doc.get_map("meta");
            let not_ws = || Error::NotADocument {
                expected: "workspace",
            };
            let schema = u32::try_from(attrs::get_int(&meta, "schema")).map_err(|_| not_ws())?;
            if schema == 0 {
                return Err(not_ws());
            }
            if schema > SCHEMA_VERSION {
                return Err(Error::NewerSchema {
                    found: schema,
                    supported: SCHEMA_VERSION,
                });
            }
            let id = attrs::get_str(&meta, "workspace")
                .and_then(|s| s.parse().ok())
                .ok_or_else(not_ws)?;
            Ok((doc, id))
        })?;
        let mut ws = Self {
            guard,
            doc,
            id,
            nodes: HashMap::new(),
            slots: HashMap::new(),
            trees: Vec::new(),
            twins: Vec::new(),
            stand_ins: Vec::new(),
            renamed: HashSet::new(),
        };
        ws.reindex();
        Ok(ws)
    }

    pub fn id(&self) -> WorkspaceId {
        self.id
    }

    pub fn is_poisoned(&self) -> bool {
        self.guard.is_poisoned()
    }

    /// The document at `slot`: 0 for this one, `n` for the `n`th restricted tree.
    fn doc_at(&self, slot: usize) -> &LoroDoc {
        match slot {
            0 => &self.doc,
            n => self.trees.get(n - 1).map_or(&self.doc, |t| &t.doc),
        }
    }

    fn tree_at(&self, slot: usize) -> LoroTree {
        self.doc_at(slot).get_tree("pages")
    }

    /// Where page `id` is listed.
    fn slot(&self, id: PageId) -> Result<usize> {
        self.slots.get(&id).copied().ok_or(Error::UnknownPage(id))
    }

    /// The tree page `id` is listed in.
    fn tree_for(&self, id: PageId) -> Result<LoroTree> {
        Ok(self.tree_at(self.slot(id)?))
    }

    /// Commits whatever is pending in this document and every restricted tree (an edit touches
    /// one of them; committing the others does nothing).
    fn commit_all(&self) {
        self.doc.commit();
        for t in &self.trees {
            t.doc.commit();
        }
    }

    fn reindex(&mut self) {
        let mut nodes: HashMap<PageId, TreeID> = HashMap::new();
        let mut slots = HashMap::new();
        self.twins.clear();
        self.stand_ins.clear();
        // Restricted trees first: a page listed in one is that tree's, whatever the workspace's own
        // tree says. Anyone who may edit the workspace can list any page there, and what's written
        // about the page (its title, its properties) goes in the entry that counts. Only the tree's
        // people can take it out of the tree, as moving it to the workspace does.
        for slot in (1..=self.trees.len()).chain([0]) {
            let tree = self.tree_at(slot);
            for n in tree.nodes() {
                if tree.is_node_deleted(&n).unwrap_or(true) {
                    continue;
                }
                let Ok(meta) = tree.get_meta(n) else {
                    continue;
                };
                let id = |key| attrs::get_str(&meta, key).and_then(|s| s.parse::<PageId>().ok());
                let Some(id) = id("page") else {
                    if let Some(of) = id(twins::STANDS_FOR) {
                        self.stand_ins.push((slot, n, of));
                    }
                    continue;
                };
                // A page listed in two trees (moved on two devices at once, say) shows once. Twice in
                // one tree is the same page made on two devices at once: see `twins`.
                if let Some(at) = slots.get(&id) {
                    if *at == slot
                        && let Some(first) = nodes.get_mut(&id)
                    {
                        self.twins.push((slot, (*first).max(n), id));
                        *first = (*first).min(n);
                    }
                    continue;
                }
                nodes.insert(id, n);
                slots.insert(id, slot);
            }
        }
        self.nodes = nodes;
        self.slots = slots;
    }

    fn node(&self, id: PageId) -> Result<TreeID> {
        self.nodes.get(&id).copied().ok_or(Error::UnknownPage(id))
    }

    fn parent_of(&self, parent: Option<PageId>) -> Result<TreeParentId> {
        Ok(match parent {
            Some(p) => TreeParentId::Node(self.node(p)?),
            None => TreeParentId::Root,
        })
    }

    /// The slot a page made under `parent` goes in: its parent's.
    fn slot_under(&self, parent: Option<PageId>) -> Result<usize> {
        parent.map_or(Ok(0), |p| self.slot(p))
    }

    /// Creates a page as the last child of `parent` (or at the top level) and returns its
    /// document, which the caller saves. This is the only place pages come from.
    pub fn create_page(&mut self, parent: Option<PageId>, title: &str) -> Result<Page> {
        self.create_page_of(parent, title, PageKind::Page, &[])
    }

    /// Creates a page of `kind` with `properties`, as [`Self::create_page`] does.
    pub fn create_page_of(
        &mut self,
        parent: Option<PageId>,
        title: &str,
        kind: PageKind,
        properties: &[Property],
    ) -> Result<Page> {
        let page = if kind == PageKind::Canvas {
            Page::create_canvas()?
        } else {
            Page::create()?
        };
        self.place_page(&page, parent, title, kind, properties)?;
        Ok(page)
    }

    /// Lists a page made by [`Page::create_same`] as the last child of `parent`, as
    /// [`Self::create_page_of`] does one it makes.
    pub fn place_page(
        &mut self,
        page: &Page,
        parent: Option<PageId>,
        title: &str,
        kind: PageKind,
        properties: &[Property],
    ) -> Result<()> {
        let id = page.id();
        let slot = self.slot_under(parent)?;
        let node = self.guard.run(|| {
            let tree = self.tree_at(slot);
            let parent = self.parent_of(parent)?;
            let index = tree.children_num(parent).unwrap_or(0);
            let node = tree.create_at(parent, index)?;
            let meta = tree.get_meta(node)?;
            meta.insert("page", id.to_string())?;
            if kind != PageKind::Page {
                meta.insert("kind", kind.name())?;
            }
            let text = meta.insert_container("title", LoroText::new())?;
            text.insert(0, &clean_title(title))?;
            for p in properties {
                self.write_prop(slot, &meta, &p.name, &p.value)?;
            }
            self.commit_all();
            Ok(node)
        })?;
        self.nodes.insert(id, node);
        self.slots.insert(id, slot);
        Ok(())
    }

    /// Moves a page to position `index` among `parent`'s children (or the top-level pages).
    pub fn move_page(&mut self, id: PageId, parent: Option<PageId>, index: usize) -> Result<()> {
        self.guard.run(|| {
            let node = self.node(id)?;
            if let Some(p) = parent
                && (p == id || self.is_descendant(p, id)?)
            {
                return Err(Error::Cycle);
            }
            if let Some(p) = parent
                && self.is_trashed(p)?
            {
                return Err(Error::Invalid("that page is in the trash".into()));
            }
            let slot = self.slot(id)?;
            if self.slot_under(parent)? != slot {
                return Err(Error::Invalid(
                    "that page is shared with other people: move it there with its sharing".into(),
                ));
            }
            let tree = self.tree_at(slot);
            let parent = self.parent_of(parent)?;
            let siblings = tree.children_num(parent).unwrap_or(0);
            let already_there = tree.parent(node) == Some(parent);
            let max = if already_there {
                siblings.saturating_sub(1)
            } else {
                siblings
            };
            tree.mov_to(node, parent, index.min(max))?;
            self.commit_all();
            Ok(())
        })
    }

    /// Whether two pages are in the same tree: the workspace's own, or one shared with others.
    pub fn same_tree(&self, a: PageId, b: PageId) -> Result<bool> {
        Ok(self.slot(a)? == self.slot(b)?)
    }

    /// Moves a page to right after `sibling`, under the same parent. The place is counted among
    /// every page there, those in the trash too (they keep their places, hidden), which an index
    /// among the pages shown would not be: with one in the trash above `sibling`, it would land
    /// before `sibling` instead.
    pub fn move_page_after(&mut self, id: PageId, sibling: PageId) -> Result<()> {
        if id == sibling {
            return Ok(());
        }
        let index = self.guard.run(|| {
            let tree = self.tree_for(sibling)?;
            let at = self.node(sibling)?;
            let node = self.node(id)?;
            let parent = tree
                .parent(at)
                .ok_or_else(|| Error::Invalid("that page isn't in the tree".into()))?;
            // Where it goes once it has left its own place, if it's already there.
            let others: Vec<TreeID> = tree
                .children(parent)
                .unwrap_or_default()
                .into_iter()
                .filter(|n| *n != node)
                .collect();
            Ok(others
                .iter()
                .position(|n| *n == at)
                .map_or(others.len(), |i| i + 1))
        })?;
        let parent = match self.tree_for(sibling)?.parent(self.node(sibling)?) {
            Some(TreeParentId::Node(n)) => self.page_of(self.slot(sibling)?, n),
            _ => None,
        };
        self.move_page(id, parent, index)
    }

    /// Takes a page, and its subpages, out of the tree for good. Returns every page that went,
    /// so the caller can drop their documents. Pages reach this through the trash
    /// ([`Self::trash_page`]); this is "delete forever".
    pub fn delete_page(&mut self, id: PageId) -> Result<Vec<PageId>> {
        let gone = self.guard.run(|| {
            let mut gone = vec![id];
            let slot = self.slot(id)?;
            gone.extend(self.descendants(slot, self.node(id)?));
            self.tree_at(slot).delete(self.node(id)?)?;
            self.commit_all();
            Ok(gone)
        })?;
        self.reindex();
        Ok(gone)
    }

    /// Moves a page, and its subpages with it, to the trash, at `now` (Unix milliseconds). It
    /// keeps its place in the tree, hidden, so [`Self::restore_page`] puts it back where it
    /// was, and a concurrent edit or move on another device is kept.
    pub fn trash_page(&mut self, id: PageId, now: i64) -> Result<()> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            if attrs::get_int(&meta, TRASHED) == 0 {
                meta.insert(TRASHED, now)?;
                self.commit_all();
            }
            Ok(())
        })
    }

    /// Takes a page out of the trash. If the page it was under is still in the trash, it comes
    /// back at the top level instead.
    pub fn restore_page(&mut self, id: PageId) -> Result<()> {
        self.guard.run(|| {
            let node = self.node(id)?;
            let slot = self.slot(id)?;
            let tree = self.tree_at(slot);
            tree.get_meta(node)?.delete(TRASHED)?;
            if self.hidden_above(slot, node) {
                let index = tree.children_num(TreeParentId::Root).unwrap_or(0);
                tree.mov_to(node, TreeParentId::Root, index)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// The pages put in the trash, most recent first. Subpages that went with their parent
    /// aren't listed on their own.
    pub fn trash(&self) -> Result<Vec<TrashedPage>> {
        self.guard.run(|| {
            let mut out = Vec::new();
            for (&id, &node) in &self.nodes {
                let slot = self.slot(id)?;
                let tree = self.tree_at(slot);
                let meta = tree.get_meta(node)?;
                let at = attrs::get_int(&meta, TRASHED);
                if at == 0 {
                    continue;
                }
                let parent = match tree.parent(node) {
                    Some(TreeParentId::Node(p)) => self.page_of(slot, p),
                    _ => None,
                };
                out.push(TrashedPage {
                    id,
                    title: self.title_in(id)?,
                    parent,
                    trashed_at: at,
                    subpages: self.descendants(slot, node).len(),
                });
            }
            out.sort_by(|a, b| b.trashed_at.cmp(&a.trashed_at).then(a.id.cmp(&b.id)));
            Ok(out)
        })
    }

    /// Every page in the trash, itself or under a page that is, with when that was (the latest,
    /// under several), in Unix milliseconds.
    pub fn deleted_pages(&self) -> Result<HashMap<PageId, i64>> {
        self.guard.run(|| {
            let mut out: HashMap<PageId, i64> = HashMap::new();
            for (&id, &node) in &self.nodes {
                let slot = self.slot(id)?;
                let at = attrs::get_int(&self.tree_at(slot).get_meta(node)?, TRASHED);
                if at == 0 {
                    continue;
                }
                for page in std::iter::once(id).chain(self.descendants(slot, node)) {
                    let latest = out.entry(page).or_insert(at);
                    *latest = (*latest).max(at);
                }
            }
            Ok(out)
        })
    }

    /// Whether a page is in the trash, itself or under a page that is.
    pub fn is_trashed(&self, id: PageId) -> Result<bool> {
        self.guard.run(|| {
            let node = self.node(id)?;
            let slot = self.slot(id)?;
            let meta = self.tree_at(slot).get_meta(node)?;
            Ok(attrs::get_int(&meta, TRASHED) != 0 || self.hidden_above(slot, node))
        })
    }

    /// Whether some page above `node` is in the trash.
    fn hidden_above(&self, slot: usize, node: TreeID) -> bool {
        let tree = self.tree_at(slot);
        let mut at = tree.parent(node);
        while let Some(TreeParentId::Node(n)) = at {
            if tree
                .get_meta(n)
                .is_ok_and(|m| attrs::get_int(&m, TRASHED) != 0)
            {
                return true;
            }
            at = tree.parent(n);
        }
        false
    }

    /// Every page below `node`, at any depth.
    fn descendants(&self, slot: usize, node: TreeID) -> Vec<PageId> {
        let tree = self.tree_at(slot);
        let mut out = Vec::new();
        let mut stack = tree.children(TreeParentId::Node(node)).unwrap_or_default();
        while let Some(n) = stack.pop() {
            out.extend(self.page_of(slot, n));
            stack.extend(tree.children(TreeParentId::Node(n)).unwrap_or_default());
        }
        out
    }

    pub fn title(&self, id: PageId) -> Result<String> {
        self.guard.run(|| self.title_in(id))
    }

    /// Sets a page's title, changing only the part that differs so a concurrent edit to the
    /// rest of it survives. Of two to the same part, one does (see `names`).
    pub fn set_title(&mut self, id: PageId, title: &str) -> Result<()> {
        self.guard.run(|| {
            let was = self.title_in(id)?;
            let text = self.title_text(id)?;
            let old: Vec<char> = text.to_string().chars().collect();
            let new: Vec<char> = clean_title(title).chars().collect();
            let (prefix, suffix) = around(&old, &new);
            let removed = old.len() - prefix - suffix;
            if removed > 0 {
                text.delete(prefix, removed)?;
            }
            let inserted: String = new[prefix..new.len() - suffix].iter().collect();
            if !inserted.is_empty() {
                text.insert(prefix, &inserted)?;
            }
            self.write_name(id, was, &clean_title(title))?;
            self.commit_all();
            Ok(())
        })
    }

    pub fn kind(&self, id: PageId) -> Result<PageKind> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(attrs::get_str(&meta, "kind").map_or(PageKind::Page, |k| PageKind::from_name(&k)))
        })
    }

    /// A page's icon.
    pub fn icon(&self, id: PageId) -> Result<Option<PageIcon>> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(read_json(&meta, ICON))
        })
    }

    /// Which writer last set a page's icon.
    pub fn icon_writer(&self, id: PageId) -> Option<u64> {
        self.entry_writer(id, ICON)
    }

    /// Which writer last set a page's cover.
    pub fn cover_writer(&self, id: PageId) -> Option<u64> {
        self.entry_writer(id, COVER)
    }

    fn entry_writer(&self, id: PageId, key: &str) -> Option<u64> {
        let tree = self.tree_for(id).ok()?;
        tree.get_meta(self.node(id).ok()?)
            .ok()?
            .get_last_editor(key)
    }

    /// Which writer last saved the library's icon `id`.
    pub fn library_icon_writer(&self, id: &str) -> Option<u64> {
        self.icons_map().get_last_editor(id)
    }

    /// Sets a page's icon, or takes it away (`None`). Last writer wins.
    pub fn set_icon(&mut self, id: PageId, icon: Option<&PageIcon>) -> Result<()> {
        if let Some(i) = icon {
            i.check().map_err(Error::Invalid)?;
        }
        self.set_json(id, ICON, icon)
    }

    /// A page's cover.
    pub fn cover(&self, id: PageId) -> Result<Option<PageCover>> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(read_json(&meta, COVER))
        })
    }

    /// Sets a page's cover (or moves it: a new position), or takes it away (`None`). Last writer
    /// wins.
    pub fn set_cover(&mut self, id: PageId, cover: Option<&PageCover>) -> Result<()> {
        let cover = cover
            .cloned()
            .map(PageCover::checked)
            .transpose()
            .map_err(Error::Invalid)?;
        self.set_json(id, COVER, cover.as_ref())
    }

    /// A page's description; empty for none.
    pub fn description(&self, id: PageId) -> Result<String> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(attrs::get_str(&meta, DESCRIPTION).unwrap_or_default())
        })
    }

    /// Sets a page's description; empty takes it away. Kept to [`MAX_DESCRIPTION`] characters,
    /// without control characters other than line breaks. Last writer wins.
    pub fn set_description(&mut self, id: PageId, description: &str) -> Result<()> {
        let clean: String = description
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .take(MAX_DESCRIPTION)
            .collect();
        let clean = clean.trim();
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            if attrs::get_str(&meta, DESCRIPTION).unwrap_or_default() == clean {
                return Ok(());
            }
            if clean.is_empty() {
                meta.delete(DESCRIPTION)?;
            } else {
                meta.insert(DESCRIPTION, clean)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Whether a page is marked as a template, as stored (see [`Workspace::is_template`]).
    pub fn template_mark(&self, id: PageId) -> Result<bool> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(attrs::get_bool(&meta, TEMPLATE))
        })
    }

    /// Marks a page as a template, or takes the mark away; nothing changes when it's so already.
    /// Last writer wins. [`Workspace::set_template`] checks the page can be one first.
    fn set_template_mark(&mut self, id: PageId, on: bool) -> Result<()> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            if attrs::get_bool(&meta, TEMPLATE) == on {
                return Ok(());
            }
            if on {
                meta.insert(TEMPLATE, true)?;
            } else {
                meta.delete(TEMPLATE)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Writes `value` as JSON at `key` of a page's entry, or deletes the key (`None`); nothing
    /// changes when it's there already.
    fn set_json<T: serde::Serialize>(
        &mut self,
        id: PageId,
        key: &str,
        value: Option<&T>,
    ) -> Result<()> {
        let json = value
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| Error::Invalid(e.to_string()))?;
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            if attrs::get_str(&meta, key) == json {
                return Ok(());
            }
            match &json {
                Some(j) => meta.insert(key, j.as_str())?,
                None => meta.delete(key)?,
            }
            self.commit_all();
            Ok(())
        })
    }

    fn settings_map(&self) -> LoroMap {
        self.doc.get_map("settings")
    }

    /// Every setting stored in the workspace, which syncs with it.
    pub fn settings(&self) -> Result<Vec<(String, SettingValue)>> {
        self.guard.run(|| {
            let map = self.settings_map();
            let mut out = Vec::new();
            map.for_each(|key, value| {
                let value = match value {
                    ValueOrContainer::Value(LoroValue::String(s)) => {
                        SettingValue::Text(s.to_string())
                    }
                    ValueOrContainer::Value(LoroValue::I64(i)) => SettingValue::Int(i),
                    ValueOrContainer::Value(LoroValue::Bool(b)) => SettingValue::Bool(b),
                    _ => return,
                };
                out.push((key.to_owned(), value));
            });
            out.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(out)
        })
    }

    /// Sets a setting, or removes it (`None`). Last writer wins, per setting.
    pub fn set_setting(&mut self, key: &str, value: Option<SettingValue>) -> Result<()> {
        self.guard.run(|| {
            let map = self.settings_map();
            match value {
                Some(SettingValue::Text(s)) => map.insert(key, s)?,
                Some(SettingValue::Int(i)) => map.insert(key, i)?,
                Some(SettingValue::Bool(b)) => map.insert(key, b)?,
                None => map.delete(key)?,
            }
            self.commit_all();
            Ok(())
        })
    }

    /// The workspace's icon library: icons saved for any page or callout, by name.
    fn icons_map(&self) -> LoroMap {
        self.doc.get_map(ICONS)
    }

    /// Every icon in the workspace's library, in name order. An entry this build can't read
    /// (from a newer app) is left out.
    pub fn icons(&self) -> Result<Vec<WorkspaceIcon>> {
        self.guard.run(|| {
            let mut out = Vec::new();
            self.icons_map().for_each(|id, value| {
                let ValueOrContainer::Value(LoroValue::String(json)) = value else {
                    return;
                };
                let Ok(entry) = serde_json::from_str::<IconEntry>(&json) else {
                    return;
                };
                out.push(WorkspaceIcon {
                    id: id.to_owned(),
                    name: entry.name,
                    file: entry.file,
                });
            });
            out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
            Ok(out)
        })
    }

    /// Saves an icon to the library under `icon.id` (a new one, or a new name or file for one
    /// there), or takes the icon with ID `id` out (`None`). Last writer wins, per icon. Names are
    /// the caller's to check: two devices can each save one by the same name.
    pub fn set_library_icon(&mut self, id: &str, icon: Option<&WorkspaceIcon>) -> Result<()> {
        let json = icon
            .map(|i| {
                serde_json::to_string(&IconEntry {
                    name: i.name.clone(),
                    file: i.file.clone(),
                })
            })
            .transpose()
            .map_err(|e| Error::Invalid(e.to_string()))?;
        self.guard.run(|| {
            let map = self.icons_map();
            match &json {
                Some(j) => map.insert(id, j.as_str())?,
                None => map.delete(id)?,
            }
            self.commit_all();
            Ok(())
        })
    }

    fn title_text(&self, id: PageId) -> Result<LoroText> {
        let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
        match meta.get("title") {
            Some(ValueOrContainer::Container(c)) => c
                .into_text()
                .map_err(|_| Error::Loro("page title isn't text".into())),
            _ => Ok(meta.insert_container("title", LoroText::new())?),
        }
    }

    fn page_of(&self, slot: usize, node: TreeID) -> Option<PageId> {
        attrs::get_str(&self.tree_at(slot).get_meta(node).ok()?, "page")?
            .parse()
            .ok()
    }

    fn is_descendant(&self, maybe_child: PageId, ancestor: PageId) -> Result<bool> {
        let tree = self.tree_for(maybe_child)?;
        let target = self.node(ancestor)?;
        let mut at = tree.parent(self.node(maybe_child)?);
        while let Some(TreeParentId::Node(n)) = at {
            if n == target {
                return Ok(true);
            }
            at = tree.parent(n);
        }
        Ok(false)
    }

    /// Every page the workspace holds, the ones in the trash included (they still sync, so
    /// they can be restored), in no particular order.
    pub fn all_pages(&self) -> Vec<PageId> {
        self.nodes.keys().copied().collect()
    }

    /// Whether page `id` is among them.
    pub fn has_page(&self, id: PageId) -> bool {
        self.nodes.contains_key(&id)
    }

    /// The top-level pages, in order: the workspace's own, then each restricted tree's that
    /// doesn't show under a page of the workspace.
    pub fn roots(&self) -> Vec<PageId> {
        let mut out = self.children_of(0, TreeParentId::Root);
        for slot in 1..=self.trees.len() {
            for id in self.children_of(slot, TreeParentId::Root) {
                if self.under(id).is_none() {
                    out.push(id);
                }
            }
        }
        out
    }

    /// The page a restricted tree's top page shows under, if this device has it.
    fn under(&self, id: PageId) -> Option<PageId> {
        let slot = self.slots.get(&id).copied()?;
        if slot == 0 {
            return None;
        }
        let meta = self.tree_at(slot).get_meta(*self.nodes.get(&id)?).ok()?;
        let under: PageId = attrs::get_str(&meta, UNDER)?.parse().ok()?;
        self.nodes.contains_key(&under).then_some(under)
    }

    /// The pages directly under `parent` in the tree at `slot`, in order, leaving out those in
    /// the trash.
    fn children_of(&self, slot: usize, parent: TreeParentId) -> Vec<PageId> {
        let tree = self.tree_at(slot);
        tree.children(parent)
            .unwrap_or_default()
            .into_iter()
            .filter(|&n| {
                tree.get_meta(n)
                    .is_ok_and(|m| attrs::get_int(&m, TRASHED) == 0)
            })
            .filter_map(|n| Some((n, self.page_of(slot, n)?)))
            // Only by the entry that's the page's, when it has several (`twins`).
            .filter(|(n, id)| self.nodes.get(id) == Some(n))
            .map(|(_, id)| id)
            .collect()
    }

    /// The pages shown under `id`: its children, and the top pages of restricted trees that
    /// show under it.
    fn shown_children(&self, id: PageId) -> Result<Vec<PageId>> {
        let slot = self.slot(id)?;
        let mut out = self.children_of(slot, TreeParentId::Node(self.node(id)?));
        for s in 1..=self.trees.len() {
            for top in self.children_of(s, TreeParentId::Root) {
                if self.under(top) == Some(id) {
                    out.push(top);
                }
            }
        }
        Ok(out)
    }

    /// The pages shown under a page, in order, leaving out those in the trash.
    pub fn children(&self, id: PageId) -> Result<Vec<PageId>> {
        self.guard.run(|| self.shown_children(id))
    }

    /// The page a page shows under: its parent in its tree, or, for the top page of a restricted
    /// tree, the page of the workspace it shows under. `None` at the top level.
    pub fn parent(&self, id: PageId) -> Result<Option<PageId>> {
        self.guard.run(|| {
            let slot = self.slot(id)?;
            match self.tree_at(slot).parent(self.node(id)?) {
                Some(TreeParentId::Node(n)) => Ok(self.page_of(slot, n)),
                _ => Ok(self.under(id)),
            }
        })
    }

    /// Every page in the tree, parents before children, siblings in order.
    pub fn pages(&self) -> Result<Vec<PageNode>> {
        self.guard.run(|| {
            let rules = self.all_tag_rules();
            let options: Vec<own::Options> =
                (0..=self.trees.len()).map(|s| self.options_of(s)).collect();
            let mut out = Vec::with_capacity(self.nodes.len());
            let mut stack: Vec<(Option<PageId>, PageId)> =
                self.roots().into_iter().rev().map(|r| (None, r)).collect();
            while let Some((parent, id)) = stack.pop() {
                let node = self.node(id)?;
                let meta = self.tree_for(id)?.get_meta(node)?;
                // A page in the trash is hidden, and its subpages with it.
                if attrs::get_int(&meta, TRASHED) != 0 {
                    continue;
                }
                let children = self.shown_children(id)?;
                stack.extend(children.iter().rev().map(|&c| (Some(id), c)));
                out.push(PageNode {
                    id,
                    parent,
                    title: self.title_in(id)?,
                    children,
                    kind: attrs::get_str(&meta, "kind")
                        .map_or(PageKind::Page, |k| PageKind::from_name(&k)),
                    properties: own::read_props(id, &meta, &options[self.slot(id)?]),
                    icon: read_json(&meta, ICON),
                    cover: read_json(&meta, COVER),
                    description: attrs::get_str(&meta, DESCRIPTION).unwrap_or_default(),
                    template: attrs::get_bool(&meta, TEMPLATE),
                    locked: attrs::get_bool(&meta, flags::LOCKED),
                    expand: flags::read_expand(&meta),
                    tags: tags::read(&meta, &rules[self.slot(id)?])
                        .into_values()
                        .map(|name| Tag {
                            name,
                            color: Color::default(),
                        })
                        .collect(),
                });
            }
            self.dress_tags(&mut out, &rules);
            Ok(out)
        })
    }

    /// How a page is shared to the web, if it is (see [`ShareMirror`]).
    pub fn share(&self, id: PageId) -> Result<Option<ShareMirror>> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(match meta.get(SHARE) {
                Some(ValueOrContainer::Value(v)) => decode_share(&v),
                _ => None,
            })
        })
    }

    /// The pages shared to the web, whether or not they're in the trash.
    pub fn shared_pages(&self) -> Vec<PageId> {
        let mut out: Vec<PageId> = self
            .nodes
            .iter()
            .filter(|(id, n)| {
                self.tree_for(**id).is_ok_and(|tree| tree.get_meta(**n).is_ok_and(|m| {
                    matches!(m.get(SHARE), Some(ValueOrContainer::Value(v)) if decode_share(&v).is_some())
                }))
            })
            .map(|(id, _)| *id)
            .collect();
        out.sort();
        out
    }

    /// Records how a page is shared, or that it isn't (`None`). The server calls this after
    /// it changes its own record.
    pub fn set_share(&mut self, id: PageId, share: Option<&ShareMirror>) -> Result<()> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            match share {
                Some(s) => meta.insert(SHARE, encode_share(s))?,
                None => meta.delete(SHARE)?,
            }
            self.commit_all();
            Ok(())
        })
    }

    pub fn import(&mut self, bytes: &[u8]) -> Result<()> {
        let before = self.doc.oplog_vv();
        let result = self.guard.run(|| {
            crate::guard::import_checked(&self.doc, bytes)?;
            Ok(())
        });
        if matches!(result, Err(Error::WrongDocument)) {
            self.guard.poison();
        }
        result?;
        self.reindex();
        self.note_renames(0, &before)
    }

    pub fn export_snapshot(&self) -> Result<Vec<u8>> {
        self.guard
            .run(|| Ok(self.doc.export(ExportMode::Snapshot)?))
    }

    /// Imported updates still waiting for changes from another writer (see
    /// [`crate::Page::export_pending`]).
    pub fn export_pending(&self) -> Result<Option<Vec<u8>>> {
        self.guard.run(|| Ok(self.doc.export_pending_updates()?))
    }

    pub fn export_updates(&self, since: &VersionVector) -> Result<Vec<u8>> {
        self.guard
            .run(|| Ok(self.doc.export(ExportMode::updates(since))?))
    }

    pub fn version(&self) -> VersionVector {
        self.doc.oplog_vv()
    }

    /// The Loro peer this copy of the workspace writes as.
    pub fn peer(&self) -> u64 {
        self.doc.peer_id()
    }

    /// Every change in this workspace's history, oldest first. See [`crate::history`].
    pub fn changes(&self) -> Result<Vec<crate::history::Change>> {
        self.guard.run(|| Ok(crate::history::changes(&self.doc)))
    }

    /// The containers that hold page `id`'s entry: its title, properties, row values and
    /// database columns. A change that wrote to one of them changed the page.
    pub fn entry_containers(&self, id: PageId) -> Result<HashSet<loro::ContainerID>> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            let mut out = HashSet::new();
            out.insert(meta.id());
            meta.for_each(|_, v| {
                if let ValueOrContainer::Container(c) = v {
                    out.insert(c.id());
                }
            });
            Ok(out)
        })
    }

    /// Whether `change` wrote to any of `containers`.
    pub fn change_touches(
        &self,
        change: &crate::history::Change,
        containers: &HashSet<loro::ContainerID>,
    ) -> bool {
        self.entry_change_touches(None, change, containers)
    }

    /// Whether `change`, in the document that lists `page` (or this one, for `None`), wrote to
    /// any of `containers`.
    pub fn entry_change_touches(
        &self,
        page: Option<PageId>,
        change: &crate::history::Change,
        containers: &HashSet<loro::ContainerID>,
    ) -> bool {
        let slot = page.and_then(|p| self.slot(p).ok()).unwrap_or(0);
        self.guard
            .run(|| {
                Ok(crate::history::touched(self.doc_at(slot), change)
                    .iter()
                    .any(|c| containers.contains(c)))
            })
            .unwrap_or(false)
    }

    /// Names the kind of the next edit; see [`crate::Page::label_next`].
    pub fn label_next(&self, kind: &crate::history::Kind) {
        if let Some(m) = kind.message() {
            self.doc.set_next_commit_message(&m);
        }
    }

    /// The workspace as it was at `version`, to read from. Edits made to the copy go nowhere.
    pub fn fork_at(&self, version: &VersionVector) -> Result<Self> {
        let guard = Guard::default();
        let doc = guard.run(|| {
            if !self.doc.oplog_vv().includes_vv(version) {
                return Err(Error::Invalid(
                    "that version isn't in this workspace's history".into(),
                ));
            }
            let doc = self.doc.fork_at(&self.doc.vv_to_frontiers(version))?;
            doc.set_peer_id(u64::MAX - (LoroDoc::new().peer_id() >> 16))?;
            Ok(doc)
        })?;
        let mut ws = Self {
            guard,
            doc,
            id: self.id,
            nodes: HashMap::new(),
            slots: HashMap::new(),
            trees: Vec::new(),
            twins: Vec::new(),
            stand_ins: Vec::new(),
            renamed: HashSet::new(),
        };
        ws.reindex();
        Ok(ws)
    }

    /// What page `id`'s entry holds that history covers: its title, and every plain key
    /// (properties, row values, database columns and views) except those [`Entry`] leaves out.
    /// `None` when the page didn't exist at this version.
    pub fn entry(&self, id: PageId) -> Result<Option<Entry>> {
        if !self.nodes.contains_key(&id) {
            return Ok(None);
        }
        let title = self.title(id)?;
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            let mut keys = BTreeMap::new();
            meta.for_each(|key, value| {
                if let ValueOrContainer::Value(v) = value
                    && Entry::covers(key)
                {
                    keys.insert(
                        key.to_owned(),
                        serde_json::to_value(&v).unwrap_or(serde_json::Value::Null),
                    );
                }
            });
            Ok(Some(Entry { title, keys }))
        })
    }

    /// Puts page `id`'s entry back to `old` (from [`Self::entry`] on a fork), changing only
    /// what differs, as one edit labelled `kind`.
    pub fn restore_entry(
        &mut self,
        id: PageId,
        old: &Entry,
        kind: &crate::history::Kind,
    ) -> Result<()> {
        let Some(now) = self.entry(id)? else {
            return Err(Error::UnknownPage(id));
        };
        if &now == old {
            return Ok(());
        }
        let label = kind.message();
        let doc_label = |ws: &Self| -> Result<()> {
            if let Some(m) = &label {
                ws.doc_at(ws.slot(id)?).set_next_commit_message(m);
            }
            Ok(())
        };
        if now.title != old.title {
            doc_label(self)?;
            self.set_title(id, &old.title)?;
        }
        doc_label(self)?;
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            for (key, value) in &old.keys {
                if now.keys.get(key) != Some(value) {
                    meta.insert(
                        key,
                        serde_json::from_value::<LoroValue>(value.clone())
                            .map_err(|e| Error::Invalid(e.to_string()))?,
                    )?;
                }
            }
            for key in now.keys.keys() {
                if !old.keys.contains_key(key) {
                    meta.delete(key)?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    // ---- A page's entry, wherever it's listed ----

    /// Every change of the document that lists page `id` (this workspace's, or its restricted
    /// tree's), oldest first.
    pub fn entry_changes(&self, id: PageId) -> Result<Vec<crate::history::Change>> {
        let slot = self.slot(id)?;
        self.guard
            .run(|| Ok(crate::history::changes(self.doc_at(slot))))
    }

    /// A copy of the document that lists page `id`, to read the page's entry in at any of its
    /// versions, one after another.
    pub fn past_entry(&self, id: PageId) -> Result<PastEntry> {
        let slot = self.slot(id)?;
        let guard = Guard::default();
        let doc = guard.run(|| Ok(self.doc_at(slot).fork()))?;
        Ok(PastEntry {
            page: id,
            ws: Self {
                guard,
                doc,
                id: self.id,
                nodes: HashMap::new(),
                slots: HashMap::new(),
                trees: Vec::new(),
                twins: Vec::new(),
                stand_ins: Vec::new(),
                renamed: HashSet::new(),
            },
        })
    }

    // ---- Restricted trees ----

    /// The restricted trees attached, by ID.
    pub fn tree_ids(&self) -> Vec<WorkspaceId> {
        self.trees.iter().map(|t| t.id).collect()
    }

    /// The restricted tree page `id` is listed in, or `None` for the workspace's own.
    pub fn tree_of(&self, id: PageId) -> Option<WorkspaceId> {
        match self.slots.get(&id) {
            Some(0) | None => None,
            Some(n) => self.trees.get(n - 1).map(|t| t.id),
        }
    }

    /// Every page a restricted tree lists, and which trees do. A page can be in one and in the
    /// workspace's own tree too (moved on two devices at once, or listed there by someone else),
    /// and [`Self::tree_of`] then answers only where it shows.
    pub fn restricted_pages(&self) -> HashMap<PageId, HashSet<WorkspaceId>> {
        let mut out: HashMap<PageId, HashSet<WorkspaceId>> = HashMap::new();
        for (i, t) in self.trees.iter().enumerate() {
            let tree = self.tree_at(i + 1);
            for n in tree.nodes() {
                if !tree.is_node_deleted(&n).unwrap_or(true)
                    && let Some(id) = self.page_of(i + 1, n)
                {
                    out.entry(id).or_default().insert(t.id);
                }
            }
        }
        out
    }

    fn tree_slot(&self, tree: WorkspaceId) -> Result<usize> {
        self.trees
            .iter()
            .position(|t| t.id == tree)
            .map(|i| i + 1)
            .ok_or_else(|| Error::Invalid("no such restricted tree here".into()))
    }

    /// Makes a new, empty restricted tree, attached. It's created once, here; every other copy
    /// comes from its changes ([`Self::attach_tree`]).
    pub fn create_tree(&mut self) -> Result<WorkspaceId> {
        let doc = LoroDoc::new();
        crate::history::configure_workspace(&doc);
        let id = WorkspaceId::new();
        let meta = doc.get_map("meta");
        meta.insert("schema", i64::from(SCHEMA_VERSION))?;
        meta.insert("workspace", id.to_string())?;
        meta.insert("tree", true)?;
        doc.get_tree("pages").enable_fractional_index(0);
        doc.commit();
        self.trees.push(Tree { id, doc });
        Ok(id)
    }

    /// Attaches a restricted tree from its saved parts (a snapshot and updates). Attaching one
    /// already here imports the parts into it.
    ///
    /// `id` is the tree they were sent or stored as. The ID they hold themselves is only what
    /// someone who can edit the tree wrote: parts of another tree are refused rather than merged
    /// into that one, and an update that would make this tree out to be another is left out.
    pub fn attach_tree(&mut self, id: WorkspaceId, parts: &[&[u8]]) -> Result<()> {
        if self.trees.iter().any(|t| t.id == id) {
            return parts.iter().try_for_each(|p| self.tree_import(id, p));
        }
        // The first part is the whole tree as it once was, and the others are what changed since.
        let whole = parts.first().and_then(|first| Self::load(first).ok());
        let mut loaded = match whole {
            Some(whole) => whole,
            None => Self::load_all(parts)?,
        };
        if loaded.id != id {
            return Err(Error::WrongDocument);
        }
        for part in parts {
            let doc = &mut loaded.doc;
            let imported = loaded.guard.run(|| crate::guard::import_or_undo(doc, part));
            if !matches!(imported, Err(Error::WrongDocument)) {
                imported?;
            }
        }
        self.trees.push(Tree {
            id,
            doc: loaded.doc,
        });
        self.reindex();
        Ok(())
    }

    /// Detaches a restricted tree (this person can't reach it any more). Returns the pages it
    /// listed, whose documents the caller drops.
    pub fn detach_tree(&mut self, tree: WorkspaceId) -> Vec<PageId> {
        let Ok(slot) = self.tree_slot(tree) else {
            return Vec::new();
        };
        let gone: Vec<PageId> = self
            .slots
            .iter()
            .filter(|(_, s)| **s == slot)
            .map(|(id, _)| *id)
            .collect();
        self.trees.remove(slot - 1);
        self.reindex();
        gone
    }

    /// Imports changes into a restricted tree here. Changes that belong to another document, or
    /// that make this one out to be another, are refused and leave nothing behind: kept, they
    /// would be taken for known the next time they came, and saved.
    pub fn tree_import(&mut self, tree: WorkspaceId, bytes: &[u8]) -> Result<()> {
        let slot = self.tree_slot(tree)?;
        let before = self.doc_at(slot).oplog_vv();
        let doc = &mut self.trees[slot - 1].doc;
        let imported = self.guard.run(|| crate::guard::import_or_undo(doc, bytes));
        self.reindex();
        imported?;
        self.note_renames(slot, &before)
    }

    pub fn tree_export_snapshot(&self, tree: WorkspaceId) -> Result<Vec<u8>> {
        let slot = self.tree_slot(tree)?;
        self.guard
            .run(|| Ok(self.doc_at(slot).export(ExportMode::Snapshot)?))
    }

    pub fn tree_export_updates(&self, tree: WorkspaceId, since: &VersionVector) -> Result<Vec<u8>> {
        let slot = self.tree_slot(tree)?;
        self.guard
            .run(|| Ok(self.doc_at(slot).export(ExportMode::updates(since))?))
    }

    pub fn tree_export_pending(&self, tree: WorkspaceId) -> Result<Option<Vec<u8>>> {
        let slot = self.tree_slot(tree)?;
        self.guard
            .run(|| Ok(self.doc_at(slot).export_pending_updates()?))
    }

    pub fn tree_version(&self, tree: WorkspaceId) -> Result<VersionVector> {
        Ok(self.doc_at(self.tree_slot(tree)?).oplog_vv())
    }

    pub fn tree_peer(&self, tree: WorkspaceId) -> Result<u64> {
        Ok(self.doc_at(self.tree_slot(tree)?).peer_id())
    }

    /// Moves page `id`, with every page under it, into restricted tree `target`, or back into
    /// the workspace's own tree (`None`). The pages keep their IDs (their documents don't
    /// move), titles, properties, row values and order; the top page shows under the page it
    /// was under, for whoever can see that page. Returns the pages moved.
    pub fn move_to_tree(&mut self, id: PageId, target: Option<WorkspaceId>) -> Result<Vec<PageId>> {
        let from = self.slot(id)?;
        let to = match target {
            Some(t) => self.tree_slot(t)?,
            None => 0,
        };
        if from == to {
            return Ok(Vec::new());
        }
        let source = self.tree_at(from);
        let root = self.node(id)?;
        // Where it shows: under its parent page, or the page its tree showed under.
        let above: Option<PageId> = match source.parent(root) {
            Some(TreeParentId::Node(p)) => self.page_of(from, p),
            _ => self
                .tree_at(from)
                .get_meta(root)
                .ok()
                .and_then(|m| attrs::get_str(&m, UNDER))
                .and_then(|s| s.parse().ok()),
        };
        // The subtree, parents before children, each with its plain keys and title.
        struct Item {
            id: PageId,
            parent: Option<PageId>,
            title: String,
            keys: Vec<(String, LoroValue)>,
        }
        let mut items = Vec::new();
        let mut stack = vec![(root, None::<PageId>)];
        while let Some((node, parent)) = stack.pop() {
            let Some(page) = self.page_of(from, node) else {
                continue;
            };
            let meta = source.get_meta(node)?;
            let mut keys = Vec::new();
            meta.for_each(|k, v| {
                if let ValueOrContainer::Value(v) = v
                    && k != UNDER
                {
                    keys.push((k.to_owned(), v));
                }
            });
            items.push(Item {
                id: page,
                parent,
                title: self.title(page)?,
                keys,
            });
            let kids = source
                .children(TreeParentId::Node(node))
                .unwrap_or_default();
            stack.extend(kids.into_iter().rev().map(|k| (k, Some(page))));
        }
        let dest = self.tree_at(to);
        self.guard.run(|| {
            let mut placed: HashMap<PageId, TreeID> = HashMap::new();
            for item in &items {
                let parent = match item.parent {
                    Some(p) => TreeParentId::Node(placed[&p]),
                    None => match (to, above) {
                        // Into the workspace's own tree: under the page it showed under, when
                        // that's in the workspace's tree too.
                        (0, Some(a)) if self.slots.get(&a) == Some(&0) => {
                            TreeParentId::Node(self.node(a)?)
                        }
                        _ => TreeParentId::Root,
                    },
                };
                let index = dest.children_num(parent).unwrap_or(0);
                let node = dest.create_at(parent, index)?;
                let meta = dest.get_meta(node)?;
                for (k, v) in &item.keys {
                    meta.insert(k, v.clone())?;
                }
                let text = meta.insert_container("title", LoroText::new())?;
                text.insert(0, &item.title)?;
                if item.parent.is_none()
                    && to != 0
                    && let Some(a) = above
                {
                    meta.insert(UNDER, a.to_string())?;
                }
                placed.insert(item.id, node);
            }
            source.delete(root)?;
            self.commit_all();
            Ok(())
        })?;
        self.reindex();
        let moved: Vec<PageId> = items.into_iter().map(|i| i.id).collect();
        self.guard.run(|| {
            self.carry_tags(from, to, &moved)?;
            self.carry_options(from, to, &moved)?;
            self.commit_all();
            self.carry_names(from, to, &moved)?;
            self.commit_all();
            Ok(())
        })?;
        Ok(moved)
    }

    /// The names given to versions of page `id` in the document at `slot`, as kept: by version key.
    fn named_in(&self, slot: usize, id: PageId) -> Vec<(String, String)> {
        let prefix = format!("{id}/");
        let mut out = Vec::new();
        self.doc_at(slot).get_map(NAMED).for_each(|key, value| {
            if let Some(vid) = key.strip_prefix(&prefix)
                && let ValueOrContainer::Value(LoroValue::String(json)) = value
            {
                out.push((vid.to_owned(), json.to_string()));
            }
        });
        out
    }

    /// Moves the names of `pages`' versions along with them, out of the document they were in.
    fn carry_names(&self, from: usize, to: usize, pages: &[PageId]) -> Result<()> {
        let (source, dest) = (
            self.doc_at(from).get_map(NAMED),
            self.doc_at(to).get_map(NAMED),
        );
        for id in pages {
            for (vid, json) in self.named_in(from, *id) {
                let key = format!("{id}/{vid}");
                dest.insert(&key, json)?;
                source.delete(&key)?;
            }
        }
        Ok(())
    }

    /// The versions of page `id` someone named, newest first. They're kept in a map of their
    /// own, not in the page's entry, so naming a version isn't a change to the page.
    pub fn named_versions(&self, id: PageId) -> Result<Vec<NamedVersion>> {
        self.guard.run(|| {
            let slot = self.slots.get(&id).copied().unwrap_or(0);
            let mut kept: HashMap<String, String> = self.named_in(0, id).into_iter().collect();
            if slot != 0 {
                kept.extend(self.named_in(slot, id));
            }
            let mut out: Vec<NamedVersion> = kept
                .into_iter()
                .filter_map(|(vid, json)| {
                    let mut v = serde_json::from_str::<NamedVersion>(&json).ok()?;
                    v.id = vid;
                    Some(v)
                })
                .collect();
            out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
            Ok(out)
        })
    }

    /// Names a version of page `id` (or renames it), or takes its name away (`None`).
    pub fn name_version(
        &mut self,
        id: PageId,
        vid: &str,
        named: Option<&NamedVersion>,
    ) -> Result<()> {
        if vid.is_empty() || vid.chars().any(|c| c.is_control() || c == '/') {
            return Err(Error::Invalid("not a version id".into()));
        }
        let slot = self.slot(id)?;
        self.guard.run(|| {
            let map = self.doc_at(slot).get_map(NAMED);
            let key = format!("{id}/{vid}");
            // One from before, where everyone in the workspace has it.
            let everyones = self.doc.get_map(NAMED);
            if slot != 0 && everyones.get(&key).is_some() {
                everyones.delete(&key)?;
            }
            match named {
                Some(v) => map.insert(
                    &key,
                    serde_json::to_string(v).map_err(|e| Error::Invalid(e.to_string()))?,
                )?,
                None => map.delete(&key)?,
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Takes back what changed between `before` and `after` as a new edit, keeping everything
    /// else; see [`crate::Page::revert_change`]. For titles and properties: a page an edit
    /// created is better put in the trash than taken back, since that can be undone too.
    pub fn revert_change(&mut self, before: &VersionVector, after: &VersionVector) -> Result<()> {
        if !after.includes_vv(before) || !self.doc.oplog_vv().includes_vv(after) {
            return Err(Error::Invalid(
                "that change isn't in this workspace's history".into(),
            ));
        }
        let updates = self.guard.run(|| {
            let doc = self.doc.fork_at(&self.doc.vv_to_frontiers(after))?;
            crate::history::configure_workspace(&doc);
            doc.set_peer_id(u64::MAX - (LoroDoc::new().peer_id() >> 16))?;
            doc.revert_to(&doc.vv_to_frontiers(before))?;
            doc.commit();
            Ok(doc.export(ExportMode::updates(after))?)
        })?;
        self.import(&updates)
    }
}

/// A property value as stored: `{t: type, v: value}`, so a date stays a date and a text that
/// looks like one stays text.
fn encode_value(value: &PropertyValue) -> LoroValue {
    let (t, v): (&str, LoroValue) = match value {
        PropertyValue::Text(s) => ("text", s.as_str().into()),
        PropertyValue::Number(n) => ("number", (*n).into()),
        PropertyValue::Checkbox(b) => ("checkbox", (*b).into()),
        PropertyValue::Date(d) => ("date", d.to_string().into()),
        // Kept another way (`own`): never written as one.
        PropertyValue::Typed(_) => ("typed", LoroValue::Null),
    };
    let mut map = std::collections::HashMap::new();
    map.insert("t".to_owned(), t.into());
    map.insert("v".to_owned(), v);
    map.into()
}

fn decode_value(value: &LoroValue) -> Option<PropertyValue> {
    let LoroValue::Map(map) = value else {
        return None;
    };
    let v = map.get("v")?;
    Some(match (map.get("t")?, v) {
        (LoroValue::String(t), LoroValue::String(s)) if t.as_str() == "text" => {
            PropertyValue::Text(s.to_string())
        }
        (LoroValue::String(t), LoroValue::Double(n)) if t.as_str() == "number" => {
            PropertyValue::Number(*n)
        }
        (LoroValue::String(t), LoroValue::I64(n)) if t.as_str() == "number" => {
            PropertyValue::Number(*n as f64)
        }
        (LoroValue::String(t), LoroValue::Bool(b)) if t.as_str() == "checkbox" => {
            PropertyValue::Checkbox(*b)
        }
        (LoroValue::String(t), LoroValue::String(s)) if t.as_str() == "date" => {
            PropertyValue::Date(s.parse().ok()?)
        }
        _ => return None,
    })
}

fn encode_share(s: &ShareMirror) -> LoroValue {
    let mut map = std::collections::HashMap::new();
    map.insert("url".to_owned(), s.url.as_str().into());
    map.insert("subpages".to_owned(), s.include_subpages.into());
    map.insert("indexing".to_owned(), s.allow_indexing.into());
    map.insert("expires".to_owned(), s.expires_at.unwrap_or(0).into());
    map.insert("password".to_owned(), s.has_password.into());
    map.into()
}

fn decode_share(value: &LoroValue) -> Option<ShareMirror> {
    let LoroValue::Map(map) = value else {
        return None;
    };
    let flag = |k: &str| matches!(map.get(k), Some(LoroValue::Bool(true)));
    let LoroValue::String(url) = map.get("url")? else {
        return None;
    };
    Some(ShareMirror {
        url: url.to_string(),
        include_subpages: flag("subpages"),
        allow_indexing: flag("indexing"),
        expires_at: match map.get("expires") {
            Some(LoroValue::I64(n)) if *n > 0 => Some(*n),
            _ => None,
        },
        has_password: flag("password"),
    })
}

/// The key a property is stored under in its page's tree entry.
/// A value kept as JSON at `key` of a tree entry; none if it's missing or this build can't read
/// it.
fn read_json<T: serde::de::DeserializeOwned>(meta: &LoroMap, key: &str) -> Option<T> {
    serde_json::from_str(&attrs::get_str(meta, key)?).ok()
}

fn prop_key(name: &str) -> String {
    format!("{PROP_PREFIX}{name}")
}

const PROP_PREFIX: &str = "prop:";

/// Titles are one line, without the block marker.
/// How many letters two names start with alike, and how many more they end with alike.
fn around(old: &[char], new: &[char]) -> (usize, usize) {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix, suffix)
}

fn clean_title(title: &str) -> String {
    title
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' {
                ' '
            } else if c == MARKER {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}
