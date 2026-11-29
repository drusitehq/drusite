// SPDX-License-Identifier: AGPL-3.0-or-later

//! Enrolling (docs/phase11.md §6.4): the one-time code gets this agent device a sign-in bound to
//! its own key; then it asks to be approved, shows its six digits, and waits for its person to
//! compare them and approve it in the app. It ends holding only what it was given.

use std::path::Path;
use std::time::Duration;

use drusite_core::api::{Command, E2eeStatus, Response};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use serde_json::{Value, json};
use url::Url;

use crate::http;

/// How long it waits for its person to approve it.
const WAIT: Duration = Duration::from_secs(15 * 60);

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// The store that holds this agent device's identity and sign-in.
pub(crate) fn identity(data: &Path, key: &StoreKey) -> Result<Core, String> {
    Core::open(&data.join("identity"), key, Box::new(|_| {})).map_err(|e| e.to_string())
}

fn handle(core: &mut Core, command: Command) -> Result<Response, String> {
    core.handle(command).map_err(|e| e.message)
}

pub async fn enroll(
    data: &Path,
    store_key: &StoreKey,
    server: &Url,
    code: &str,
) -> Result<(), String> {
    if data.join(crate::ENROLLED).exists() {
        return Err(format!(
            "{} is enrolled already: use another --data folder for another agent device",
            data.display()
        ));
    }
    let key = SoftwareKey::generate().map_err(|e| e.to_string())?;
    let host = std::env::var("HOSTNAME").ok();
    let enrolled = http::ok(
        server,
        &key,
        "POST",
        "api/v1/agent-devices/enroll",
        None,
        Some(json!({ "code": code, "host": host })),
    )
    .await?;
    let access = enrolled["access_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let refresh = enrolled["refresh_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let me = crate::Enrolled {
        server: server.clone(),
        agent_device: serde_json::from_value(enrolled["agentDevice"].clone())
            .map_err(|e| e.to_string())?,
        user: serde_json::from_value(enrolled["user"].clone()).map_err(|e| e.to_string())?,
        name: enrolled["name"].as_str().unwrap_or_default().to_owned(),
        workspaces: serde_json::from_value(enrolled["workspaces"].clone())
            .map_err(|e| e.to_string())?,
        write: enrolled["write"].as_bool().unwrap_or(false),
    };
    let mut core = identity(data, store_key)?;
    core.set_agent_secret("agent.dpop", Some(&hex(&key.to_bytes())))
        .map_err(|e| e.message)?;
    core.set_agent_secret("agent.refresh", Some(&refresh))
        .map_err(|e| e.message)?;
    eprintln!(
        "Enrolled as “{}”. Now approve it in Drusite: Settings → Agents shows it waiting.",
        me.name
    );

    // Asking to be approved: the same steps as a new phone, by comparing six digits.
    let Response::E2eeBody { body } = handle(&mut core, Command::E2eeRequestApproval)? else {
        return Err("the core didn't make an approval request".to_owned());
    };
    let body: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let asked = http::ok(
        server,
        &key,
        "POST",
        "api/v1/account/approvals",
        Some(&access),
        Some(body),
    )
    .await?;
    let id = asked["id"].as_str().unwrap_or_default().to_owned();
    let mut access = access;
    let mut refresh = refresh;
    let started = std::time::Instant::now();
    let mut revealed = false;
    loop {
        if started.elapsed() > WAIT {
            return Err("nobody approved it in time: make a new code and enroll again".to_owned());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let path = format!("api/v1/account/approvals/{id}");
        let (status, seen) = http::call(server, &key, "GET", &path, Some(&access), None).await?;
        if status == 401 {
            let (a, r, _) = http::refresh(server, &key, &refresh).await?;
            core.set_agent_secret("agent.refresh", Some(&r))
                .map_err(|e| e.message)?;
            (access, refresh) = (a, r);
            continue;
        }
        if status == 404 {
            return Err("the approval ran out or was turned down".to_owned());
        }
        match seen["state"].as_str() {
            Some("answered") if !revealed => {
                let keys = http::ok(
                    server,
                    &key,
                    "GET",
                    "api/v1/account/keys?since=0",
                    Some(&access),
                    None,
                )
                .await?;
                let account_signing = keys["keys"]["signingPublic"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let Response::E2eeCode {
                    code,
                    body: Some(reveal),
                } = handle(
                    &mut core,
                    Command::E2eeReveal {
                        approval: seen.to_string(),
                        account_signing,
                    },
                )?
                else {
                    return Err("the approving device's certificate didn't check out".to_owned());
                };
                http::ok(
                    server,
                    &key,
                    "POST",
                    &format!("api/v1/account/approvals/{id}/reveal"),
                    Some(&access),
                    Some(serde_json::from_str(&reveal).map_err(|e| e.to_string())?),
                )
                .await?;
                revealed = true;
                eprintln!(
                    "\n    {} {}\n\nThe app should show the same six digits. Approve it there if \
                     they match.",
                    &code[..3.min(code.len())],
                    &code[3.min(code.len())..]
                );
            }
            Some("approved") => break,
            Some("denied") => return Err("it was turned down".to_owned()),
            _ => {}
        }
    }
    let keys = http::ok(
        server,
        &key,
        "GET",
        "api/v1/account/keys?since=0",
        Some(&access),
        None,
    )
    .await?;
    let Response::E2ee { status, .. } = handle(
        &mut core,
        Command::E2eeSync {
            keys: keys.to_string(),
        },
    )?
    else {
        return Err("the core didn't take the keys".to_owned());
    };
    if !matches!(status, E2eeStatus::Ready { .. }) {
        return Err(format!("approved, but its keys aren't ready: {status:?}"));
    }
    std::fs::write(
        data.join(crate::ENROLLED),
        serde_json::to_string_pretty(&me).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    eprintln!("Approved. Start it with `drusite agent run --address <where agents reach it>`.");
    Ok(())
}
