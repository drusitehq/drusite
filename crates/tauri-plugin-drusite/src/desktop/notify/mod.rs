// SPDX-License-Identifier: AGPL-3.0-or-later

//! The desktops' notifications (see [`crate::notify`]).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use crate::notify::{Note, Permission};

/// Called with a notification's ID and the action ("open", "dismiss", or a button's ID).
pub(crate) type Handler = Box<dyn Fn(String, String) + Send + Sync>;

pub(crate) fn init(handler: Handler) {
    #[cfg(target_os = "macos")]
    macos::init(handler);
    #[cfg(target_os = "linux")]
    linux::init(handler);
    #[cfg(target_os = "windows")]
    windows::init(handler);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    drop(handler);
}

pub(crate) fn permission() -> Permission {
    #[cfg(target_os = "macos")]
    return macos::permission();
    #[cfg(target_os = "linux")]
    return linux::permission();
    #[cfg(target_os = "windows")]
    return windows::permission();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    Permission::Unsupported
}

/// Asks the system, and waits for the person's answer (macOS shows its prompt; the others
/// don't ask).
pub(crate) fn request_permission() -> Permission {
    #[cfg(target_os = "macos")]
    return macos::request_permission();
    #[cfg(not(target_os = "macos"))]
    permission()
}

pub(crate) fn show(note: &Note) -> crate::Result<()> {
    #[cfg(target_os = "macos")]
    return macos::show(note);
    #[cfg(target_os = "linux")]
    return linux::show(note);
    #[cfg(target_os = "windows")]
    return windows::show(note);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = note;
        Ok(())
    }
}

pub(crate) fn withdraw(id: &str) {
    #[cfg(target_os = "macos")]
    macos::withdraw(id);
    #[cfg(target_os = "linux")]
    linux::withdraw(id);
    #[cfg(target_os = "windows")]
    windows::withdraw(id);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let _ = id;
}

/// Whether the session has a tray host (`org.kde.StatusNotifierWatcher`).
#[cfg(target_os = "linux")]
pub(crate) fn tray_host() -> bool {
    linux::tray_host()
}
