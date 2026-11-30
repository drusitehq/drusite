// SPDX-License-Identifier: AGPL-3.0-or-later

//! Calls to the Drusite server, each with a DPoP proof from the agent device's key.

use std::time::Duration;

use drusite_dpop::SoftwareKey;
use serde_json::Value;
use url::Url;

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// A JSON call, with `access` as the DPoP-bound access token (none for enrolling). Returns the
/// status and the answer (`null` when there's none).
pub(crate) async fn call(
    server: &Url,
    key: &SoftwareKey,
    method: &'static str,
    path: &str,
    access: Option<&str>,
    body: Option<Value>,
) -> Result<(u16, Value), String> {
    let url = server.join(path).map_err(|e| e.to_string())?;
    let mut htu = url.clone();
    htu.set_query(None);
    let proof =
        drusite_core::auth::proof(key, method, &htu, access, now()).map_err(|e| e.to_string())?;
    let authorization = access.map(|t| format!("DPoP {t}"));
    tokio::task::spawn_blocking(move || {
        let mut request = http::Request::builder()
            .method(method)
            .uri(url.as_str())
            .header("DPoP", &proof);
        if let Some(a) = &authorization {
            request = request.header("Authorization", a);
        }
        let request = match body {
            Some(b) => request
                .header("Content-Type", "application/json")
                .body(b.to_string()),
            None => request.body(String::new()),
        }
        .map_err(|e| e.to_string())?;
        let mut response = agent().run(request).map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        Ok((status, value))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A call that must succeed.
pub(crate) async fn ok(
    server: &Url,
    key: &SoftwareKey,
    method: &'static str,
    path: &str,
    access: Option<&str>,
    body: Option<Value>,
) -> Result<Value, String> {
    let (status, v) = call(server, key, method, path, access, body).await?;
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        let why = v["error_description"]
            .as_str()
            .or_else(|| v["message"].as_str())
            .map_or_else(|| v.to_string(), str::to_owned);
        Err(format!("the server answered {status}: {why}"))
    }
}

/// Swaps the refresh token for a new access token (and a new refresh token, which replaces it).
pub(crate) async fn refresh(
    server: &Url,
    key: &SoftwareKey,
    refresh_token: &str,
) -> Result<(String, String, i64), String> {
    let endpoint = drusite_core::auth::token_endpoint(server).map_err(|e| e.to_string())?;
    let proof = drusite_core::auth::proof(key, "POST", &endpoint, None, now())
        .map_err(|e| e.to_string())?;
    let form = drusite_core::auth::refresh_form(refresh_token);
    let v: Value = tokio::task::spawn_blocking(move || {
        let mut response = agent()
            .post(endpoint.as_str())
            .header("DPoP", &proof)
            .send_form(form.iter().map(|(k, v)| (*k, v.as_str())))
            .map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let v: Value = response.body_mut().read_json().map_err(|e| e.to_string())?;
        if status == 200 {
            Ok(v)
        } else {
            Err(format!(
                "the server refused the sign-in ({}): this agent device may have been removed",
                v["error"].as_str().unwrap_or("?")
            ))
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok((
        v["access_token"].as_str().unwrap_or_default().to_owned(),
        v["refresh_token"].as_str().unwrap_or_default().to_owned(),
        v["expires_in"].as_i64().unwrap_or(300),
    ))
}
