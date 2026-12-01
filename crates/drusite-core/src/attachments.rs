// SPDX-License-Identifier: AGPL-3.0-or-later

//! Attachments on this device: files kept in the store by the BLAKE3 hash of their content,
//! sent to the server and fetched from it by the sync driver.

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

/// The sealed form of `blob` in a page's blocks, if one of them carries it.
fn sealed_in(page: &drusite_crdt::Page, blob: &str) -> Option<drusite_model::SealedFile> {
    page.blocks().ok()?.into_iter().find_map(|b| match b.kind {
        BlockKind::Attachment {
            blob: b2,
            sealed: Some(s),
            ..
        } if b2 == blob => Some(s),
        _ => None,
    })
}

/// Which of a page's own files: its icon or its cover.
#[derive(Clone, Copy)]
pub(crate) enum EntryFile {
    Icon,
    Cover,
}

/// The files pages show above their titles (uploaded icons and covers), with the page and which.
pub(crate) fn entry_files(
    ws: &drusite_crdt::Workspace,
) -> Vec<(drusite_model::PageId, EntryFile, drusite_model::PageFile)> {
    let mut out = Vec::new();
    for n in ws.pages().unwrap_or_default() {
        if let Some(drusite_model::PageIcon::Image { file }) = &n.icon {
            out.push((n.id, EntryFile::Icon, file.clone()));
        }
        if let Some(drusite_model::CoverImage::Image { file }) = n.cover.as_ref().map(|c| &c.image)
        {
            out.push((n.id, EntryFile::Cover, file.clone()));
        }
    }
    out
}

/// Gives a page's icon or cover file `file` instead (the same file, with or without its key).
fn set_entry_file(
    ws: &mut drusite_crdt::Workspace,
    page: drusite_model::PageId,
    which: EntryFile,
    file: drusite_model::PageFile,
) -> Result<(), ApiError> {
    match which {
        EntryFile::Icon => ws.set_icon(page, Some(&drusite_model::PageIcon::Image { file }))?,
        EntryFile::Cover => {
            if let Some(mut cover) = ws.cover(page)? {
                cover.image = drusite_model::CoverImage::Image { file };
                ws.set_cover(page, Some(&cover))?;
            }
        }
    }
    Ok(())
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
        // In an end-to-end encrypted workspace, sealed at once with a key of its own, which the
        // block carries (docs/phase11.md §7.1).
        let ws = *self.workspace.id().as_uuid();
        let sealed = if crate::e2ee::is_encrypted(&self.store, &ws)? {
            Some(crate::e2ee::seal_new_file(
                &mut self.store,
                &ws,
                &blob,
                bytes,
            )?)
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
        if !is_blob_id(blob) {
            return Err(ApiError::new(ErrorCode::Invalid, "not an attachment ID"));
        }
        if let Some(bytes) = self.store.blob(blob)? {
            return Ok(STANDARD.encode(bytes));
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
        let missing: Vec<String> = pending
            .iter()
            .filter(|b| {
                crate::e2ee::file_ref(&self.store, b)
                    .ok()
                    .flatten()
                    .is_none()
            })
            .cloned()
            .collect();
        if !missing.is_empty() {
            self.seal_attachment_blocks(&missing)?;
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

    /// Where the server keeps a file: its sealed ID in an encrypted workspace, else its own.
    /// The open workspace is being decrypted: files go up readable, under their own IDs.
    fn decrypting(&self) -> bool {
        self.converting_to().as_deref() == Some("decrypting")
    }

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
        if let Some(r) = crate::e2ee::file_ref(&self.store, blob)? {
            return Ok(Some(r));
        }
        let ws = *self.workspace.id().as_uuid();
        if !crate::e2ee::is_encrypted(&self.store, &ws)? {
            return Ok(None);
        }
        // An uploaded icon or cover carries its key in the page's entry.
        let mut found = entry_files(&self.workspace)
            .into_iter()
            .find(|(_, _, f)| f.blob == blob)
            .and_then(|(_, _, f)| f.sealed);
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

    /// Gives the attachment blocks of `blobs` (files without a key yet) a key of their own each,
    /// sealing the files, so they can go to an encrypted workspace's server.
    pub(crate) fn seal_attachment_blocks(&mut self, blobs: &[String]) -> Result<(), ApiError> {
        let ws = *self.workspace.id().as_uuid();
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
                if let BlockKind::Attachment {
                    blob,
                    name,
                    mime,
                    size,
                    sealed: None,
                } = &block.kind
                    && blobs.contains(blob)
                    && let Some(bytes) = self.store.blob(blob)?
                {
                    let r = crate::e2ee::seal_new_file(&mut self.store, &ws, blob, &bytes)?;
                    page.set_kind(
                        block.id,
                        &BlockKind::Attachment {
                            blob: blob.clone(),
                            name: name.clone(),
                            mime: mime.clone(),
                            size: *size,
                            sealed: Some(r),
                        },
                    )?;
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
        // Icons and covers, in the pages' entries.
        let mut entries = false;
        for (page, which, file) in entry_files(&self.workspace) {
            if file.sealed.is_none()
                && blobs.contains(&file.blob)
                && let Some(bytes) = self.store.blob(&file.blob)?
            {
                let r = crate::e2ee::seal_new_file(&mut self.store, &ws, &file.blob, &bytes)?;
                let sealed = drusite_model::PageFile {
                    sealed: Some(r),
                    ..file
                };
                set_entry_file(&mut self.workspace, page, which, sealed)?;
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
                if let BlockKind::Attachment {
                    blob,
                    name,
                    mime,
                    size,
                    sealed: Some(_),
                } = &block.kind
                    && blobs.contains(blob)
                {
                    page.set_kind(
                        block.id,
                        &BlockKind::Attachment {
                            blob: blob.clone(),
                            name: name.clone(),
                            mime: mime.clone(),
                            size: *size,
                            sealed: None,
                        },
                    )?;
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
        for (page, which, file) in entry_files(&self.workspace) {
            if file.sealed.is_some() && blobs.contains(&file.blob) {
                let open = drusite_model::PageFile {
                    sealed: None,
                    ..file
                };
                set_entry_file(&mut self.workspace, page, which, open)?;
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
        Ok(self.store.blob_uploaded(blob)?)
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
        (self.events)(Event::AttachmentArrived {
            blob: blob.to_owned(),
        });
        Ok(())
    }

    /// Gives up on fetching a file (the server doesn't have it).
    pub fn attachment_unavailable(&mut self, blob: &str) {
        self.wanted_blobs.remove(blob);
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
}
