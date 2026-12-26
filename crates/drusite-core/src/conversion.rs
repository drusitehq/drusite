// SPDX-License-Identifier: AGPL-3.0-or-later

//! Converting the open workspace (docs/phase11.md §8), this device's part: the server can't seal
//! or open, so devices do the work. Each converts the documents it has whole and may edit: a
//! sealed snapshot of each (to turn encryption on), or a readable one (to turn it off), sent in
//! batches the server switches one by one. A page's files go first: each is sealed with a key of
//! its own (or opened) and its block rewritten, so the snapshot has them. Edits never stop: a
//! document's subscription follows its state.
//!
//! The app drives it (`Supervisor::convert`): [`Core::conversion_batch`] gives a batch, and
//! [`Core::conversion_done`] takes what the server switched.

use std::collections::{BTreeSet, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use drusite_model::{PageId, WorkspaceId};
use drusite_proto::DocKind as WireKind;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api::{ApiError, ErrorCode};
use crate::engine::Core;

/// A document's bytes, and its version vector, encoded.
type Whole = (Vec<u8>, Vec<u8>);

fn corrupt(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, e.to_string())
}

impl Core {
    /// Turning encryption on for the open workspace (an owner): its first key, made here and
    /// wrapped to this account, for `POST …/encryption`.
    pub fn begin_encryption(&mut self) -> Result<Value, ApiError> {
        let ws = *self.workspace.id().as_uuid();
        if self.encrypted_here() {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "This workspace is end-to-end encrypted already.",
            ));
        }
        let keys = crate::e2ee::conversion_keys(&mut self.store, &ws)?;
        let keys: Vec<Value> = keys
            .iter()
            .map(|k| {
                json!({
                    "container": B64.encode(&k.container),
                    "epoch": k.epoch,
                    "accountVersion": k.account_version,
                    "wrapped": B64.encode(&k.wrapped),
                })
            })
            .collect();
        Ok(json!({ "to": "encrypted", "keys": keys }))
    }

    /// Turning encryption off for the open workspace (an owner), for `POST …/encryption`: with the
    /// proof, made with the workspace's key, that the other devices ask for before they send anything
    /// readable (docs/security/e2ee.md §6.6). The server's word that an owner did isn't enough.
    pub fn begin_decryption(&mut self) -> Result<Value, ApiError> {
        if !self.encrypted_here() {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "This workspace isn't end-to-end encrypted.",
            ));
        }
        let ws = *self.workspace.id().as_uuid();
        let proof = crate::e2ee::turn_off(&mut self.store, &ws)?;
        Ok(json!({ "to": "standard", "proof": B64.encode(proof) }))
    }

    /// The server didn't take what [`Self::begin_encryption`] or [`Self::begin_decryption`] made:
    /// the workspace stays as it was.
    pub fn conversion_refused(&mut self) -> Result<(), ApiError> {
        let ws = *self.workspace.id().as_uuid();
        if self.encrypted_here() {
            crate::e2ee::not_turned_off(&mut self.store, &ws)
        } else {
            crate::e2ee::forget_container_key(&mut self.store, &ws)
        }
    }

    /// Takes the proof the server passed on, as `GET …/encryption` gives it, that someone turned the
    /// open workspace's encryption off. Answers whether this device has been shown one that checks
    /// out.
    pub fn turned_off(&mut self, proof: Option<&str>) -> Result<bool, ApiError> {
        if let Some(proof) = proof.and_then(|p| B64.decode(p).ok()) {
            crate::e2ee::take_proofs(&mut self.store, &[proof])?;
        }
        crate::e2ee::is_turned_off(&self.store, self.workspace.id().as_uuid())
    }

    /// Whether the open workspace's encryption was being turned on when this device last looked, or
    /// still has documents here it hasn't seen sealed.
    #[cfg(feature = "net")]
    pub(crate) fn turning_on(&self) -> bool {
        crate::e2ee::turning_on(&self.store, self.workspace.id().as_uuid()).unwrap_or(false)
    }

    /// The server started (or is running) a conversion of the open workspace, going `to`
    /// (`encrypting` or `decrypting`): this device's documents follow. To turn encryption off, only
    /// once it's been shown that someone with the key did ([`Self::turned_off`]).
    pub fn conversion_started(&mut self, to: &str) -> Result<(), ApiError> {
        let ws = *self.workspace.id().as_uuid();
        let first = !self.encrypted_here();
        if to != "encrypting" && !crate::e2ee::is_turned_off(&self.store, &ws)? {
            return Ok(());
        }
        if !first && to == "encrypting" {
            let docs = self.converting_docs()?;
            crate::e2ee::turned_on_again(&mut self.store, &ws, &docs)?;
        }
        crate::e2ee::set_converting(&mut self.store, &ws, Some(to))?;
        if first && to == "encrypting" {
            // Everything the server has of it is standard until its turn. The rest goes up sealed.
            crate::e2ee::mark_encrypted(&mut self.store, &ws)?;
            let mut docs = self.converting_docs()?;
            let mut there = Vec::new();
            for d in docs.drain(..) {
                if self.store.sync_state(&d.to_string())?.on_server {
                    there.push(d);
                }
            }
            crate::e2ee::set_standard(&mut self.store, &there, true)?;
            if let Some(session) = self.sync.as_mut() {
                session.subscribed.clear();
            }
            if let Some(notify) = &self.on_change {
                notify();
            }
        }
        Ok(())
    }

    /// The conversion is over: the open workspace is `encrypted` or standard now. Standard only if
    /// someone turned encryption off ([`Self::turned_off`]).
    pub fn conversion_finished(&mut self, encrypted: bool) -> Result<(), ApiError> {
        let ws = *self.workspace.id().as_uuid();
        if encrypted {
            let docs = self.converting_docs()?;
            crate::e2ee::all_sealed(&mut self.store, &ws, &docs)?;
        } else if self.encrypted_here() && crate::e2ee::is_turned_off(&self.store, &ws)? {
            let docs = self.converting_docs()?;
            crate::e2ee::unmark_encrypted(&mut self.store, &ws, &docs)?;
            self.back_to_standard += 1;
        } else {
            return Ok(());
        }
        if let Some(session) = self.sync.as_mut() {
            session.subscribed.clear();
        }
        if let Some(notify) = &self.on_change {
            notify();
        }
        Ok(())
    }

    /// Which way the open workspace is being converted, as the server last said.
    pub fn converting_to(&self) -> Option<String> {
        crate::e2ee::converting(&self.store, self.workspace.id().as_uuid())
            .ok()
            .flatten()
    }

    /// Every document of the open workspace this device has: its own, its trees, its pages.
    fn converting_docs(&self) -> Result<Vec<Uuid>, ApiError> {
        let mut docs = vec![*self.workspace.id().as_uuid()];
        docs.extend(self.workspace.tree_ids().iter().map(|t| *t.as_uuid()));
        for id in self.store.docs(crate::store::DocKind::Page)? {
            if let Ok(u) = id.parse::<Uuid>()
                && !self.is_account_document(u)
            {
                docs.push(u);
            }
        }
        Ok(docs)
    }

    fn kind_of_doc(&self, doc: Uuid) -> WireKind {
        if doc == *self.workspace.id().as_uuid() {
            WireKind::Workspace
        } else if self
            .workspace
            .tree_ids()
            .contains(&WorkspaceId::from_uuid(doc))
        {
            WireKind::Tree
        } else {
            WireKind::Page
        }
    }

    /// A document's whole state as this device has it, and its version.
    fn whole(&self, doc: Uuid, kind: WireKind) -> Result<Option<Whole>, ApiError> {
        Ok(match kind {
            WireKind::Workspace => Some((
                self.workspace.export_snapshot()?,
                self.workspace.version().encode(),
            )),
            WireKind::Tree => {
                let tree = WorkspaceId::from_uuid(doc);
                Some((
                    self.workspace
                        .tree_export_updates(tree, &drusite_crdt::VersionVector::default())?,
                    self.workspace.tree_version(tree)?.encode(),
                ))
            }
            _ => self
                .page_snapshot(PageId::from_uuid(doc))
                .map_err(ApiError::from)?
                .map(|(b, v)| (b, v.encode())),
        })
    }

    /// The attachment blocks of the pages in `docs`, sealed or not.
    fn files_of(&self, docs: &[Uuid], sealed: bool) -> Result<BTreeSet<String>, ApiError> {
        let mut out = BTreeSet::new();
        // The workspace document (or a restricted tree) carries the pages' icons and covers.
        let entries = docs.iter().any(|d| {
            d == self.workspace.id().as_uuid()
                || self.workspace.tree_ids().iter().any(|t| t.as_uuid() == d)
        });
        if entries {
            for (_, file) in crate::attachments::entry_files(&self.workspace) {
                if file.sealed.is_some() == sealed {
                    out.insert(file.blob);
                }
            }
        }
        for doc in docs {
            let page = PageId::from_uuid(*doc);
            let blocks = match self.open.get(&page) {
                Some(o) => o.page.blocks()?,
                None => match self.store.load_page(page) {
                    Ok((p, _)) => p.blocks()?,
                    Err(_) => continue,
                },
            };
            for b in blocks {
                if let Some((blob, s)) = crate::attachments::block_file(&b.kind)
                    && s.is_some() == sealed
                {
                    out.insert(blob.to_owned());
                }
            }
        }
        Ok(out)
    }

    /// Up to `max` documents this device has converted, as the body of
    /// `POST …/encryption/documents`; none when there's nothing it can do now.
    pub fn conversion_batch(&mut self, max: usize) -> Result<Option<Value>, ApiError> {
        let Some(to) = self.converting_to() else {
            return Ok(None);
        };
        let ws = *self.workspace.id().as_uuid();
        let ready: HashSet<Uuid> = self
            .sync
            .as_ref()
            .map(|s| {
                s.subscribed
                    .iter()
                    .filter(|(_, sub)| sub.ready && sub.writable)
                    .map(|(d, _)| *d)
                    .collect()
            })
            .unwrap_or_default();
        let readable = self.readable().map_err(ApiError::from)?;
        let encrypting = to == "encrypting";
        if !encrypting && !crate::e2ee::is_turned_off(&self.store, &ws)? {
            return Ok(None);
        }
        // The documents to convert: still standard (to encrypt) or sealed (to decrypt), synced.
        let candidates: Vec<Uuid> = self
            .converting_docs()?
            .into_iter()
            .filter(|d| ready.contains(d) && readable.is(d, || self.container_of(*d)) == encrypting)
            .take(max)
            .collect();
        if candidates.is_empty() {
            return Ok(None);
        }
        let pages: Vec<Uuid> = candidates
            .iter()
            .copied()
            .filter(|d| self.kind_of_doc(*d) == WireKind::Page)
            .collect();
        // Their files first, from the server if they aren't here: a page waits for its own.
        let files = self.files_of(&pages, !encrypting)?;
        let missing: Vec<String> = files
            .iter()
            .filter(|b| self.store.blob(b).ok().flatten().is_none())
            .cloned()
            .collect();
        for b in &missing {
            self.wanted_blobs.insert(b.clone());
        }
        let waiting: HashSet<Uuid> = if missing.is_empty() {
            HashSet::new()
        } else {
            pages
                .iter()
                .copied()
                .filter(|p| {
                    self.files_of(&[*p], !encrypting)
                        .is_ok_and(|f| f.iter().any(|b| missing.contains(b)))
                })
                .collect()
        };
        let here: Vec<String> = files.into_iter().filter(|b| !missing.contains(b)).collect();
        if !here.is_empty() {
            if encrypting {
                self.seal_files_for_conversion(&here)?;
            } else {
                self.open_files_for_conversion(&here)?;
            }
        }
        let sealer = if encrypting {
            crate::e2ee::Sealer::load(&self.store)?
        } else {
            None
        };
        let mut docs = Vec::new();
        let mut sent = Vec::new();
        for doc in candidates.into_iter().filter(|d| !waiting.contains(d)) {
            let kind = self.kind_of_doc(doc);
            let state = self.store.sync_state(&doc.to_string())?;
            let Some((bytes, version)) = self.whole(doc, kind)? else {
                continue;
            };
            let kind_name = match kind {
                WireKind::Workspace => "workspace",
                WireKind::Tree => "tree",
                _ => "page",
            };
            if encrypting {
                let container = self.container_of(doc);
                let mut sealer_now = sealer.as_ref();
                let fresh;
                let mut tree_key = Value::Null;
                if sealer_now.is_none_or(|s| !s.holds(&container)) {
                    if container == ws {
                        // The workspace's key comes from its owner's device: next time.
                        continue;
                    }
                    // A restricted tree's first key: made here, by the first of its people to
                    // convert it.
                    tree_key = crate::e2ee::new_container_key(&mut self.store, &container)?;
                    fresh = crate::e2ee::Sealer::load(&self.store)?;
                    sealer_now = fresh.as_ref();
                }
                let Some(sealer_now) = sealer_now else {
                    continue;
                };
                let entry = sealer_now.seal(
                    &ws,
                    &container,
                    &doc,
                    kind,
                    &bytes,
                    Some((state.server_seq, &version)),
                )?;
                docs.push(json!({
                    "doc": doc,
                    "kind": kind_name,
                    "entry": B64.encode(&entry),
                    "treeKey": tree_key,
                }));
            } else {
                sent.push(doc);
                docs.push(json!({
                    "doc": doc,
                    "kind": kind_name,
                    "plain": B64.encode(&bytes),
                    "throughSeq": state.server_seq,
                }));
            }
        }
        if docs.is_empty() {
            return Ok(None);
        }
        // For the people of a private or shared tree, whose devices may have its key and not the
        // workspace's; and for the workspace's, again, should its key have been replaced meanwhile.
        let proofs: Vec<String> = if encrypting {
            Vec::new()
        } else {
            let mut of: BTreeSet<Uuid> = sent.iter().map(|d| self.container_of(*d)).collect();
            of.insert(ws);
            let of: Vec<Uuid> = of.into_iter().collect();
            crate::e2ee::proofs_for(&self.store, &ws, &of)?
                .iter()
                .map(|p| B64.encode(p))
                .collect()
        };
        Ok(Some(json!({ "docs": docs, "proofs": proofs })))
    }

    /// What the server switched: their subscriptions follow. A tree whose first key the server
    /// already had another of: this device's goes, and the right one comes through key work.
    pub fn conversion_done(&mut self, done: &[Uuid], rekey: &[Uuid]) -> Result<(), ApiError> {
        let ws = *self.workspace.id().as_uuid();
        match self.converting_to().as_deref() {
            Some("encrypting") => {
                let readable = self.readable().map_err(ApiError::from)?;
                // Only a tree still to be sealed: any other's key is the one its people have.
                for tree in rekey {
                    if readable.is(tree, || *tree) {
                        crate::e2ee::forget_container_key(&mut self.store, tree)?;
                    }
                }
                crate::e2ee::now_sealed(&mut self.store, &ws, done)?;
            }
            Some(_) => crate::e2ee::set_standard(&mut self.store, done, true)?,
            None => return Ok(()),
        }
        if let Some(session) = self.sync.as_mut() {
            for d in done {
                session.subscribed.remove(d);
            }
        }
        if let Some(notify) = &self.on_change {
            notify();
        }
        Ok(())
    }

    /// Files of a workspace being encrypted: sealed with keys of their own, in their blocks, and
    /// sent again sealed.
    fn seal_files_for_conversion(&mut self, blobs: &[String]) -> Result<(), ApiError> {
        self.seal_attachment_blocks(blobs)?;
        for b in blobs {
            if let Some(bytes) = self.store.blob(b)? {
                self.store.put_blob(b, &bytes, false).map_err(corrupt)?;
                self.store.set_blob_pending(b).map_err(corrupt)?;
            }
        }
        Ok(())
    }

    /// Files of a workspace being decrypted: their blocks lose their keys, and they're sent
    /// again readable.
    fn open_files_for_conversion(&mut self, blobs: &[String]) -> Result<(), ApiError> {
        self.unseal_attachment_blocks(blobs)?;
        for b in blobs {
            self.store.set_blob_pending(b).map_err(corrupt)?;
        }
        Ok(())
    }
}
