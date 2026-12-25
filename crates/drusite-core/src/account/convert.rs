// SPDX-License-Identifier: AGPL-3.0-or-later

//! Converting the open workspace, through the server (docs/phase11.md §8): an owner turns
//! encryption on or off, and every device does its part in the background (the server can't
//! seal), batch by batch, until the server says it's done. Each person's Ask chats move from the
//! server into their own sealed document as it starts.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use super::Supervisor;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    encryption: String,
    converting: Option<String>,
    /// This person's chats the server still keeps, in an encrypted workspace (older servers leave
    /// it out).
    #[serde(default)]
    chats_left: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchDone {
    done: Vec<uuid::Uuid>,
    #[serde(default)]
    rekey: Vec<uuid::Uuid>,
    finished: bool,
}

impl Supervisor {
    fn with_core<T>(
        &self,
        f: impl FnOnce(&mut crate::engine::Core) -> Result<T, crate::api::ApiError>,
    ) -> Result<T, String> {
        let mut core = self
            .inner
            .core
            .lock()
            .map_err(|_| "the core crashed".to_owned())?;
        f(&mut core).map_err(|e| e.message)
    }

    /// Turns end-to-end encryption on for the open workspace (owners).
    pub async fn start_encryption(&self) -> Result<(), String> {
        let body = self.with_core(crate::engine::Core::begin_encryption)?;
        let _: Value = self
            .call("POST", &self.ws_path("encryption")?, Some(body))
            .await
            .map_err(|f| f.message)?;
        self.with_core(|c| c.conversion_started("encrypting"))?;
        self.move_chats().await;
        Ok(())
    }

    /// Turns it off again (owners): the same steps, the other way.
    pub async fn stop_encryption(&self) -> Result<(), String> {
        let _: Value = self
            .call(
                "POST",
                &self.ws_path("encryption")?,
                Some(serde_json::json!({ "to": "standard" })),
            )
            .await
            .map_err(|f| f.message)?;
        self.with_core(|c| c.conversion_started("decrypting"))
    }

    /// This device's part of converting the open workspace, one batch. Returns how many
    /// documents it converted (0 when there's nothing it can do now).
    pub async fn convert(&self) -> Result<usize, String> {
        let encrypted_here = self.with_core(|c| Ok(c.encrypted_here()))?;
        let converting_here = self.with_core(|c| Ok(c.converting_to()))?;
        let status: Status = match self.call("GET", &self.ws_path("encryption")?, None).await {
            Ok(s) => s,
            // An older server, or a workspace not on the server: nothing to convert.
            Err(_) => return Ok(0),
        };
        match status.converting.as_deref() {
            Some(to) => {
                let first = converting_here.as_deref() != Some(to);
                self.with_core(|c| c.conversion_started(to))?;
                if first && to == "encrypting" {
                    self.move_chats().await;
                }
            }
            None => {
                if converting_here.is_some() || (encrypted_here && status.encryption == "standard")
                {
                    let encrypted = status.encryption == "encrypted";
                    self.with_core(|c| c.conversion_finished(encrypted))?;
                }
                // This device was away while it was encrypted, or a chat couldn't be moved then.
                if status.encryption == "encrypted" && status.chats_left > 0 {
                    self.move_chats().await;
                }
                return Ok(0);
            }
        }
        let Some(batch) = self.with_core(|c| c.conversion_batch(20))? else {
            return Ok(0);
        };
        let done: BatchDone = self
            .call("POST", &self.ws_path("encryption/documents")?, Some(batch))
            .await
            .map_err(|f| f.message)?;
        let encrypting = status.converting.as_deref() == Some("encrypting");
        self.with_core(|c| c.conversion_done(&done.done, &done.rekey))?;
        if done.finished {
            self.with_core(|c| c.conversion_finished(encrypting))?;
        }
        Ok(done.done.len())
    }

    /// This person's chats on the server go into their own sealed document (§6.3), and then off
    /// the server, which can't keep them for an encrypted workspace.
    async fn move_chats(&self) {
        let Ok(ids) = self.server_conversations().await else {
            return;
        };
        for id in ids {
            let Ok(c) = self.server_conversation(&id).await else {
                continue;
            };
            let question = c
                .messages
                .iter()
                .find(|m| m.role == crate::api::AskRole::User)
                .map_or_else(|| c.title.clone(), |m| m.text.clone());
            let kept = self.with_core(|core| {
                // Some of it may be here already: moved before, but not taken off the server.
                let here: HashSet<String> = core
                    .local_conversation(&c.id)
                    .map(|l| l.messages.into_iter().map(|m| m.id).collect())
                    .unwrap_or_default();
                let missing: Vec<_> = c
                    .messages
                    .iter()
                    .filter(|m| !here.contains(&m.id))
                    .cloned()
                    .collect();
                if !here.is_empty() && missing.is_empty() {
                    return Ok(());
                }
                core.local_chat_add(&c.id, &question, &missing)?;
                core.local_chat_rename(&c.id, &c.title)
            });
            if kept.is_ok() {
                let _ = self.forget_server_conversation(&id).await;
            }
        }
    }
}
