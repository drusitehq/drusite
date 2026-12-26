// SPDX-License-Identifier: AGPL-3.0-or-later

//! Attachments over HTTP, beside the sync connection: files this device has that the server
//! doesn't go up, and files the UI asked for that aren't here come down.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use url::Url;

use crate::auth::{DeviceKey, proof};
use crate::engine::Core;

/// How many files move at once.
const AT_ONCE: usize = 4;
/// How long one file may take: long, for big files on slow networks.
const TRANSFER_WITHIN: Duration = Duration::from_secs(15 * 60);

/// How a transfer ended.
#[derive(Debug)]
pub(crate) enum Done {
    /// To this workspace.
    Uploaded(String, String),
    /// A file of a workspace that isn't open, refused or failed: not tried again on this
    /// connection.
    NotTaken(String, String, String),
    Downloaded(String, Vec<u8>),
    /// The server doesn't have it (or won't say).
    Missing(String),
    /// Tried again at the next ping.
    Failed(String, String),
}

impl Done {
    fn blob(&self) -> &str {
        match self {
            Self::Uploaded(_, b)
            | Self::NotTaken(_, b, _)
            | Self::Downloaded(b, _)
            | Self::Missing(b)
            | Self::Failed(b, _) => b,
        }
    }
}

/// Transfers under way.
#[derive(Debug, Default)]
pub(crate) struct Files {
    moving: HashSet<String>,
    /// Files of workspaces that aren't open the server didn't take: `(workspace, file)`.
    not_taken: HashSet<(String, String)>,
    /// Files that failed, until [`Files::retry`].
    failed: HashSet<String>,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(TRANSFER_WITHIN))
        .http_status_as_error(false)
        .build()
        .into()
}

impl Files {
    /// Lets files that failed be tried again.
    pub(crate) fn retry(&mut self) {
        self.failed.clear();
    }

    /// Starts what needs moving, up to [`AT_ONCE`] at a time. Each one's end is sent to `done`.
    pub(crate) fn start(
        &mut self,
        core: &Arc<Mutex<Core>>,
        server: &Url,
        access: &str,
        key: &(impl DeviceKey + ?Sized),
        done: &UnboundedSender<Done>,
    ) {
        let (ws, up, down) = {
            let Ok(mut core) = core.lock() else { return };
            // Until the server has the workspace, it has nowhere to put its files.
            let up = if core.current_on_server() {
                core.attachments_to_upload().unwrap_or_default()
            } else {
                Vec::new()
            };
            (
                *core.workspace.id().as_uuid(),
                up,
                core.attachments_wanted(),
            )
        };
        let work = up
            .into_iter()
            .map(|b| (b, true))
            .chain(down.into_iter().map(|b| (b, false)));
        for (blob, upload) in work {
            if self.moving.len() >= AT_ONCE {
                break;
            }
            if self.moving.contains(&blob) || self.failed.contains(&blob) {
                continue;
            }
            // Its address and its bytes together, and only while its own workspace is open: whether
            // they're sealed goes by the open one.
            let (address, bytes) = {
                let Ok(mut core) = core.lock() else { return };
                if *core.workspace.id().as_uuid() != ws {
                    break;
                }
                // In an encrypted workspace the server knows a file by its sealed ID.
                let Ok(address) = core.attachment_address(&blob) else {
                    continue;
                };
                if upload {
                    match core.attachment_for_upload(&blob) {
                        Ok(Some(b)) => (address, Some(b)),
                        _ => continue,
                    }
                } else {
                    (address, None)
                }
            };
            let Ok(url) = server.join(&format!("api/v1/workspaces/{ws}/attachments/{address}"))
            else {
                continue;
            };
            let method = if upload { "PUT" } else { "GET" };
            let Ok(dpop) = proof(key, method, &url, Some(access), now()) else {
                continue;
            };
            self.moving.insert(blob.clone());
            let authorization = format!("DPoP {access}");
            let done = done.clone();
            tokio::task::spawn_blocking(move || {
                let result = transfer(&url, &authorization, &dpop, &ws.to_string(), blob, bytes);
                let _ = done.send(result);
            });
        }
        self.start_elsewhere(core, server, access, key, done);
    }

    /// Files of workspaces that aren't open, once the open one's are on their way.
    fn start_elsewhere(
        &mut self,
        core: &Arc<Mutex<Core>>,
        server: &Url,
        access: &str,
        key: &(impl DeviceKey + ?Sized),
        done: &UnboundedSender<Done>,
    ) {
        if self.moving.len() >= AT_ONCE {
            return;
        }
        let files = core
            .lock()
            .ok()
            .and_then(|c| c.attachments_elsewhere().ok())
            .unwrap_or_default();
        for (ws, blob) in files {
            if self.moving.len() >= AT_ONCE {
                break;
            }
            let place = (ws, blob);
            if self.moving.contains(&place.1) || self.not_taken.contains(&place) {
                continue;
            }
            let (ws, blob) = place.clone();
            let ready = core
                .lock()
                .ok()
                .and_then(|mut c| c.attachment_for_elsewhere(&ws, &blob).ok().flatten());
            let Some((address, bytes)) = ready else {
                self.not_taken.insert(place);
                continue;
            };
            let Ok(url) = server.join(&format!("api/v1/workspaces/{ws}/attachments/{address}"))
            else {
                continue;
            };
            let Ok(dpop) = proof(key, "PUT", &url, Some(access), now()) else {
                continue;
            };
            self.moving.insert(blob.clone());
            let authorization = format!("DPoP {access}");
            let done = done.clone();
            tokio::task::spawn_blocking(move || {
                let result = transfer(&url, &authorization, &dpop, &ws, blob, Some(bytes));
                let _ = done.send(match result {
                    Done::Failed(blob, why) => Done::NotTaken(ws, blob, why),
                    other => other,
                });
            });
        }
    }

    /// Records a transfer's end in the core.
    pub(crate) fn finish(&mut self, core: &Arc<Mutex<Core>>, done: Done) {
        self.moving.remove(done.blob());
        let Ok(mut core) = core.lock() else { return };
        match done {
            Done::Uploaded(ws, blob) => {
                let _ = core.attachment_uploaded_to(&ws, &blob);
            }
            Done::NotTaken(ws, blob, why) => {
                eprintln!("drusite: attachment {blob}: {why}");
                self.not_taken.insert((ws, blob));
            }
            Done::Downloaded(blob, bytes) => {
                if let Err(error) = core.attachment_arrived(&blob, &bytes) {
                    eprintln!("drusite: attachment {blob}: {}", error.message);
                }
            }
            Done::Missing(blob) => core.attachment_unavailable(&blob),
            Done::Failed(blob, why) => {
                eprintln!("drusite: attachment {blob}: {why}");
                self.failed.insert(blob);
            }
        }
    }
}

fn transfer(
    url: &Url,
    authorization: &str,
    dpop: &str,
    ws: &str,
    blob: String,
    upload: Option<Vec<u8>>,
) -> Done {
    let agent = agent();
    let response = match &upload {
        Some(bytes) => agent
            .put(url.as_str())
            .header("authorization", authorization)
            .header("dpop", dpop)
            .header("content-type", "application/octet-stream")
            .send(bytes.as_slice()),
        None => agent
            .get(url.as_str())
            .header("authorization", authorization)
            .header("dpop", dpop)
            .call(),
    };
    let mut response = match response {
        Ok(r) => r,
        Err(e) => return Done::Failed(blob, e.to_string()),
    };
    let status = response.status();
    match (upload.is_some(), status.as_u16()) {
        (true, 200..=299) => Done::Uploaded(ws.to_owned(), blob),
        (false, 200..=299) => match response
            .body_mut()
            .with_config()
            .limit(u64::from(u32::MAX))
            .read_to_vec()
        {
            Ok(bytes) => Done::Downloaded(blob, bytes),
            Err(e) => Done::Failed(blob, e.to_string()),
        },
        (false, 403 | 404) => Done::Missing(blob),
        _ => Done::Failed(blob, format!("the server answered {status}")),
    }
}
