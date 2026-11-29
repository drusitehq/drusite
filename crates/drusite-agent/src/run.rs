// SPDX-License-Identifier: AGPL-3.0-or-later

//! Running: one store per workspace this agent device was given, each synced with the server like
//! any device's and kept live, and the MCP endpoint in front of them all.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use drusite_core::api::{Command, Response};
use drusite_core::sync::net::{NetError, run_observed};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::WorkspaceId;
use url::Url;

use crate::enroll::{identity, unhex};
use crate::{Enrolled, http};

/// The sign-in, shared by every workspace's sync and by the endpoint's token checks.
#[derive(Debug)]
pub(crate) struct Tokens {
    pub(crate) access: String,
    refresh: String,
    until: i64,
}

pub(crate) type SharedTokens = Arc<Mutex<Tokens>>;

pub(crate) fn access(tokens: &SharedTokens) -> String {
    tokens.lock().map(|t| t.access.clone()).unwrap_or_default()
}

/// Gets a new access token, keeping the new refresh token in the identity store first.
async fn refresh(
    server: &Url,
    key: &SoftwareKey,
    tokens: &SharedTokens,
    identity: &Arc<Mutex<Core>>,
) -> Result<(), String> {
    let old = tokens
        .lock()
        .map(|t| t.refresh.clone())
        .map_err(|_| "tokens".to_owned())?;
    let (access, refresh, expires_in) = http::refresh(server, key, &old).await?;
    identity
        .lock()
        .map_err(|_| "the core crashed".to_owned())?
        .set_agent_secret("agent.refresh", Some(&refresh))
        .map_err(|e| e.message)?;
    if let Ok(mut t) = tokens.lock() {
        *t = Tokens {
            access,
            refresh,
            until: http::now() + expires_in,
        };
    }
    Ok(())
}

/// Takes this agent device's keys from the server (its account's key versions, its certificate)
/// into a store.
async fn sync_keys(
    server: &Url,
    key: &SoftwareKey,
    tokens: &SharedTokens,
    core: &Arc<Mutex<Core>>,
) -> Result<(), String> {
    let keys = http::ok(
        server,
        key,
        "GET",
        "api/v1/account/keys?since=0",
        Some(&access(tokens)),
        None,
    )
    .await?;
    let answer = core
        .lock()
        .map_err(|_| "the core crashed".to_owned())?
        .handle(Command::E2eeSync {
            keys: keys.to_string(),
        })
        .map_err(|e| e.message)?;
    match answer {
        Response::E2ee {
            status: drusite_core::api::E2eeStatus::Ready { .. },
            ..
        } => Ok(()),
        Response::E2ee { status, .. } => Err(format!(
            "its keys aren't ready ({status:?}): it may have been removed"
        )),
        _ => Ok(()),
    }
}

/// The restricted trees it can reach in `ws`, as the apps' supervisor keeps them.
async fn sync_trees(
    server: &Url,
    key: &SoftwareKey,
    tokens: &SharedTokens,
    ws: WorkspaceId,
    core: &Arc<Mutex<Core>>,
) -> Result<(), String> {
    let list = http::ok(
        server,
        key,
        "GET",
        &format!("api/v1/workspaces/{ws}/trees"),
        Some(&access(tokens)),
        None,
    )
    .await?;
    let trees: Vec<drusite_core::trees::TreeAccess> =
        serde_json::from_value(list).map_err(|e| e.to_string())?;
    core.lock()
        .map_err(|_| "the core crashed".to_owned())?
        .set_trees(&trees)
        .map_err(|e| e.to_string())
}

/// Keeps one workspace's store in sync, reconnecting when the server ends the connection (it
/// does when keys change, so the device looks again).
fn keep_synced(
    server: Url,
    key: SoftwareKey,
    tokens: SharedTokens,
    identity: Arc<Mutex<Core>>,
    ws: WorkspaceId,
    core: Arc<Mutex<Core>>,
) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = sync_keys(&server, &key, &tokens, &core).await {
                tracing::warn!(%ws, error = %e, "the agent device's keys");
            }
            let _ = sync_trees(&server, &key, &tokens, ws, &core).await;
            let here = core.lock().map(|c| c.workspace_id()).ok();
            let joining = (here != Some(ws)).then_some(ws);
            let t = Arc::clone(&tokens);
            let ended = run_observed(
                Arc::clone(&core),
                &server,
                move || access(&t),
                &key,
                joining,
                http::now(),
                |_| {},
            )
            .await;
            match ended {
                Err(NetError::Unauthorized) => {
                    if let Err(e) = refresh(&server, &key, &tokens, &identity).await {
                        tracing::error!(error = %e, "signing in again");
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                }
                Err(e) => {
                    tracing::info!(%ws, error = %e, "sync connection ended");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                Ok(()) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    });
}

pub async fn run(
    data: &Path,
    store_key: &StoreKey,
    me: Enrolled,
    listen: &str,
    address: &Url,
) -> Result<(), String> {
    let id = identity(data, store_key)?;
    let key_hex = id
        .agent_secret("agent.dpop")
        .map_err(|e| e.message)?
        .ok_or("its sign-in key is missing: enroll it again")?;
    let key = SoftwareKey::from_bytes(&unhex(&key_hex).ok_or("its sign-in key is damaged")?)
        .map_err(|e| e.to_string())?;
    let refresh_token = id
        .agent_secret("agent.refresh")
        .map_err(|e| e.message)?
        .ok_or("its sign-in is missing: enroll it again")?;
    let identity_json = id
        .agent_identity()
        .map_err(|e| e.message)?
        .ok_or("it was never approved: enroll it again")?;
    let identity = Arc::new(Mutex::new(id));
    let tokens: SharedTokens = Arc::new(Mutex::new(Tokens {
        access: String::new(),
        refresh: refresh_token.to_string(),
        until: 0,
    }));
    refresh(&me.server, &key, &tokens, &identity).await?;

    // A store per workspace, each with this agent device's identity.
    let mut stores = BTreeMap::new();
    for ws in &me.workspaces {
        let mut core = Core::open(
            &data.join("workspaces").join(ws.to_string()),
            store_key,
            Box::new(|_| {}),
        )
        .map_err(|e| e.to_string())?;
        if core.agent_identity().map_err(|e| e.message)?.is_none() {
            core.adopt_agent_identity(&identity_json)
                .map_err(|e| e.message)?;
        }
        core.mark_workspace_encrypted(*ws).map_err(|e| e.message)?;
        let core = Arc::new(Mutex::new(core));
        keep_synced(
            me.server.clone(),
            key.clone(),
            Arc::clone(&tokens),
            Arc::clone(&identity),
            *ws,
            Arc::clone(&core),
        );
        stores.insert(*ws, drusite_core::agents::local::LocalNotes::new(core));
    }

    // The access token, fresh before it runs out; where agents reach it, now and then.
    {
        let (server, key, tokens, identity) = (
            me.server.clone(),
            key.clone(),
            Arc::clone(&tokens),
            Arc::clone(&identity),
        );
        let mcp = address.join("mcp").map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let mut reported = 0;
            loop {
                let until = tokens.lock().map(|t| t.until).unwrap_or(0);
                if until - http::now() < 60
                    && let Err(e) = refresh(&server, &key, &tokens, &identity).await
                {
                    tracing::error!(error = %e, "refreshing its sign-in");
                }
                if http::now() - reported > 300 {
                    let body = serde_json::json!({ "address": mcp.as_str() });
                    match http::ok(
                        &server,
                        &key,
                        "PUT",
                        "api/v1/agent-devices/me",
                        Some(&access(&tokens)),
                        Some(body),
                    )
                    .await
                    {
                        Ok(_) => reported = http::now(),
                        Err(e) => tracing::warn!(error = %e, "telling the server where it is"),
                    }
                }
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
        });
    }

    let notes = crate::notes::AgentNotes {
        stores,
        write: me.write,
    };
    tracing::info!(
        name = %me.name,
        workspaces = me.workspaces.len(),
        %listen,
        "agent device running"
    );
    crate::serve::serve(
        notes,
        crate::serve::Check {
            server: me.server.clone(),
            key,
            tokens,
        },
        listen,
        address,
    )
    .await
}
