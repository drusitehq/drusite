// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Drusite app: the Tauri 2 shell around the core, on desktops and phones.
//!
//! This crate is only an adapter. It carries the Core API ([`drusite_core::api`]) over Tauri's
//! IPC as a single command, `core`, and forwards the core's events to the UI as the Tauri event
//! [`EVENT`]. The UI talks to a transport interface and never to Tauri itself
//! (`ui/src/core/tauri.ts` is the one file that does).
//!
//! The account commands (signing in and out, and the account's status) are answered here rather
//! than by the core, since they need the browser and the device's key store
//! (`tauri-plugin-drusite`); the sync connection itself is [`drusite_core::account`]'s.
//!
//! Meetings are recorded natively (the plugin's recorders), reached from the UI through a second
//! command, `recorder`; see [`recordings`].
//!
//! Environment, for benchmarks and tests:
//! - `DRUSITE_DATA_DIR`: the folder holding the store, instead of the app's data folder. On
//!   desktops the window's size and place are kept there too (see [`window`]).
//! - `DRUSITE_BENCH_KEY_FILE`: the store key as hex, instead of the platform's key store. The
//!   device key is then a throwaway one in memory.
//! - `DRUSITE_BENCH_READY_FILE`: created once the UI reports it is ready (`cargo xtask budgets
//!   ram` waits for it). On desktops its second line is the main window's place and inner size,
//!   `window <x> <y> <width> <height>` in physical pixels (`cargo xtask launch` checks it).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use drusite_core::account::{SharedKey, Supervisor};
use drusite_core::api::{ApiError, Command, ErrorCode, Event, Response};
use drusite_core::{Core, StoreKey};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_drusite::DrusiteExt;
use tokio::sync::OnceCell;

mod recordings;
mod shell;
mod updates;
#[cfg(desktop)]
mod window;

/// The Tauri event the core's events are sent on.
const EVENT: &str = "drusite://event";

/// The core and the connection, once the store is open.
struct Ready {
    core: Arc<Mutex<Core>>,
    supervisor: Supervisor,
    /// The Markdown bridge, while it's on.
    #[cfg(desktop)]
    bridge: Mutex<Option<drusite_core::bridge::watch::Watch>>,
    /// The local MCP endpoint, while it's on, and why it isn't when it should be.
    #[cfg(desktop)]
    agents: tokio::sync::Mutex<(
        Option<drusite_core::agents::local::LocalServer>,
        Option<String>,
    )>,
    /// The sign-in waiting in the browser, if any.
    sign_in: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

struct AppState {
    handle: AppHandle,
    /// Opened off the main thread, since the key stores may call into the platform (which on
    /// phones runs on the main thread). Commands wait for it.
    ready: OnceCell<Ready>,
    ready_file: Option<PathBuf>,
    recordings: recordings::Recordings,
    shell: shell::Shell,
    /// On desktops, the lock that keeps this the only Drusite on these notes.
    #[cfg(desktop)]
    _single: shell::single::Held,
}

/// The folder holding the store (and the recordings).
fn data_dir(handle: &AppHandle) -> Result<PathBuf, String> {
    match std::env::var_os("DRUSITE_DATA_DIR") {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => handle.path().app_data_dir().map_err(|e| e.to_string()),
    }
}

fn internal(message: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, message.to_string())
}

fn emit(handle: &AppHandle, event: Event) {
    if let Err(err) = handle.emit(EVENT, event) {
        eprintln!("drusite: can't send an event to the UI: {err}");
    }
}

/// The store key and the device key.
fn keys(handle: &AppHandle) -> Result<(StoreKey, SharedKey), String> {
    if let Some(file) = std::env::var_os("DRUSITE_BENCH_KEY_FILE") {
        let hex = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
        let store = StoreKey::from_hex(&hex).map_err(|e| e.to_string())?;
        let device = drusite_dpop::SoftwareKey::generate().map_err(|e| e.to_string())?;
        return Ok((store, Arc::new(device)));
    }
    let plugin = handle.drusite();
    let store = plugin.store_key().map_err(|e| e.to_string())?;
    let device = plugin.device_key().map_err(|e| e.to_string())?;
    Ok((store, device))
}

async fn open(handle: AppHandle) -> Result<Ready, ApiError> {
    let opening = handle.clone();
    let (core, key, device_name) = tauri::async_runtime::spawn_blocking(move || {
        let handle = opening;
        let data_dir = data_dir(&handle)?;
        let (store_key, device_key) = keys(&handle)?;
        let events = handle.clone();
        let core = Core::open(
            &data_dir,
            &store_key,
            Box::new(move |event| emit(&events, event)),
        )
        .map_err(|e| e.to_string())?;
        Ok::<_, String>((core, device_key, handle.drusite().device_name()))
    })
    .await
    .map_err(internal)?
    .map_err(|e| {
        // Also on the console, for whoever started the app from a terminal (and CI's launch
        // check): the UI shows it too, but only to someone looking at the window.
        eprintln!("drusite: can't open the notes: {e}");
        ApiError::new(ErrorCode::Storage, format!("can't open the notes: {e}"))
    })?;

    let core = Arc::new(Mutex::new(core));
    let events = handle.clone();
    let supervisor = Supervisor::start(
        &tokio::runtime::Handle::current(),
        Arc::clone(&core),
        key,
        device_name,
        move |status| {
            emit(
                &events,
                Event::AccountChanged {
                    status: status.clone(),
                },
            );
        },
    );
    let ready = Ready {
        core,
        supervisor,
        #[cfg(desktop)]
        bridge: Mutex::new(None),
        #[cfg(desktop)]
        agents: tokio::sync::Mutex::new((None, None)),
        sign_in: Mutex::new(None),
    };
    #[cfg(desktop)]
    ready.start_bridge();
    #[cfg(desktop)]
    ready.restart_agents().await;
    background(ready.supervisor.clone());
    Ok(ready)
}

/// What an end-to-end encrypted workspace needs done in the background (docs/phase11.md §6):
/// meeting notes the server made with the owner's opt-in, written into their pages, and, on
/// desktops, vectors for search by meaning, made with this device's embedding model (or the
/// server's, with the opt-in). A batch of vectors at a time until all are made, then a look every
/// half minute.
fn background(supervisor: Supervisor) {
    tauri::async_runtime::spawn(async move {
        loop {
            if let Err(e) = supervisor.collect_meetings().await {
                eprintln!("drusite: meeting notes from the server: {e}");
            }
            // Converting the open workspace (docs/phase11.md §8): batch after batch while there's
            // work.
            let converted = match supervisor.convert().await {
                Ok(n) => n,
                Err(e) => {
                    eprintln!("drusite: converting the workspace: {e}");
                    0
                }
            };
            #[cfg(desktop)]
            let made = supervisor.make_vectors().await;
            #[cfg(not(desktop))]
            let made: Result<usize, String> = Ok(0);
            let pause = match made {
                _ if converted > 0 => std::time::Duration::from_millis(200),
                Ok(n) if n > 0 => std::time::Duration::from_millis(200),
                Ok(_) => std::time::Duration::from_secs(30),
                Err(e) => {
                    eprintln!("drusite: making vectors: {e}");
                    std::time::Duration::from_secs(300)
                }
            };
            tokio::time::sleep(pause).await;
        }
    });
}

impl AppState {
    async fn ready(&self) -> Result<&Ready, ApiError> {
        self.ready
            .get_or_try_init(|| open(self.handle.clone()))
            .await
    }

    fn mark_ready(&self) {
        let Some(path) = &self.ready_file else {
            return;
        };
        #[allow(unused_mut)]
        let mut text = String::from("ready\n");
        #[cfg(desktop)]
        if let Some(window) = self.handle.get_webview_window("main")
            && let (Ok(at), Ok(size)) = (window.outer_position(), window.inner_size())
        {
            text.push_str(&format!(
                "window {} {} {} {}\n",
                at.x, at.y, size.width, size.height
            ));
        }
        if let Err(err) = std::fs::write(path, text) {
            eprintln!("drusite: can't write the ready file: {err}");
        }
    }
}

/// Opens a link the person clicked in a page, in the system's browser or mail app. Only
/// `http`, `https` and `mailto` (see [`drusite_core::links`]); release links have their own,
/// narrower command.
fn open_web_link(handle: &AppHandle, url: &str) -> Result<Response, ApiError> {
    let url = drusite_core::links::web_link(url).ok_or_else(|| {
        ApiError::new(
            ErrorCode::Invalid,
            "Drusite opens only web (http, https) and email (mailto) links",
        )
    })?;
    handle.drusite().open_link(&url).map_err(internal)?;
    Ok(Response::Done)
}

fn account_error(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Account, e.to_string())
}

impl Ready {
    /// Runs the Markdown bridge if it has a folder.
    #[cfg(desktop)]
    fn start_bridge(&self) {
        let on = self
            .core
            .lock()
            .ok()
            .and_then(|c| c.bridge_folder().ok().flatten())
            .is_some();
        let watch = if on {
            match drusite_core::bridge::watch::watch(Arc::clone(&self.core), |_| {}) {
                Ok(w) => Some(w),
                Err(e) => {
                    eprintln!("drusite: can't watch the Markdown folder: {}", e.message);
                    None
                }
            }
        } else {
            None
        };
        if let Ok(mut current) = self.bridge.lock() {
            *current = watch;
        }
    }

    /// Starts (or stops) the local MCP endpoint as the store says.
    #[cfg(desktop)]
    async fn restart_agents(&self) {
        let mut agents = self.agents.lock().await;
        // The old one lets go of its port first.
        agents.0 = None;
        agents.1 = None;
        let wanted = self.core.lock().ok().and_then(|c| c.local_agents().ok());
        if let Some((true, port)) = wanted {
            match drusite_core::agents::local::serve(
                Arc::clone(&self.core),
                port,
                env!("CARGO_PKG_VERSION"),
            )
            .await
            {
                Ok(server) => agents.0 = Some(server),
                Err(e) => agents.1 = Some(format!("can't listen on port {port}: {e}")),
            }
        }
    }

    /// The agents on this computer and its local MCP endpoint.
    async fn agents(&self) -> Result<Response, ApiError> {
        #[cfg(desktop)]
        {
            let problem = self.agents.lock().await.1.clone();
            self.core
                .lock()
                .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                .agents(problem)
        }
        #[cfg(mobile)]
        self.core
            .lock()
            .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
            .handle(Command::Agents)
    }

    /// What agents changed, a page at a time (DRU-23): this computer's calls and, signed in,
    /// the server's, merged into one page newest first.
    async fn agent_activity(
        &self,
        query: drusite_core::api::AgentActivityQuery,
    ) -> Result<Response, ApiError> {
        use drusite_core::agent_activity::{SourcePage, merge};
        let here = self
            .core
            .lock()
            .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
            .handle(Command::AgentActivity {
                query: query.clone(),
            })?;
        let Response::AgentActivity {
            calls,
            next,
            mut agents,
            ..
        } = here
        else {
            return Err(internal("the core answered something else"));
        };
        let mut sources = vec![SourcePage { calls, next }];
        let mut server_problem = None;
        if self.supervisor.status().server.is_some() {
            match self.supervisor.server_agent_activity_page(&query).await {
                Ok((page, names)) => {
                    sources.push(page);
                    agents.extend(names);
                }
                Err(e) => server_problem = Some(e),
            }
        }
        agents.sort();
        agents.dedup();
        let (calls, next) = merge(query.page_size() as usize, sources);
        Ok(Response::AgentActivity {
            calls,
            next,
            agents,
            server_problem,
        })
    }

    #[cfg(desktop)]
    fn stop_bridge(&self) {
        let old = self.bridge.lock().ok().and_then(|mut b| b.take());
        drop(old);
    }

    fn replace_sign_in(&self, task: Option<tauri::async_runtime::JoinHandle<()>>) {
        if let Ok(mut current) = self.sign_in.lock()
            && let Some(old) = std::mem::replace(&mut *current, task)
        {
            old.abort();
        }
    }

    /// On Android 17 and later, a connection to the local network (a home server, the
    /// emulator's host at 10.0.2.2) is dropped without an error unless the app has the
    /// local-network permission. Signing in asks for it; so does using an AI provider kept on
    /// this device whose address is there: saving one (which saves whatever the answer),
    /// listing its models, testing it, and asking it.
    #[cfg(target_os = "android")]
    async fn reach_device_provider(
        &self,
        handle: &AppHandle,
        command: &Command,
    ) -> Result<(), ApiError> {
        let (address, needed) = match command {
            Command::SaveAiProvider {
                base_url: Some(url),
                ..
            } => (Some(url.clone()), false),
            Command::AiModels { provider } | Command::TestAiProvider { provider, .. } => {
                (self.device_provider_address(provider), true)
            }
            Command::Ask {
                model: Some(model), ..
            } => {
                let provider = model
                    .strip_prefix("device:")
                    .and_then(|rest| rest.split_once('/'))
                    .map(|(provider, _)| provider);
                (provider.and_then(|p| self.device_provider_address(p)), true)
            }
            _ => (None, false),
        };
        let Some(address) = address.filter(|a| !a.trim().is_empty()) else {
            return Ok(());
        };
        match handle.drusite().prepare_to_reach(&address).await {
            Err(e) if needed => Err(account_error(e)),
            _ => Ok(()),
        }
    }

    /// The address of a provider kept on this device, when it has one of its own.
    #[cfg(target_os = "android")]
    fn device_provider_address(&self, id: &str) -> Option<String> {
        match self.core.lock().ok()?.handle(Command::Ai).ok()? {
            Response::Ai { providers, .. } => providers.into_iter().find(|p| p.id == id)?.base_url,
            _ => None,
        }
    }

    async fn sign_in(&self, handle: &AppHandle, server: &str) -> Result<Response, ApiError> {
        self.replace_sign_in(None);
        handle
            .drusite()
            .prepare_to_reach(server)
            .await
            .map_err(account_error)?;
        let redirect = handle.drusite().redirect().await.map_err(account_error)?;
        let url = self
            .supervisor
            .begin_sign_in(server, redirect.uri())
            .await
            .map_err(account_error)?;
        let supervisor = self.supervisor.clone();
        let task = tauri::async_runtime::spawn(async move {
            match redirect.open(&url).await {
                Ok(callback) => {
                    // A failure is reported in the account status.
                    let _ = supervisor.finish_sign_in(&callback).await;
                }
                Err(tauri_plugin_drusite::Error::Cancelled) => supervisor.cancel_sign_in(),
                Err(e) => supervisor.sign_in_failed(&e.to_string()),
            }
        });
        self.replace_sign_in(Some(task));
        Ok(Response::Done)
    }
}

/// Meetings being transcribed on this device, and how to stop each.
fn meetings_running() -> &'static Mutex<
    std::collections::HashMap<drusite_model::PageId, Arc<std::sync::atomic::AtomicBool>>,
> {
    static RUNNING: std::sync::OnceLock<
        Mutex<std::collections::HashMap<drusite_model::PageId, Arc<std::sync::atomic::AtomicBool>>>,
    > = std::sync::OnceLock::new();
    RUNNING.get_or_init(Mutex::default)
}

/// Marks a meeting as running here: its stop flag, which Stop sets.
fn running_meeting(
    page: drusite_model::PageId,
) -> Result<Arc<std::sync::atomic::AtomicBool>, ApiError> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    meetings_running()
        .lock()
        .map_err(|_| internal("meetings lock"))?
        .insert(page, Arc::clone(&stop));
    Ok(stop)
}

/// A meeting's work here is over.
fn meeting_done(page: drusite_model::PageId) {
    if let Ok(mut running) = meetings_running().lock() {
        running.remove(&page);
    }
}

/// The whole Core API, as one IPC command.
#[tauri::command]
async fn core(state: tauri::State<'_, AppState>, command: Command) -> Result<Response, ApiError> {
    let ready = state.ready().await?;
    #[cfg(target_os = "android")]
    ready.reach_device_provider(&state.handle, &command).await?;
    match command {
        Command::AccountStatus => Ok(Response::Account {
            status: ready.supervisor.status(),
        }),
        Command::SignIn { server } => ready.sign_in(&state.handle, &server).await,
        Command::CancelSignIn => {
            ready.replace_sign_in(None);
            state.handle.drusite().cancel_sign_in();
            ready.supervisor.cancel_sign_in();
            Ok(Response::Done)
        }
        Command::SignOut { .. } => {
            ready.supervisor.sign_out().await.map_err(account_error)?;
            Ok(Response::Done)
        }
        Command::Agents => ready.agents().await,
        Command::AgentActivity { query } => ready.agent_activity(query).await,
        Command::AskStatus => Ok(Response::AskStatus {
            status: ready.supervisor.ask_status().await,
        }),
        Command::Conversations => Ok(Response::Conversations {
            conversations: ready
                .supervisor
                .conversations()
                .await
                .map_err(account_error)?,
        }),
        Command::Conversation { id } => Ok(Response::Conversation {
            conversation: ready
                .supervisor
                .conversation(&id)
                .await
                .map_err(account_error)?,
        }),
        Command::RenameConversation { id, title } => {
            ready
                .supervisor
                .rename_conversation(&id, &title)
                .await
                .map_err(account_error)?;
            Ok(Response::Done)
        }
        Command::DeleteConversation { id } => {
            ready
                .supervisor
                .delete_conversation(&id)
                .await
                .map_err(account_error)?;
            Ok(Response::Done)
        }
        Command::Ask {
            request,
            conversation,
            question,
            today,
            page,
            model,
        } => {
            let events = state.handle.clone();
            let on_update = move |request: &str, update| {
                emit(
                    &events,
                    Event::Ask {
                        request: request.to_owned(),
                        update,
                    },
                );
            };
            let device = match model.as_deref().filter(|m| m.starts_with("device:")) {
                Some(reference) => Some(
                    ready
                        .core
                        .lock()
                        .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                        .device_model(reference)?,
                ),
                None => None,
            };
            let q = drusite_core::account::Question {
                request,
                conversation,
                question,
                today,
                page,
                model,
            };
            // A model on this device: the server finds the notes, this device asks it.
            match device {
                Some(device) => ready.supervisor.ask_device(q, device, on_update).await,
                None => ready.supervisor.ask(q, on_update).await,
            }
            .map_err(account_error)?;
            Ok(Response::Done)
        }
        Command::TranscribeMeeting {
            page,
            blob,
            name,
            mime,
            transcription,
            summaries,
            language,
        } => {
            let device = |m: &str| m.starts_with("device:");
            if summaries
                .as_deref()
                .is_some_and(|s| device(s) != device(&transcription))
            {
                return Err(ApiError::new(
                    ErrorCode::Invalid,
                    "Choose both models from this device, or both from your server or account: they run in the same place.",
                ));
            }
            if device(&transcription) {
                // This device transcribes, and the app has to stay open.
                let stop = running_meeting(page)?;
                let core = Arc::clone(&ready.core);
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = drusite_core::ai::transcribe_meeting(
                        core,
                        page,
                        blob,
                        name,
                        mime,
                        transcription,
                        summaries,
                        language,
                        stop,
                    )
                    .await
                    {
                        eprintln!("transcribing a meeting here: {}", error.message);
                    }
                    meeting_done(page);
                });
            } else {
                ready
                    .supervisor
                    .transcribe_meeting(
                        page,
                        &blob,
                        &name,
                        &mime,
                        &transcription,
                        summaries.as_deref(),
                        language.as_deref(),
                    )
                    .await
                    .map_err(account_error)?;
            }
            Ok(Response::Done)
        }
        Command::SummarizeMeeting { page, summaries } => {
            if summaries.starts_with("device:") {
                // Checked before it starts, so the person hears at once.
                {
                    let c = ready
                        .core
                        .lock()
                        .map_err(|_| internal("the core crashed earlier; restart Drusite"))?;
                    if c.meeting_transcript(page)?.trim().is_empty()
                        && c.meeting_notes(page)?.trim().is_empty()
                    {
                        return Err(ApiError::new(
                            ErrorCode::Invalid,
                            drusite_core::ai::NOTHING_TO_SUMMARIZE,
                        ));
                    }
                }
                let stop = running_meeting(page)?;
                let core = Arc::clone(&ready.core);
                tauri::async_runtime::spawn(async move {
                    if let Err(error) =
                        drusite_core::ai::summarize_meeting(core, page, summaries, stop).await
                    {
                        eprintln!("summarising a meeting here: {}", error.message);
                    }
                    meeting_done(page);
                });
            } else {
                ready
                    .supervisor
                    .summarize_meeting(page, &summaries)
                    .await
                    .map_err(account_error)?;
            }
            Ok(Response::Done)
        }
        // A recording from this app's recorder, read from its file; the file goes once kept.
        Command::AttachMeetingRecording {
            page,
            path,
            name,
            mime,
        } => {
            let id = state.recordings.id_of(&path)?;
            let core = Arc::clone(&ready.core);
            // Reads the whole recording: off the async threads.
            let response = tauri::async_runtime::spawn_blocking(move || {
                core.lock()
                    .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                    .handle(Command::AttachMeetingRecording {
                        page,
                        path,
                        name,
                        mime,
                    })
            })
            .await
            .map_err(internal)??;
            state.recordings.kept(&id);
            Ok(response)
        }
        Command::StopMeeting { page } => {
            let here = meetings_running()
                .lock()
                .map_err(|_| internal("meetings lock"))?
                .remove(&page);
            match here {
                Some(stop) => stop.store(true, std::sync::atomic::Ordering::SeqCst),
                None => ready
                    .supervisor
                    .stop_meeting(page)
                    .await
                    .map_err(account_error)?,
            }
            Ok(Response::Done)
        }
        Command::AccountAi => Ok(Response::AccountAi {
            ai: ready.supervisor.account_ai().await,
        }),
        Command::SaveAccountAiProvider {
            id,
            kind,
            name,
            base_url,
            api_key,
        } => {
            let (provider, key_dropped) = ready
                .supervisor
                .save_account_ai_provider(
                    id.as_deref(),
                    kind,
                    &name,
                    base_url.as_deref(),
                    api_key.as_deref(),
                )
                .await
                .map_err(account_error)?;
            emit(&state.handle, Event::AiChanged);
            Ok(Response::AccountAiProviderSaved {
                provider,
                key_dropped,
            })
        }
        Command::DeleteAccountAiProvider { id } => {
            ready
                .supervisor
                .delete_account_ai_provider(&id)
                .await
                .map_err(account_error)?;
            emit(&state.handle, Event::AiChanged);
            Ok(Response::Done)
        }
        Command::AccountAiModels { provider } => Ok(Response::AiModels {
            models: ready
                .supervisor
                .account_ai_models(&provider)
                .await
                .map_err(account_error)?,
        }),
        Command::SetAccountAiModels { provider, models } => {
            let models = drusite_core::ai::clean_models(models)?;
            ready
                .supervisor
                .set_account_ai_models(&provider, &models)
                .await
                .map_err(account_error)?;
            emit(&state.handle, Event::AiChanged);
            Ok(Response::Done)
        }
        Command::TestAccountAiProvider {
            provider,
            chat_model,
            embedding_model,
        } => Ok(Response::AiCheck {
            steps: ready
                .supervisor
                .test_account_ai_provider(
                    &provider,
                    chat_model.as_deref(),
                    embedding_model.as_deref(),
                )
                .await
                .map_err(account_error)?,
        }),
        Command::SetAiChoice { feature, model } => {
            ready
                .supervisor
                .set_ai_choice(feature, model.as_deref())
                .await
                .map_err(account_error)?;
            emit(&state.handle, Event::AiChanged);
            Ok(Response::Done)
        }
        Command::Api { method, path, body } => Ok(Response::Api {
            body: ready
                .supervisor
                .api(&method, &path, body.as_deref())
                .await
                .map_err(account_error)?
                .to_string(),
        }),
        Command::CancelAsk { request } => {
            Supervisor::cancel_ask(&request);
            Ok(Response::Done)
        }
        // Publishing goes to the server; when it can't be asked, the workspace's last word.
        Command::Share { page } => match ready.supervisor.share(page).await {
            Ok(share) => Ok(Response::Share { share }),
            Err(message) => {
                let mut share = ready
                    .core
                    .lock()
                    .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                    .local_share(page)?;
                share.message = Some(if ready.supervisor.status().server.is_some() {
                    message
                } else {
                    "Sign in to a Drusite server to publish pages.".to_owned()
                });
                Ok(Response::Share { share })
            }
        },
        Command::SetEncryption { on } => {
            if on {
                ready.supervisor.start_encryption().await
            } else {
                ready.supervisor.stop_encryption().await
            }
            .map_err(account_error)?;
            Ok(Response::Done)
        }
        Command::SetServerAi { enabled } => {
            ready
                .supervisor
                .set_server_ai(enabled)
                .await
                .map_err(account_error)?;
            let workspaces = ready
                .core
                .lock()
                .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                .list_workspaces()?;
            Ok(Response::Workspaces { workspaces })
        }
        Command::Publish { page, change } => Ok(Response::Share {
            share: ready
                .supervisor
                .publish(page, &change)
                .await
                .map_err(account_error)?,
        }),
        Command::Unpublish { page } => Ok(Response::Share {
            share: ready
                .supervisor
                .unpublish(page)
                .await
                .map_err(account_error)?,
        }),
        Command::RegenerateShareLink { page } => Ok(Response::Share {
            share: ready
                .supervisor
                .regenerate_share_link(page)
                .await
                .map_err(account_error)?,
        }),
        command if drusite_core::database::notion_api::is_notion_api(&command) => {
            drusite_core::database::notion_api::run(&ready.core, command).await
        }
        command @ (Command::ImportNotion { .. }
        | Command::ImportNotionData { .. }
        | Command::ExportWorkspace) => {
            let core = Arc::clone(&ready.core);
            // Reads the whole export: off the async threads.
            tauri::async_runtime::spawn_blocking(move || {
                core.lock()
                    .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                    .handle(command)
            })
            .await
            .map_err(internal)?
        }
        Command::PageVersion {
            page,
            version,
            compare,
            window,
        } => {
            let core = Arc::clone(&ready.core);
            // Going back in a long history takes a while: off the async threads, and without
            // keeping the core from anything else. One at a time, as each has a copy of the page.
            static READING: std::sync::Mutex<()> = std::sync::Mutex::new(());
            tauri::async_runtime::spawn_blocking(move || {
                let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
                let past = core
                    .lock()
                    .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                    .page_version(page, &version, compare.as_deref(), window)?;
                let version = past.read()?;
                Ok(Response::Version { version })
            })
            .await
            .map_err(internal)?
        }
        Command::CheckForUpdates { prereleases } => updates::check(prereleases).await,
        Command::InstallUpdate { version, .. } => updates::install(&state.handle, &version).await,
        Command::OpenReleaseLink { url } => updates::open_link(&state.handle, &url),
        Command::OpenWebLink { url } => open_web_link(&state.handle, &url),
        command if drusite_core::ai::is_network(&command) => {
            drusite_core::ai::run(&ready.core, command).await
        }
        Command::UndoAgentCall {
            id,
            source: drusite_core::api::AgentSource::Server,
        } => {
            ready
                .supervisor
                .undo_server_agent_call(&id)
                .await
                .map_err(|e| ApiError::new(ErrorCode::Account, e))?;
            emit(&state.handle, Event::AgentsChanged);
            Ok(Response::Done)
        }
        #[cfg(desktop)]
        command @ Command::SetLocalAgents { .. } => {
            let response = ready
                .core
                .lock()
                .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                .handle(command)?;
            ready.restart_agents().await;
            emit(&state.handle, Event::AgentsChanged);
            Ok(response)
        }
        #[cfg(mobile)]
        Command::BridgeStatus | Command::SetBridgeFolder { .. } | Command::ImportFolder { .. } => {
            Err(ApiError::new(
                ErrorCode::Unsupported,
                "Markdown folders are on desktops only",
            ))
        }
        #[cfg(desktop)]
        command @ Command::ImportFolder { .. } => {
            let core = Arc::clone(&ready.core);
            // Reads every note and file in the folder: off the async threads.
            tauri::async_runtime::spawn_blocking(move || {
                core.lock()
                    .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                    .handle(command)
            })
            .await
            .map_err(internal)?
        }
        #[cfg(desktop)]
        Command::SetBridgeFolder { folder, force } => {
            ready.stop_bridge();
            let core = Arc::clone(&ready.core);
            // The first round reads and writes every file: off the async threads.
            let response = tauri::async_runtime::spawn_blocking(move || {
                core.lock()
                    .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                    .handle(Command::SetBridgeFolder { folder, force })
            })
            .await
            .map_err(internal)?;
            ready.start_bridge();
            response
        }
        command => {
            let is_ready = matches!(command, Command::Ready);
            let response = ready
                .core
                .lock()
                .map_err(|_| internal("the core crashed earlier; restart Drusite"))?
                .handle(command);
            if is_ready {
                state.mark_ready();
            }
            response
        }
    }
}

/// The meeting recorder: start, pause, stop, and recordings left unfinished.
#[tauri::command]
async fn recorder(
    state: tauri::State<'_, AppState>,
    call: recordings::Call,
) -> Result<serde_json::Value, ApiError> {
    state.recordings.call(&state.handle, call).await
}

/// Notifications, meeting reminders, the menu bar and running in the background.
#[tauri::command]
async fn shell(
    state: tauri::State<'_, AppState>,
    call: shell::Call,
) -> Result<serde_json::Value, ApiError> {
    state.shell.call(&state.handle, call).await
}

/// The folder picker, on desktops; nothing on phones.
#[cfg(desktop)]
fn dialog() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_dialog::init()
}

#[cfg(mobile)]
fn dialog() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("no-dialog").build()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_drusite::init())
        .plugin(dialog());
    // The updater, on desktops (see `updates`). The UI never calls it: only the core command does.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    // The window keeps its size and place between runs (see `window`), on desktops.
    #[cfg(desktop)]
    let builder = builder.plugin(window::plugin());
    // The menu bar's Undo and Redo reach the editor (see `shell::app_menu`).
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(shell::app_menu::build)
        .on_menu_event(shell::app_menu::clicked);
    let app = builder
        .invoke_handler(tauri::generate_handler![core, recorder, shell])
        .setup(|app| {
            let handle = app.handle().clone();
            let folder = data_dir(&handle).unwrap_or_else(|_| std::env::temp_dir().join("drusite"));
            // Another Drusite on these notes already: it comes forward instead, and this one goes.
            #[cfg(desktop)]
            let single = {
                let showing = handle.clone();
                match shell::single::claim(&folder, move || shell::show_main(&showing)) {
                    Some(held) => held,
                    None => std::process::exit(0),
                }
            };
            #[cfg(target_os = "linux")]
            let tray = handle.drusite().tray_available();
            #[cfg(all(desktop, not(target_os = "linux")))]
            let tray = true;
            #[cfg(mobile)]
            let tray = false;
            app.manage(AppState {
                handle: handle.clone(),
                ready: OnceCell::new(),
                ready_file: std::env::var_os("DRUSITE_BENCH_READY_FILE").map(PathBuf::from),
                recordings: recordings::Recordings::new(&folder),
                shell: shell::Shell::new(&folder, tray),
                #[cfg(desktop)]
                _single: single,
            });
            // Clicks on notifications and their buttons (desktops; phones keep theirs for the UI).
            #[cfg(desktop)]
            {
                let clicks = handle.clone();
                handle.drusite().on_note_click(move |id, action| {
                    let state = clicks.state::<AppState>();
                    state.shell.clicked(&clicks, &id, &action);
                });
                if tray {
                    shell::tray::start(&handle);
                }
                // Meeting reminders that come due.
                let ticking = handle.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        ticking.state::<AppState>().shell.tick(&ticking);
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    }
                });
            }
            // Restored by the window plugin as it was made, it starts hidden, and shows once
            // the page has drawn its splash screen (`shell` `painted`), so nothing blank or
            // white shows first; or after a few seconds whatever happened. Not when the app was
            // started at login to wait in the menu bar.
            #[cfg(desktop)]
            {
                let showing = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    showing.state::<AppState>().shell.show_main(&showing);
                });
            }
            // Start opening now rather than at the UI's first command.
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                if let Err(err) = state.ready().await {
                    eprintln!("drusite: {err}");
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // Back in the foreground: the connection likely died while the phone slept.
            #[cfg(mobile)]
            if matches!(event, tauri::WindowEvent::Resumed)
                && let Some(ready) = window.state::<AppState>().ready.get()
            {
                ready.supervisor.kick();
            }
            // Closing the window leaves the app in the menu bar or tray, when it runs on there.
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
                && window.state::<AppState>().shell.keeps_running()
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(err) => {
            eprintln!("drusite: {err}");
            std::process::exit(1);
        }
    };
    app.run(|handle, event| {
        // The Dock's icon clicked while the window is hidden (macOS).
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } = event
        {
            shell::show_main(handle);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (handle, event);
    });
}

#[cfg(test)]
mod tests {
    /// Every command the app registers (build.rs, `generate_handler!`) is let through the
    /// isolation frame; one left out is refused before it reaches Rust.
    #[test]
    fn the_isolation_frame_lets_every_command_through() {
        let isolation = include_str!("../isolation/index.js");
        let build = include_str!("../build.rs");
        let list = build
            .split(".commands(&[")
            .nth(1)
            .and_then(|s| s.split(']').next())
            .expect("build.rs lists the commands");
        let commands: Vec<&str> = list
            .split(',')
            .map(|c| c.trim().trim_matches('"'))
            .collect();
        assert!(commands.contains(&"recorder"), "{commands:?}");
        for command in commands {
            assert!(
                isolation.contains(&format!("\"{command}\",")),
                "isolation/index.js doesn't let `{command}` through"
            );
        }
    }

    /// Attachments (a meeting's recording, an image) are shown from `blob:` URLs, which the
    /// webview refuses unless the CSP lets them load.
    #[test]
    fn the_csp_lets_attachments_play_and_show() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let csp = &conf["app"]["security"]["csp"];
        for directive in ["media-src", "img-src"] {
            let value = csp[directive].as_str().unwrap_or_default();
            assert!(
                value.split(' ').any(|s| s == "blob:"),
                "{directive}: {value:?}"
            );
        }
    }
}
