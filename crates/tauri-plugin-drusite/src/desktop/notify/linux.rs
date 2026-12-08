// SPDX-License-Identifier: AGPL-3.0-or-later

//! Linux: the desktop's notification server (`org.freedesktop.Notifications`, the Desktop
//! Notifications Specification), over the session bus with zbus. Buttons where the server shows
//! them (GNOME, KDE, and most others); a click is its `default` action.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

use super::Handler;
use crate::notify::{Note, Permission, actions};

static HANDLER: OnceLock<Handler> = OnceLock::new();

/// The server's ID for each of ours, both ways.
#[derive(Default)]
struct Ids {
    server: HashMap<String, u32>,
    ours: HashMap<u32, String>,
}

static IDS: OnceLock<Mutex<Ids>> = OnceLock::new();
static BUS: OnceLock<Option<Connection>> = OnceLock::new();

fn ids() -> &'static Mutex<Ids> {
    IDS.get_or_init(Mutex::default)
}

fn bus() -> Option<&'static Connection> {
    BUS.get_or_init(|| Connection::session().ok()).as_ref()
}

fn proxy(conn: &Connection) -> Option<Proxy<'_>> {
    Proxy::new(
        conn,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .ok()
}

pub(super) fn init(handler: Handler) {
    let _ = HANDLER.set(handler);
    let Some(conn) = bus() else { return };
    // Clicks and closes arrive as signals: listened to on a thread of their own.
    let listen = |signal: &'static str| {
        let conn = conn.clone();
        std::thread::Builder::new()
            .name(format!("drusite-notify-{signal}"))
            .spawn(move || {
                let Some(p) = proxy(&conn) else { return };
                let Ok(stream) = p.receive_signal(signal) else {
                    return;
                };
                for message in stream {
                    let (server, action) = if signal == "ActionInvoked" {
                        let Ok((id, key)) = message.body().deserialize::<(u32, String)>() else {
                            continue;
                        };
                        (
                            id,
                            if key == "default" {
                                "open".to_owned()
                            } else {
                                key
                            },
                        )
                    } else {
                        let Ok((id, reason)) = message.body().deserialize::<(u32, u32)>() else {
                            continue;
                        };
                        // 2: dismissed by the person. Others (expired, closed by us) say nothing.
                        if reason != 2 {
                            let mut ids = ids()
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            if let Some(ours) = ids.ours.remove(&id) {
                                ids.server.remove(&ours);
                            }
                            continue;
                        }
                        (id, "dismiss".to_owned())
                    };
                    let ours = ids()
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .ours
                        .get(&server)
                        .cloned();
                    if let (Some(id), Some(handler)) = (ours, HANDLER.get()) {
                        handler(id, action);
                    }
                }
            })
            .ok();
    };
    listen("ActionInvoked");
    listen("NotificationClosed");
}

pub(super) fn permission() -> Permission {
    let available = bus().and_then(proxy).is_some_and(|p| {
        p.call::<_, _, (String, String, String, String)>("GetServerInformation", &())
            .is_ok()
    });
    if available {
        Permission::Granted
    } else {
        Permission::Unsupported
    }
}

pub(super) fn show(note: &Note) -> crate::Result<()> {
    let platform = |e: zbus::Error| crate::Error::Platform(format!("can't notify: {e}"));
    let Some(conn) = bus() else { return Ok(()) };
    let Some(p) = proxy(conn) else { return Ok(()) };
    let replaces = ids()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .server
        .get(&note.id)
        .copied()
        .unwrap_or(0);
    let mut keys: Vec<&str> = vec!["default", "Open"];
    for (id, label) in actions(&note.kind) {
        keys.push(id);
        keys.push(label);
    }
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("desktop-entry", Value::from("drusite"));
    // A reminder stays until it's answered; a request too.
    hints.insert(
        "urgency",
        Value::from(if note.kind == "approval" { 1u8 } else { 2u8 }),
    );
    let id: u32 = p
        .call(
            "Notify",
            &(
                "Drusite",
                replaces,
                "drusite",
                note.title.as_str(),
                note.body.as_str(),
                keys,
                hints,
                0i32,
            ),
        )
        .map_err(platform)?;
    let mut ids = ids()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ids.server.insert(note.id.clone(), id);
    ids.ours.insert(id, note.id.clone());
    Ok(())
}

pub(super) fn withdraw(id: &str) {
    let server = ids()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .server
        .remove(id);
    if let (Some(server), Some(p)) = (server, bus().and_then(proxy)) {
        let _ = p.call::<_, _, ()>("CloseNotification", &(server,));
    }
}

pub(super) fn tray_host() -> bool {
    let Some(conn) = bus() else { return false };
    let Ok(dbus) = Proxy::new(
        conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return false;
    };
    dbus.call::<_, _, bool>("NameHasOwner", &("org.kde.StatusNotifierWatcher",))
        .unwrap_or(false)
}
