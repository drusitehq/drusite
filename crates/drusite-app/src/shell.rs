// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notifications and running in the background: the app's third command, `shell`, which the UI
//! reaches through `ui/src/core/tauri.ts` (`NativeShell`).
//!
//! - **Notifications** are the system's own, through the plugin ([`tauri_plugin_drusite::notify`]).
//! - **Meeting reminders**: the UI gives the coming ones ([`Reminder`]) whenever the calendars
//!   change. On desktops this keeps them and, when one comes due, shows a notification with the
//!   meeting's buttons and a floating panel at the top of the screen (`ui/panel.html`), as
//!   Notion does. Phones hand them to the system, which shows them at their time, with the app
//!   closed too. Each event's reminder comes once (by its ID and start); Snooze is the platform's
//!   own.
//! - **Clicks** (a notification, one of its buttons, the panel, the menu bar's menu) wait in a
//!   queue for the UI, which is told by the Tauri event [`EVENT`] and takes them with `actions`.
//! - **The menu bar** (macOS) or **system tray** (Windows, Linux where the desktop has one):
//!   upcoming meetings, devices asking for your keys, Open Drusite, Quit. With **background
//!   running** on (the default), closing the window hides it there, and the app goes on.
//! - **Open at login**: a launch agent (macOS), an autostart entry (Linux), or the Run key
//!   (Windows), starting the app with [`BACKGROUND_ARG`], which keeps the window hidden.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_drusite::DrusiteExt;
use tauri_plugin_drusite::notify::Note;

use drusite_core::api::{ApiError, ErrorCode};

/// The Tauri event that tells the UI there are clicks to take.
pub(crate) const EVENT: &str = "drusite://shell";

/// Given to the app when it's started at login: the window stays hidden.
pub(crate) const BACKGROUND_ARG: &str = "--background";

/// A meeting reminder, as the UI gives it.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reminder {
    id: String,
    title: String,
    body: String,
    /// When to show it, and when the meeting starts: milliseconds since 1970.
    at: i64,
    start: i64,
    /// The call's service, for the panel's icon; "" when unknown or without a call link.
    provider: String,
    /// Whether the event has a call link (Join is offered only then).
    #[serde(default)]
    link: bool,
    data: String,
}

/// A click, for the UI.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    kind: String,
    id: String,
    action: String,
    data: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MenuMeeting {
    id: String,
    title: String,
    when: String,
    #[serde(default)]
    link: bool,
    data: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MenuApproval {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Call {
    Info,
    RequestPermission,
    Notify {
        id: String,
        kind: String,
        title: String,
        body: String,
        data: String,
    },
    Withdraw {
        id: String,
    },
    Schedule {
        reminders: Vec<Reminder>,
    },
    Actions,
    Status {
        meetings: Vec<MenuMeeting>,
        approvals: Vec<MenuApproval>,
    },
    SetBackground {
        running: bool,
        at_login: bool,
    },
    /// From the floating panel: one of its buttons.
    PanelAction {
        id: String,
        action: String,
    },
    /// The page has drawn its first frame (the splash screen): the main window can show, with
    /// nothing blank or white in it first.
    Painted,
    /// A picture on the clipboard that a paste in the webview doesn't carry: a Mac's screenshot
    /// copied while it takes HDR shots is HEIC alone, and WebKit hands a page only PNG, JPEG,
    /// GIF and TIFF. Its type and bytes (base64), or null.
    ClipboardPicture,
}

/// What's kept between runs, in the data folder.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Prefs {
    /// Closing the window leaves the app running in the menu bar or tray.
    background: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { background: true }
    }
}

#[derive(Default)]
struct Inner {
    prefs: Prefs,
    reminders: Vec<Reminder>,
    /// Snoozed reminders, shown again at their new time.
    snoozed: Vec<Reminder>,
    /// Reminders already shown, by event and start.
    fired: HashSet<String>,
    /// What each notification shown is about: its kind and data, for its clicks.
    notes: HashMap<String, (String, String)>,
    /// The reminder each panel or notification ID shows, for Snooze.
    showing: HashMap<String, Reminder>,
    actions: VecDeque<Action>,
    meetings: Vec<MenuMeeting>,
    approvals: Vec<MenuApproval>,
}

pub(crate) struct Shell {
    inner: Mutex<Inner>,
    file: PathBuf,
    /// The main window has been shown (it starts hidden until the page has drawn).
    #[cfg(desktop)]
    shown: std::sync::atomic::AtomicBool,
    /// Whether this desktop shows a menu bar or tray icon (Linux needs a tray host).
    #[cfg(desktop)]
    tray: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, e.to_string())
}

fn lock(shell: &Shell) -> std::sync::MutexGuard<'_, Inner> {
    shell
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shell {
    pub(crate) fn new(folder: &std::path::Path, tray: bool) -> Self {
        let file = folder.join("shell.json");
        let prefs = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Prefs>(&b).ok())
            .unwrap_or_default();
        #[cfg(mobile)]
        let _ = tray;
        Self {
            inner: Mutex::new(Inner {
                prefs,
                ..Inner::default()
            }),
            file,
            #[cfg(desktop)]
            shown: std::sync::atomic::AtomicBool::new(false),
            #[cfg(desktop)]
            tray,
        }
    }

    /// Shows the main window, once: when the page has drawn its splash screen, or after a few
    /// seconds whatever happened. Not when the app was started at login to wait in the menu bar.
    #[cfg(desktop)]
    pub(crate) fn show_main(&self, handle: &AppHandle) {
        if self.shown.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let at_login = std::env::args().any(|a| a == BACKGROUND_ARG);
        if at_login && self.keeps_running() {
            return;
        }
        if let Some(window) = handle.get_webview_window("main") {
            crate::window::show(&window);
        }
    }

    /// Whether closing the window should hide it rather than quit.
    #[cfg(desktop)]
    pub(crate) fn keeps_running(&self) -> bool {
        self.tray && lock(self).prefs.background
    }

    fn save(&self, prefs: &Prefs) {
        if let Ok(bytes) = serde_json::to_vec(prefs)
            && let Err(e) = std::fs::write(&self.file, bytes)
        {
            eprintln!("drusite: can't keep the background setting: {e}");
        }
    }

    /// A click from a notification (or the panel, or the menu): queued for the UI, which is
    /// told. Snooze and Dismiss are answered here.
    pub(crate) fn clicked(&self, handle: &AppHandle, id: &str, action: &str) {
        let (kind, data) = {
            let inner = lock(self);
            inner.notes.get(id).cloned().unwrap_or_else(|| {
                (
                    id.split(':').next().unwrap_or("app").to_owned(),
                    String::new(),
                )
            })
        };
        match action {
            "dismiss" => {
                #[cfg(desktop)]
                close_panel(handle, id);
                return;
            }
            "snooze" => {
                self.snooze(handle, id);
                return;
            }
            _ => {}
        }
        #[cfg(desktop)]
        close_panel(handle, id);
        let kind = if kind.starts_with("meeting") {
            "meeting".to_owned()
        } else {
            kind
        };
        let bare = id.split_once(':').map_or(id, |(_, rest)| rest).to_owned();
        lock(self).actions.push_back(Action {
            kind,
            id: bare,
            action: action.to_owned(),
            data,
        });
        show_main(handle);
        let _ = handle.emit(EVENT, ());
    }

    fn snooze(&self, handle: &AppHandle, id: &str) {
        #[cfg(desktop)]
        close_panel(handle, id);
        let mut inner = lock(self);
        if let Some(mut r) = inner.showing.get(id).cloned() {
            r.at = now_ms() + tauri_plugin_drusite::notify::SNOOZE_MS;
            inner.snoozed.retain(|s| s.id != r.id);
            inner.snoozed.push(r);
        }
        drop(inner);
        handle.drusite().withdraw_note(id);
    }

    fn info(&self, handle: &AppHandle) -> Value {
        let permission = handle.drusite().notify_permission();
        #[cfg(desktop)]
        let background = {
            let inner = lock(self);
            Some(json!({
                "supported": true,
                "running": inner.prefs.background && self.tray,
                "atLogin": login::enabled(handle),
                "tray": self.tray,
            }))
        };
        #[cfg(mobile)]
        let background: Option<Value> = None;
        json!({ "platform": platform(), "notifications": permission, "background": background })
    }

    pub(crate) async fn call(&self, handle: &AppHandle, call: Call) -> Result<Value, ApiError> {
        match call {
            Call::Info => Ok(self.info(handle)),
            Call::RequestPermission => {
                let p = handle.drusite().request_notify_permission().await;
                Ok(json!(p))
            }
            Call::Notify {
                id,
                kind,
                title,
                body,
                data,
            } => {
                lock(self)
                    .notes
                    .insert(id.clone(), (kind.clone(), data.clone()));
                let note = Note {
                    id,
                    kind,
                    title,
                    body,
                    data,
                    at: None,
                };
                handle.drusite().show_note(&note).map_err(internal)?;
                Ok(Value::Null)
            }
            Call::Withdraw { id } => {
                lock(self).notes.remove(&id);
                handle.drusite().withdraw_note(&id);
                Ok(Value::Null)
            }
            Call::Schedule { reminders } => {
                self.schedule(handle, reminders)?;
                Ok(Value::Null)
            }
            Call::Actions => {
                #[cfg(mobile)]
                for c in handle.drusite().take_clicks() {
                    let kind = if c.kind.starts_with("meeting") {
                        "meeting".to_owned()
                    } else {
                        c.kind
                    };
                    let id =
                        c.id.split_once(':')
                            .map_or(c.id.as_str(), |(_, rest)| rest)
                            .to_owned();
                    lock(self).actions.push_back(Action {
                        kind,
                        id,
                        action: c.action,
                        data: c.data,
                    });
                }
                let taken: Vec<Action> = lock(self).actions.drain(..).collect();
                Ok(json!(taken))
            }
            Call::Status {
                meetings,
                approvals,
            } => {
                {
                    let mut inner = lock(self);
                    inner.meetings = meetings;
                    inner.approvals = approvals;
                }
                #[cfg(desktop)]
                tray::update(handle, self);
                Ok(Value::Null)
            }
            Call::SetBackground { running, at_login } => {
                #[cfg(desktop)]
                {
                    let prefs = {
                        let mut inner = lock(self);
                        inner.prefs.background = running;
                        inner.prefs.clone()
                    };
                    self.save(&prefs);
                    login::set(handle, at_login).map_err(internal)?;
                }
                #[cfg(mobile)]
                let _ = (running, at_login);
                Ok(self.info(handle))
            }
            Call::PanelAction { id, action } => {
                self.clicked(handle, &id, &action);
                Ok(Value::Null)
            }
            Call::Painted => {
                #[cfg(desktop)]
                self.show_main(handle);
                Ok(Value::Null)
            }
            Call::ClipboardPicture => Ok(clipboard_picture().map_or(
                Value::Null,
                |(mime, data)| json!({ "mime": mime, "data": data }),
            )),
        }
    }

    fn schedule(&self, handle: &AppHandle, reminders: Vec<Reminder>) -> Result<(), ApiError> {
        #[cfg(mobile)]
        {
            // The system shows a reminder already due at once: one it was given before (when it
            // was still to come, or due) has been shown, and isn't given again.
            let now = now_ms();
            let file = self.file.with_file_name("reminders-given.json");
            let mut given: HashMap<String, i64> = std::fs::read(&file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            given.retain(|_, start| *start > now - 86_400_000);
            let notes: Vec<Note> = reminders
                .iter()
                .filter(|r| r.at > now || !given.contains_key(&format!("{}@{}", r.id, r.start)))
                .map(note_for)
                .collect();
            for r in &reminders {
                given.insert(format!("{}@{}", r.id, r.start), r.start);
            }
            if let Ok(bytes) = serde_json::to_vec(&given) {
                let _ = std::fs::write(&file, bytes);
            }
            for r in &reminders {
                lock(self)
                    .notes
                    .insert(note_id(r), (note_kind(r).to_owned(), r.data.clone()));
            }
            handle.drusite().schedule_notes(&notes).map_err(internal)?;
        }
        #[cfg(desktop)]
        let _ = handle;
        lock(self).reminders = reminders;
        Ok(())
    }

    /// Desktops: shows the reminders that came due, and the snoozed ones whose time came.
    #[cfg(desktop)]
    pub(crate) fn tick(&self, handle: &AppHandle) {
        let now = now_ms();
        let due: Vec<Reminder> = {
            let mut inner = lock(self);
            let mut due = Vec::new();
            let fresh: Vec<Reminder> = inner
                .reminders
                .iter()
                .filter(|r| r.at <= now && r.start + 60_000 > now)
                .filter(|r| !inner.fired.contains(&format!("{}@{}", r.id, r.start)))
                .cloned()
                .collect();
            for r in fresh {
                inner.fired.insert(format!("{}@{}", r.id, r.start));
                due.push(r);
            }
            let (now_due, later): (Vec<Reminder>, Vec<Reminder>) = inner
                .snoozed
                .drain(..)
                .filter(|r| r.start + SHOWN_FOR_MS > now)
                .partition(|r| r.at <= now);
            inner.snoozed = later;
            due.extend(now_due);
            due
        };
        // A meeting well under way needs no reminder: take it away, from the panel too, so
        // notifications that stay until answered (Linux's) don't pile up.
        let over: Vec<String> = {
            let mut inner = lock(self);
            let over: Vec<String> = inner
                .showing
                .iter()
                .filter(|(_, r)| r.start + SHOWN_FOR_MS <= now)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &over {
                inner.showing.remove(id);
                inner.notes.remove(id);
            }
            over
        };
        for id in over {
            handle.drusite().withdraw_note(&id);
            close_panel(handle, &id);
        }
        for r in due {
            let id = note_id(&r);
            {
                let mut inner = lock(self);
                inner
                    .notes
                    .insert(id.clone(), (note_kind(&r).to_owned(), r.data.clone()));
                inner.showing.insert(id.clone(), r.clone());
            }
            if let Err(e) = handle.drusite().show_note(&note_for(&r)) {
                eprintln!("drusite: {e}");
            }
            open_panel(handle, &id, &r);
        }
    }
}

/// How long after a meeting starts its reminder stays.
#[cfg(desktop)]
const SHOWN_FOR_MS: i64 = 10 * 60 * 1000;

fn note_id(r: &Reminder) -> String {
    format!("meeting:{}", r.id)
}

fn note_kind(r: &Reminder) -> &'static str {
    if r.link { "meeting" } else { "meeting-nolink" }
}

fn note_for(r: &Reminder) -> Note {
    Note {
        id: note_id(r),
        kind: note_kind(r).to_owned(),
        title: r.title.clone(),
        body: r.body.clone(),
        data: r.data.clone(),
        at: Some(r.at),
    }
}

/// What the app runs on, as the server's requests and the UI name it.
fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "linux"
    }
}

/// Brings the main window back (from the menu bar, a click, or a second launch).
pub(crate) fn show_main(handle: &AppHandle) {
    #[cfg(desktop)]
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    #[cfg(mobile)]
    let _ = handle;
}

// ---- The floating panel (desktops) ----

#[cfg(desktop)]
const PANEL: &str = "reminder";
#[cfg(desktop)]
const PANEL_WIDTH: f64 = 560.0;
#[cfg(desktop)]
const PANEL_HEIGHT: f64 = 76.0;

/// Shows a reminder's panel at the top of the screen, over everything, without taking focus.
#[cfg(desktop)]
fn open_panel(handle: &AppHandle, id: &str, r: &Reminder) {
    let content = json!({
        "id": id,
        "title": r.title,
        "body": r.body,
        "start": r.start,
        "provider": r.provider,
        "link": note_kind(r) == "meeting",
    });
    let hash: String =
        url::form_urlencoded::byte_serialize(content.to_string().as_bytes()).collect();
    *PANEL_SHOWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id.to_owned());
    // Another reminder's panel is up: this one takes its place, in the same window (one being
    // destroyed keeps its label a while, so a new one can't be made at once).
    if let Some(window) = handle.get_webview_window(PANEL) {
        if let Ok(mut url) = window.url() {
            url.set_fragment(Some(&hash));
            let _ = window.navigate(url);
        }
        let _ = window.show();
        return;
    }
    let url = tauri::WebviewUrl::App(format!("panel.html#{hash}").into());
    let builder = tauri::WebviewWindowBuilder::new(handle, PANEL, url)
        .title("Meeting reminder")
        .inner_size(PANEL_WIDTH, PANEL_HEIGHT)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .shadow(true)
        .visible_on_all_workspaces(true);
    let window = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("drusite: can't show the reminder's panel: {e}");
            return;
        }
    };
    // Top centre of the screen the pointer is on (else the main one), under the menu bar.
    let monitor = handle
        .cursor_position()
        .ok()
        .and_then(|p| handle.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| handle.primary_monitor().ok().flatten());
    if let Some(m) = monitor {
        let area = m.work_area();
        let scale = m.scale_factor();
        let width = PANEL_WIDTH * scale;
        let x = f64::from(area.position.x) + (f64::from(area.size.width) - width) / 2.0;
        let y = f64::from(area.position.y) + 12.0 * scale;
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    }
    #[cfg(target_os = "macos")]
    round_corners(&window);
    // GTK sizes a window that can't be resized to its content's natural size, and a webview
    // has none, so GTK falls back to 200 × 200: the panel grew an invisible strip under the card
    // that took clicks. Holding the content at the panel's size keeps the window there.
    #[cfg(target_os = "linux")]
    if let Ok(content) = window.default_vbox() {
        use gtk::prelude::WidgetExt;
        content.set_size_request(PANEL_WIDTH as i32, PANEL_HEIGHT as i32);
    }
    let _ = window.show();
}

/// The reminder the panel shows: closing one reminder leaves another's panel be.
#[cfg(desktop)]
static PANEL_SHOWS: Mutex<Option<String>> = Mutex::new(None);

#[cfg(desktop)]
fn close_panel(handle: &AppHandle, id: &str) {
    let mut shows = PANEL_SHOWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if shows.as_deref() != Some(id) {
        return;
    }
    *shows = None;
    if let Some(w) = handle.get_webview_window(PANEL) {
        let _ = w.destroy();
    }
}

/// The panel as a rounded card, as Notion's: a clear, non-opaque window whose content is clipped
/// to rounded corners.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn round_corners(window: &tauri::WebviewWindow) {
    use objc2_app_kit::{NSColor, NSWindow};
    let w = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(ptr) = w.ns_window() else { return };
        // SAFETY: Tauri hands the live NSWindow of this window; this runs on the main thread.
        let ns: &NSWindow = unsafe { &*ptr.cast::<NSWindow>() };
        ns.setOpaque(false);
        ns.setBackgroundColor(Some(&NSColor::clearColor()));
        if let Some(view) = ns.contentView() {
            view.setWantsLayer(true);
            if let Some(layer) = view.layer() {
                layer.setCornerRadius(16.0);
                layer.setMasksToBounds(true);
            }
        }
        ns.invalidateShadow();
    });
}

// ---- The Mac's menu bar ----

/// The clipboard's picture, if it's one a paste in the webview leaves out (see
/// `Call::ClipboardPicture`): its type, and its bytes in base64.
#[cfg(target_os = "macos")]
fn clipboard_picture() -> Option<(&'static str, String)> {
    use base64::Engine as _;
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::NSString;
    const KINDS: [(&str, &str); 2] = [("public.heic", "image/heic"), ("public.heif", "image/heif")];
    let board = NSPasteboard::generalPasteboard();
    KINDS.iter().find_map(|(uti, mime)| {
        let data = board.dataForType(&NSString::from_str(uti))?;
        Some((
            *mime,
            base64::engine::general_purpose::STANDARD.encode(data.to_vec()),
        ))
    })
}

#[cfg(not(target_os = "macos"))]
fn clipboard_picture() -> Option<(&'static str, String)> {
    None
}

/// Tauri's own menu bar, but its Edit → Undo and Redo do what ⌘Z and ⇧⌘Z do in the page. Its
/// built-in ones send WebKit's `undo:`, which has nothing to undo: the editor (ProseMirror) and
/// the canvas keep histories of their own. These ask the page (ui/src/core/menu-edit.ts). A ⌘Z
/// typed still goes to the page first, as before, and comes here only when nothing there took it.
#[cfg(target_os = "macos")]
pub(crate) mod app_menu {
    use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
    use tauri::{AppHandle, Emitter, Runtime};

    /// The event the menu bar's Undo and Redo reach the page on ("undo" or "redo").
    const EVENT: &str = "drusite://edit";
    const UNDO: &str = "edit:undo";
    const REDO: &str = "edit:redo";

    pub(crate) fn build<R: Runtime>(handle: &AppHandle<R>) -> tauri::Result<Menu<R>> {
        let menu = Menu::default(handle)?;
        for item in menu.items()? {
            let MenuItemKind::Submenu(edit) = item else {
                continue;
            };
            // Tauri's Edit menu starts with its Undo and Redo.
            if edit.text()? != "Edit"
                || !matches!(edit.items()?.first(), Some(MenuItemKind::Predefined(_)))
            {
                continue;
            }
            edit.remove_at(0)?;
            edit.remove_at(0)?;
            edit.insert(
                &MenuItem::with_id(handle, UNDO, "Undo", true, Some("CmdOrCtrl+Z"))?,
                0,
            )?;
            edit.insert(
                &MenuItem::with_id(handle, REDO, "Redo", true, Some("CmdOrCtrl+Shift+Z"))?,
                1,
            )?;
        }
        Ok(menu)
    }

    pub(crate) fn clicked<R: Runtime>(handle: &AppHandle<R>, event: MenuEvent) {
        let action = match event.id().as_ref() {
            UNDO => "undo",
            REDO => "redo",
            _ => return,
        };
        let _ = handle.emit(EVENT, action);
    }
}

// ---- The menu bar or tray (desktops) ----

#[cfg(desktop)]
pub(crate) mod tray {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
    use tauri::tray::TrayIconBuilder;
    use tauri::{AppHandle, Manager};

    use super::{Shell, lock};

    const ID: &str = "drusite";

    /// Makes the icon, with its menu.
    pub(crate) fn start(handle: &AppHandle) {
        // Raw RGBA (icons/tray-*.rgba, from tray@2x.png and 32x32.png), so no image decoder
        // is built in: on macOS a template the menu bar tints, elsewhere the app's icon.
        let icon = if cfg!(target_os = "macos") {
            tauri::image::Image::new(include_bytes!("../icons/tray-44.rgba"), 44, 44)
        } else {
            tauri::image::Image::new(include_bytes!("../icons/tray-32.rgba"), 32, 32)
        };
        let menu = match build(handle, &[], &[]) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("drusite: can't make the menu bar's menu: {e}");
                return;
            }
        };
        let made = TrayIconBuilder::with_id(ID)
            .icon(icon.to_owned())
            .icon_as_template(cfg!(target_os = "macos"))
            .tooltip("Drusite")
            .menu(&menu)
            .show_menu_on_left_click(true)
            .on_menu_event(|handle, event| clicked(handle, event.id().as_ref()))
            .build(handle);
        if let Err(e) = made {
            eprintln!("drusite: can't put Drusite in the menu bar: {e}");
        }
    }

    pub(super) fn update(handle: &AppHandle, shell: &Shell) {
        let (meetings, approvals) = {
            let inner = lock(shell);
            (inner.meetings.clone(), inner.approvals.clone())
        };
        let Some(tray) = handle.tray_by_id(ID) else {
            return;
        };
        let menu = match build(handle, &meetings, &approvals) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("drusite: can't make the menu bar's menu: {e}");
                return;
            }
        };
        let _ = tray.set_menu(Some(menu));
        let _ = tray.set_tooltip(Some(if approvals.is_empty() {
            "Drusite".to_owned()
        } else {
            format!("Drusite: {} asking for your keys", approvals.len())
        }));
    }

    fn build(
        handle: &AppHandle,
        meetings: &[super::MenuMeeting],
        approvals: &[super::MenuApproval],
    ) -> tauri::Result<Menu<tauri::Wry>> {
        let menu = Menu::new(handle)?;
        if !approvals.is_empty() {
            for a in approvals {
                menu.append(&MenuItem::with_id(
                    handle,
                    format!("approval:{}", a.id),
                    format!("{} is asking for your keys…", a.name),
                    true,
                    None::<&str>,
                )?)?;
            }
            menu.append(&PredefinedMenuItem::separator(handle)?)?;
        }
        menu.append(&MenuItem::with_id(
            handle,
            "heading",
            "Upcoming meetings",
            false,
            None::<&str>,
        )?)?;
        if meetings.is_empty() {
            menu.append(&MenuItem::with_id(
                handle,
                "none",
                "Nothing coming up",
                false,
                None::<&str>,
            )?)?;
        }
        for (i, m) in meetings.iter().enumerate() {
            let link = m.link;
            let sub = Submenu::with_id(
                handle,
                format!("m{i}"),
                format!("{}  {}", m.when, m.title),
                true,
            )?;
            if link {
                sub.append(&MenuItem::with_id(
                    handle,
                    format!("meeting:join-transcribe:{i}"),
                    "Join and transcribe",
                    true,
                    None::<&str>,
                )?)?;
                sub.append(&MenuItem::with_id(
                    handle,
                    format!("meeting:join:{i}"),
                    "Join only",
                    true,
                    None::<&str>,
                )?)?;
            }
            sub.append(&MenuItem::with_id(
                handle,
                format!("meeting:transcribe:{i}"),
                if link {
                    "Transcribe only"
                } else {
                    "Transcribe"
                },
                true,
                None::<&str>,
            )?)?;
            sub.append(&MenuItem::with_id(
                handle,
                format!("meeting:open:{i}"),
                "Open meeting notes",
                true,
                None::<&str>,
            )?)?;
            menu.append(&sub)?;
        }
        menu.append(&PredefinedMenuItem::separator(handle)?)?;
        menu.append(&MenuItem::with_id(
            handle,
            "open",
            "Open Drusite",
            true,
            None::<&str>,
        )?)?;
        menu.append(&MenuItem::with_id(
            handle,
            "settings",
            "Notification settings…",
            true,
            None::<&str>,
        )?)?;
        menu.append(&PredefinedMenuItem::separator(handle)?)?;
        menu.append(&MenuItem::with_id(
            handle,
            "quit",
            "Quit Drusite",
            true,
            None::<&str>,
        )?)?;
        Ok(menu)
    }

    fn clicked(handle: &AppHandle, id: &str) {
        let shell = handle.state::<crate::AppState>();
        let shell = &shell.shell;
        match id {
            "quit" => handle.exit(0),
            "open" => super::show_main(handle),
            "settings" => {
                lock(shell).actions.push_back(super::Action {
                    kind: "app".to_owned(),
                    id: String::new(),
                    action: "settings".to_owned(),
                    data: String::new(),
                });
                super::show_main(handle);
                let _ = tauri::Emitter::emit(handle, super::EVENT, ());
            }
            _ => {
                if let Some(approval) = id.strip_prefix("approval:") {
                    lock(shell).actions.push_back(super::Action {
                        kind: "approval".to_owned(),
                        id: approval.to_owned(),
                        action: "open".to_owned(),
                        data: String::new(),
                    });
                } else if let Some(rest) = id.strip_prefix("meeting:")
                    && let Some((action, i)) = rest.rsplit_once(':')
                    && let Ok(i) = i.parse::<usize>()
                {
                    let Some(m) = lock(shell).meetings.get(i).cloned() else {
                        return;
                    };
                    lock(shell).actions.push_back(super::Action {
                        kind: "meeting".to_owned(),
                        id: m.id,
                        action: action.to_owned(),
                        data: m.data,
                    });
                } else {
                    return;
                }
                super::show_main(handle);
                let _ = tauri::Emitter::emit(handle, super::EVENT, ());
            }
        }
    }
}

// ---- Open at login (desktops) ----

#[cfg(desktop)]
mod login {
    use std::path::PathBuf;

    use tauri::AppHandle;

    /// The app to start: on Linux the AppImage itself when it runs from one.
    fn program() -> std::io::Result<PathBuf> {
        #[cfg(target_os = "linux")]
        if let Some(image) = std::env::var_os("APPIMAGE") {
            return Ok(PathBuf::from(image));
        }
        std::env::current_exe()
    }

    #[cfg(target_os = "macos")]
    fn file(handle: &AppHandle) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{}.login.plist", handle.config().identifier)),
        )
    }

    #[cfg(target_os = "linux")]
    fn file(handle: &AppHandle) -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(
            config
                .join("autostart")
                .join(format!("{}.desktop", handle.config().identifier)),
        )
    }

    pub(super) fn enabled(handle: &AppHandle) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            file(handle).is_some_and(|f| f.exists())
        }
        #[cfg(target_os = "windows")]
        {
            reg(&["query", RUN, "/v", &handle.config().identifier]).is_ok_and(|s| s.success())
        }
    }

    #[cfg(target_os = "macos")]
    fn escape_xml(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub(super) fn set(handle: &AppHandle, on: bool) -> std::io::Result<()> {
        if on == enabled(handle) {
            return Ok(());
        }
        let program = program()?;
        #[cfg(target_os = "macos")]
        {
            let Some(file) = file(handle) else {
                return Ok(());
            };
            if !on {
                return std::fs::remove_file(file);
            }
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let id = handle.config().identifier.clone();
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{}.login</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>{}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
                escape_xml(&id),
                escape_xml(&program.to_string_lossy()),
                super::BACKGROUND_ARG,
            );
            std::fs::write(file, plist)
        }
        #[cfg(target_os = "linux")]
        {
            let Some(file) = file(handle) else {
                return Ok(());
            };
            if !on {
                return std::fs::remove_file(file);
            }
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let quoted = format!("\"{}\"", program.to_string_lossy().replace('"', "\\\""));
            std::fs::write(
                file,
                format!(
                    "[Desktop Entry]\nType=Application\nName=Drusite\nExec={quoted} {}\nIcon=drusite\nX-GNOME-Autostart-enabled=true\n",
                    super::BACKGROUND_ARG
                ),
            )
        }
        #[cfg(target_os = "windows")]
        {
            let name = handle.config().identifier.clone();
            let status = if on {
                let value = format!(
                    "\"{}\" {}",
                    program.to_string_lossy(),
                    super::BACKGROUND_ARG
                );
                reg(&["add", RUN, "/v", &name, "/t", "REG_SZ", "/d", &value, "/f"])?
            } else {
                reg(&["delete", RUN, "/v", &name, "/f"])?
            };
            if status.success() {
                Ok(())
            } else {
                Err(std::io::Error::other("the registry refused the change"))
            }
        }
    }

    #[cfg(target_os = "windows")]
    const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    #[cfg(target_os = "windows")]
    fn reg(args: &[&str]) -> std::io::Result<std::process::ExitStatus> {
        use std::os::windows::process::CommandExt as _;
        // No console window flashing up.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("reg")
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
    }
}

// ---- One app at a time (desktops) ----

/// With the app running on in the background, starting it again (from the Start menu, a dock or
/// an app launcher) must bring the running one forward, not open a second on the same notes. The
/// first holds a lock on a file in the data folder and listens on a local port; a second finds
/// the lock taken, asks the first to show its window, and quits.
#[cfg(desktop)]
pub(crate) mod single {
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::path::Path;
    use std::time::Duration;

    /// The lock, held for as long as the app runs (none when the folder can't be written: then
    /// it runs without one).
    pub(crate) struct Held(#[allow(dead_code)] Option<std::fs::File>);

    const HELLO: &[u8] = b"drusite-show";

    /// Takes the lock, or (another is running) asks it to come forward and returns `None`.
    pub(crate) fn claim(folder: &Path, show: impl Fn() + Send + 'static) -> Option<Held> {
        let _ = std::fs::create_dir_all(folder);
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("app.lock"));
        let Ok(lock) = lock else {
            // Can't tell: run.
            return Some(Held(None));
        };
        let port_file = folder.join("app.port");
        if lock.try_lock().is_err() {
            if let Ok(port) = std::fs::read_to_string(&port_file)
                && let Ok(port) = port.trim().parse::<u16>()
                && let Ok(mut s) = TcpStream::connect_timeout(
                    &(Ipv4Addr::LOCALHOST, port).into(),
                    Duration::from_secs(2),
                )
            {
                let _ = s.write_all(HELLO);
            }
            return None;
        }
        if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            && let Ok(addr) = listener.local_addr()
        {
            let _ = std::fs::write(&port_file, addr.port().to_string());
            std::thread::Builder::new()
                .name("drusite-single".to_owned())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let mut stream = stream;
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut got = [0u8; 12];
                        if stream.read_exact(&mut got).is_ok() && got == HELLO {
                            show();
                        }
                    }
                })
                .ok();
        }
        Some(Held(Some(lock)))
    }
}

#[cfg(test)]
mod tests {
    use super::Call;

    /// What `ui/src/core/tauri.ts` sends, as the UI makes it (lib/notify/reminders.svelte.ts).
    #[test]
    fn the_uis_calls_read() {
        let schedule = r#"{"type":"schedule","reminders":[{"id":"cal:1","title":"Weekly sync","body":"10:00 → 10:30 AM · Zoom","at":1796752800000,"start":1796752920000,"provider":"zoom","link":true,"data":"{}"}]}"#;
        assert!(
            matches!(
                serde_json::from_str::<Call>(schedule),
                Ok(Call::Schedule { .. })
            ),
            "{:?}",
            serde_json::from_str::<Call>(schedule)
        );
        let status = r#"{"type":"status","meetings":[{"id":"cal:1","title":"Weekly sync","when":"Today 10:00 AM","link":true,"data":"{}"}],"approvals":[{"id":"a","name":"Pixel"}]}"#;
        assert!(
            matches!(
                serde_json::from_str::<Call>(status),
                Ok(Call::Status { .. })
            ),
            "{:?}",
            serde_json::from_str::<Call>(status)
        );
        let notify = r#"{"type":"notify","id":"approval:a","kind":"approval","title":"t","body":"b","data":""}"#;
        assert!(matches!(
            serde_json::from_str::<Call>(notify),
            Ok(Call::Notify { .. })
        ));
        let background = r#"{"type":"setBackground","running":true,"atLogin":false}"#;
        assert!(matches!(
            serde_json::from_str::<Call>(background),
            Ok(Call::SetBackground { .. })
        ));
    }
}
