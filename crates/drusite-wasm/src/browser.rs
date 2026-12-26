// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the worker calls, through `wasm-bindgen`.

use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use drusite_core::api::Event;
use drusite_core::sync::{Join, SyncError};
use drusite_core::{Core, StoreKey};
use drusite_model::WorkspaceId;
use drusite_proto::{ClientMessage, Ping, ServerMessage, client_message, server_message};
use js_sys::{Array, Uint8Array};
use rsqlite_vfs::VfsFilesManager as _;
use sqlite_wasm_rs::WasmOsCallback;
use sqlite_wasm_vfs::sahpool::{OpfsSAHPoolCfgBuilder, OpfsSAHPoolUtil, install};
use wasm_bindgen::prelude::*;
// Here only for their browser features (randomness, clock).
use {getrandom as _, getrandom03 as _, wasm_bindgen_futures as _};

/// Where in OPFS the store's files are kept (the VFS's own folder of pooled files).
const OPFS_DIRECTORY: &str = ".drusite";
/// The store's "folder": a name inside the VFS, not a real path.
const DATA_DIR: &str = "/drusite";

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    /// The OPFS pool, once installed: kept to clear on sign-out.
    static POOL: RefCell<Option<OpfsSAHPoolUtil>> = const { RefCell::new(None) };
}
static CHANGED: AtomicBool = AtomicBool::new(false);
/// Set when the open workspace changes: sync reconnects.
static SWITCHED: AtomicBool = AtomicBool::new(false);

fn js_error(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

fn invalid(message: &str) -> drusite_core::api::ApiError {
    drusite_core::api::ApiError::new(drusite_core::api::ErrorCode::Invalid, message)
}

fn frames(messages: Vec<ClientMessage>) -> Array {
    messages
        .iter()
        .map(|m| JsValue::from(Uint8Array::from(drusite_proto::encode(m).as_slice())))
        .collect()
}

/// The core, in a worker.
#[wasm_bindgen]
#[derive(Debug)]
pub struct WasmCore {
    core: Core,
    persistent: bool,
    /// Texts waiting for their vectors (search by meaning in an encrypted workspace).
    vector_jobs: Vec<drusite_core::meaning::VectorJob>,
}

#[wasm_bindgen]
impl WasmCore {
    /// Opens the store with `key` (32 bytes): in OPFS if `persistent` and the browser allows it,
    /// else in memory (gone when the worker ends). [`Self::persistent`] says which it got.
    pub async fn open(key: Vec<u8>, persistent: bool) -> Result<WasmCore, JsError> {
        let key: [u8; 32] = key
            .try_into()
            .map_err(|_| JsError::new("a store key is 32 bytes"))?;
        let key = StoreKey::from_bytes(key);
        let persistent = persistent && {
            let cfg = OpfsSAHPoolCfgBuilder::new()
                .directory(OPFS_DIRECTORY)
                .build();
            match install::<WasmOsCallback>(&cfg, true).await {
                Ok(util) => {
                    POOL.with(|p| *p.borrow_mut() = Some(util));
                    true
                }
                Err(e) => {
                    web_log(&format!(
                        "drusite: OPFS isn't available ({e}); keeping notes in memory"
                    ));
                    false
                }
            }
        };
        let sink = Box::new(|event: Event| EVENTS.with(|e| e.borrow_mut().push(event)));
        let mut core = Core::open(Path::new(DATA_DIR), &key, sink).map_err(js_error)?;
        core.set_change_listener(Some(Box::new(|| CHANGED.store(true, Ordering::SeqCst))));
        core.set_switch_listener(Some(Box::new(|| SWITCHED.store(true, Ordering::SeqCst))));
        Ok(Self {
            core,
            persistent,
            vector_jobs: Vec::new(),
        })
    }

    #[wasm_bindgen(getter)]
    pub fn persistent(&self) -> bool {
        self.persistent
    }

    /// Runs one command (JSON) and answers `{"ok": response}` or `{"err": error}`.
    pub fn handle(&mut self, command: &str) -> String {
        let result = crate::command(command).and_then(|c| match crate::unsupported_here(&c) {
            Some(e) => Err(e),
            None => self.core.handle(c),
        });
        crate::answer(result)
    }

    /// The core's events since the last call, as a JSON array.
    #[wasm_bindgen(js_name = takeEvents)]
    pub fn take_events(&mut self) -> String {
        let events = EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()));
        serde_json::to_string(&events).unwrap_or_else(|_| "[]".to_owned())
    }

    /// Whether something changed locally since the last call: then there's sync to push.
    #[wasm_bindgen(js_name = takeChanged)]
    pub fn take_changed(&mut self) -> bool {
        CHANGED.swap(false, Ordering::SeqCst)
    }

    /// Whether the open workspace changed since the last call: then sync reconnects for it.
    #[wasm_bindgen(js_name = takeSwitched)]
    pub fn take_switched(&mut self) -> bool {
        SWITCHED.swap(false, Ordering::SeqCst)
    }

    /// Whether the open workspace has been on the server (see `Core::current_on_server`).
    #[wasm_bindgen(js_name = currentOnServer)]
    pub fn current_on_server(&self) -> bool {
        self.core.current_on_server()
    }

    /// The restricted trees of the open workspace this person can reach, as the server lists
    /// them (`GET …/trees`, JSON). `lost` is which of [`Self::trees_in_doubt`] the server doesn't
    /// have at all (JSON), or nothing if it couldn't say.
    #[wasm_bindgen(js_name = setTrees)]
    pub fn set_trees(&mut self, list: &str, lost: Option<String>) -> Result<(), JsError> {
        let list: Vec<drusite_core::trees::TreeAccess> =
            serde_json::from_str(list).map_err(js_error)?;
        let lost: Option<Vec<uuid::Uuid>> = match lost {
            Some(l) => Some(serde_json::from_str(&l).map_err(js_error)?),
            None => None,
        };
        self.core
            .set_trees(&list, lost.as_deref())
            .map_err(js_error)
    }

    /// The documents here that `list` gives this person no longer (see `Core::trees_in_doubt`):
    /// the server is asked which of them it doesn't have.
    #[wasm_bindgen(js_name = treesInDoubt)]
    pub fn trees_in_doubt(&self, list: &str) -> Result<Vec<String>, JsError> {
        let list: Vec<drusite_core::trees::TreeAccess> =
            serde_json::from_str(list).map_err(js_error)?;
        Ok(self
            .core
            .trees_in_doubt(&list)
            .map_err(js_error)?
            .iter()
            .map(uuid::Uuid::to_string)
            .collect())
    }

    /// Whether to list the trees again (see `Core::take_access_in_doubt`).
    #[wasm_bindgen(js_name = takeAccessInDoubt)]
    pub fn take_access_in_doubt(&mut self) -> bool {
        self.core.take_access_in_doubt()
    }

    /// Who this browser is signed in as (the account's ID on its server): see
    /// `Core::set_account_user`.
    #[wasm_bindgen(js_name = setAccountUser)]
    pub fn set_account_user(&mut self, user: &str) -> Result<(), JsError> {
        self.core.set_account_user(user).map_err(js_error)
    }

    /// The email this browser is signed in with, or none any more: whose changes and rows are "you".
    #[wasm_bindgen(js_name = setAccountEmail)]
    pub fn set_account_email(&mut self, email: Option<String>) -> Result<(), JsError> {
        self.core
            .set_account_email(email.as_deref())
            .map_err(js_error)
    }

    /// How many documents and files here the server may not have.
    pub fn unsent(&mut self) -> usize {
        self.core.unsent().unwrap_or(1)
    }

    /// Why the open workspace doesn't sync though the browser is connected, if it doesn't.
    #[wasm_bindgen(js_name = notSyncing)]
    pub fn not_syncing(&self) -> Option<String> {
        self.core
            .waits_for_keys()
            .then(|| drusite_core::sync::NO_KEYS.to_owned())
    }

    /// Workspace `id`, open when the server was asked about it, isn't this person's any more:
    /// `removed` or `deleted`.
    #[wasm_bindgen(js_name = loseWorkspace)]
    pub fn lose_workspace(&mut self, id: &str, why: &str) -> Result<(), JsError> {
        let id = id.parse().map_err(js_error)?;
        self.core.lose_workspace(id, why).map_err(js_error)
    }

    /// Whether this browser holds nothing of its own yet (a first visit, or just signed out).
    #[wasm_bindgen(js_name = isBlank)]
    pub fn is_blank(&self) -> bool {
        self.core.is_blank().unwrap_or(false)
    }

    #[wasm_bindgen(js_name = workspaceId)]
    pub fn workspace_id(&self) -> String {
        self.core.workspace_id().to_string()
    }

    /// Which workspace to sync, from the account's (`[{"id": …, "role": …}]`, as the server lists
    /// them): `"own"`, `"conflict"`, or the id of the account's workspace to take.
    #[wasm_bindgen(js_name = workspaceToJoin)]
    pub fn workspace_to_join(&mut self, account: &str) -> Result<String, JsError> {
        #[derive(serde::Deserialize)]
        struct Info {
            id: WorkspaceId,
            role: String,
            #[serde(default)]
            name: String,
            #[serde(default)]
            encrypted: bool,
            #[serde(default, rename = "serverAi")]
            server_ai: bool,
        }
        let list: Vec<Info> = serde_json::from_str(account).map_err(js_error)?;
        for w in &list {
            let _ = self.core.workspace_listed(w.id, w.encrypted);
            if w.encrypted {
                let _ = self.core.set_workspace_server_ai(w.id, w.server_ai);
            }
        }
        let named: Vec<(String, String, String)> = list
            .iter()
            .map(|w| (w.id.to_string(), w.name.clone(), w.role.clone()))
            .collect();
        let _ = self.core.set_account_workspaces(&named);
        let ids: Vec<(WorkspaceId, bool)> =
            list.iter().map(|w| (w.id, w.role == "owner")).collect();
        Ok(match self.core.workspace_to_join(&ids).map_err(js_error)? {
            Join::Own => "own".to_owned(),
            Join::Conflict => "conflict".to_owned(),
            Join::Take(id) => id.to_string(),
        })
    }

    /// The server's version from its first frame, which must be a welcome.
    pub fn welcome(frame: &[u8]) -> Result<String, JsError> {
        let message: ServerMessage = drusite_proto::decode(frame).map_err(js_error)?;
        match message.body {
            Some(server_message::Body::Welcome(w)) => Ok(w.server_version),
            _ => Err(JsError::new("the server didn't start with a welcome")),
        }
    }

    /// Starts syncing: the frames to send first. `join` is the account's workspace to take in
    /// place of this blank device's own.
    #[wasm_bindgen(js_name = syncStart)]
    pub fn sync_start(&mut self, join: Option<String>) -> Result<Array, JsError> {
        let messages = match join {
            Some(id) => {
                let id: WorkspaceId = id.parse().map_err(js_error)?;
                self.core.sync_start_join(id)
            }
            None => self.core.sync_start(),
        }
        .map_err(js_error)?;
        Ok(frames(messages))
    }

    /// One frame from the server: the frames to send back. An error ends the connection.
    #[wasm_bindgen(js_name = syncReceive)]
    pub fn sync_receive(&mut self, frame: &[u8]) -> Result<Array, JsError> {
        let message: ServerMessage = drusite_proto::decode(frame).map_err(js_error)?;
        Ok(frames(self.core.sync_receive(message).map_err(
            |e| match e {
                SyncError::Forbidden(_) => JsError::new(drusite_core::sync::NOT_YOURS),
                e => js_error(e),
            },
        )?))
    }

    /// What changed here since: the frames to push.
    #[wasm_bindgen(js_name = syncOutgoing)]
    pub fn sync_outgoing(&mut self) -> Result<Array, JsError> {
        Ok(frames(self.core.sync_outgoing().map_err(js_error)?))
    }

    /// Now and then while connected: anything unanswered, sent again.
    #[wasm_bindgen(js_name = syncRetry)]
    pub fn sync_retry(&mut self) -> Result<Array, JsError> {
        Ok(frames(self.core.sync_retry().map_err(js_error)?))
    }

    /// Every few seconds while connected (`drusite_core`'s `SETTLE_EVERY`).
    #[wasm_bindgen(js_name = syncSettle)]
    pub fn sync_settle(&mut self) -> Result<(), JsError> {
        self.core.sync_settle().map_err(js_error)
    }

    #[wasm_bindgen(js_name = syncStop)]
    pub fn sync_stop(&mut self) {
        self.core.sync_stop();
    }

    /// A ping frame, to keep proxies from closing an idle connection.
    pub fn ping(nonce: u64) -> Uint8Array {
        let message = ClientMessage::new(client_message::Body::Ping(Ping { nonce }));
        Uint8Array::from(drusite_proto::encode(&message).as_slice())
    }

    /// How a page is shared as the workspace last heard (when the server can't be asked), as
    /// the JSON of a `ShareInfo`.
    #[wasm_bindgen(js_name = localShare)]
    pub fn local_share(&self, page: &str) -> String {
        let result = page
            .parse()
            .map_err(|_| {
                drusite_core::api::ApiError::new(
                    drusite_core::api::ErrorCode::Invalid,
                    "not a page",
                )
            })
            .and_then(|page| self.core.local_share(page));
        match result {
            Ok(share) => serde_json::to_string(&share).unwrap_or_default(),
            Err(e) => crate::answer(Err(e)),
        }
    }

    // ---- Ask in an encrypted workspace (docs/phase11.md §6): found and kept here ----

    /// Whether Ask runs here: the open workspace is end-to-end encrypted.
    #[wasm_bindgen(js_name = asksHere)]
    pub fn asks_here(&self) -> bool {
        self.core.asks_here()
    }

    /// Whether its owner lets the server's AI read pages when asked.
    #[wasm_bindgen(js_name = serverAiHere)]
    pub fn server_ai_here(&self) -> bool {
        self.core.server_ai_here()
    }

    /// The rest of Ask in an encrypted workspace, by name, with JSON arguments, answering JSON
    /// `{ "ok": … }` or `{ "err": … }` (one export, so the worker's glue stays small):
    /// `conversations`, `conversation {id}`, `rename {id, title}`, `delete {id}`,
    /// `prompt {question, conversation?, today, page?, model?, vector?}` (the prompt, its sources
    /// and the blocks they came from), `answered {conversation, question, asked, sources, text,
    /// model?, modelRef?, error?}` (keeps the chat; the message and what it cited),
    /// `wanted {model, max}` (texts that need vectors) and `made {model, vectors}`.
    ///
    /// Each names the `workspace` it began in. If another has been opened since, it's refused; and
    /// so is what reads text to send (`prompt`, `wanted`, `meetingNotes`) once the server's AI is
    /// off there. For `workspace`, open or not: `serverAi {enabled}` keeps an owner's choice,
    /// `refused` that the server said no, `stillOn` answers whether it's on still, and
    /// `meetingAsked {job, page, blob?, summary}` and `meetingOver {job}` keep which meetings this
    /// browser asked for.
    #[wasm_bindgen(js_name = askHere)]
    pub fn ask_here(&mut self, op: &str, args: &str) -> String {
        let v: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        let o = |k: &str| v[k].as_str().map(str::to_owned);
        let json =
            |r: Result<serde_json::Value, drusite_core::api::ApiError>| crate::answer_json(r);
        let done = |r: Result<(), drusite_core::api::ApiError>| {
            crate::answer_json(r.map(|()| serde_json::Value::Null))
        };
        let Ok(ws) = s("workspace").parse::<WorkspaceId>() else {
            return json(Err(invalid("no workspace")));
        };
        let page = || s("page").parse().map_err(|_| invalid("not a page"));
        let job = || s("job").parse().map_err(|_| invalid("not a job"));
        let allowed = match op {
            "serverAi" | "refused" | "meetingAsked" | "meetingOver" => Ok(()),
            "stillOn" => self.core.server_ai_still_on(ws),
            "prompt" | "wanted" | "meetingNotes" => self.core.may_send_text(ws),
            _ => self.core.still_open(ws),
        };
        if allowed.is_err() {
            return done(allowed);
        }
        match op {
            "stillOn" => done(Ok(())),
            "serverAi" => done(
                self.core
                    .choose_server_ai(ws, v["enabled"].as_bool().unwrap_or(false)),
            ),
            "refused" => done(self.core.set_workspace_server_ai(ws, false)),
            "offToKeep" => json(Ok(serde_json::json!(
                self.core.server_ai_off_to_keep() == Some(ws)
            ))),
            "meetingAsked" => done((|| {
                self.core.meeting_asked(
                    ws,
                    job()?,
                    page()?,
                    o("blob").as_deref(),
                    v["summary"].as_bool().unwrap_or(false),
                )
            })()),
            "meetingOver" => done(job().and_then(|j| self.core.meeting_over(ws, j))),
            // How a job the server lists is doing: shown if this browser asked for it.
            "meetingProgress" => json((|| {
                let (page, job) = (page()?, job()?);
                let known = match o("status") {
                    Some(status) => self.core.sealed_meeting_status(page, job, &status)?,
                    None => self.core.asked_for_meeting(page, job)?,
                };
                Ok(serde_json::json!(known))
            })()),
            "conversations" => json(
                self.core
                    .local_conversations()
                    .map(|c| serde_json::to_value(c).unwrap_or_default()),
            ),
            "conversation" => json(
                self.core
                    .local_conversation(&s("id"))
                    .map(|c| serde_json::to_value(c).unwrap_or_default()),
            ),
            "rename" => json(
                self.core
                    .local_chat_rename(&s("id"), &s("title"))
                    .map(|()| serde_json::Value::Null),
            ),
            "delete" => json(
                self.core
                    .local_chat_delete(&s("id"))
                    .map(|()| serde_json::Value::Null),
            ),
            "prompt" => json(self.prompt(&v)),
            "answered" => {
                let sources: Vec<drusite_core::asking::Retrieved> =
                    serde_json::from_value(v["sources"].clone()).unwrap_or_default();
                let now = js_sys::Date::now() as i64;
                let question = s("question");
                let text = s("text");
                let mut asked = drusite_core::asking::user_message(&question, now);
                asked.id = s("asked");
                let (numbered, cited) = drusite_core::asking::cited_sources(&sources, &text);
                let answer = drusite_core::api::AskMessage {
                    id: drusite_core::asking::new_id(),
                    role: drusite_core::api::AskRole::Assistant,
                    text,
                    sources: numbered,
                    model: o("model"),
                    model_ref: o("modelRef"),
                    error: o("error"),
                    at: now + 1,
                };
                let id = answer.id.clone();
                json(
                    self.core
                        .local_chat_add(&s("conversation"), &question, &[asked, answer])
                        .map(|()| serde_json::json!({ "message": id, "cited": cited })),
                )
            }
            "wanted" => {
                let max = v["max"]
                    .as_u64()
                    .and_then(|m| usize::try_from(m).ok())
                    .unwrap_or(32);
                let jobs = self.core.vectors_wanted(&s("model"), max);
                json(jobs.map(|jobs| {
                    let texts: Vec<String> = jobs.iter().map(|j| j.text.clone()).collect();
                    self.vector_jobs = jobs;
                    serde_json::json!(texts)
                }))
            }
            "made" => {
                let jobs = std::mem::take(&mut self.vector_jobs);
                let vectors: Vec<Vec<f32>> =
                    serde_json::from_value(v["vectors"].clone()).unwrap_or_default();
                json(
                    self.core
                        .vectors_made(&s("model"), &jobs, &vectors)
                        .map(|()| serde_json::Value::Null),
                )
            }
            "meetingNotes" => json(page().and_then(|p| {
                let notes = self.core.meeting_notes(p)?;
                let transcript = self.core.meeting_transcript(p)?;
                let instructions = self.core.settings()?.meeting_instructions;
                Ok(serde_json::json!({
                    "notes": notes, "transcript": transcript, "instructions": instructions,
                }))
            })),
            "meetingStatus" => {
                done(page().and_then(|p| self.core.set_meeting_status(p, o("status").as_deref())))
            }
            "meetingArrived" => {
                use base64::Engine as _;
                let b = |k: &str| {
                    base64::engine::general_purpose::STANDARD
                        .decode(s(k))
                        .unwrap_or_default()
                };
                let arrived = (|| {
                    let version = v["version"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| invalid("no key version"))?;
                    self.core.sealed_meeting_arrived(
                        page()?,
                        job()?,
                        version,
                        &b("key"),
                        &b("result"),
                    )
                })();
                json(arrived.map(|taken| serde_json::json!(taken)))
            }
            _ => json(Err(invalid("no such call"))),
        }
    }

    // ---- Published pages of an encrypted workspace, sent as readable copies ----

    /// Keeps how `page` is shared (the JSON of a `ShareInfo` the server answered) in the
    /// workspace document, where the server can't write it in an encrypted workspace. `asked` is
    /// what the person asked (the JSON of a `ShareAsked`), which the answer can't go beyond.
    /// Answers how it's shared, as [`Self::handle`] answers.
    #[wasm_bindgen(js_name = mirrorShare)]
    pub fn mirror_share(&mut self, page: &str, share: &str, asked: &str) -> String {
        let read = |e: serde_json::Error| invalid(&e.to_string());
        let kept = (|| {
            let page = page.parse().map_err(|_| invalid("not a page"))?;
            let share = serde_json::from_str(share).map_err(read)?;
            let asked = serde_json::from_str(asked).map_err(read)?;
            self.core.mirror_share(page, &share, asked)
        })();
        crate::answer_json(kept.map(|s| serde_json::to_value(s).unwrap_or_default()))
    }

    /// Published pages whose copies are due to be sent.
    #[wasm_bindgen(js_name = publishedDue)]
    pub fn published_due(&self) -> Vec<String> {
        self.core
            .published_due()
            .into_iter()
            .map(|p| p.to_string())
            .collect()
    }

    /// The copy `page`'s link shows, as JSON `{ "copy": …, "files": [content IDs] }`.
    #[wasm_bindgen(js_name = publishedCopy)]
    pub fn published_copy(&self, page: &str) -> Option<String> {
        let page = page.parse().ok()?;
        let (copy, files) = self.core.published_copy(page).ok()?;
        serde_json::to_string(&serde_json::json!({ "copy": copy, "files": files })).ok()
    }

    /// A published file's readable bytes, to send with the copy.
    #[wasm_bindgen(js_name = publishedFile)]
    pub fn published_file(&self, blob: &str) -> Option<Vec<u8>> {
        self.core.attachment(blob).ok().flatten()
    }

    #[wasm_bindgen(js_name = publishedSent)]
    pub fn published_sent(&mut self, page: &str) {
        if let Ok(page) = page.parse() {
            self.core.published_sent(page);
        }
    }

    // ---- Attachments, which move over HTTP beside the connection ----

    #[wasm_bindgen(js_name = attachmentsToUpload)]
    pub fn attachments_to_upload(&mut self) -> Vec<String> {
        // Until the server has the workspace, it has nowhere to put its files.
        if !self.core.current_on_server() {
            return Vec::new();
        }
        self.core.attachments_to_upload().unwrap_or_default()
    }

    #[wasm_bindgen(js_name = attachmentsWanted)]
    pub fn attachments_wanted(&self) -> Vec<String> {
        self.core.attachments_wanted()
    }

    /// The bytes to upload: sealed again with the file's key in an encrypted workspace.
    pub fn attachment(&mut self, blob: &str) -> Option<Vec<u8>> {
        self.core.attachment_for_upload(blob).ok().flatten()
    }

    /// Where the server keeps a file: its sealed ID in an encrypted workspace.
    #[wasm_bindgen(js_name = attachmentAddress)]
    pub fn attachment_address(&mut self, blob: &str) -> String {
        self.core
            .attachment_address(blob)
            .unwrap_or_else(|_| blob.to_owned())
    }

    #[wasm_bindgen(js_name = attachmentUploaded)]
    pub fn attachment_uploaded(&mut self, blob: &str) {
        let _ = self.core.attachment_uploaded(blob);
    }

    /// Files to send for workspaces that aren't open, as `workspace/file`.
    #[wasm_bindgen(js_name = attachmentsElsewhere)]
    pub fn attachments_elsewhere(&self) -> Vec<String> {
        self.core
            .attachments_elsewhere()
            .unwrap_or_default()
            .into_iter()
            .map(|(ws, blob)| format!("{ws}/{blob}"))
            .collect()
    }

    /// Where a file of a workspace that isn't open goes, and its bytes: `[address, bytes]`, or
    /// nothing if it can't go up now.
    #[wasm_bindgen(js_name = attachmentElsewhere)]
    pub fn attachment_elsewhere(&mut self, ws: &str, blob: &str) -> Option<Array> {
        let (address, bytes) = self.core.attachment_for_elsewhere(ws, blob).ok()??;
        Some(Array::of2(
            &address.into(),
            &Uint8Array::from(bytes.as_slice()).into(),
        ))
    }

    #[wasm_bindgen(js_name = attachmentUploadedTo)]
    pub fn attachment_uploaded_to(&mut self, ws: &str, blob: &str) {
        let _ = self.core.attachment_uploaded_to(ws, blob);
    }

    #[wasm_bindgen(js_name = attachmentArrived)]
    pub fn attachment_arrived(&mut self, blob: &str, bytes: &[u8]) -> Result<(), JsError> {
        self.core
            .attachment_arrived(blob, bytes)
            .map_err(|e| JsError::new(&e.message))
    }

    #[wasm_bindgen(js_name = attachmentUnavailable)]
    pub fn attachment_unavailable(&mut self, blob: &str) {
        self.core.attachment_unavailable(blob);
    }
}

impl WasmCore {
    /// The prompt for `askHere("prompt", …)`.
    fn prompt(
        &mut self,
        v: &serde_json::Value,
    ) -> Result<serde_json::Value, drusite_core::api::ApiError> {
        let question = v["question"].as_str().unwrap_or_default();
        let history = match v["conversation"].as_str() {
            Some(id) => self.core.local_history(id)?,
            None => Vec::new(),
        };
        let vector: Option<Vec<f32>> = serde_json::from_value(v["vector"].clone()).ok();
        let meaning = v["model"].as_str().zip(vector.as_deref());
        let page = v["page"].as_str().and_then(|p| p.parse().ok());
        let mut tag = [0u8; 6];
        let _ = getrandom03::fill(&mut tag);
        let p = self.core.ask_prompt(
            question,
            &history,
            v["today"].as_str().unwrap_or_default(),
            page,
            meaning,
            tag,
        )?;
        let blocks: Vec<serde_json::Value> = p
            .sources
            .iter()
            .map(|s| serde_json::json!([s.page, s.block]))
            .collect();
        Ok(serde_json::json!({
            "system": p.system,
            "messages": p.messages,
            "sources": p.sources,
            "numbered": drusite_core::asking::numbered(&p.sources),
            "blocks": blocks,
        }))
    }
}

/// Deletes the store's files from OPFS (signing out). The core must be closed first (`free()`).
#[wasm_bindgen(js_name = wipeStore)]
pub fn wipe_store() -> Result<(), JsError> {
    POOL.with(|p| match p.borrow().as_ref() {
        Some(pool) => pool.clear().map_err(js_error),
        None => Ok(()),
    })
}

fn web_log(message: &str) {
    web_console(message);
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = warn)]
    fn web_console(message: &str);
}
