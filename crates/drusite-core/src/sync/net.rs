// SPDX-License-Identifier: AGPL-3.0-or-later

//! The sync driver for native apps: one WebSocket to the server, running a [`Core`]'s sync
//! session until the connection ends. Reconnecting, and refreshing the access token first, is
//! the caller's loop.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use drusite_model::WorkspaceId;
use drusite_proto::{
    ClientMessage, Ping, SUBPROTOCOL, SUBPROTOCOL_V1, ServerMessage, client_message, server_message,
};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use url::Url;

use super::SyncError;
use crate::auth::{AuthError, DeviceKey, proof};
use crate::engine::Core;

/// How often an idle connection pings, so proxies keep it open.
const PING_EVERY: Duration = Duration::from_secs(30);
/// A connection that has heard nothing from the server for this long is dead (a half-open
/// TCP connection after the network changed, say), even though nothing has failed: drop it, so
/// the caller reconnects.
const SILENT_FOR: Duration = Duration::from_secs(75);
/// How long one send may take. A write to a dead connection can block for as long as the OS
/// keeps retrying (many minutes), and nothing else in the loop runs meanwhile.
const SEND_WITHIN: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("can't connect to the server: {0}")]
    Connect(String),
    #[error("the server isn't a Drusite sync server it understands: {0}")]
    Protocol(String),
    #[error("the access token was refused; refresh it and connect again")]
    Unauthorized,
    #[error("signed out from the server")]
    SignedOut,
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error("the core is unusable after a panic elsewhere")]
    Poisoned,
}

/// Where a server's sync endpoint is, as an `http(s)` URL (what a DPoP proof names) and as the
/// `ws(s)` URL to connect to.
pub fn endpoints(server: &Url) -> Result<(Url, Url), NetError> {
    let http = server
        .join("api/v1/sync")
        .map_err(|e| NetError::Connect(e.to_string()))?;
    let mut ws = http.clone();
    let scheme = if http.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    ws.set_scheme(scheme)
        .map_err(|()| NetError::Connect("bad server URL".to_owned()))?;
    Ok((http, ws))
}

fn lock(core: &Mutex<Core>) -> Result<std::sync::MutexGuard<'_, Core>, NetError> {
    core.lock().map_err(|_| NetError::Poisoned)
}

/// Connects and syncs until the connection ends. `join` takes the account's workspace in place
/// of a blank device's own (see [`Core::sync_start_join`]). `now` is the clock, in seconds since
/// the Unix epoch, for the DPoP proof.
pub async fn run(
    core: Arc<Mutex<Core>>,
    server: &Url,
    access_token: &str,
    key: &(impl DeviceKey + ?Sized),
    join: Option<WorkspaceId>,
    now: i64,
) -> Result<(), NetError> {
    let token = access_token.to_owned();
    run_observed(core, server, move || token.clone(), key, join, now, |_| {}).await
}

/// [`run`], calling `on_open` with the server's version once it has welcomed the connection. `access` gives the
/// access token to use now: the caller may refresh it while the connection stays open, and
/// attachments started later take the new one.
pub async fn run_observed(
    core: Arc<Mutex<Core>>,
    server: &Url,
    access: impl Fn() -> String,
    key: &(impl DeviceKey + ?Sized),
    join: Option<WorkspaceId>,
    now: i64,
    on_open: impl FnOnce(&str),
) -> Result<(), NetError> {
    let access_token = &access();
    let (http, ws_url) = endpoints(server)?;
    let mut request = ws_url
        .as_str()
        .into_client_request()
        .map_err(|e| NetError::Connect(e.to_string()))?;
    let headers = request.headers_mut();
    let header =
        |v: &str| http::HeaderValue::from_str(v).map_err(|e| NetError::Connect(e.to_string()));
    headers.insert("authorization", header(&format!("DPoP {access_token}"))?);
    headers.insert(
        "dpop",
        header(&proof(key, "GET", &http, Some(access_token), now)?)?,
    );
    // Protocol 2 first; an older server picks 1, and encrypted workspaces wait for it to update.
    headers.insert(
        "sec-websocket-protocol",
        header(&format!("{SUBPROTOCOL}, {SUBPROTOCOL_V1}"))?,
    );

    let (mut socket, _) = match tokio_tungstenite::connect_async(request).await {
        Ok(ok) => ok,
        Err(tokio_tungstenite::tungstenite::Error::Http(response))
            if response.status() == http::StatusCode::UNAUTHORIZED =>
        {
            return Err(NetError::Unauthorized);
        }
        Err(e) => return Err(NetError::Connect(e.to_string())),
    };

    // The server speaks first.
    let version = match socket.next().await {
        Some(Ok(Message::Binary(frame))) => {
            let welcome: ServerMessage =
                drusite_proto::decode(&frame).map_err(|e| NetError::Protocol(e.to_string()))?;
            match welcome.body {
                Some(server_message::Body::Welcome(w)) => w.server_version,
                _ => return Err(NetError::Protocol("no welcome".to_owned())),
            }
        }
        other => return Err(NetError::Protocol(format!("no welcome: {other:?}"))),
    };
    on_open(&version);
    if join.is_none() {
        list_trees(&core, server, access_token, key).await;
    }

    let changed = Arc::new(Notify::new());
    let first = {
        let mut core = lock(&core)?;
        let notify = Arc::clone(&changed);
        core.set_change_listener(Some(Box::new(move || notify.notify_one())));
        match join {
            Some(ws) => core.sync_start_join(ws),
            None => core.sync_start(),
        }
        .map_err(SyncError::from)?
    };

    // Reading never waits on writing: outgoing messages go through a queue to a writer task.
    // Otherwise both ends can block writing to each other (a device sending many subscriptions
    // while the server sends catch-ups), and neither ever reads again.
    let (mut sink, mut stream) = socket.split();
    let (outgoing, mut queue) = tokio::sync::mpsc::unbounded_channel::<ClientMessage>();
    let mut writer = tokio::spawn(async move {
        while let Some(message) = queue.recv().await {
            send_one(&mut sink, &message).await?;
        }
        let _ = sink.close().await;
        Ok::<(), NetError>(())
    });
    let queue_all = |messages: Vec<ClientMessage>| {
        for m in messages {
            // The writer only stops after an error, which the loop below picks up.
            let _ = outgoing.send(m);
        }
    };

    // Attachments move over HTTP beside the connection.
    let (files_done, mut files_end) = tokio::sync::mpsc::unbounded_channel();
    let mut files = super::files::Files::default();
    // Published pages of an encrypted workspace, a minute after an edit (docs/phase11.md §6).
    let copies = super::copies::Copies::default();
    let mut joining = join;
    let result = async {
        queue_all(first);
        files.start(&core, server, &access(), key, &files_done);
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        let mut settle = tokio::time::interval(super::SETTLE_EVERY);
        let mut nonce = 0;
        let mut heard = tokio::time::Instant::now();
        loop {
            tokio::select! {
                incoming = stream.next() => {
                    heard = tokio::time::Instant::now();
                    let frame = match incoming {
                        Some(Ok(Message::Binary(frame))) => frame,
                        Some(Ok(Message::Close(frame))) => {
                            return match frame {
                                Some(f) if u16::from(f.code) == 4001 => Err(NetError::SignedOut),
                                _ => Ok(()),
                            };
                        }
                        None => return Ok(()),
                        Some(Ok(_)) => continue,
                        Some(Err(e)) => return Err(NetError::Connect(e.to_string())),
                    };
                    let message: ServerMessage = drusite_proto::decode(&frame)
                        .map_err(|e| NetError::Protocol(e.to_string()))?;
                    queue_all(lock(&core)?.sync_receive(message)?);
                    // Joined: the workspace's restricted trees this person has (a page a group
                    // shares with them already) weren't listed for it. This connection is open,
                    // so a later change closes it.
                    if let Some(ws) = joining
                        && lock(&core)?.workspace_id() == ws
                    {
                        joining = None;
                        list_trees(&core, server, &access(), key).await;
                        queue_all(lock(&core)?.sync_subscribe_missing().map_err(SyncError::from)?);
                    }
                    let in_doubt = lock(&core)?.take_access_in_doubt();
                    if in_doubt {
                        list_trees(&core, server, &access(), key).await;
                        queue_all(lock(&core)?.sync_subscribe_missing().map_err(SyncError::from)?);
                    }
                }
                () = changed.notified() => {
                    queue_all(lock(&core)?.sync_outgoing().map_err(SyncError::from)?);
                    files.start(&core, server, &access(), key, &files_done);
                    copies.start(&core, server, &access(), key);
                }
                Some(done) = files_end.recv() => {
                    files.finish(&core, done);
                    files.start(&core, server, &access(), key, &files_done);
                }
                _ = settle.tick() => lock(&core)?.sync_settle().map_err(SyncError::from)?,
                _ = ping.tick() => {
                    if heard.elapsed() > SILENT_FOR {
                        return Err(NetError::Connect("the server stopped answering".to_owned()));
                    }
                    nonce += 1;
                    queue_all(vec![ClientMessage::new(client_message::Body::Ping(Ping { nonce }))]);
                    queue_all(lock(&core)?.sync_retry().map_err(SyncError::from)?);
                    files.retry();
                    files.start(&core, server, &access(), key, &files_done);
                    copies.start(&core, server, &access(), key);
                }
                ended = &mut writer => {
                    return match ended {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(e)) => Err(e),
                        Err(e) => Err(NetError::Connect(e.to_string())),
                    };
                }
            }
        }
    }
    .await;
    writer.abort();

    if let Ok(mut core) = core.lock() {
        core.sync_stop();
        core.set_change_listener(None);
    }
    result
}

async fn send_one<S>(sink: &mut S, message: &ClientMessage) -> Result<(), NetError>
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    tokio::time::timeout(
        SEND_WITHIN,
        sink.send(Message::Binary(drusite_proto::encode(message).into())),
    )
    .await
    .map_err(|_| NetError::Connect("the connection stopped taking data".to_owned()))?
    .map_err(|e| NetError::Connect(e.to_string()))
}

/// Looks again at the restricted trees of the open workspace, now the server is listening for
/// changes to this person's access: one made after the supervisor listed them (whose notice found
/// no connection to close) shows here, and any later one closes this connection. Keeps the
/// supervisor's list when the server can't be asked.
async fn list_trees(
    core: &Arc<Mutex<Core>>,
    server: &Url,
    access: &str,
    key: &(impl DeviceKey + ?Sized),
) {
    // A workspace not on the server yet has no trees there.
    let Some(ws) = lock(core)
        .ok()
        .filter(|c| c.current_on_server())
        .map(|c| c.workspace_id())
    else {
        return;
    };
    let Ok(url) = server.join(&format!("api/v1/workspaces/{ws}/trees")) else {
        return;
    };
    let Ok(dpop) = proof(key, "GET", &url, Some(access), now_secs()) else {
        return;
    };
    let authorization = format!("DPoP {access}");
    let listed = tokio::task::spawn_blocking(move || {
        let mut response = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .new_agent()
            .get(url.as_str())
            .header("authorization", &authorization)
            .header("dpop", &dpop)
            .call()
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response
            .body_mut()
            .read_json::<Vec<crate::trees::TreeAccess>>()
            .ok()
    })
    .await
    .ok()
    .flatten();
    let Some(trees) = listed else { return };
    let doubt = lock(core)
        .ok()
        .and_then(|c| c.trees_in_doubt(&trees).ok())
        .unwrap_or_default();
    let lost = lost_documents(server, ws, access, key, &doubt).await;
    if let Ok(mut core) = lock(core)
        && core.workspace_id() == ws
    {
        let _ = core.set_trees(&trees, lost.as_deref());
    }
}

/// The most documents one question names (the server's limit).
const ASK_AT_ONCE: usize = 5000;

/// Which of `docs` the server doesn't have at all, for anyone: it lost them. `None` if it can't
/// say (it can't be reached, or it's older than the question), and then nothing here is dropped.
pub(crate) async fn lost_documents(
    server: &Url,
    ws: WorkspaceId,
    access: &str,
    key: &(impl DeviceKey + ?Sized),
    docs: &[uuid::Uuid],
) -> Option<Vec<uuid::Uuid>> {
    #[derive(serde::Deserialize)]
    struct Answer {
        unknown: Vec<uuid::Uuid>,
    }
    let url = server
        .join(&format!("api/v1/workspaces/{ws}/unknown-documents"))
        .ok()?;
    let mut lost = Vec::new();
    for some in docs.chunks(ASK_AT_ONCE) {
        let dpop = proof(key, "POST", &url, Some(access), now_secs()).ok()?;
        let authorization = format!("DPoP {access}");
        let url = url.clone();
        let body = serde_json::json!({ "docs": some });
        let answer = tokio::task::spawn_blocking(move || {
            let mut response = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(30)))
                .http_status_as_error(false)
                .build()
                .new_agent()
                .post(url.as_str())
                .header("authorization", &authorization)
                .header("dpop", &dpop)
                .send_json(&body)
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            response.body_mut().read_json::<Answer>().ok()
        })
        .await
        .ok()??;
        lost.extend(answer.unknown);
    }
    Some(lost)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
