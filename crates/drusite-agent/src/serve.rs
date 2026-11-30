// SPDX-License-Identifier: AGPL-3.0-or-later

//! The MCP endpoint, `<address>/mcp` (Streamable HTTP), an OAuth protected resource of the
//! Drusite server (docs/phase11.md §6.4). An agent signs in exactly as it does for the server's
//! own `/mcp`: the same consent screen and grants in Settings → Agents, with this agent device's
//! address as the token's resource. Each token is checked with the server (introspection, kept a
//! minute), which also narrows what it may do to what this agent device holds.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use drusite_dpop::SoftwareKey;
use drusite_mcp::{Access, Agent, McpServer};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use url::Url;

use crate::http;
use crate::notes::AgentNotes;
use crate::run::{SharedTokens, access};

const METADATA_PATH: &str = "/.well-known/oauth-protected-resource";
/// How long a token's check is kept.
const KEEP: Duration = Duration::from_secs(60);

/// What checking an agent's token needs: the server, and this agent device's own sign-in.
#[derive(Debug, Clone)]
pub(crate) struct Check {
    pub(crate) server: Url,
    pub(crate) key: SoftwareKey,
    pub(crate) tokens: SharedTokens,
}

/// A token as the server described it.
#[derive(Debug, Clone)]
struct Checked {
    agent: Option<Agent>,
    dpop_jkt: Option<String>,
    at: Instant,
}

#[derive(Default)]
struct Cache {
    tokens: HashMap<[u8; 32], Checked>,
    /// DPoP proofs seen lately, so none is used twice.
    proofs: HashSet<String>,
    proofs_since: Option<Instant>,
}

fn unauthorized(address: &Url) -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({
            "error": "invalid_token",
            "error_description": "sign in through the Drusite server this agent device belongs to",
        })),
    )
        .into_response();
    let base = address.as_str().trim_end_matches('/');
    if let Ok(v) = HeaderValue::from_str(&format!(
        r#"Bearer resource_metadata="{base}{METADATA_PATH}/mcp", scope="read write""#
    )) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    response
}

/// Asks the server about `token`.
async fn introspect(check: &Check, token: &str) -> Result<Checked, String> {
    let v = http::ok(
        &check.server,
        &check.key,
        "POST",
        "api/v1/agent-devices/introspect",
        Some(&access(&check.tokens)),
        Some(serde_json::json!({ "token": token })),
    )
    .await?;
    if v["active"] != true {
        return Ok(Checked {
            agent: None,
            dpop_jkt: None,
            at: Instant::now(),
        });
    }
    let access: Access = serde_json::from_value(v["access"].clone()).map_err(|e| e.to_string())?;
    Ok(Checked {
        agent: Some(Agent {
            name: v["name"].as_str().unwrap_or("An agent").to_owned(),
            access,
            user: serde_json::from_value(v["user"].clone()).ok(),
            grant: serde_json::from_value(v["grant"].clone()).map_err(|e| e.to_string())?,
            unlock: None,
        }),
        dpop_jkt: v["dpopJkt"].as_str().map(str::to_owned),
        at: Instant::now(),
    })
}

pub(crate) async fn serve(
    notes: AgentNotes,
    check: Check,
    listen: &str,
    address: &Url,
) -> Result<(), String> {
    let resource = address.join("mcp").map_err(|e| e.to_string())?;
    let host = address.host_str().unwrap_or("localhost").to_owned();
    let notes = Arc::new(notes);
    let service = StreamableHttpService::new(
        move || {
            Ok(McpServer::new(
                Arc::clone(&notes),
                env!("CARGO_PKG_VERSION"),
            ))
        },
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            // Its own name, and the loopback names, against DNS rebinding.
            .with_allowed_hosts([host, "localhost".to_owned(), "127.0.0.1".to_owned()])
            .enforce_origin_validation(),
    );
    let cache = Arc::new(Mutex::new(Cache::default()));
    let server_url = check.server.clone();
    let gate = {
        let address = address.clone();
        let resource = resource.clone();
        move |mut request: Request, next: Next| {
            let (check, cache, address, resource) = (
                check.clone(),
                Arc::clone(&cache),
                address.clone(),
                resource.clone(),
            );
            async move {
                let Some(auth) = request
                    .headers()
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
                else {
                    return unauthorized(&address);
                };
                let (scheme, token) = auth.split_once(' ').unwrap_or((&auth, ""));
                let token = token.trim().to_owned();
                let hash = token_hash(&token);
                let kept = cache
                    .lock()
                    .ok()
                    .and_then(|c| c.tokens.get(&hash).cloned())
                    .filter(|c| c.at.elapsed() < KEEP);
                let checked = match kept {
                    Some(c) => c,
                    None => match introspect(&check, &token).await {
                        Ok(c) => {
                            if let Ok(mut cache) = cache.lock() {
                                cache.tokens.retain(|_, c| c.at.elapsed() < KEEP);
                                cache.tokens.insert(hash, c.clone());
                            }
                            c
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "checking an agent's token");
                            return (
                                StatusCode::SERVICE_UNAVAILABLE,
                                "can't reach the Drusite server",
                            )
                                .into_response();
                        }
                    },
                };
                let Some(agent) = checked.agent else {
                    return unauthorized(&address);
                };
                // A token bound to a key comes with a proof from it.
                match &checked.dpop_jkt {
                    None if scheme.eq_ignore_ascii_case("bearer") => {}
                    Some(bound) if scheme.eq_ignore_ascii_case("dpop") => {
                        let proof = request
                            .headers()
                            .get("dpop")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default();
                        let verified = drusite_dpop::verify(
                            proof,
                            &drusite_dpop::Expected {
                                htm: request.method().as_str(),
                                htu: resource.as_str(),
                                now: http::now(),
                                max_skew: 60,
                                access_token: Some(&token),
                            },
                        );
                        let fresh = verified.as_ref().is_ok_and(|v| {
                            cache.lock().is_ok_and(|mut c| {
                                if c.proofs_since
                                    .is_none_or(|s| s.elapsed() > Duration::from_secs(150))
                                {
                                    c.proofs.clear();
                                    c.proofs_since = Some(Instant::now());
                                }
                                c.proofs.insert(v.jti.clone())
                            })
                        });
                        if !verified.is_ok_and(|v| v.jkt == *bound) || !fresh {
                            return unauthorized(&address);
                        }
                    }
                    _ => return unauthorized(&address),
                }
                request.extensions_mut().insert(agent);
                next.run(request).await
            }
        }
    };
    let metadata = {
        let resource = resource.clone();
        let server = server_url.as_str().trim_end_matches('/').to_owned();
        move || {
            let (resource, server) = (resource.clone(), server.clone());
            async move {
                axum::Json(serde_json::json!({
                    "resource": resource.as_str().trim_end_matches('/'),
                    "authorization_servers": [server],
                    "scopes_supported": ["read", "write"],
                    "bearer_methods_supported": ["header"],
                    "resource_name": "Drusite (agent device)",
                }))
            }
        }
    };
    let app = axum::Router::new()
        .route(METADATA_PATH, get(metadata.clone()))
        .route(&format!("{METADATA_PATH}/mcp"), get(metadata))
        .route_service(
            "/mcp",
            tower::ServiceBuilder::new()
                .layer(axum::middleware::from_fn(gate))
                .service(service),
        );
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| format!("can't listen on {listen}: {e}"))?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())
}

/// The cache's key for a token: its BLAKE3 hash (the token itself isn't kept).
fn token_hash(token: &str) -> [u8; 32] {
    *blake3::hash(token.as_bytes()).as_bytes()
}
