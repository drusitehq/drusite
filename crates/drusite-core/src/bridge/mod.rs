// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Markdown bridge: every page as a Markdown file in a folder on this device, kept in step
//! both ways. Edits to the files, by a person, an editor or an agent, come back into the pages;
//! edits in the app go out to the files.
//!
//! [`Core::bridge_sync`] does one round: it reads the files that changed since it last wrote
//! them and merges each into its page ([`merge`]), makes a page for each new file, moves to the
//! trash the pages whose files were deleted, then writes the pages that changed in the app.
//! [`watch`] runs a round whenever the folder or the pages change.
//!
//! The folder also keeps what it was written from ([`record`]), so one turned off and on again, or
//! chosen on another device, is compared with the pages instead of going over them. Files of pages
//! this workspace doesn't have, a folder that's all that's left, make them again ([`rebuild`]).
//!
//! The folder holds plain text, outside the encrypted store: it is off until someone picks a
//! folder, and only on that device.

pub mod paths;
mod rebuild;
mod record;
#[cfg(feature = "watch")]
pub mod watch;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use drusite_crdt::{Page, Patch, VersionVector};
use drusite_markdown::{BlockRef, Frontmatter, MdPage, Resolver};
use drusite_model::tag::tag_key;
use drusite_model::{Block, BlockKind, PageId, PageKind, Property, WorkspaceId};

use crate::api::{ApiError, ErrorCode, Event};
use crate::attachments::{blob_id, guess_mime, is_blob_id};
use crate::engine::{Core, patch_for};
use crate::folder::{Folder, stamp};
use crate::store::{BLOB_PREFIX, BridgeFile};
use drusite_crdt::merge::{self, Wanted};
use paths::{ATTACHMENTS, children_dir, file_name, layout, relative, resolve};

/// How a page links to another in its text.
pub const PAGE_LINK: &str = "drusite:page/";

/// The hidden file that marks a folder as this workspace's bridge folder.
const MARKER: &str = ".drusite";

/// The largest file a page's embed is read from.
const MAX_EMBED: u64 = 100 * 1024 * 1024;

/// What one round did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Files whose edits came back into their pages.
    pub merged: usize,
    /// Pages made for new files.
    pub created: usize,
    /// Pages moved to the trash because their files were deleted.
    pub trashed: usize,
    /// Files written from the pages.
    pub written: usize,
    /// What went wrong with single files; the round carried on past them.
    pub problems: Vec<String>,
    /// Files changed so lately that whoever changed them may still be writing them: left
    /// alone, neither read nor written over, for a later round.
    pub waiting: usize,
}

/// What became of one changed file.
enum Read {
    /// It came into its page, or made one (`created`).
    In { page: PageId, created: bool },
    /// It waits, as it is, because of a lock (`why`): it changes its page, or adds a page inside
    /// one, that's locked. `page` is its page, if it has one, which keeps it.
    Locked { page: Option<PageId>, why: String },
}

fn err(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Storage, e.to_string())
}

/// What to say when a page's file isn't written because it would go through a link; anything else
/// that kept it from being written ends the round.
fn outside(path: &str, e: std::io::Error) -> Result<String, ApiError> {
    if e.kind() == std::io::ErrorKind::InvalidInput {
        Ok(format!("{path}: {e}"))
    } else {
        Err(err(e))
    }
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Where an attachment is written, relative to the root; `None` for an ID that isn't one (a page's
/// blocks come from anyone who can edit it).
fn attachment_path(blob: &str, name: &str) -> Option<String> {
    if !is_blob_id(blob) {
        return None;
    }
    let prefix = blob.get(..BLOB_PREFIX)?;
    Some(format!("{ATTACHMENTS}/{prefix}/{}", file_name(name)))
}

/// The `.md` files under `root`, relative, with `/` between parts. Hidden entries, links and the
/// attachments folder are skipped.
///
/// Every stamp the bridge compares comes from [`std::fs::symlink_metadata`] or the open file, never
/// a directory listing's: on Windows those are copies that can lag behind the file.
fn scan(root: &Path) -> std::io::Result<Vec<(String, std::fs::Metadata)>> {
    let mut out = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || (rel.is_empty() && name == ATTACHMENTS) {
                continue;
            }
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let meta = std::fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                dirs.push((entry.path(), path));
            } else if meta.is_file() && name.to_lowercase().ends_with(".md") {
                out.push((path, meta));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len() + 1
            && let Some(h) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(h);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// Links and attachments for one page's file.
struct Links<'a> {
    root: &'a Folder,
    /// The file, relative to the root.
    from: &'a str,
    paths: &'a HashMap<PageId, String>,
    by_path: HashMap<String, PageId>,
    by_title: HashMap<String, PageId>,
    /// Every page's title, for links to pages shown as blocks and mentions.
    titles: &'a HashMap<PageId, String>,
    store: &'a crate::store::Store,
    /// Attachments the file names, to write beside it.
    out: RefCell<Vec<(String, String)>>,
    /// Files the file embeds that weren't attachments yet: their ID, name and bytes.
    new_files: RefCell<Vec<(String, String, Vec<u8>)>>,
}

impl<'a> Links<'a> {
    fn new(
        root: &'a Folder,
        from: &'a str,
        paths: &'a HashMap<PageId, String>,
        titles: &'a HashMap<PageId, String>,
        store: &'a crate::store::Store,
    ) -> Self {
        let by_path = paths
            .iter()
            .map(|(id, p)| (p.to_lowercase(), *id))
            .collect();
        let mut by_title = HashMap::new();
        for (id, t) in titles {
            by_title.entry(t.to_lowercase()).or_insert(*id);
        }
        Self {
            root,
            from,
            paths,
            by_path,
            by_title,
            titles,
            store,
            out: RefCell::new(Vec::new()),
            new_files: RefCell::new(Vec::new()),
        }
    }

    fn page_href(id: PageId) -> String {
        format!("{PAGE_LINK}{id}")
    }

    /// The bridge-relative path an embed points at, trying the file's folder, then the top.
    fn embedded(&self, dest: &str, wiki: bool) -> Option<String> {
        let dest = percent_decode(dest.split('#').next().unwrap_or(dest));
        let mut tries = vec![resolve(self.from, &dest)];
        if wiki {
            tries.push(resolve("x", &dest));
        }
        tries.into_iter().flatten().find(|p| self.root.is_file(p))
    }
}

impl Resolver for Links<'_> {
    fn page_title(&self, page: PageId) -> Option<String> {
        self.titles.get(&page).cloned()
    }

    fn link_out(&self, href: &str) -> String {
        if let Some(id) = href
            .strip_prefix(PAGE_LINK)
            .and_then(|s| s.parse::<PageId>().ok())
            && let Some(path) = self.paths.get(&id)
        {
            return relative(self.from, path);
        }
        href.to_owned()
    }

    fn link_in(&self, dest: &str, wiki: bool) -> String {
        let target = percent_decode(dest.split('#').next().unwrap_or(dest));
        if wiki {
            let key = target.trim().to_lowercase();
            let by_path = self
                .by_path
                .get(&format!("{key}.md"))
                .or_else(|| self.by_path.get(&key));
            if let Some(id) = by_path.or_else(|| self.by_title.get(&key)) {
                return Self::page_href(*id);
            }
            return dest.to_owned();
        }
        if !target.contains("://")
            && target.to_lowercase().ends_with(".md")
            && let Some(path) = resolve(self.from, &target)
            && let Some(id) = self.by_path.get(&path.to_lowercase())
        {
            return Self::page_href(*id);
        }
        dest.to_owned()
    }

    fn attachment_out(&self, blob: &str, name: &str) -> String {
        self.out
            .borrow_mut()
            .push((blob.to_owned(), name.to_owned()));
        attachment_path(blob, name)
            .map_or_else(|| file_name(name), |path| relative(self.from, &path))
    }

    fn attachment_in(&self, dest: &str, wiki: bool) -> Option<BlockKind> {
        let path = self.embedded(dest, wiki)?;
        let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
        // One already written out: found by its ID's start.
        let mut parts = path.split('/');
        if parts.next() == Some(ATTACHMENTS)
            && let Some(prefix) = parts.next()
            && let Ok(Some(blob)) = self.store.blob_by_prefix(prefix)
            && let Ok(Some(bytes)) = self.store.blob(&blob)
        {
            return Some(BlockKind::Attachment {
                mime: guess_mime(&name).to_owned(),
                size: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
                blob,
                name,
                sealed: None,
            });
        }
        // Any other file beside the notes becomes an attachment.
        let bytes = self.root.read_up_to(&path, MAX_EMBED).ok()??;
        let blob = blob_id(&bytes);
        let kind = BlockKind::Attachment {
            blob: blob.clone(),
            mime: guess_mime(&name).to_owned(),
            size: u32::try_from(bytes.len()).ok()?,
            name: name.clone(),
            sealed: None,
        };
        self.new_files.borrow_mut().push((blob, name, bytes));
        Some(kind)
    }
}

/// Whose pages a folder holds, by its marker.
fn owner_of(root: &Folder) -> Option<WorkspaceId> {
    root.read_to_string(MARKER)
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("workspace:")?.trim().parse().ok())
}

/// The frontmatter a page's file carries.
fn front_of(
    id: PageId,
    title: &str,
    kind: PageKind,
    template: bool,
    props: &[Property],
    path: &str,
) -> Frontmatter {
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md");
    Frontmatter {
        id: Some(id),
        kind,
        title: (stem != title).then(|| title.to_owned()),
        template,
        tags: Vec::new(),
        tags_apart: false,
        properties: props.to_vec(),
        extra: String::new(),
        ..Default::default()
    }
}

/// What the record remembers as the file's facts: its path, then its frontmatter.
fn meta_of(path: &str, front: &Frontmatter) -> String {
    format!("{path}\n{}", front.to_yaml())
}

fn wanted_of(page: &MdPage) -> Vec<Wanted> {
    page.blocks
        .iter()
        .map(|b| Wanted {
            style: None,
            id: match &b.id {
                Some(BlockRef::Block(id)) => Some(*id),
                _ => None,
            },
            kind: b.kind.clone(),
            indent: b.indent,
            spans: b.spans.clone(),
        })
        .collect()
}

impl Core {
    /// The bridge's folder and its last round.
    pub fn bridge_status(&self) -> Result<crate::api::BridgeStatus, ApiError> {
        Ok(crate::api::BridgeStatus {
            folder: self.store.bridge_folder()?,
            last: self.bridge_last.clone(),
        })
    }

    /// Remembers how a round went, and tells the UI when it did something or failed.
    pub fn bridge_record(&mut self, result: Result<Report, ApiError>) {
        let round = match result {
            Ok(r) => crate::api::BridgeRound {
                merged: u32::try_from(r.merged).unwrap_or(u32::MAX),
                created: u32::try_from(r.created).unwrap_or(u32::MAX),
                trashed: u32::try_from(r.trashed).unwrap_or(u32::MAX),
                written: u32::try_from(r.written).unwrap_or(u32::MAX),
                problems: r.problems,
                error: None,
            },
            Err(e) => crate::api::BridgeRound {
                error: Some(e.message),
                ..crate::api::BridgeRound::default()
            },
        };
        let quiet = round == crate::api::BridgeRound::default();
        if quiet && self.bridge_last.as_ref().is_some_and(|l| l.error.is_none()) {
            return;
        }
        self.bridge_last = Some(round);
        if let Ok(status) = self.bridge_status() {
            (self.events)(Event::BridgeChanged { status });
        }
    }

    /// The bridge's folder, if it's on.
    pub fn bridge_folder(&self) -> Result<Option<PathBuf>, ApiError> {
        Ok(self.store.bridge_folder()?.map(PathBuf::from))
    }

    /// [`Core::choose_bridge_folder`], refusing another workspace's folder.
    pub fn set_bridge_folder(&mut self, folder: Option<&Path>) -> Result<Report, ApiError> {
        self.choose_bridge_folder(folder, false)
    }

    /// Turns the bridge on with `folder` (made if it isn't there), or off. Changing folders
    /// forgets the old one's files; they stay on disk. Runs the first round at once.
    ///
    /// A folder that holds another workspace's pages is refused, unless `force` or this
    /// workspace has nothing in it yet (the folder is what's left, on a new device): its pages
    /// would become this one's too.
    pub fn choose_bridge_folder(
        &mut self,
        folder: Option<&Path>,
        force: bool,
    ) -> Result<Report, ApiError> {
        let mut before = Vec::new();
        let folder = match folder {
            Some(f) => {
                if !f.is_absolute() {
                    return Err(ApiError::new(
                        ErrorCode::Invalid,
                        "the Markdown folder must be a full path",
                    ));
                }
                std::fs::create_dir_all(f).map_err(err)?;
                let inside = Folder::new(f);
                let another = owner_of(&inside).is_some_and(|w| w != self.workspace.id());
                if another && !force && !self.is_untouched()? {
                    return Err(ApiError::new(
                        ErrorCode::OtherWorkspace,
                        "This folder holds another workspace's pages. Using it here copies them \
                         into this workspace, and the other workspace stops using the folder. \
                         Choose an empty folder to keep the two apart.",
                    ));
                }
                if !another {
                    before = record::read(&inside);
                }
                self.store.set_bridge_folder(Some(&f.to_string_lossy()))?;
                inside
                    .write(
                        MARKER,
                        format!(
                            "This folder holds a Drusite workspace's pages as Markdown.\nworkspace: {}\n",
                            self.workspace.id()
                        )
                        .as_bytes(),
                    )
                    .map_err(err)?;
                Some(f.to_string_lossy().into_owned())
            }
            None => None,
        };
        match folder {
            Some(f) => {
                self.bridge_remember(&Folder::new(Path::new(&f)), before)?;
                self.bridge_sync()
            }
            None => {
                self.store.set_bridge_folder(None)?;
                Ok(Report::default())
            }
        }
    }

    /// Takes up a folder's record of what its files were written from, so a file nobody changed
    /// since doesn't go over a page that was, and one that did is merged from there.
    ///
    /// Only for files that are there: one gone while the bridge was off isn't a page deleted.
    /// And not where the record is of a later version than this device has (a server restored
    /// from a backup): the file is the newer one, and comes in.
    fn bridge_remember(&mut self, root: &Folder, before: Vec<BridgeFile>) -> Result<(), ApiError> {
        if before.is_empty() {
            return Ok(());
        }
        let known: HashSet<&str> = before.iter().map(|r| r.path.as_str()).collect();
        let files = scan(root.root()).map_err(err)?;
        let there: HashSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        // Files moved since, by the page each says it is.
        let moved: HashSet<PageId> = files
            .iter()
            .filter(|(p, _)| !known.contains(p.as_str()))
            .filter_map(|(p, _)| {
                let text = root.read(p).ok()?;
                let text = String::from_utf8_lossy(&text);
                Frontmatter::parse(drusite_markdown::split_frontmatter(&text).0?).id
            })
            .collect();
        for r in &before {
            let Ok(id) = r.page.parse::<PageId>() else {
                continue;
            };
            if self.workspace.title(id).is_err()
                || !(there.contains(r.path.as_str()) || moved.contains(&id))
            {
                continue;
            }
            let (Ok((_, now)), Ok(then)) =
                (self.bridge_page(id), VersionVector::decode(&r.version))
            else {
                continue;
            };
            if now.includes_vv(&then) {
                self.store.put_bridge_file(r)?;
                // Looked at again whatever the record says: the page may have changed since.
                self.bridge_dirty.insert(id);
            }
        }
        Ok(())
    }

    /// One round of the bridge (see the module docs). Does nothing while it's off.
    pub fn bridge_sync(&mut self) -> Result<Report, ApiError> {
        self.bridge_sync_settled(std::time::Duration::ZERO)
    }

    /// One round, leaving alone each file someone changed less than `settle` ago
    /// ([`Report::waiting`]).
    ///
    /// A program that saves a file in place empties it, then writes it. A round in between would
    /// read the empty file, then rename the page's file over it, and the program's text would go
    /// into the file it had open, which is no longer in the folder: the edit lost. The watcher
    /// passes how long a burst of changes takes to settle, and comes back for the files left.
    pub fn bridge_sync_settled(&mut self, settle: std::time::Duration) -> Result<Report, ApiError> {
        let Some(root) = self.bridge_folder()? else {
            return Ok(Report::default());
        };
        let mut report = Report::default();
        if !root.is_dir() {
            return Err(ApiError::new(
                ErrorCode::Storage,
                format!("the Markdown folder {} isn't there", root.display()),
            ));
        }
        let folder = Folder::new(&root);
        // Without its marker the folder isn't the one the bridge wrote (a drive not mounted
        // over an empty mount point, a folder replaced): its missing files are not deletions.
        if !folder.is_file(MARKER) {
            return Err(ApiError::new(
                ErrorCode::Storage,
                format!(
                    "{} isn't the Markdown folder Drusite wrote (its {MARKER} file is gone); \
                     choose the folder again in Settings",
                    root.display()
                ),
            ));
        }
        if owner_of(&folder).is_some_and(|w| w != self.workspace.id()) {
            return Err(ApiError::new(
                ErrorCode::OtherWorkspace,
                format!(
                    "{} is another workspace's Markdown folder now, so this workspace no longer \
                     uses it; choose another folder in Settings",
                    root.display()
                ),
            ));
        }
        let files = scan(&root).map_err(err)?;
        let records: HashMap<String, BridgeFile> = self
            .store
            .bridge_files()?
            .into_iter()
            .map(|r| (r.page.clone(), r))
            .collect();
        let by_path: HashMap<&str, &BridgeFile> =
            records.values().map(|r| (r.path.as_str(), r)).collect();
        let mut seen: HashSet<PageId> = HashSet::new();
        let mut workspace_changed = false;
        let on_disk: HashSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        let now = std::time::SystemTime::now();
        let mut made: Vec<rebuild::Made> = Vec::new();

        // Files: what changed comes in.
        for (path, meta) in &files {
            let (mtime, size) = stamp(meta);
            let record = by_path.get(path.as_str()).copied();
            if let Some(r) = record
                && r.mtime == mtime
                && r.size == size
            {
                if let Ok(id) = r.page.parse() {
                    seen.insert(id);
                }
                continue;
            }
            // Changed just now: maybe still being written. (A time ahead of the clock isn't.)
            if meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age < settle)
            {
                report.waiting += 1;
                if let Some(id) = record.and_then(|r| r.page.parse().ok()) {
                    seen.insert(id);
                }
                continue;
            }
            let bytes = match folder.read(path) {
                Ok(b) => b,
                Err(e) => {
                    report.problems.push(format!("{path}: {e}"));
                    continue;
                }
            };
            let h = hash(&bytes);
            if let Some(r) = record
                && r.hash == h
            {
                // Touched, not changed.
                let mut r = r.clone();
                r.mtime = mtime;
                r.size = size;
                self.store.put_bridge_file(&r)?;
                if let Ok(id) = r.page.parse() {
                    seen.insert(id);
                }
                continue;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            // Left as it is until the merge is finished, and its page with it.
            if rebuild::has_conflict(&text) {
                if let Some(id) = record.and_then(|r| r.page.parse().ok()) {
                    seen.insert(id);
                }
                report.problems.push(format!(
                    "{path}: Git couldn't merge this file. Finish the merge, then its changes \
                     come in"
                ));
                continue;
            }
            match self.bridge_read(&folder, path, &text, record, &records, &seen, &on_disk) {
                // Not remembered as read, so the file isn't written over, and it comes in on
                // the first round after the page is unlocked.
                Ok(Read::Locked { page, why }) => {
                    if let Some(id) = page {
                        seen.insert(id);
                    }
                    report.problems.push(format!("{path}: {why}"));
                }
                Ok(Read::In { page: id, created }) => {
                    seen.insert(id);
                    // Remembered at once, so this file is this page's from now on; the empty
                    // facts make the next write put the page's IDs and frontmatter in it.
                    let version = record
                        .filter(|r| r.page == id.to_string())
                        .or_else(|| records.get(&id.to_string()))
                        .map(|r| r.version.clone())
                        .unwrap_or_default();
                    self.store.put_bridge_file(&BridgeFile {
                        page: id.to_string(),
                        path: path.clone(),
                        version,
                        hash: h,
                        meta: String::new(),
                        mtime,
                        size,
                    })?;
                    workspace_changed = true;
                    if created {
                        report.created += 1;
                        made.push(rebuild::Made {
                            page: id,
                            path: path.clone(),
                            text,
                        });
                    } else {
                        report.merged += 1;
                    }
                }
                Err(e) => report.problems.push(format!("{path}: {}", e.message)),
            }
        }

        // Pages whose files are gone were deleted there: to the trash. Not while a file is
        // still being written: it may be one of them, moved.
        for r in records.values().filter(|_| report.waiting == 0) {
            let Ok(id) = r.page.parse::<PageId>() else {
                continue;
            };
            if seen.contains(&id) {
                continue;
            }
            self.store.delete_bridge_file(&r.page)?;
            // A locked page stays, and its file is written again below.
            if self.workspace.locked(id).unwrap_or(false) {
                report.problems.push(format!(
                    "{}: \"{}\" is locked, so its file is put back",
                    r.path,
                    self.workspace.title(id).unwrap_or_default()
                ));
                continue;
            }
            if self.workspace.is_trashed(id).is_ok_and(|t| !t) {
                self.workspace.trash_page(id, crate::trash::now_ms())?;
                workspace_changed = true;
                report.trashed += 1;
            }
        }
        if !made.is_empty() {
            self.bridge_link_up(&folder, &made)?;
        }
        if workspace_changed {
            self.save_workspace()?;
        }

        // Pages: what changed goes out.
        self.bridge_write_all(&folder, &mut report)?;
        let record = record::text(&self.store.bridge_files()?);
        if record != self.bridge_recorded || !record::is_there(&folder) {
            record::write(&folder, &record).map_err(err)?;
            self.bridge_recorded = record;
        }
        Ok(report)
    }

    /// Brings one changed file into its page, or makes a page for it, unless a lock keeps it out.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn bridge_read(
        &mut self,
        root: &Folder,
        path: &str,
        text: &str,
        record: Option<&BridgeFile>,
        records: &HashMap<String, BridgeFile>,
        seen: &HashSet<PageId>,
        on_disk: &HashSet<&str>,
    ) -> Result<Read, ApiError> {
        let nodes = self.workspace.pages()?;
        let paths = layout(&nodes);
        let titles: HashMap<PageId, String> =
            nodes.iter().map(|n| (n.id, n.title.clone())).collect();
        let links = Links::new(root, path, &paths, &titles, &self.store);
        let mut md = drusite_markdown::read(text, &links);
        let new_files = links.new_files.take();
        drop(links);
        for (blob, _, bytes) in &new_files {
            self.store.put_blob(blob, bytes, false)?;
        }
        if !new_files.is_empty()
            && let Some(notify) = &self.on_change
        {
            notify();
        }

        // Which page: the one the file names, else the one last written there. Not if another
        // file already is that page (this one's a copy): then it's a new page.
        let known = |id: PageId| {
            self.workspace.title(id).is_ok()
                && !seen.contains(&id)
                && records
                    .get(&id.to_string())
                    .is_none_or(|r| r.path == path || !on_disk.contains(r.path.as_str()))
        };
        let page = md.front.id.filter(|&id| known(id)).or_else(|| {
            record
                .and_then(|r| r.page.parse().ok())
                .filter(|&id| known(id))
        });
        let stem = path
            .rsplit('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".md")
            .trim_end_matches(".MD")
            .to_owned();
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_owned();

        let Some(id) = page else {
            // A new file: a new page where its folder says.
            if let Some(why) = self.bridge_locked_dir(&dir)? {
                return Ok(Read::Locked { page: None, why });
            }
            let parent = self.bridge_parent(&dir)?;
            let title = md.front.title.clone().unwrap_or(stem);
            // A canvas's shapes can't come from Markdown: a copied canvas file is a page of its
            // text.
            let kind = match md.front.kind {
                PageKind::Canvas => PageKind::Page,
                k => k,
            };
            if !parent.is_some_and(|p| self.workspace.has_tags_column(p)) {
                md.front.take_tags();
            }
            let mut page =
                self.workspace
                    .create_page_of(parent, &title, kind, &md.front.properties)?;
            let base = page.version();
            page.set_label(Some(&drusite_crdt::history::Kind::Folder));
            merge::merge(&mut page, &base, &wanted_of(&md))?;
            page.set_label(None);
            self.store.create_page(&page)?;
            if kind == PageKind::Database {
                self.database_from_file(page.id(), text)?;
            }
            // A new file in a database's folder is a new row: its frontmatter is its values.
            for p in &md.front.properties {
                if self.row_property_from_file(page.id(), &p.name, Some(&p.value))? {
                    self.workspace.set_property(page.id(), &p.name, None)?;
                } else if md.front.types.contains_key(&p.name) {
                    self.property_from_file(page.id(), p, &md.front, false)?;
                }
            }
            for tag in &md.front.tags {
                self.workspace.set_tag(page.id(), tag, true)?;
            }
            // A page that can't be a template (a database's file) stays an ordinary one.
            if md.front.template {
                let _ = self.workspace.set_template(page.id(), true);
            }
            self.changed(*page.id().as_uuid());
            return Ok(Read::In {
                page: page.id(),
                created: true,
            });
        };

        // A locked page takes nothing from its file: not its text, title, properties or place.
        // Nor does a page move inside a locked one.
        if self.workspace.locked(id)? {
            let why = format!(
                "\"{}\" is locked; unlock it in Drusite to bring this file's changes in",
                self.workspace.title(id)?
            );
            return Ok(Read::Locked {
                page: Some(id),
                why,
            });
        }
        let own_path = records.get(&id.to_string()).map(|r| r.path.as_str());
        if own_path != Some(path)
            && let Some(why) = self.bridge_locked_dir(&dir)?
        {
            return Ok(Read::Locked {
                page: Some(id),
                why,
            });
        }

        if self.workspace.is_trashed(id)? {
            // A file brought back for a page in the trash brings the page back too.
            self.workspace.restore_page(id)?;
        }
        let own = records.get(&id.to_string());
        let mut base_front = own
            .and_then(|r| r.meta.split_once('\n'))
            .map(|(_, yaml)| Frontmatter::parse(yaml));
        let base_path = own.map(|r| r.path.as_str());
        if !self.workspace.tags_name_taken(id) {
            md.front.take_tags();
            if let Some(f) = &mut base_front {
                f.take_tags();
            }
        }

        // Where it is and what it's called.
        if base_path != Some(path) {
            // Moved or renamed in the folder.
            let parent = self.bridge_parent(&dir)?;
            if parent
                != self
                    .workspace
                    .pages()?
                    .iter()
                    .find(|n| n.id == id)
                    .and_then(|n| n.parent)
                && parent != Some(id)
            {
                let index = self
                    .workspace
                    .pages()?
                    .iter()
                    .filter(|n| n.parent == parent)
                    .count();
                let _ = self.workspace.move_page(id, parent, index);
            }
            let old_stem = base_path.map(|p| {
                p.rsplit('/')
                    .next()
                    .unwrap_or(p)
                    .trim_end_matches(".md")
                    .to_owned()
            });
            // A journal entry keeps its day's name, whatever its file is called: the file goes
            // back to it on the next round.
            if old_stem.as_deref() != Some(stem.as_str())
                && self.workspace.fixed_title(id)?.is_none()
            {
                self.workspace.set_title(id, &stem)?;
            }
        } else if md.front.title != base_front.as_ref().and_then(|f| f.title.clone())
            && let Some(title) = &md.front.title
            && self.workspace.fixed_title(id)?.is_none()
        {
            self.workspace.set_title(id, title)?;
        }
        // Properties and kind that changed in the file since it was written.
        let base_props = match &base_front {
            Some(f) => f.properties.clone(),
            None => self.workspace.properties(id)?,
        };
        for p in &md.front.properties {
            if !base_props.contains(p) {
                self.property_from_file(id, p, &md.front, true)?;
            }
        }
        for p in &base_props {
            if !md.front.properties.iter().any(|q| q.name == p.name)
                && !self.row_property_from_file(id, &p.name, None)?
            {
                self.workspace.set_property(id, &p.name, None)?;
            }
        }
        // Tags put on or taken off in the file.
        let base_tags = match &base_front {
            Some(f) => f.tags.clone(),
            None => self.workspace.tags(id)?,
        };
        let has = |tags: &[String], tag: &str| tags.iter().any(|t| tag_key(t) == tag_key(tag));
        for tag in md.front.tags.iter().filter(|t| !has(&base_tags, t)) {
            self.workspace.set_tag(id, tag, true)?;
        }
        for tag in base_tags.iter().filter(|t| !has(&md.front.tags, t)) {
            self.workspace.set_tag(id, tag, false)?;
        }
        // Marked or unmarked as a template in the file.
        let base_template = match &base_front {
            Some(f) => f.template,
            None => self.workspace.is_template(id)?,
        };
        if md.front.template != base_template {
            let _ = self.workspace.set_template(id, md.front.template);
        }

        // The text. A canvas's file is its text to read, never written back: where a note sits
        // can't be said in Markdown, and a merge that guessed would move things.
        if self.workspace.kind(id)? == PageKind::Canvas {
            return Ok(Read::In {
                page: id,
                created: false,
            });
        }
        let base = match own.map(|r| VersionVector::decode(&r.version)) {
            Some(Ok(v)) => Some(v),
            _ => None,
        };
        let wanted = wanted_of(&md);
        self.bridge_merge(id, base, &wanted)?;
        Ok(Read::In {
            page: id,
            created: false,
        })
    }

    /// Why a page can't be added in a folder (relative to the bridge's), if it can't: the page
    /// it would go inside, the deepest the folder already stands for, is locked. A locked
    /// database still takes new rows, as in the app.
    fn bridge_locked_dir(&self, dir: &str) -> Result<Option<String>, ApiError> {
        if dir.is_empty() {
            return Ok(None);
        }
        let nodes = self.workspace.pages()?;
        let paths = layout(&nodes);
        let mut inside = None;
        let mut at = String::new();
        for part in dir.split('/') {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(part);
            match paths
                .iter()
                .find(|(_, p)| children_dir(p).eq_ignore_ascii_case(&at))
            {
                Some((id, _)) => inside = Some(*id),
                None => break,
            }
        }
        let Some(node) = inside.and_then(|id| nodes.into_iter().find(|n| n.id == id)) else {
            return Ok(None);
        };
        if node.kind == PageKind::Database || !self.workspace.locked(node.id)? {
            return Ok(None);
        }
        Ok(Some(format!(
            "\"{}\" is locked; unlock it in Drusite to bring this file in",
            node.title
        )))
    }

    /// The page a folder (relative to the bridge's) stands for, making pages for folders that
    /// have none yet. `""` is the top level.
    fn bridge_parent(&mut self, dir: &str) -> Result<Option<PageId>, ApiError> {
        if dir.is_empty() {
            return Ok(None);
        }
        let mut parent = None;
        let mut at = String::new();
        for part in dir.split('/') {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(part);
            let paths = layout(&self.workspace.pages()?);
            let found = paths
                .iter()
                .find(|(_, p)| children_dir(p).eq_ignore_ascii_case(&at))
                .map(|(id, _)| *id);
            parent = Some(match found {
                Some(id) => id,
                None => {
                    let page = self.workspace.create_page(parent, part)?;
                    self.store.create_page(&page)?;
                    self.changed(*page.id().as_uuid());
                    page.id()
                }
            });
        }
        Ok(parent)
    }

    /// Merges a file's blocks into a page, open or not. With no base (a file never written
    /// from this page), the file's version wins wherever it differs.
    fn bridge_merge(
        &mut self,
        id: PageId,
        base: Option<VersionVector>,
        wanted: &[Wanted],
    ) -> Result<(), ApiError> {
        let run = |page: &mut Page| -> Result<Patch, ApiError> {
            let base = base
                .clone()
                .filter(|b| page.version().includes_vv(b))
                .unwrap_or_else(|| page.version());
            page.set_label(Some(&drusite_crdt::history::Kind::Folder));
            let out = merge::merge(page, &base, wanted);
            page.set_label(None);
            Ok(out?)
        };
        if let Some(open) = self.open.get_mut(&id) {
            let patch = run(&mut open.page)?;
            self.store.save_page(&open.page, &mut open.at)?;
            let view = patch_for(&open.page, &patch.updated, &patch.removed)?;
            if !view.is_empty() {
                (self.events)(Event::PageChanged {
                    page: id,
                    patch: view,
                });
            }
        } else {
            let (mut page, mut at) = self.store.load_page(id)?;
            run(&mut page)?;
            self.store.save_page(&page, &mut at)?;
        }
        self.changed(*id.as_uuid());
        Ok(())
    }

    /// A page's blocks and version, from the open copy if there is one. A canvas's are its
    /// text in reading order ([`canvas_text`]).
    pub(crate) fn bridge_page(&self, id: PageId) -> Result<(Vec<Block>, VersionVector), ApiError> {
        let of = |page: &Page| -> Result<Vec<Block>, ApiError> {
            if page.is_canvas() {
                canvas_text(page)
            } else {
                Ok(page.blocks()?)
            }
        };
        if let Some(open) = self.open.get(&id) {
            return Ok((of(&open.page)?, open.page.version()));
        }
        let (page, _) = self.store.load_page(id)?;
        Ok((of(&page)?, page.version()))
    }

    /// Writes every page whose file is out of date, and removes the files of pages that went.
    #[allow(clippy::too_many_lines)]
    fn bridge_write_all(&mut self, root: &Folder, report: &mut Report) -> Result<(), ApiError> {
        let nodes = self.workspace.pages()?;
        let paths = layout(&nodes);
        let titles: HashMap<PageId, String> =
            nodes.iter().map(|n| (n.id, n.title.clone())).collect();
        let records: HashMap<String, BridgeFile> = self
            .store
            .bridge_files()?
            .into_iter()
            .map(|r| (r.page.clone(), r))
            .collect();
        // Each page is crossed off once its file is right, so a round that fails partway
        // leaves the rest for the next.
        let dirty: HashSet<PageId> = self.bridge_dirty.clone();
        let shown: HashSet<PageId> = nodes.iter().map(|n| n.id).collect();
        self.bridge_dirty.retain(|id| shown.contains(id));

        // Files of pages no longer shown (in the trash, deleted) go.
        let live: HashSet<String> = nodes.iter().map(|n| n.id.to_string()).collect();
        for r in records.values() {
            if !live.contains(&r.page) {
                // Unless it changed since: then it stays, to bring its page back.
                let _ = root.remove_unchanged(&r.path, (r.mtime, r.size));
                self.store.delete_bridge_file(&r.page)?;
            }
        }

        let clock = crate::database::Clock::utc();
        let dbs = crate::database::compute::Db::new(&self.workspace, clock.now, clock.utc_offset);
        let mut fronts = HashMap::new();
        for node in &nodes {
            let path = &paths[&node.id];
            let template = self.workspace.node_is_template(node);
            let mut front = front_of(
                node.id,
                &node.title,
                node.kind,
                template,
                &node.properties,
                path,
            );
            // A row's values, and a database's schema (see database::markdown).
            let (values, extra) = self.database_front(node.id, &dbs);
            front.properties.extend(values);
            front.extra = extra;
            front.tags = node.tags.iter().map(|t| t.name.clone()).collect();
            front.tags_apart = !front.tags.is_empty() && self.workspace.tags_name_taken(node.id);
            fronts.insert(node.id, front);
        }
        drop(dbs);
        for node in &nodes {
            let path = &paths[&node.id];
            let front = fronts.remove(&node.id).unwrap_or_default();
            let meta = meta_of(path, &front);
            let record = records.get(&node.id.to_string());
            let fresh = record.is_some_and(|r| r.meta == meta) && !dirty.contains(&node.id);
            if fresh {
                continue;
            }
            // A file that isn't as this round last saw it (changed, deleted, or not read yet
            // because it's still being written) isn't written over: it comes in first, on the
            // next round.
            if let Some(r) = record
                && root.stamp(&r.path) != Some((r.mtime, r.size))
            {
                self.bridge_dirty.insert(node.id);
                continue;
            }
            // On its way from the server, or listed here and another workspace's.
            if !self.open.contains_key(&node.id) && !self.store.is_here(&node.id.to_string())? {
                self.bridge_dirty.insert(node.id);
                continue;
            }
            let (blocks, version) = self.bridge_page(node.id)?;
            if let Some(r) = record
                && r.meta == meta
                && VersionVector::decode(&r.version).is_ok_and(|v| v == version)
            {
                self.bridge_dirty.remove(&node.id);
                continue;
            }
            // Written again on the next round too (an attachment still on its way).
            let mut again = false;
            let links = Links::new(root, path, &paths, &titles, &self.store);
            let text = drusite_markdown::write(&front, &blocks, &links);
            let attachments = links.out.take();
            drop(links);
            for (blob, name) in attachments {
                let Some(file) = attachment_path(&blob, &name) else {
                    report
                        .problems
                        .push(format!("{path}: \"{name}\" isn't a file Drusite can write"));
                    continue;
                };
                if root.is_file(&file) {
                    continue;
                }
                // Only a file of this workspace: a block can name one of another's.
                let bytes = if self.store.blob_here(&blob)? {
                    self.store.blob(&blob)?
                } else {
                    None
                };
                match bytes {
                    Some(bytes) => {
                        if let Err(e) = root.write(&file, &bytes) {
                            report.problems.push(outside(&file, e)?);
                        }
                    }
                    // Not here yet: fetched, and written on a later round.
                    None => {
                        self.wanted_blobs.insert(blob);
                        again = true;
                    }
                }
            }
            // A different file where this one goes, written by someone else, isn't overwritten
            // unread: it comes in first, on the next round.
            if record.is_none_or(|r| r.path != *path)
                && std::fs::symlink_metadata(root.root().join(path)).is_ok()
                && !records.values().any(|r| r.path == *path)
            {
                self.bridge_dirty.insert(node.id);
                report
                    .problems
                    .push(format!("{path}: already there; reading it before writing"));
                continue;
            }
            let (mtime, size) = match root.write(path, text.as_bytes()) {
                Ok(written) => written,
                Err(e) => {
                    report.problems.push(outside(path, e)?);
                    self.bridge_dirty.insert(node.id);
                    continue;
                }
            };
            if let Some(r) = record
                && r.path != *path
            {
                let _ = root.remove_unchanged(&r.path, (r.mtime, r.size));
            }
            self.store.put_bridge_file(&BridgeFile {
                page: node.id.to_string(),
                path: path.clone(),
                version: version.encode(),
                hash: hash(text.as_bytes()),
                meta,
                mtime,
                size,
            })?;
            if !again {
                self.bridge_dirty.remove(&node.id);
            }
            report.written += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// A canvas's text in reading order, for its Markdown file: each frame (left to right, top to
/// bottom) as a heading followed by the text in it, then the text that isn't in a frame.
pub(crate) fn canvas_text(page: &Page) -> Result<Vec<Block>, ApiError> {
    use drusite_model::canvas::{Shape, ShapeKind};
    use drusite_model::{HeadingLevel, Span};
    let shapes = page.shapes()?;
    let by_id: HashMap<_, _> = shapes.iter().map(|s| (s.id, s)).collect();
    let frame_of = |s: &Shape| {
        s.frame
            .and_then(|f| by_id.get(&f))
            .filter(|f| f.kind == ShapeKind::Frame)
            .copied()
    };
    let at = |s: &Shape| match frame_of(s) {
        Some(f) => (f.at[0] + s.at[0], f.at[1] + s.at[1]),
        None => (s.at[0], s.at[1]),
    };
    // Rows of 80 units, then left to right: how people read a board.
    #[allow(clippy::cast_possible_truncation)]
    let key = |s: &Shape| {
        let (x, y) = at(s);
        ((y / 80.0).round() as i64, x as i64)
    };
    let texts: HashMap<_, _> = page
        .blocks()?
        .into_iter()
        .filter_map(|b| match b.kind {
            BlockKind::CanvasText { shape } => Some((shape, b)),
            _ => None,
        })
        .collect();
    let mut frames: Vec<&Shape> = shapes
        .iter()
        .filter(|s| s.kind == ShapeKind::Frame)
        .collect();
    frames.sort_by_key(|s| key(s));
    let mut out = Vec::new();
    let texts_in = |frame: Option<drusite_model::ShapeId>, out: &mut Vec<Block>| {
        let mut list: Vec<&Shape> = shapes
            .iter()
            .filter(|s| frame_of(s).map(|f| f.id) == frame && texts.contains_key(&s.id))
            .collect();
        list.sort_by_key(|s| key(s));
        for s in list {
            let mut b = texts[&s.id].clone();
            if b.text().trim().is_empty() {
                continue;
            }
            b.kind = BlockKind::Paragraph;
            b.indent = 0;
            out.push(b);
        }
    };
    for f in frames {
        out.push(Block {
            style: Default::default(),
            id: drusite_model::BlockId::from_uuid(*f.id.as_uuid()),
            kind: BlockKind::Heading {
                level: HeadingLevel::H2,
            },
            indent: 0,
            spans: vec![Span::plain(
                f.name.clone().unwrap_or_else(|| "Frame".into()),
            )],
        });
        texts_in(Some(f.id), &mut out);
    }
    texts_in(None, &mut out);
    Ok(out)
}
