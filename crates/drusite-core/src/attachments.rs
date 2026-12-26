// SPDX-License-Identifier: AGPL-3.0-or-later

//! Attachments on this device: files kept in the store by the BLAKE3 hash of their content,
//! sent to the server and fetched from it by the sync driver.

use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use drusite_model::BlockKind;

use crate::api::{ApiError, ErrorCode, Event};
use crate::engine::Core;

/// Whether `s` is an attachment ID: 64 lowercase hex digits.
pub fn is_blob_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A block's file and its key, if it shows one: an attachment, or a callout's picture.
pub(crate) fn block_file(kind: &BlockKind) -> Option<(&str, Option<&drusite_model::SealedFile>)> {
    match kind {
        BlockKind::Attachment { blob, sealed, .. } => Some((blob.as_str(), sealed.as_ref())),
        BlockKind::Callout {
            image: Some(file), ..
        } => Some((file.blob.as_str(), file.sealed.as_ref())),
        _ => None,
    }
}

/// The block with its file's key `sealed` instead (or none).
fn with_sealed(kind: &BlockKind, sealed: Option<drusite_model::SealedFile>) -> BlockKind {
    match kind {
        BlockKind::Attachment {
            blob,
            name,
            mime,
            size,
            ..
        } => BlockKind::Attachment {
            blob: blob.clone(),
            name: name.clone(),
            mime: mime.clone(),
            size: *size,
            sealed,
        },
        BlockKind::Callout {
            icon,
            image: Some(file),
            variant,
        } => BlockKind::Callout {
            variant: *variant,
            icon: icon.clone(),
            image: Some(drusite_model::PageFile {
                sealed,
                ..file.clone()
            }),
        },
        other => other.clone(),
    }
}

/// The sealed form of `blob` in a page's blocks, if one of them carries it.
fn sealed_in(page: &drusite_crdt::Page, blob: &str) -> Option<drusite_model::SealedFile> {
    page.blocks()
        .ok()?
        .into_iter()
        .find_map(|b| match block_file(&b.kind) {
            Some((b2, Some(s))) if b2 == blob => Some(s.clone()),
            _ => None,
        })
}

/// Where a file the workspace document holds is: a page's icon or cover, or an icon of the
/// workspace's library.
#[derive(Clone)]
pub(crate) enum EntryFile {
    Icon(drusite_model::PageId),
    Cover(drusite_model::PageId),
    Library(drusite_model::WorkspaceIcon),
}

/// The files the workspace document holds (uploaded icons and covers, and the icon library's),
/// with where each is.
pub(crate) fn entry_files(
    ws: &drusite_crdt::Workspace,
) -> Vec<(EntryFile, drusite_model::PageFile)> {
    let mut out = Vec::new();
    for n in ws.pages().unwrap_or_default() {
        if let Some(drusite_model::PageIcon::Image { file }) = &n.icon {
            out.push((EntryFile::Icon(n.id), file.clone()));
        }
        if let Some(drusite_model::CoverImage::Image { file }) = n.cover.as_ref().map(|c| &c.image)
        {
            out.push((EntryFile::Cover(n.id), file.clone()));
        }
    }
    for icon in ws.icons().unwrap_or_default() {
        let file = icon.file.clone();
        out.push((EntryFile::Library(icon), file));
    }
    out
}

/// Gives an icon or cover `file` instead (the same file, with or without its key).
fn set_entry_file(
    ws: &mut drusite_crdt::Workspace,
    which: EntryFile,
    file: drusite_model::PageFile,
) -> Result<(), ApiError> {
    match which {
        EntryFile::Icon(page) => {
            ws.set_icon(page, Some(&drusite_model::PageIcon::Image { file }))?
        }
        EntryFile::Cover(page) => {
            if let Some(mut cover) = ws.cover(page)? {
                cover.image = drusite_model::CoverImage::Image { file };
                ws.set_cover(page, Some(&cover))?;
            }
        }
        EntryFile::Library(icon) => {
            let id = icon.id.clone();
            ws.set_library_icon(&id, Some(&drusite_model::WorkspaceIcon { file, ..icon }))?
        }
    }
    Ok(())
}

/// Which references to files get a key ([`Core::seal_files`]).
pub(crate) enum Seal<'a> {
    /// Of each document, these files.
    In(&'a HashMap<uuid::Uuid, BTreeSet<String>>),
    /// These files, where this device put them.
    Ours(&'a BTreeSet<String>),
}

impl Seal<'_> {
    fn looks_at(&self, doc: &uuid::Uuid) -> bool {
        match self {
            Self::In(docs) => docs.contains_key(doc),
            Self::Ours(_) => true,
        }
    }

    fn takes(
        &self,
        store: &crate::store::Store,
        doc: &uuid::Uuid,
        blob: &str,
        writer: Option<u64>,
    ) -> bool {
        match self {
            Self::In(docs) => docs.get(doc).is_some_and(|files| files.contains(blob)),
            Self::Ours(files) => {
                files.contains(blob)
                    && writer.is_some_and(|w| store.is_own_peer(&doc.to_string(), w))
            }
        }
    }
}

/// The key of each file sealed in one go.
#[derive(Default)]
struct Keys(HashMap<String, drusite_model::SealedFile>);

impl Keys {
    /// The file's key: the one this device knows, if it's right, or a new one. None if the file
    /// isn't here.
    fn of(
        &mut self,
        store: &mut crate::store::Store,
        ws: &uuid::Uuid,
        blob: &str,
    ) -> Result<Option<drusite_model::SealedFile>, ApiError> {
        if let Some(r) = self.0.get(blob) {
            return Ok(Some(r.clone()));
        }
        let Some(bytes) = store.blob(blob)? else {
            return Ok(None);
        };
        let known = crate::e2ee::file_ref(store, blob)?
            .filter(|r| crate::e2ee::seal_for_upload(ws, r, &bytes).is_ok());
        let r = match known {
            Some(r) => r,
            None => crate::e2ee::seal_new_file(store, ws, blob, &bytes)?,
        };
        self.0.insert(blob.to_owned(), r.clone());
        Ok(Some(r))
    }
}

/// The ID of a file's content.
pub fn blob_id(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// A file name fit for a block: one line, no path.
fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let one_line: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = one_line.trim();
    if trimmed.is_empty() {
        "file".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The longest side a picture made for a screen has: sharp on any display, quick to make.
const PICTURE_SIDE: u32 = 4096;

/// A media type from a file name, for when the caller didn't know one.
pub fn guess_mime(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "pdf" => "application/pdf",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "txt" | "md" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

impl Core {
    /// Keeps a file and returns the attachment block for it.
    pub fn attach(&mut self, name: &str, mime: &str, bytes: &[u8]) -> Result<BlockKind, ApiError> {
        let size = u32::try_from(bytes.len())
            .map_err(|_| ApiError::new(ErrorCode::Invalid, "files over 4 GB can't be attached"))?;
        let blob = blob_id(bytes);
        self.store.put_blob(&blob, bytes, false)?;
        if let Some(notify) = &self.on_change {
            notify();
        }
        let name = clean_name(name);
        let mime = if mime.trim().is_empty() || !mime.contains('/') {
            guess_mime(&name).to_owned()
        } else {
            mime.trim().to_ascii_lowercase()
        };
        // Sent (again) whether or not the server has it: that's how it knows this person does, and an
        // encrypted workspace's may have it under another key only.
        self.store.set_blob_pending(&blob)?;
        // In an end-to-end encrypted workspace, sealed at once with a key of its own, which the
        // block carries (docs/phase11.md §7.1).
        let ws = *self.workspace.id().as_uuid();
        let sealed = if crate::e2ee::is_encrypted(&self.store, &ws)? {
            Keys::default().of(&mut self.store, &ws, &blob)?
        } else {
            None
        };
        Ok(BlockKind::Attachment {
            blob,
            name,
            mime,
            size,
            sealed,
        })
    }

    pub(crate) fn add_attachment(
        &mut self,
        name: &str,
        mime: &str,
        data: &str,
    ) -> Result<BlockKind, ApiError> {
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| ApiError::new(ErrorCode::Invalid, "the file isn't base64"))?;
        self.attach(name, mime, &bytes)
    }

    /// A file's bytes, if it's on this device.
    pub fn attachment(&self, blob: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self.store.blob(blob)?)
    }

    pub(crate) fn read_attachment(&mut self, blob: &str) -> Result<String, ApiError> {
        Ok(STANDARD.encode(self.attachment_here(blob)?))
    }

    /// A picture as every screen can show it: a HEIF one as JPEG (with its type), any other
    /// as it is.
    pub(crate) fn read_picture(
        &mut self,
        blob: &str,
    ) -> Result<(String, Option<String>), ApiError> {
        let bytes = self.attachment_here(blob)?;
        if !drusite_image::is_heif(&bytes) {
            return Ok((STANDARD.encode(bytes), None));
        }
        let jpeg = drusite_image::heif_to_jpeg(&bytes, PICTURE_SIDE)
            .map_err(|e| ApiError::new(ErrorCode::Invalid, e.to_string()))?;
        Ok((STANDARD.encode(jpeg), Some("image/jpeg".to_owned())))
    }

    /// A file's bytes, asking the server for it when it isn't on this device yet.
    fn attachment_here(&mut self, blob: &str) -> Result<Vec<u8>, ApiError> {
        if !is_blob_id(blob) {
            return Err(ApiError::new(ErrorCode::Invalid, "not an attachment ID"));
        }
        if let Some(bytes) = self.store.blob(blob)? {
            return Ok(bytes);
        }
        if self.wanted_blobs.insert(blob.to_owned())
            && let Some(notify) = &self.on_change
        {
            notify();
        }
        Err(ApiError::new(
            ErrorCode::NotHere,
            "the file is on its way from the server",
        ))
    }

    /// Files to send to the server.
    pub fn attachments_to_upload(&mut self) -> Result<Vec<String>, ApiError> {
        let pending = self.store.blobs_to_upload()?;
        let ws = *self.workspace.id().as_uuid();
        if pending.is_empty() || !crate::e2ee::is_encrypted(&self.store, &ws)? || self.decrypting()
        {
            return Ok(pending);
        }
        // An encrypted workspace: only sealed files go up. Files that came in without a key (an
        // import, the Markdown folder) get one first, in their blocks.
        let missing: BTreeSet<String> = pending
            .iter()
            .filter(|b| {
                !self.unnamed_blobs.contains(*b)
                    && crate::e2ee::file_ref(&self.store, b)
                        .ok()
                        .flatten()
                        .is_none()
            })
            .cloned()
            .collect();
        if !missing.is_empty() {
            // Where this device put them, and nowhere else: someone else may have named one.
            let sealed = self.seal_files(&Seal::Ours(&missing))?;
            self.unnamed_blobs
                .extend(missing.into_iter().filter(|b| !sealed.contains(b)));
        }
        Ok(pending
            .into_iter()
            .filter(|b| {
                crate::e2ee::file_ref(&self.store, b)
                    .ok()
                    .flatten()
                    .is_some()
            })
            .collect())
    }

    /// The open workspace is being decrypted, and someone in it showed they turned encryption off:
    /// files go up readable, under their own IDs.
    fn decrypting(&self) -> bool {
        self.converting_to().as_deref() == Some("decrypting")
            && crate::e2ee::is_turned_off(&self.store, self.workspace.id().as_uuid())
                .unwrap_or(false)
    }

    /// Where the server keeps a file: its sealed ID in an encrypted workspace, else its own.
    pub fn attachment_address(&mut self, blob: &str) -> Result<String, ApiError> {
        // Being decrypted: a file here goes up readable, under its own ID; one still to fetch
        // comes down sealed.
        if self.decrypting() && self.store.blob(blob)?.is_some() {
            return Ok(blob.to_owned());
        }
        Ok(match self.file_ref(blob)? {
            Some(r) => r.id,
            None => blob.to_owned(),
        })
    }

    /// The bytes to upload: the file sealed again with its key in an encrypted workspace.
    pub fn attachment_for_upload(&mut self, blob: &str) -> Result<Option<Vec<u8>>, ApiError> {
        let Some(bytes) = self.store.blob(blob)? else {
            return Ok(None);
        };
        let ws = *self.workspace.id().as_uuid();
        self.store.blob_uploading(&ws.to_string(), blob);
        if !crate::e2ee::is_encrypted(&self.store, &ws)? || self.decrypting() {
            return Ok(Some(bytes));
        }
        match crate::e2ee::file_ref(&self.store, blob)? {
            Some(r) => Ok(Some(crate::e2ee::seal_for_upload(&ws, &r, &bytes)?)),
            // Never unsealed to an encrypted workspace's server.
            None => Ok(None),
        }
    }

    /// A file's sealed form: kept, or found in the blocks of the pages here (another device sealed
    /// it), and kept from then on.
    fn file_ref(&mut self, blob: &str) -> Result<Option<drusite_model::SealedFile>, ApiError> {
        // A standard workspace has none. One may still be kept from when it was encrypted, or from
        // another workspace with the same file.
        let ws = *self.workspace.id().as_uuid();
        if !crate::e2ee::is_encrypted(&self.store, &ws)? {
            return Ok(None);
        }
        if let Some(r) = crate::e2ee::file_ref(&self.store, blob)? {
            return Ok(Some(r));
        }
        // An uploaded icon or cover carries its key in the page's entry.
        let mut found = entry_files(&self.workspace)
            .into_iter()
            .find(|(_, f)| f.blob == blob)
            .and_then(|(_, f)| f.sealed);
        for open in self.open.values() {
            found = found.or_else(|| sealed_in(&open.page, blob));
        }
        if found.is_none() {
            for id in self.store.docs(crate::store::DocKind::Page)? {
                let Ok(id) = id.parse() else { continue };
                if let Ok((page, _)) = self.store.load_page(id) {
                    found = sealed_in(&page, blob);
                    if found.is_some() {
                        break;
                    }
                }
            }
        }
        if let Some(r) = &found {
            crate::e2ee::keep_file_ref(&mut self.store, blob, r)?;
        }
        Ok(found)
    }

    /// Gives files without a key yet one of their own, in the blocks, icons and covers `which` says,
    /// so they can go to an encrypted workspace's server. The key opens the file for everyone who
    /// reads it there, and anyone may name any file in a page of theirs: so never just because a page
    /// names a file this device has. A file has the same key wherever it's sealed here: whoever may
    /// read it in one place learns no more from the key in another.
    pub(crate) fn seal_files(&mut self, which: &Seal<'_>) -> Result<BTreeSet<String>, ApiError> {
        let ws = *self.workspace.id().as_uuid();
        let mut keys = Keys::default();
        let mut changed_pages = Vec::new();
        for id in self.store.docs(crate::store::DocKind::Page)? {
            let Ok(page_id) = id.parse::<drusite_model::PageId>() else {
                continue;
            };
            let doc = *page_id.as_uuid();
            if !which.looks_at(&doc) {
                continue;
            }
            // An open page is edited where it is; any other is loaded and saved.
            let mut loaded = None;
            if !self.open.contains_key(&page_id) {
                match self.store.load_page(page_id) {
                    Ok(p) => loaded = Some(p),
                    Err(_) => continue,
                }
            }
            let (page, at) = match (&mut loaded, self.open.get_mut(&page_id)) {
                (Some((p, a)), _) => (p, a),
                (None, Some(o)) => (&mut o.page, &mut o.at),
                (None, None) => continue,
            };
            let mut changed = false;
            for block in page.blocks()? {
                if let Some((blob, None)) = block_file(&block.kind)
                    && which.takes(&self.store, &doc, blob, page.file_writer(block.id))
                    && let Some(r) = keys.of(&mut self.store, &ws, blob)?
                {
                    page.set_kind(block.id, &with_sealed(&block.kind, Some(r)))?;
                    changed = true;
                }
            }
            if changed {
                self.store.save_page(page, at)?;
                changed_pages.push(doc);
            }
        }
        for doc in changed_pages {
            self.mark_changed(doc);
        }
        // Icons and covers, in the pages' entries, and the icon library's.
        let mut entries = false;
        for (entry, file) in entry_files(&self.workspace) {
            let (doc, writer) = self.entry_at(&entry);
            if file.sealed.is_none()
                && which.takes(&self.store, &doc, &file.blob, writer)
                && let Some(r) = keys.of(&mut self.store, &ws, &file.blob)?
            {
                let sealed = drusite_model::PageFile {
                    sealed: Some(r),
                    ..file
                };
                set_entry_file(&mut self.workspace, entry, sealed)?;
                entries = true;
            }
        }
        if entries {
            self.save_workspace()?;
        }
        if let Some(notify) = &self.on_change {
            notify();
        }
        Ok(keys.0.into_keys().collect())
    }

    /// The document an icon or cover is in (the workspace's, or a restricted tree), and who set it.
    pub(crate) fn entry_at(&self, entry: &EntryFile) -> (uuid::Uuid, Option<u64>) {
        let ws = &self.workspace;
        match entry {
            EntryFile::Icon(p) => (self.container_of(*p.as_uuid()), ws.icon_writer(*p)),
            EntryFile::Cover(p) => (self.container_of(*p.as_uuid()), ws.cover_writer(*p)),
            EntryFile::Library(i) => (*ws.id().as_uuid(), ws.library_icon_writer(&i.id)),
        }
    }

    /// Whether `key`, which a block carries for its file, really is that file's: the block has it
    /// from someone who has the file. Checked once for each, with the file here.
    pub(crate) fn is_files_key(&self, blob: &str, key: &drusite_model::SealedFile) -> bool {
        let known = (blob.to_owned(), key.clone());
        let mut keys = self
            .true_keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if keys.contains(&known) {
            return true;
        }
        let ws = *self.workspace.id().as_uuid();
        let right = matches!(self.store.blob(blob), Ok(Some(bytes))
            if crate::e2ee::seal_for_upload(&ws, key, &bytes).is_ok());
        if right {
            keys.insert(known);
        }
        right
    }

    /// The blocks showing `blobs` lose their keys: their workspace is being decrypted
    /// (docs/phase11.md §8), and the files go up readable.
    pub(crate) fn unseal_attachment_blocks(&mut self, blobs: &[String]) -> Result<(), ApiError> {
        let mut changed_pages = Vec::new();
        for id in self.store.docs(crate::store::DocKind::Page)? {
            let Ok(page_id) = id.parse::<drusite_model::PageId>() else {
                continue;
            };
            // An open page is edited where it is; any other is loaded and saved.
            let mut loaded = None;
            if !self.open.contains_key(&page_id) {
                match self.store.load_page(page_id) {
                    Ok(p) => loaded = Some(p),
                    Err(_) => continue,
                }
            }
            let (page, at) = match (&mut loaded, self.open.get_mut(&page_id)) {
                (Some((p, a)), _) => (p, a),
                (None, Some(o)) => (&mut o.page, &mut o.at),
                (None, None) => continue,
            };
            let mut changed = false;
            for block in page.blocks()? {
                if let Some((blob, Some(_))) = block_file(&block.kind)
                    && blobs.iter().any(|b| b == blob)
                {
                    page.set_kind(block.id, &with_sealed(&block.kind, None))?;
                    changed = true;
                }
            }
            if changed {
                self.store.save_page(page, at)?;
                changed_pages.push(*page_id.as_uuid());
            }
        }
        for doc in changed_pages {
            self.mark_changed(doc);
        }
        let mut entries = false;
        for (which, file) in entry_files(&self.workspace) {
            if file.sealed.is_some() && blobs.contains(&file.blob) {
                let open = drusite_model::PageFile {
                    sealed: None,
                    ..file
                };
                set_entry_file(&mut self.workspace, which, open)?;
                entries = true;
            }
        }
        if entries {
            self.save_workspace()?;
        }
        if let Some(notify) = &self.on_change {
            notify();
        }
        Ok(())
    }

    pub fn attachment_uploaded(&mut self, blob: &str) -> Result<(), ApiError> {
        let ws = self.workspace.id().to_string();
        Ok(self.store.blob_uploaded(&ws, blob)?)
    }

    /// Files to send for workspaces that aren't open, as `(workspace, file)`.
    pub fn attachments_elsewhere(&self) -> Result<Vec<(String, String)>, ApiError> {
        Ok(self.store.blobs_to_upload_elsewhere()?)
    }

    /// Where a file of workspace `ws`, which isn't open, goes on the server, and its bytes: sealed
    /// if the workspace is encrypted. None when it can't go up now: a file without a key yet
    /// waits until its workspace is opened.
    pub fn attachment_for_elsewhere(
        &mut self,
        ws: &str,
        blob: &str,
    ) -> Result<Option<(String, Vec<u8>)>, ApiError> {
        let id: drusite_model::WorkspaceId = ws
            .parse()
            .map_err(|_| ApiError::new(ErrorCode::Invalid, "not a workspace ID"))?;
        if !crate::e2ee::is_encrypted(&self.store, id.as_uuid())? {
            self.store.blob_uploading(ws, blob);
            return Ok(self.store.blob(blob)?.map(|b| (blob.to_owned(), b)));
        }
        let mut there = self.elsewhere(id)?;
        self.visit(&mut there, |core| {
            if core.file_ref(blob)?.is_none() {
                return Ok(None);
            }
            let address = core.attachment_address(blob)?;
            Ok(core.attachment_for_upload(blob)?.map(|b| (address, b)))
        })
    }

    /// The server has this file of workspace `ws`.
    pub fn attachment_uploaded_to(&mut self, ws: &str, blob: &str) -> Result<(), ApiError> {
        Ok(self.store.blob_uploaded(ws, blob)?)
    }

    /// The files a page's blocks show.
    pub(crate) fn files_of_page(&self, id: drusite_model::PageId) -> crate::Result<Vec<String>> {
        let of = |page: &drusite_crdt::Page| -> crate::Result<Vec<String>> {
            Ok(page
                .blocks()?
                .iter()
                .filter_map(|b| block_file(&b.kind).map(|(blob, _)| blob.to_owned()))
                .collect())
        };
        if let Some(open) = self.open.get(&id) {
            return of(&open.page);
        }
        if self.store.load(&id.to_string())?.is_none() {
            return Ok(Vec::new());
        }
        of(&self.store.load_page(id)?.0)
    }

    /// Files from before a file had a workspace (0.12 and earlier) go to the workspaces whose
    /// pages show them; the rest to the open one. Once, on the first start after updating.
    pub(crate) fn place_files(&mut self) -> Result<(), ApiError> {
        let loose: std::collections::HashSet<String> =
            self.store.unplaced_blobs()?.into_iter().collect();
        if loose.is_empty() {
            return Ok(());
        }
        fn place(
            core: &mut Core,
            loose: &std::collections::HashSet<String>,
        ) -> Result<(), ApiError> {
            let mut shown: Vec<String> = entry_files(&core.workspace)
                .into_iter()
                .map(|(_, f)| f.blob)
                .collect();
            for id in core.store.docs(crate::store::DocKind::Page)? {
                if let Ok(id) = id.parse() {
                    // A page that doesn't load is no reason not to start.
                    shown.extend(core.files_of_page(id).unwrap_or_default());
                }
            }
            for blob in shown.iter().filter(|b| loose.contains(*b)) {
                core.store.adopt_blob(blob)?;
            }
            Ok(())
        }
        for ws in self.store.workspaces()? {
            if ws == self.workspace.id() {
                place(self, &loose)?;
            } else if let Ok(mut there) = self.elsewhere(ws) {
                self.visit(&mut there, |core| place(core, &loose))?;
            }
        }
        for blob in self.store.unplaced_blobs()? {
            self.store.adopt_blob(&blob)?;
        }
        Ok(())
    }

    /// Files to fetch from the server: asked for and not here.
    pub fn attachments_wanted(&self) -> Vec<String> {
        self.wanted_blobs.iter().cloned().collect()
    }

    /// A file fetched from the server. Refused if it isn't the file `blob` names.
    pub fn attachment_arrived(&mut self, blob: &str, bytes: &[u8]) -> Result<(), ApiError> {
        self.wanted_blobs.remove(blob);
        // Sealed (an encrypted workspace's): opened with the key its block carries.
        let opened;
        let bytes = match self.file_ref(blob)? {
            Some(r) if blob_id(bytes) != blob => {
                opened = crate::e2ee::open_download(self.workspace.id().as_uuid(), &r, bytes)?;
                opened.as_slice()
            }
            _ => bytes,
        };
        if blob_id(bytes) != blob {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "the server sent a different file",
            ));
        }
        self.store.put_blob(blob, bytes, true)?;
        self.gone_blobs.remove(blob);
        (self.events)(Event::AttachmentArrived {
            blob: blob.to_owned(),
        });
        Ok(())
    }

    /// Gives up on fetching a file (the server doesn't have it).
    pub fn attachment_unavailable(&mut self, blob: &str) {
        self.wanted_blobs.remove(blob);
        self.gone_blobs.insert(blob.to_owned());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use drusite_model::BlockKind;

    use crate::api::{Command, ErrorCode, Response};
    use crate::{Core, StoreKey};

    /// A HEIC picture (a Mac's screenshot) is shown as a JPEG; the file itself stays HEIC, and
    /// other pictures come back as they are.
    #[test]
    fn heic_pictures_are_shown_as_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let shot = include_bytes!("../../drusite-image/testdata/shot.heic");
        let mut blob_of = |name: &str, bytes: &[u8]| {
            let Response::Attachment {
                kind: BlockKind::Attachment { blob, mime, .. },
            } = core
                .handle(Command::AddAttachment {
                    name: name.into(),
                    mime: String::new(),
                    data: STANDARD.encode(bytes),
                })
                .unwrap()
            else {
                panic!()
            };
            (blob, mime)
        };
        let (heic, mime) = blob_of("Screenshot.heic", shot);
        let (png, _) = blob_of("a.png", b"\x89PNG\r\n\x1a\nrest");
        assert_eq!(mime, "image/heic");
        let Response::Picture { data, mime } = core
            .handle(Command::ReadPicture { blob: heic.clone() })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(mime.as_deref(), Some("image/jpeg"));
        assert!(
            STANDARD
                .decode(data)
                .unwrap()
                .starts_with(&[0xff, 0xd8, 0xff])
        );
        let Response::AttachmentData { data } =
            core.handle(Command::ReadAttachment { blob: heic }).unwrap()
        else {
            panic!()
        };
        assert_eq!(STANDARD.decode(data).unwrap(), shot);
        let Response::Picture { data, mime } =
            core.handle(Command::ReadPicture { blob: png }).unwrap()
        else {
            panic!()
        };
        assert_eq!(mime, None);
        assert_eq!(STANDARD.decode(data).unwrap(), b"\x89PNG\r\n\x1a\nrest");
    }

    #[test]
    fn files_are_kept_by_their_hash_and_queued_for_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let Response::Attachment { kind } = core
            .handle(Command::AddAttachment {
                name: "../Photos/beach.JPG".into(),
                mime: String::new(),
                data: STANDARD.encode(b"jpeg bytes"),
            })
            .unwrap()
        else {
            panic!()
        };
        let BlockKind::Attachment {
            blob,
            name,
            mime,
            size,
            ..
        } = kind
        else {
            panic!()
        };
        assert_eq!(blob, blake3::hash(b"jpeg bytes").to_hex().as_str());
        assert_eq!(
            (name.as_str(), mime.as_str(), size),
            ("beach.JPG", "image/jpeg", 10)
        );
        let Response::AttachmentData { data } = core
            .handle(Command::ReadAttachment { blob: blob.clone() })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(STANDARD.decode(data).unwrap(), b"jpeg bytes");
        assert_eq!(
            core.attachments_to_upload().unwrap(),
            std::slice::from_ref(&blob)
        );
        assert!(core.attachment_for_upload(&blob).unwrap().is_some());
        core.attachment_uploaded(&blob).unwrap();
        assert!(core.attachments_to_upload().unwrap().is_empty());
        // Added again, it goes up again: that's how the server knows this person has it. The end of
        // an upload from before that doesn't count.
        core.attach("beach.jpg", "", b"jpeg bytes").unwrap();
        core.attachment_uploaded(&blob).unwrap();
        assert_eq!(
            core.attachments_to_upload().unwrap(),
            std::slice::from_ref(&blob)
        );
        assert!(core.attachment_for_upload(&blob).unwrap().is_some());
        core.attachment_uploaded(&blob).unwrap();
        assert!(core.attachments_to_upload().unwrap().is_empty());

        // One that isn't here is wanted, and arrives only if it's the right file.
        let other = blake3::hash(b"other").to_hex().to_string();
        let err = core
            .handle(Command::ReadAttachment {
                blob: other.clone(),
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotHere);
        assert_eq!(core.attachments_wanted(), std::slice::from_ref(&other));
        assert!(core.attachment_arrived(&other, b"not it").is_err());
        core.attachment_arrived(&other, b"other").unwrap();
        assert!(core.attachments_wanted().is_empty());
        assert!(
            core.attachments_to_upload().unwrap().is_empty(),
            "came from the server"
        );
    }

    #[test]
    fn the_icon_library_keeps_named_pictures_and_pages_keep_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let Response::Attachment { kind } = core
            .handle(Command::AddAttachment {
                name: "rss.png".into(),
                mime: "image/png".into(),
                data: STANDARD.encode(b"png bytes"),
            })
            .unwrap()
        else {
            panic!()
        };
        let BlockKind::Attachment {
            blob, mime, sealed, ..
        } = kind
        else {
            panic!()
        };
        let file = drusite_model::PageFile { blob, mime, sealed };
        let icons = |r: Response| match r {
            Response::WorkspaceIcons { icons } => icons,
            other => panic!("{other:?}"),
        };
        // Saved under a tidied name; the same name again is refused.
        let list = icons(
            core.handle(Command::AddWorkspaceIcon {
                name: " FreshRSS Logo ".into(),
                file: file.clone(),
            })
            .unwrap(),
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "freshrss_logo");
        let err = core
            .handle(Command::AddWorkspaceIcon {
                name: "freshrss_logo".into(),
                file: file.clone(),
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);
        assert!(
            core.handle(Command::AddWorkspaceIcon {
                name: "no/slashes".into(),
                file: file.clone(),
            })
            .is_err()
        );
        // Its file counts as one the workspace document holds (sealed with the rest).
        assert!(
            super::entry_files(&core.workspace)
                .iter()
                .any(|(_, f)| f.blob == file.blob)
        );

        // A page uses it, then it's renamed and removed: the page keeps it.
        let Response::PageCreated { page } = core
            .handle(Command::CreatePage {
                parent: None,
                title: "Feeds".into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        let page = page.id;
        core.handle(Command::SetPageIcon {
            page,
            icon: Some(drusite_model::PageIcon::Image { file: file.clone() }),
        })
        .unwrap();
        let id = list[0].id.clone();
        let list = icons(
            core.handle(Command::RenameWorkspaceIcon {
                id: id.clone(),
                name: "feeds".into(),
            })
            .unwrap(),
        );
        assert_eq!(list[0].name, "feeds");
        assert!(icons(core.handle(Command::RemoveWorkspaceIcon { id }).unwrap()).is_empty());
        assert_eq!(
            core.workspace.icon(page).unwrap(),
            Some(drusite_model::PageIcon::Image { file })
        );
    }

    /// A file that came in without a key (an import) gets one where this device put it, to go up to
    /// an encrypted workspace. Someone who knows its hash may have named it elsewhere: there it gets
    /// none, since that would give them the file.
    #[test]
    fn a_file_gets_its_key_only_where_this_device_put_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let ws = core.workspace_id();
        core.mark_workspace_encrypted(ws).unwrap();
        let mut page = |title: &str| {
            let Response::PageCreated { page } = core
                .handle(Command::CreatePage {
                    parent: None,
                    title: title.into(),
                    placed: false,
                })
                .unwrap()
            else {
                panic!()
            };
            page.id
        };
        let (ours, theirs) = (page("Ours"), page("Theirs"));
        let blob = super::blob_id(b"map");
        let names_it = |sealed| BlockKind::Attachment {
            blob: blob.clone(),
            name: "map.png".into(),
            mime: "image/png".into(),
            size: 3,
            sealed,
        };
        // Theirs, as it comes from the server; and on our page too.
        for id in [theirs, ours] {
            let (mut copy, _) = core.store.load_page(id).unwrap();
            let before = copy.version();
            copy.insert_block_after(None, names_it(None)).unwrap();
            let (mut here, mut at) = core.store.load_page(id).unwrap();
            here.import(&copy.export_updates(&before).unwrap()).unwrap();
            core.store.save_page(&here, &mut at).unwrap();
        }
        core.store.put_blob(&blob, b"map", false).unwrap();
        assert!(core.attachments_to_upload().unwrap().is_empty());

        // As an import puts it.
        let (mut page, mut at) = core.store.load_page(ours).unwrap();
        page.insert_block_after(None, names_it(None)).unwrap();
        core.store.save_page(&page, &mut at).unwrap();
        core.changed(*ours.as_uuid());
        assert_eq!(
            core.attachments_to_upload().unwrap(),
            std::slice::from_ref(&blob)
        );
        let keys = |id| -> Vec<bool> {
            let (page, _) = core.store.load_page(id).unwrap();
            let blocks = page.blocks().unwrap();
            blocks
                .iter()
                .filter_map(|b| super::block_file(&b.kind))
                .map(|(_, key)| key.is_some())
                .collect()
        };
        assert_eq!(keys(theirs), [false]);
        let mut both = keys(ours);
        both.sort_unstable();
        assert_eq!(both, [false, true]);
    }
}
