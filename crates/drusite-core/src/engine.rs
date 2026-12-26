// SPDX-License-Identifier: AGPL-3.0-or-later

//! The engine behind the Core API: one workspace, its store, and the pages that are open.
//!
//! Every command that changes something saves it before answering, so a change the UI has
//! seen confirmed is on disk. The open page's Loro document lives here and nowhere else; the UI
//! holds a view of it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use drusite_crdt::{Page, Workspace};
use drusite_model::{BlockId, PageId};

use crate::api::{
    ApiError, Command, Edit, EditOutcome, ErrorCode, Event, PageInfo, PagePatch, PageView,
    PlacedBlock, Response,
};
use crate::key::StoreKey;
use crate::store::{STORE_FILE, SavePoint, Store};
use crate::{Error, Result};

/// Where the core's events go: the platform adapter forwards them to the UI.
pub type EventSink = Box<dyn Fn(Event) + Send>;

/// The engine. One per workspace.
pub struct Core {
    pub(crate) store: Store,
    pub(crate) workspace: Workspace,
    pub(crate) workspace_at: SavePoint,
    pub(crate) open: HashMap<PageId, OpenPage>,
    pub(crate) events: EventSink,
    /// The connection to the server, while there is one.
    pub(crate) sync: Option<crate::sync::Session>,
    /// Called after every local change, so a sync driver knows to push.
    pub(crate) on_change: Option<Box<dyn Fn() + Send>>,
    pub(crate) search: crate::search::Search,
    /// Attachments the UI asked for that aren't here: the sync driver fetches them.
    pub(crate) wanted_blobs: HashSet<String>,
    /// Attachments the server said it doesn't have, since the app started.
    pub(crate) gone_blobs: HashSet<String>,
    /// Files to go up to an encrypted workspace that nothing this device wrote names yet, since its
    /// last change here.
    pub(crate) unnamed_blobs: HashSet<String>,
    /// Files sealed for the conversion under way: sent once.
    pub(crate) sealed_blobs: HashSet<String>,
    /// The keys, in pages' blocks, known to be their file's (`file`, and the key's ID and itself).
    pub(crate) true_keys: std::sync::Mutex<HashSet<(String, drusite_model::SealedFile)>>,
    /// Pages changed since the Markdown bridge last looked.
    pub(crate) bridge_dirty: HashSet<PageId>,
    /// Pages with clashes another device may part, and how often this one has looked
    /// ([`Core::sync_settle`]); `None` until the store has been asked.
    pub(crate) clashes_seen: Option<HashMap<String, u32>>,
    /// Called when a page changes, so the bridge's watcher knows to run.
    pub(crate) on_bridge_change: Option<Box<dyn Fn() + Send>>,
    /// How the bridge's last round went.
    pub(crate) bridge_last: Option<crate::api::BridgeRound>,
    /// The record last written into the bridge's folder (`bridge::record`).
    pub(crate) bridge_recorded: String,
    /// A workspace of the account's to open once it comes from the server.
    pub(crate) wanted_workspace: Option<drusite_model::WorkspaceId>,
    /// Approvals this device answered and hasn't finished.
    pub(crate) e2ee_answers: crate::e2ee::Answers,
    /// Encrypted entries that didn't check out and weren't applied, since the app started.
    pub(crate) quarantined: u64,
    /// How many times a workspace here became standard again since the app started.
    pub(crate) back_to_standard: u64,
    /// Published pages of an encrypted workspace whose copies are to be sent, since when
    /// (Unix ms; 0 for at once). See `crate::published`.
    pub(crate) published_due: HashMap<drusite_model::PageId, i64>,
    /// Published pages whose last copy left out files this device didn't have, and which.
    pub(crate) published_waiting: HashMap<drusite_model::PageId, HashSet<String>>,
    /// Called when the open workspace changes, so the sync driver reconnects for it.
    pub(crate) on_switch: Option<Box<dyn Fn() + Send>>,
    /// Where saving each restricted tree of the open workspace goes on from.
    pub(crate) tree_at: HashMap<drusite_model::WorkspaceId, SavePoint>,
    /// Restricted trees the server listed that haven't arrived yet.
    pub(crate) wanted_trees: HashSet<drusite_model::WorkspaceId>,
    /// The history someone is looking through.
    pub(crate) listing: Option<crate::history::Listing>,
}

pub(crate) struct OpenPage {
    pub(crate) page: Page,
    pub(crate) at: SavePoint,
    /// How many views have it open. A view that closes after another opened the same page (a
    /// quick switch away and back) mustn't close it under the newer one.
    pub(crate) views: u32,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("workspace", &self.workspace.id())
            .field("open", &self.open.len())
            .finish()
    }
}

impl Core {
    fn e2ee_status(&self, status: crate::api::E2eeStatus) -> Result<Response, ApiError> {
        Ok(Response::E2ee {
            safety_code: match status {
                crate::api::E2eeStatus::Ready { .. } => crate::e2ee::safety_code(&self.store)?,
                _ => None,
            },
            status,
        })
    }

    /// Opens the workspace stored in `data_dir`, creating the store and an empty workspace the
    /// first time.
    pub fn open(data_dir: &Path, key: &StoreKey, events: EventSink) -> Result<Self> {
        // In the browser the store's "folder" is a name in the VFS: there's no file system.
        #[cfg(not(target_family = "wasm"))]
        std::fs::create_dir_all(data_dir)
            .map_err(|e| Error::Corrupt(format!("can't create {}: {e}", data_dir.display())))?;
        let mut store = Store::open(&data_dir.join(STORE_FILE), key)?;
        let (workspace, workspace_at) = match store.workspace_id()? {
            Some(id) => {
                store.set_current(&id.to_string())?;
                store.load_workspace(id)?
            }
            None => {
                let ws = Workspace::create()?;
                store.set_current(&ws.id().to_string())?;
                let at = store.create_workspace(&ws)?;
                // A new store's first workspace is due the Welcome page (crate::welcome).
                store.set_device_value(crate::welcome::DUE, Some(&ws.id().to_string()))?;
                (ws, at)
            }
        };
        let mut core = Self {
            store,
            workspace,
            workspace_at,
            open: HashMap::new(),
            events,
            sync: None,
            on_change: None,
            search: crate::search::Search::default(),
            wanted_blobs: HashSet::new(),
            gone_blobs: HashSet::new(),
            unnamed_blobs: HashSet::new(),
            sealed_blobs: HashSet::new(),
            true_keys: std::sync::Mutex::default(),
            bridge_dirty: HashSet::new(),
            clashes_seen: None,
            on_bridge_change: None,
            bridge_last: None,
            bridge_recorded: String::new(),
            wanted_workspace: None,
            e2ee_answers: crate::e2ee::Answers::default(),
            quarantined: 0,
            back_to_standard: 0,
            published_due: HashMap::new(),
            published_waiting: HashMap::new(),
            on_switch: None,
            tree_at: HashMap::new(),
            wanted_trees: HashSet::new(),
            listing: None,
        };
        core.attach_trees()?;
        core.place_docs()?;
        core.place_files()
            .map_err(|e| Error::Corrupt(format!("placing files: {}", e.message)))?;
        let (doc, peer) = (core.workspace.id().to_string(), core.workspace.peer());
        core.own_peer(&doc, peer);
        core.purge_trash(crate::trash::now_ms())
            .map_err(|e| Error::Corrupt(format!("emptying old trash: {}", e.message)))?;
        core.settle_workspace().map_err(|e| {
            Error::Corrupt(format!("marking the journal's template: {}", e.message))
        })?;
        Ok(core)
    }

    /// Tells the sync driver, if any, that `doc` changed locally.
    pub(crate) fn changed(&mut self, doc: uuid::Uuid) {
        self.unnamed_blobs.clear();
        self.search_changed(doc);
        self.mark_changed(doc);
        self.note_published_change(doc);
        if let Some(notify) = &self.on_change {
            notify();
        }
    }

    /// Tells the search index that `doc` changed.
    pub(crate) fn search_changed(&mut self, doc: uuid::Uuid) {
        if doc == *self.workspace.id().as_uuid() {
            self.search.workspace_changed();
        } else {
            self.search.page_changed(PageId::from_uuid(doc));
            self.bridge_dirty.insert(PageId::from_uuid(doc));
        }
        if let Some(notify) = &self.on_bridge_change {
            notify();
        }
    }

    /// Runs one command.
    pub fn handle(&mut self, command: Command) -> Result<Response, ApiError> {
        // An encrypted workspace that waited for this device's keys syncs once they're here.
        let waited = self.waits_for_keys();
        let result = self.run(command);
        if waited
            && !self.waits_for_keys()
            && let Some(notify) = &self.on_switch
        {
            notify();
        }
        result
    }

    fn run(&mut self, command: Command) -> Result<Response, ApiError> {
        // Kept only while someone looks through a page's history.
        if !matches!(
            command,
            Command::PageHistory { .. } | Command::PageVersion { .. }
        ) {
            self.listing = None;
        }
        match command {
            Command::ListPages => Ok(Response::Pages {
                pages: self.pages()?,
            }),
            Command::CreatePage {
                parent,
                title,
                placed,
            } => {
                let page = self.workspace.create_page(parent, &title)?;
                self.workspace.note_author(page.id(), self.me().as_ref())?;
                self.store.create_page(&page)?;
                self.save_workspace()?;
                if !placed {
                    self.place_subpage(parent, page.id())?;
                }
                let info = self
                    .pages()?
                    .into_iter()
                    .find(|p| p.id == page.id())
                    .ok_or_else(internal("page vanished"))?;
                Ok(Response::PageCreated { page: info })
            }
            Command::Welcome => {
                self.welcome()?;
                Ok(Response::Pages {
                    pages: self.pages()?,
                })
            }
            Command::RenamePage { page, title } => {
                self.workspace.may_rename(page, &title)?;
                self.workspace.set_title(page, &title)?;
                self.save_workspace()?;
                self.row_touched(page);
                Ok(Response::Done)
            }
            Command::MovePage {
                page,
                parent,
                index,
            } => {
                let old = self.workspace.parent(page)?;
                self.move_among_shown(page, parent, index as usize)?;
                self.save_workspace()?;
                self.subpage_moved(page, old, parent)?;
                Ok(Response::Done)
            }
            Command::DeletePage { page } => {
                self.workspace.trash_page(page, crate::trash::now_ms())?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::RecordView { page } => {
                self.workspace.title(page)?;
                self.store
                    .queue_view(&page.to_string(), crate::trash::now_ms())?;
                Ok(Response::Done)
            }
            Command::PendingViews => {
                let views = self
                    .store
                    .pending_views(crate::trash::now_ms())?
                    .into_iter()
                    .filter_map(|(id, page, at)| {
                        Some(crate::api::PendingView {
                            id: u32::try_from(id).ok()?,
                            page: page.parse().ok()?,
                            at: at as f64,
                        })
                    })
                    .collect();
                Ok(Response::Views { views })
            }
            Command::ViewsSent { ids } => {
                let ids: Vec<i64> = ids.into_iter().map(i64::from).collect();
                self.store.views_sent(&ids)?;
                Ok(Response::Done)
            }
            Command::E2eeLocal => self.e2ee_status(crate::e2ee::local_status(&self.store)?),
            Command::E2eeSetUp {
                user,
                device,
                reset_from,
            } => {
                let (body, words) =
                    crate::e2ee::set_up(&mut self.store, &user, &device, reset_from)?;
                Ok(Response::E2eeSetUp {
                    body: body.to_string(),
                    words: crate::api::SecretText(words.to_string()),
                })
            }
            Command::E2eeSync { keys } => {
                let before = crate::e2ee::local_status(&self.store)?;
                let synced = crate::e2ee::sync(&mut self.store, &keys)?;
                if synced.learned_earlier {
                    // Certificates made under the earlier keys check out now: what was held back
                    // for want of them opens, and what a device before 0.7.2 dropped comes again.
                    self.trust_grew(true)
                        .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?;
                } else if before != synced.status
                    && matches!(synced.status, crate::api::E2eeStatus::Ready { .. })
                {
                    // Keys this device didn't hold before (a version made elsewhere, or its first):
                    // the key work the server offered while it was behind (a workspace's key to
                    // replace after a device was removed) it can do now.
                    self.ask_for_key_work();
                }
                self.e2ee_status(synced.status)
            }
            Command::E2eeEarlierKeys { keys } => Ok(Response::E2eeUpload {
                body: crate::e2ee::earlier_upload(&self.store, &keys)?.map(|b| b.to_string()),
            }),
            Command::E2eeRequestApproval => Ok(Response::E2eeBody {
                body: crate::e2ee::request_approval(&mut self.store)?.to_string(),
            }),
            Command::E2eeReveal {
                approval,
                account_signing,
            } => {
                let (body, code) =
                    crate::e2ee::reveal(&mut self.store, &approval, &account_signing)?;
                Ok(Response::E2eeCode {
                    code,
                    body: Some(body.to_string()),
                })
            }
            Command::E2eeConfirmCode { code } => {
                crate::e2ee::confirm_code(&mut self.store, &code)?;
                Ok(Response::Done)
            }
            Command::E2eeAnswer { approval } => Ok(Response::E2eeBody {
                body: crate::e2ee::answer(&self.store, &mut self.e2ee_answers, &approval)?
                    .to_string(),
            }),
            Command::E2eeApproverCode { approval } => Ok(Response::E2eeCode {
                code: crate::e2ee::approver_code(&self.store, &mut self.e2ee_answers, &approval)?,
                body: None,
            }),
            Command::E2eeApprove { approval } => Ok(Response::E2eeBody {
                body: crate::e2ee::approve(&self.store, &mut self.e2ee_answers, &approval)?
                    .to_string(),
            }),
            Command::E2eeRecover { words, keys } => Ok(Response::E2eeBody {
                body: crate::e2ee::recover(&mut self.store, &words.0, &keys)?.to_string(),
            }),
            Command::E2eeRegister => Ok(Response::E2eeBody {
                body: crate::e2ee::register(&self.store)?.to_string(),
            }),
            Command::E2eeNewRecoveryKey => {
                let (body, words) = crate::e2ee::new_recovery_key(&mut self.store)?;
                Ok(Response::E2eeSetUp {
                    body: body.to_string(),
                    words: crate::api::SecretText(words.to_string()),
                })
            }
            Command::E2eeRotate { keys, remove } => Ok(Response::E2eeBody {
                body: crate::e2ee::rotate(&self.store, &keys, &remove)?.to_string(),
            }),
            Command::E2eeForget => {
                crate::e2ee::forget(&mut self.store)?;
                Ok(Response::Done)
            }
            Command::MakeAgentToken { workspaces } => {
                let (token, body) = crate::e2ee::make_agent_token(&self.store, &workspaces)?;
                Ok(Response::AgentTokenMade {
                    token: crate::api::SecretText(token.to_string()),
                    body: body.to_string(),
                })
            }
            Command::OpenServerAgentCalls { items } => Ok(Response::ServerAgentCalls {
                activity: self.open_server_agent_calls(&items)?,
            }),
            Command::UndoSealedAgentCall { id, sealed_effects } => {
                self.undo_sealed_agent_call(&id, sealed_effects.as_deref())?;
                Ok(Response::Done)
            }
            Command::E2eeMovePage { page, to, everyone } => Ok(Response::E2eeBody {
                body: self.e2ee_move(page, to, everyone.as_deref())?.to_string(),
            }),
            Command::E2eePeople => Ok(Response::E2eePeople {
                people: crate::e2ee::people(&self.store)?,
            }),
            Command::E2eeTrust {
                user,
                verified,
                code,
            } => {
                crate::e2ee::trust(&mut self.store, &user, verified, &code)?;
                self.trust_grew(false)
                    .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?;
                Ok(Response::Done)
            }
            Command::E2eeCheckWord { word } => Ok(Response::E2eeWord {
                known: crate::e2ee::is_word(&word),
            }),
            Command::Api { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "Sign in to a Drusite server for this.",
            )),
            Command::ListWorkspaces => Ok(Response::Workspaces {
                workspaces: self.list_workspaces()?,
            }),
            Command::CreateWorkspace {
                name,
                icon,
                encrypted,
            } => {
                if encrypted && !crate::e2ee::ready(&self.store)? {
                    return Err(ApiError::new(
                        ErrorCode::Invalid,
                        "Set up encryption first, in Settings → Security.",
                    ));
                }
                let id = self.create_workspace(&name, &icon)?;
                if encrypted {
                    crate::e2ee::new_workspace(&mut self.store, id.as_uuid())?;
                }
                Ok(Response::Workspaces {
                    workspaces: self.list_workspaces()?,
                })
            }
            Command::SwitchWorkspace { workspace } => {
                self.switch_workspace(workspace)?;
                Ok(Response::Done)
            }
            Command::UpdateWorkspace { name, icon } => {
                self.update_workspace(name.as_deref(), icon.as_deref())?;
                Ok(Response::Done)
            }
            Command::RemoveWorkspace { workspace, force } => {
                self.remove_workspace(workspace, force)?;
                Ok(Response::Done)
            }
            Command::PageHistory {
                page,
                window,
                before,
                limit,
                only_named,
            } => Ok(Response::History {
                history: self.page_history(page, window, before.as_deref(), limit, only_named)?,
            }),
            Command::PageVersion {
                page,
                version,
                compare,
                window,
            } => Ok(Response::Version {
                version: self
                    .page_version(page, &version, compare.as_deref(), window)?
                    .read()?,
            }),
            Command::RestoreVersion { page, version } => {
                self.restore_version(page, &version)?;
                Ok(Response::Done)
            }
            Command::NameVersion {
                page,
                version,
                name,
            } => {
                self.name_version(page, &version, name)?;
                Ok(Response::Done)
            }
            Command::Trash => Ok(Response::Trash {
                pages: self.trash()?,
            }),
            Command::RestorePage { page } => {
                self.workspace.restore_page(page)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::DeleteForever { page } => {
                if !self.workspace.trash()?.iter().any(|t| t.id == page) {
                    return Err(ApiError::new(
                        ErrorCode::Invalid,
                        "only a page in the trash can be deleted for good",
                    ));
                }
                self.delete_forever(&[page])?;
                Ok(Response::Done)
            }
            Command::AddAttachment { name, mime, data } => Ok(Response::Attachment {
                kind: self.add_attachment(&name, &mime, &data)?,
            }),
            Command::ReadAttachment { blob } => Ok(Response::AttachmentData {
                data: self.read_attachment(&blob)?,
            }),
            Command::ReadPicture { blob } => {
                let (data, mime) = self.read_picture(&blob)?;
                Ok(Response::Picture { data, mime })
            }
            Command::BridgeStatus => Ok(Response::Bridge {
                status: self.bridge_status()?,
            }),
            // A browser can't reach folders: the bridge and importing one stay out of its download.
            #[cfg(target_family = "wasm")]
            Command::SetBridgeFolder { .. } | Command::ImportFolder { .. } => Err(ApiError::new(
                ErrorCode::Invalid,
                "a browser can't use folders on this computer",
            )),
            #[cfg(not(target_family = "wasm"))]
            Command::SetBridgeFolder { folder, force } => {
                let result = self.choose_bridge_folder(folder.as_deref().map(Path::new), force);
                // Refused before anything changed: how the bridge is doing is as it was.
                if !matches!(&result, Err(e) if e.code == ErrorCode::OtherWorkspace) {
                    self.bridge_record(result.clone());
                }
                result?;
                Ok(Response::Bridge {
                    status: self.bridge_status()?,
                })
            }
            #[cfg(not(target_family = "wasm"))]
            Command::ImportFolder { folder } => Ok(Response::Imported {
                report: self.import_folder(Path::new(&folder))?,
            }),
            Command::EmptyTrash => {
                let all: Vec<PageId> = self.workspace.trash()?.iter().map(|t| t.id).collect();
                self.delete_forever(&all)?;
                Ok(Response::Done)
            }
            Command::OpenPage { page } => {
                self.open_page(page)?;
                let view = self.view(page)?;
                if let Some(open) = self.open.get_mut(&page) {
                    open.views += 1;
                }
                Ok(Response::Opened { view })
            }
            Command::ClosePage { page } => {
                if let Some(open) = self.open.get_mut(&page) {
                    open.views = open.views.saturating_sub(1);
                    if open.views == 0 {
                        self.open.remove(&page);
                    }
                }
                Ok(Response::Done)
            }
            Command::Edit { page, edits } => Ok(Response::Edited {
                outcome: self.edit(page, edits)?,
            }),
            Command::CreateCanvas {
                parent,
                title,
                placed,
            } => {
                let page = self.workspace.create_page_of(
                    parent,
                    &title,
                    drusite_model::PageKind::Canvas,
                    &[],
                )?;
                let id = page.id();
                self.workspace.note_author(id, self.me().as_ref())?;
                self.store.create_page(&page)?;
                self.save_workspace()?;
                if !placed {
                    self.place_subpage(parent, id)?;
                }
                let info = self
                    .pages()?
                    .into_iter()
                    .find(|p| p.id == id)
                    .ok_or_else(internal("the canvas vanished"))?;
                Ok(Response::PageCreated { page: info })
            }
            Command::EditCanvas { page, edits } => Ok(Response::Edited {
                outcome: self.edit_canvas(page, &edits)?,
            }),
            Command::Ready => Ok(Response::Done),
            Command::CheckForUpdates { .. }
            | Command::InstallUpdate { .. }
            | Command::OpenReleaseLink { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "updates are checked by the Drusite app",
            )),
            Command::OpenWebLink { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "opening links needs the Drusite app",
            )),
            // The app handles these, since they need the browser and the device's key store.
            Command::AccountStatus => Ok(Response::Account {
                status: crate::api::AccountStatus::signed_out(None),
            }),
            Command::SignIn { .. } | Command::CancelSignIn | Command::SignOut { .. } => Err(
                ApiError::new(ErrorCode::Unsupported, "signing in needs the Drusite app"),
            ),
            Command::SetPageIcon { page, icon } => {
                self.workspace.set_icon(page, icon.as_ref())?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::WorkspaceIcons => Ok(Response::WorkspaceIcons {
                icons: self.workspace.icons()?,
            }),
            Command::AddWorkspaceIcon { name, file } => {
                drusite_model::PageIcon::Image { file: file.clone() }
                    .check()
                    .map_err(|e| ApiError::new(ErrorCode::Invalid, e))?;
                let name = self.free_icon_name(&name, None)?;
                let id = uuid::Uuid::now_v7().to_string();
                self.workspace.set_library_icon(
                    &id,
                    Some(&drusite_model::WorkspaceIcon {
                        id: id.clone(),
                        name,
                        file,
                    }),
                )?;
                self.save_workspace()?;
                Ok(Response::WorkspaceIcons {
                    icons: self.workspace.icons()?,
                })
            }
            Command::RenameWorkspaceIcon { id, name } => {
                let Some(mut icon) = self.workspace.icons()?.into_iter().find(|i| i.id == id)
                else {
                    return Err(ApiError::new(
                        ErrorCode::Invalid,
                        "that icon isn't in the library",
                    ));
                };
                icon.name = self.free_icon_name(&name, Some(&id))?;
                self.workspace.set_library_icon(&id, Some(&icon))?;
                self.save_workspace()?;
                Ok(Response::WorkspaceIcons {
                    icons: self.workspace.icons()?,
                })
            }
            Command::RemoveWorkspaceIcon { id } => {
                self.workspace.set_library_icon(&id, None)?;
                self.save_workspace()?;
                Ok(Response::WorkspaceIcons {
                    icons: self.workspace.icons()?,
                })
            }
            Command::SetPageCover { page, cover } => {
                self.workspace.set_cover(page, cover.as_ref())?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetPageDescription { page, description } => {
                self.workspace.set_description(page, &description)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetPageTemplate { page, template } => {
                self.workspace.set_template(page, template)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetPageLocked { page, locked } => {
                self.workspace.set_locked(page, locked)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetPageExpand { page, expand } => {
                self.workspace.set_expands(page, expand)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetPageTag { page, tag, on } => {
                self.workspace.set_tag(page, &tag, on)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::RenameTag { tag, name } => {
                let may = self.may_change()?;
                self.workspace.rename_tag(&tag, &name, &may)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetTagColor { tag, color } => {
                let may = self.may_change()?;
                self.workspace.set_tag_color(&tag, color, &may)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::RemoveTag { tag } => {
                let may = self.may_change()?;
                self.workspace.remove_tag(&tag, &may)?;
                self.save_workspace()?;
                Ok(Response::Done)
            }
            Command::SetProperty { page, name, value } => {
                self.set_page_property(page, &name, value.as_ref())?;
                Ok(Response::Done)
            }
            Command::RenameProperty { page, name, to } => {
                self.workspace.rename_property(page, &name, &to)?;
                self.save_workspace()?;
                self.row_touched(page);
                Ok(Response::Done)
            }
            Command::PageProperties { page } => Ok(Response::PageProperties {
                properties: self
                    .workspace
                    .own_properties(page)?
                    .into_iter()
                    .map(|p| crate::api::PageProperty {
                        name: p.name,
                        kind: p.kind,
                        options: p.options,
                        pages: u32::try_from(p.pages).unwrap_or(u32::MAX),
                    })
                    .collect(),
            }),
            Command::SetPropertyOptions {
                page,
                name,
                options,
            } => {
                let may = self.may_change()?;
                self.workspace
                    .set_own_options(page, &name, &options, &may)?;
                self.save_workspace()?;
                Ok(Response::PropertyOptions {
                    options: self.workspace.own_options(page, &name)?,
                })
            }
            Command::OpenJournalDay { date } => {
                let (page, created) = self.journal_day(date)?;
                Ok(Response::JournalDay { page, created })
            }
            Command::JoinJournalEntries { into, from } => {
                self.join_entries(into, from)?;
                Ok(Response::Done)
            }
            Command::CompareEntries { left, right } => Ok(Response::Comparison {
                rows: self.compare_entries(left, right)?,
            }),
            Command::PageClashes { page } => Ok(Response::Clashes {
                clashes: self.page_clashes(page)?,
                settled: self.settled_clashes(page)?,
            }),
            Command::SettleClash { page, clash, keep } => Ok(Response::ClashSettled {
                undo: self.settle_clash(page, &clash, keep.as_deref())?,
            }),
            Command::UnsettleClash { page, undo } => {
                self.unsettle_clash(page, &undo)?;
                Ok(Response::Done)
            }
            Command::PeekJournalDay { date } => {
                let (page, draft) = match self.journal_entry(date)? {
                    Some(page) => (Some(page), None),
                    None => (None, Some(self.journal_draft(date)?)),
                };
                Ok(Response::JournalPeek { page, draft })
            }
            Command::PeekPage { page, from } => Ok(Response::PagePeek {
                blocks: self.peek_page(page, from)?,
            }),
            Command::Backlinks { page } => Ok(Response::Backlinks {
                links: self.backlinks(page)?,
            }),
            Command::TurnIntoPage { page, block } => Ok(Response::PageCreated {
                page: self.turn_into_page(page, block)?,
            }),
            Command::QueryPages { query } => Ok(Response::Pages {
                pages: self.query_pages(&query)?,
            }),
            Command::Settings => Ok(Response::Settings {
                settings: self.settings()?,
            }),
            Command::Search { query, tags, limit } => Ok(Response::SearchResults {
                hits: self.search(&query, &tags, limit.min(100))?,
            }),
            #[cfg(feature = "mcp")]
            Command::Agents => self.agents(None),
            #[cfg(feature = "mcp")]
            Command::AgentActivity { query } => self.agent_activity(&query),
            #[cfg(feature = "mcp")]
            Command::SetLocalAgents { enabled, port } => {
                self.set_local_agents(enabled, port)?;
                Ok(Response::Done)
            }
            #[cfg(feature = "mcp")]
            Command::CreateAgentToken { name, access } => self.create_agent_token(&name, access),
            #[cfg(feature = "mcp")]
            Command::RevokeAgentToken { id } => {
                self.revoke_agent_token(&id)?;
                Ok(Response::Done)
            }
            #[cfg(feature = "mcp")]
            Command::UndoAgentCall {
                id,
                source: crate::api::AgentSource::Device,
            } => {
                self.undo_agent_call(&id)?;
                Ok(Response::Done)
            }
            #[cfg(not(feature = "mcp"))]
            Command::Agents => Ok(Response::Agents {
                local: crate::api::LocalAgents {
                    available: false,
                    enabled: false,
                    port: crate::api::LOCAL_AGENTS_PORT,
                    url: String::new(),
                    problem: None,
                },
                tokens: Vec::new(),
            }),
            #[cfg(not(feature = "mcp"))]
            Command::AgentActivity { .. } => Ok(Response::AgentActivity {
                calls: Vec::new(),
                next: None,
                agents: Vec::new(),
                server_problem: None,
            }),
            #[cfg(not(feature = "mcp"))]
            Command::SetLocalAgents { .. }
            | Command::CreateAgentToken { .. }
            | Command::RevokeAgentToken { .. }
            | Command::UndoAgentCall { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "agents on this computer need the desktop app",
            )),
            #[cfg(feature = "mcp")]
            Command::UndoAgentCall { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "the server's agent activity is undone through the app",
            )),
            #[cfg(feature = "ai")]
            Command::Ai => self.ai(),
            #[cfg(feature = "ai")]
            Command::SaveAiProvider {
                id,
                kind,
                name,
                base_url,
                api_key,
            } => self.save_ai_provider(id, kind, &name, base_url, api_key),
            #[cfg(feature = "ai")]
            Command::DeleteAiProvider { id } => {
                self.delete_ai_provider(&id)?;
                Ok(Response::Done)
            }
            #[cfg(feature = "ai")]
            Command::SetAiFeature { feature, choice } => {
                self.set_ai_feature(feature, choice)?;
                Ok(Response::Done)
            }
            #[cfg(feature = "ai")]
            Command::SetAiModels { provider, models } => {
                self.set_ai_models(&provider, models)?;
                Ok(Response::Done)
            }
            #[cfg(feature = "ai")]
            Command::AiModels { .. } | Command::TestAiProvider { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "reaching a provider goes through drusite_core::ai::run",
            )),
            #[cfg(not(feature = "ai"))]
            Command::Ai => Ok(Response::Ai {
                available: false,
                kinds: Vec::new(),
                providers: Vec::new(),
                features: Vec::new(),
            }),
            #[cfg(not(feature = "ai"))]
            Command::SaveAiProvider { .. }
            | Command::DeleteAiProvider { .. }
            | Command::SetAiFeature { .. }
            | Command::SetAiModels { .. }
            | Command::AiModels { .. }
            | Command::TestAiProvider { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "AI providers need the app",
            )),
            // The server's AI, through the app's connection.
            Command::AccountAi => Ok(Response::AccountAi {
                ai: crate::api::AccountAi {
                    message: Some("Sign in to a Drusite server to use its AI.".to_owned()),
                    ..crate::api::AccountAi::default()
                },
            }),
            Command::SaveAccountAiProvider { .. }
            | Command::DeleteAccountAiProvider { .. }
            | Command::AccountAiModels { .. }
            | Command::SetAccountAiModels { .. }
            | Command::TestAccountAiProvider { .. }
            | Command::SetAiChoice { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "Sign in to a Drusite server to keep AI in your account.",
            )),
            // Ask your notes goes to the server, through the app's connection.
            Command::AskStatus => Ok(Response::AskStatus {
                status: crate::api::AskStatus {
                    signed_in: false,
                    available: false,
                    message: Some("Sign in to a Drusite server to ask your notes.".to_owned()),
                    reason: Some("not_signed_in".to_owned()),
                    model: None,
                    model_ref: None,
                    semantic: false,
                    embedding_model: None,
                    indexing: 0,
                    page_scope: false,
                },
            }),
            Command::Conversations => Ok(Response::Conversations {
                conversations: Vec::new(),
            }),
            Command::Conversation { .. }
            | Command::RenameConversation { .. }
            | Command::DeleteConversation { .. }
            | Command::Ask { .. }
            | Command::CancelAsk { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "Ask your notes needs a Drusite server, through the app",
            )),
            Command::StartMeeting { title, at } => Ok(Response::MeetingStarted {
                page: self.start_meeting(&title, at)?,
            }),
            Command::OpenEventNote { event } => Ok(Response::MeetingStarted {
                page: self.event_note(&event)?,
            }),
            Command::AttachMeetingAudio {
                page,
                name,
                mime,
                data,
            } => Ok(Response::Attachment {
                kind: self.attach_meeting_audio(page, &name, &mime, &data)?,
            }),
            Command::AttachMeetingRecording {
                page,
                path,
                name,
                mime,
            } => Ok(Response::Attachment {
                kind: self.attach_meeting_recording(
                    page,
                    std::path::Path::new(&path),
                    &name,
                    &mime,
                )?,
            }),
            Command::SetMeetingStatus { page, status } => {
                self.set_meeting_status(page, status.as_deref())?;
                Ok(Response::Done)
            }
            // Transcribing goes to the server, or to a model on this device, through the app.
            Command::TranscribeMeeting { .. }
            | Command::SummarizeMeeting { .. }
            | Command::StopMeeting { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "Sign in to a Drusite server to transcribe meetings.",
            )),
            Command::LocalShare { page } => Ok(Response::Share {
                share: self.local_share(page)?,
            }),
            // Without the app's connection there's no server to ask: what the workspace heard.
            Command::Share { page } => {
                let mut share = self.local_share(page)?;
                share.message = Some("Sign in to a Drusite server to publish pages.".to_owned());
                Ok(Response::Share { share })
            }
            Command::SetEncryption { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "Sign in to a Drusite server to change a workspace's encryption.",
            )),
            Command::SetServerAi { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "Sign in to a Drusite server to change what it may read.",
            )),
            Command::Publish { .. }
            | Command::Unpublish { .. }
            | Command::RegenerateShareLink { .. } => Err(ApiError::new(
                ErrorCode::Unsupported,
                "publishing to the web needs a Drusite server, through the app",
            )),
            Command::CreateDatabase {
                parent,
                title,
                inline,
                template,
                placed,
            } => {
                let (page, schema) = self.create_database(parent, &title, inline, template)?;
                if !placed {
                    self.place_subpage(parent, page.id)?;
                }
                Ok(Response::DatabaseCreated { page, schema })
            }
            Command::Database { database } => Ok(Response::Database {
                schema: self.workspace.schema(database)?,
            }),
            Command::QueryView {
                database,
                view,
                clock,
                adjust,
            } => {
                // A meetings database from before 0.7.4 is shown with its columns' types.
                if self.old_meetings(database) {
                    self.upgrade_meetings(database)?;
                }
                self.number_rows(database)?;
                Ok(Response::View {
                    result: self.query_view(database, view.as_deref(), clock, adjust)?,
                })
            }
            Command::RowCells { row, clock } => {
                if let Some(db) = self.workspace.database_of(row) {
                    if self.old_meetings(db) {
                        self.upgrade_meetings(db)?;
                    }
                    self.number_rows(db)?;
                }
                let (schema, row) = match self.row_cells(row, clock)? {
                    Some((s, r)) => (Some(s), Some(r)),
                    None => (None, None),
                };
                Ok(Response::RowCells { schema, row })
            }
            Command::PutProperty {
                database,
                property,
                twin_name,
            } => Ok(Response::Database {
                schema: self.put_property(database, property, twin_name)?,
            }),
            Command::DeleteProperty { database, property } => Ok(Response::Database {
                schema: self.delete_property(database, &property)?,
            }),
            Command::PutView { database, view } => Ok(Response::Database {
                schema: self.put_view(database, &view)?,
            }),
            Command::DeleteView { database, view } => Ok(Response::Database {
                schema: self.delete_view(database, &view)?,
            }),
            Command::SetCell {
                row,
                property,
                value,
            } => {
                self.set_cell(row, &property, value)?;
                Ok(Response::Done)
            }
            Command::CreateRow {
                database,
                title,
                values,
                after,
            } => Ok(Response::PageCreated {
                page: self.create_row(
                    database,
                    &title,
                    values.into_iter().map(|c| (c.property, c.value)).collect(),
                    after,
                )?,
            }),
            Command::DuplicateRow { row } => Ok(Response::PageCreated {
                page: self.duplicate_row(row)?,
            }),
            Command::CheckFormula {
                database,
                expression,
            } => Ok(Response::FormulaCheck {
                check: self.check_formula(database, &expression)?,
            }),
            Command::ImportNotion { path } => Ok(Response::NotionImported {
                report: self.import_notion_path(Path::new(&path))?,
            }),
            Command::ExportWorkspace => {
                let (zip, report) = self.export_zip()?;
                let title = crate::workspaces::name_of(&self.workspace);
                Ok(Response::Exported {
                    name: format!("{} export.zip", crate::bridge::paths::file_name(&title)),
                    data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &zip),
                    report,
                })
            }
            Command::ImportNotionData { name, data } => Ok(Response::NotionImported {
                report: self.import_notion_data(&name, &data)?,
            }),
            // These need the network and the device's key store: the app runs them.
            Command::ImportNotionApi { .. } | Command::NotionToken | Command::ForgetNotionToken => {
                Err(ApiError::new(
                    ErrorCode::Unsupported,
                    "importing from Notion's API needs the Drusite app",
                ))
            }
            Command::SetSetting { setting } => {
                self.set_setting(setting)?;
                Ok(Response::Settings {
                    settings: self.settings()?,
                })
            }
        }
    }

    /// Sends an event to the UI.
    pub fn emit(&self, event: Event) {
        (self.events)(event);
    }

    /// Moves a page to `index` among the pages shown under `parent` (as the sidebar and a
    /// database's rows count it), not among every page stored there: those in the trash keep
    /// their places, hidden, and counting them would land it above where it was dropped. It goes
    /// right after the shown page before it, or first.
    fn move_among_shown(
        &mut self,
        page: PageId,
        parent: Option<PageId>,
        index: usize,
    ) -> Result<(), ApiError> {
        let shown: Vec<PageId> = match parent {
            Some(p) => self.workspace.children(p)?,
            None => self
                .workspace
                .pages()?
                .into_iter()
                .filter(|n| n.parent.is_none())
                .map(|n| n.id)
                .collect(),
        };
        let others: Vec<PageId> = shown.into_iter().filter(|&p| p != page).collect();
        let before = index.min(others.len()).checked_sub(1).map(|i| others[i]);
        match before {
            // Under the same parent and in the same tree (a page shared with others is in a tree
            // of its own, where places don't mix).
            Some(sibling) if self.workspace.same_tree(sibling, page)? => {
                self.workspace.move_page_after(page, sibling)?;
            }
            _ => {
                self.workspace
                    .move_page(page, parent, if before.is_none() { 0 } else { index })?
            }
        }
        Ok(())
    }

    pub(crate) fn pages(&self) -> Result<Vec<PageInfo>, ApiError> {
        let shared: std::collections::HashSet<PageId> =
            self.workspace.shared_pages().into_iter().collect();
        let access = self.store.tree_access().unwrap_or_default();
        let mut pages: Vec<PageInfo> = self
            .workspace
            .pages()?
            .into_iter()
            .map(|n| PageInfo {
                template: n.template && self.workspace.node_is_template(&n),
                locked: n.locked,
                expand: n.expand,
                tags: n.tags,
                section: self.section_of(n.id, &access),
                published: shared.contains(&n.id),
                id: n.id,
                parent: n.parent,
                title: n.title,
                children: n.children,
                kind: n.kind,
                properties: n.properties,
                icon: n.icon,
                cover: n.cover,
                description: n.description,
                day: None,
            })
            .collect();
        self.entry_properties(&mut pages)?;
        for page in pages
            .iter_mut()
            .filter(|p| p.kind == drusite_model::PageKind::Journal && !p.template)
        {
            page.day = page
                .properties
                .iter()
                .find(|p| p.name == drusite_model::journal::DATE)
                .and_then(|p| p.value.as_day());
        }
        Ok(pages)
    }

    /// How a page is shared, as the workspace document last heard from the server.
    pub fn local_share(&self, page: PageId) -> Result<crate::api::ShareInfo, ApiError> {
        let mirror = self.workspace.share(page)?;
        let now = crate::trash::now_ms();
        Ok(match mirror {
            Some(m) => crate::api::ShareInfo {
                published: true,
                url: Some(m.url),
                include_subpages: m.include_subpages,
                allow_indexing: m.allow_indexing,
                expired: m.expires_at.is_some_and(|e| e <= now),
                expires_at: m.expires_at,
                has_password: m.has_password,
                can_publish: false,
                available: false,
                message: None,
            },
            None => crate::api::ShareInfo {
                published: false,
                url: None,
                include_subpages: false,
                allow_indexing: false,
                expires_at: None,
                expired: false,
                has_password: false,
                can_publish: false,
                available: false,
                message: None,
            },
        })
    }

    /// A workspace icon's name from what someone typed, if no other icon of the library (than
    /// `except`) has it.
    fn free_icon_name(&self, raw: &str, except: Option<&str>) -> Result<String, ApiError> {
        let name =
            drusite_model::icon_name(raw).map_err(|e| ApiError::new(ErrorCode::Invalid, e))?;
        if self
            .workspace
            .icons()?
            .iter()
            .any(|i| i.name == name && Some(i.id.as_str()) != except)
        {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                format!("the workspace has an icon called :{name}: already"),
            ));
        }
        Ok(name)
    }

    pub(crate) fn save_workspace(&mut self) -> Result<(), ApiError> {
        self.store
            .save_workspace(&self.workspace, &mut self.workspace_at)?;
        self.save_trees()?;
        for tree in self.workspace.tree_ids() {
            self.mark_changed(*tree.as_uuid());
        }
        self.changed(*self.workspace.id().as_uuid());
        self.announce_workspace()
    }

    /// Tells the UI what the workspace document now holds: the page tree and the settings.
    pub(crate) fn announce_workspace(&self) -> Result<(), ApiError> {
        (self.events)(Event::PagesChanged {
            pages: self.pages()?,
        });
        (self.events)(Event::SettingsChanged {
            settings: self.settings()?,
        });
        (self.events)(Event::WorkspaceIconsChanged {
            icons: self.workspace.icons()?,
        });
        (self.events)(Event::TrashChanged {
            pages: self.trash()?,
        });
        Ok(())
    }

    fn open_page(&mut self, id: PageId) -> Result<PageView, ApiError> {
        if !self.open.contains_key(&id) {
            // Only pages in the tree can be opened.
            self.workspace.title(id)?;
            let (page, at) = self.store.load_page(id)?;
            self.own_peer(&id.to_string(), page.peer());
            self.open.insert(id, OpenPage { page, at, views: 0 });
        }
        self.view(id)
    }

    fn view(&self, id: PageId) -> Result<PageView, ApiError> {
        let open = self.open.get(&id).ok_or_else(not_open(id))?;
        Ok(PageView {
            id,
            title: self.workspace.title(id)?,
            blocks: open.page.blocks()?,
            shapes: open.page.shapes()?,
        })
    }

    fn edit_canvas(
        &mut self,
        id: PageId,
        edits: &[drusite_model::canvas::ShapeEdit],
    ) -> Result<EditOutcome, ApiError> {
        if self.workspace.kind(id)? != drusite_model::PageKind::Canvas {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "that page isn't a canvas",
            ));
        }
        let open = self.open.get_mut(&id).ok_or_else(not_open(id))?;
        let result = open.page.edit_shapes(edits);
        if matches!(result, Err(drusite_crdt::Error::Poisoned)) || open.page.is_poisoned() {
            let reason = "the canvas had to be reloaded".to_owned();
            let views = self.open.remove(&id).map_or(0, |o| o.views);
            let view = self.open_page(id)?;
            if let Some(open) = self.open.get_mut(&id) {
                open.views = views;
            }
            (self.events)(Event::PageReloaded {
                view,
                reason: reason.clone(),
            });
            return Err(ApiError::new(ErrorCode::Reloaded, reason));
        }
        let open = self.open.get_mut(&id).ok_or_else(not_open(id))?;
        self.store.save_page(&open.page, &mut open.at)?;
        let mut patch = Default::default();
        let result = result.map(|done| {
            patch = done;
        });
        let mut out = patch_for(&open.page, &patch.blocks.updated, &patch.blocks.removed)?;
        add_shapes(&mut out, &open.page, &patch.updated, &patch.removed)?;
        self.changed(*id.as_uuid());
        result?;
        Ok(EditOutcome {
            created: Vec::new(),
            patch: out,
        })
    }

    fn edit(&mut self, id: PageId, edits: Vec<Edit>) -> Result<EditOutcome, ApiError> {
        let open = self.open.get_mut(&id).ok_or_else(not_open(id))?;
        let mut touched: Vec<BlockId> = Vec::new();
        let mut removed: Vec<BlockId> = Vec::new();
        let mut created = Vec::new();
        let mut failure = None;
        // Files this device has already, from another workspace perhaps, go up to this one too.
        for edit in &edits {
            if let Edit::InsertBlock { kind, .. } | Edit::SetKind { kind, .. } = edit
                && let Some((blob, _)) = crate::attachments::block_file(kind)
            {
                self.store.place_blob(blob)?;
            }
        }
        for edit in edits {
            match apply(&mut open.page, edit) {
                Ok((patch, new)) => {
                    touched.extend(patch.updated);
                    removed.extend(patch.removed);
                    created.extend(new);
                }
                Err(err) => {
                    failure = Some(err);
                    break;
                }
            }
        }

        if matches!(failure, Some(drusite_crdt::Error::Poisoned)) {
            // Loro failed inside this page: drop it and reload what was last saved.
            let reason = failure.map(|e| e.to_string()).unwrap_or_default();
            let views = self.open.remove(&id).map_or(0, |o| o.views);
            let view = self.open_page(id)?;
            if let Some(open) = self.open.get_mut(&id) {
                open.views = views;
            }
            (self.events)(Event::PageReloaded {
                view,
                reason: reason.clone(),
            });
            return Err(ApiError::new(ErrorCode::Reloaded, reason));
        }

        // Save whatever was applied, even if a later edit in the batch failed.
        let open = self.open.get_mut(&id).ok_or_else(not_open(id))?;
        self.store.save_page(&open.page, &mut open.at)?;
        let patch = patch_for(&open.page, &touched, &removed)?;
        self.changed(*id.as_uuid());
        self.row_touched(id);
        match failure {
            None => Ok(EditOutcome { created, patch }),
            Some(err) => {
                // The UI applied the whole batch; tell it what the page really holds.
                if !patch.is_empty() {
                    (self.events)(Event::PageChanged { page: id, patch });
                }
                Err(err.into())
            }
        }
    }
}

/// Runs one edit, returning what it changed and any block it created.
fn apply(
    page: &mut Page,
    edit: Edit,
) -> drusite_crdt::Result<(drusite_crdt::Patch, Option<BlockId>)> {
    let pos = |p: u32| p as usize;
    Ok(match edit {
        Edit::InsertText {
            block,
            pos: p,
            text,
        } => (page.insert_text(block, pos(p), &text)?, None),
        Edit::DeleteText { block, pos: p, len } => {
            (page.delete_text(block, pos(p), pos(len))?, None)
        }
        Edit::Format {
            block,
            start,
            end,
            mark,
            on,
        } => (page.format(block, pos(start), pos(end), &mark, on)?, None),
        Edit::Split {
            block,
            pos: p,
            kind,
        } => {
            let (new, patch) = page.split(block, pos(p), kind)?;
            (patch, Some(new))
        }
        Edit::InsertBlock { after, kind } => {
            let (new, patch) = page.insert_block_after(after, kind)?;
            (patch, Some(new))
        }
        Edit::Join { block } => (page.join(block)?.1, None),
        Edit::DeleteBlock { block } => (page.delete_block(block)?, None),
        Edit::SetKind { block, kind } => (page.set_kind(block, &kind)?, None),
        Edit::SetIndent { block, indent } => (page.set_indent(block, indent)?, None),
        Edit::MoveBlock { block, after } => (page.move_block(block, after)?, None),
        Edit::SetColor { block, color } => (page.set_color(block, color)?, None),
        Edit::SetBackground { block, background } => {
            (page.set_background(block, background)?, None)
        }
        Edit::SetDirection { block, dir } => (page.set_direction(block, dir)?, None),
    })
}

/// The final state of every block a batch touched, in display order, and the ones it removed.
pub(crate) fn patch_for(
    page: &Page,
    touched: &[BlockId],
    removed: &[BlockId],
) -> Result<PagePatch, ApiError> {
    let mut seen = HashSet::new();
    let mut shown: Vec<(usize, BlockId)> = touched
        .iter()
        .filter(|id| seen.insert(**id))
        .filter_map(|&id| page.position(id).map(|p| (p, id)))
        .collect();
    shown.sort_unstable();
    let upserted = shown
        .into_iter()
        .map(|(_, id)| {
            Ok(PlacedBlock {
                block: page.block(id)?,
                after: page.block_before(id),
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let mut gone = HashSet::new();
    let removed = removed
        .iter()
        .copied()
        .filter(|&id| page.position(id).is_none() && gone.insert(id))
        .collect();
    Ok(PagePatch {
        upserted,
        removed,
        order: None,
        shapes: Vec::new(),
        shapes_removed: Vec::new(),
    })
}

/// Adds a canvas's changed shapes, as they are now, to `patch`.
pub(crate) fn add_shapes(
    patch: &mut PagePatch,
    page: &Page,
    updated: &[drusite_model::ShapeId],
    removed: &[drusite_model::ShapeId],
) -> Result<(), ApiError> {
    for &id in updated {
        match page.shape(id)? {
            Some(s) => patch.shapes.push(s),
            None => patch.shapes_removed.push(id),
        }
    }
    patch.shapes_removed.extend(removed.iter().copied());
    patch.shapes_removed.sort_unstable();
    patch.shapes_removed.dedup();
    Ok(())
}

fn not_open(id: PageId) -> impl FnOnce() -> ApiError {
    move || ApiError::new(ErrorCode::PageNotOpen, format!("page {id} isn't open"))
}

fn internal(what: &'static str) -> impl FnOnce() -> ApiError {
    move || ApiError::new(ErrorCode::Internal, what)
}
