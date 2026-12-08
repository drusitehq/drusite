// SPDX-License-Identifier: AGPL-3.0-or-later

//! Windows: toast notifications, shown under the app's ID. The installer's Start menu shortcut
//! carries that ID (Tauri's NSIS installer sets it to the bundle identifier), which is what lets
//! a desktop app show toasts; the app also says it at start ([`init`]).

#![allow(unsafe_code)]

use std::sync::OnceLock;

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
    ToastNotifier,
};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::core::{HSTRING, IInspectable, Interface};

use super::Handler;
use crate::notify::{Note, Permission, actions};

/// The app's ID, as the installer gives its shortcut.
const APP_ID: &str = "app.drusite";

static HANDLER: OnceLock<Handler> = OnceLock::new();

fn notifier() -> Option<ToastNotifier> {
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID)).ok()
}

pub(super) fn init(handler: Handler) {
    let _ = HANDLER.set(handler);
    // SAFETY: a plain call with a valid wide string.
    let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID)) };
}

pub(super) fn permission() -> Permission {
    match notifier().and_then(|n| n.Setting().ok()) {
        Some(NotificationSetting::Enabled) => Permission::Granted,
        Some(_) => Permission::Denied,
        None => Permission::Unsupported,
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A toast's tag is at most 64 characters: ours, hashed when longer.
fn tag(id: &str) -> String {
    if id.len() <= 64 {
        return id.to_owned();
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub(super) fn show(note: &Note) -> crate::Result<()> {
    let fail = |e: windows::core::Error| crate::Error::Platform(format!("can't notify: {e}"));
    let Some(notifier) = notifier() else {
        return Ok(());
    };
    let buttons: String = actions(&note.kind)
        .iter()
        .map(|(id, label)| {
            format!(
                r#"<action content="{}" arguments="{}"/>"#,
                escape(label),
                escape(id)
            )
        })
        .collect();
    let xml = format!(
        r#"<toast launch="open" scenario="{}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{}</toast>"#,
        if note.kind.starts_with("meeting") {
            "reminder"
        } else {
            "default"
        },
        escape(&note.title),
        escape(&note.body),
        if buttons.is_empty() {
            String::new()
        } else {
            format!("<actions>{buttons}</actions>")
        },
    );
    let doc = XmlDocument::new().map_err(fail)?;
    doc.LoadXml(&HSTRING::from(xml)).map_err(fail)?;
    let toast = ToastNotification::CreateToastNotification(&doc).map_err(fail)?;
    toast.SetTag(&HSTRING::from(tag(&note.id))).map_err(fail)?;
    let id = note.id.clone();
    toast
        .Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, args| {
                let action = args
                    .as_ref()
                    .and_then(|a| a.cast::<ToastActivatedEventArgs>().ok())
                    .and_then(|a| a.Arguments().ok())
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "open".to_owned());
                if let Some(handler) = HANDLER.get() {
                    handler(id.clone(), action);
                }
                Ok(())
            },
        ))
        .map_err(fail)?;
    notifier.Show(&toast).map_err(fail)?;
    Ok(())
}

pub(super) fn withdraw(id: &str) {
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.RemoveGroupedTagWithId(
            &HSTRING::from(tag(id)),
            &HSTRING::new(),
            &HSTRING::from(APP_ID),
        );
        let _ = history.Remove(&HSTRING::from(tag(id)));
    }
}
