// SPDX-License-Identifier: AGPL-3.0-or-later

//! Published pages of an end-to-end encrypted workspace, sent beside the connection: the readable
//! copy of what each link shows, and its files, a minute after an edit here (see
//! `crate::published`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use url::Url;

use crate::auth::{DeviceKey, proof};
use crate::engine::Core;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Sends at most one round at a time.
#[derive(Debug, Default)]
pub(crate) struct Copies {
    busy: Arc<AtomicBool>,
    /// Files already sent for a link, so each goes once.
    sent: Arc<Mutex<HashSet<(String, String)>>>,
}

impl Copies {
    pub(crate) fn start(
        &self,
        core: &Arc<Mutex<Core>>,
        server: &Url,
        access: &str,
        key: &(impl DeviceKey + ?Sized),
    ) {
        let due = match core.lock() {
            Ok(c) => c.published_due(),
            Err(_) => return,
        };
        if due.is_empty() || self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        // Proofs are made here, where the key is: one per request.
        let mut work = Vec::new();
        {
            let Ok(c) = core.lock() else {
                self.busy.store(false, Ordering::SeqCst);
                return;
            };
            let ws = *c.workspace.id().as_uuid();
            for page in due {
                let Ok((copy, files)) = c.published_copy(page) else {
                    continue;
                };
                let Ok(body) = serde_json::to_vec(&copy) else {
                    continue;
                };
                let base = format!("api/v1/workspaces/{ws}/pages/{page}/share");
                let mut requests = Vec::new();
                for blob in files {
                    if self
                        .sent
                        .lock()
                        .is_ok_and(|s| s.contains(&(page.to_string(), blob.clone())))
                    {
                        continue;
                    }
                    let Ok(Some(bytes)) = c.attachment(&blob) else {
                        continue;
                    };
                    let Ok(url) = server.join(&format!("{base}/files/{blob}")) else {
                        continue;
                    };
                    let Ok(dpop) = proof(key, "PUT", &url, Some(access), now()) else {
                        continue;
                    };
                    requests.push((url, dpop, bytes, "application/octet-stream", Some(blob)));
                }
                let Ok(url) = server.join(&format!("{base}/copy")) else {
                    continue;
                };
                let Ok(dpop) = proof(key, "PUT", &url, Some(access), now()) else {
                    continue;
                };
                requests.push((url, dpop, body, "application/json", None));
                work.push((page, requests));
            }
        }
        let authorization = format!("DPoP {access}");
        let core = Arc::clone(core);
        let busy = Arc::clone(&self.busy);
        let sent = Arc::clone(&self.sent);
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(300)))
                .http_status_as_error(false)
                .build()
                .into();
            for (page, requests) in work {
                let mut ok = true;
                for (url, dpop, body, kind, blob) in requests {
                    let answered = agent
                        .put(url.as_str())
                        .header("authorization", &authorization)
                        .header("dpop", &dpop)
                        .header("content-type", kind)
                        .send(body.as_slice());
                    match answered {
                        Ok(r) if r.status().is_success() => {
                            if let (Some(b), Ok(mut s)) = (blob, sent.lock()) {
                                s.insert((page.to_string(), b));
                            }
                        }
                        _ => ok = false,
                    }
                }
                if ok && let Ok(mut c) = core.lock() {
                    c.published_sent(page);
                }
            }
            busy.store(false, Ordering::SeqCst);
        });
    }
}
