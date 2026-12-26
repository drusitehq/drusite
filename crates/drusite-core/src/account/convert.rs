// SPDX-License-Identifier: AGPL-3.0-or-later

//! Converting the open workspace, through the server (docs/phase11.md §8): an owner turns
//! encryption on or off, and every device does its part in the background (the server can't
//! seal), batch by batch, until the server says it's done. Each person's Ask chats move from the
//! server into their own sealed document as it starts.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use super::Supervisor;
use crate::conversion::Placed;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    encryption: String,
    converting: Option<String>,
    /// This person's chats the server still keeps, in an encrypted workspace (older servers leave
    /// it out).
    #[serde(default)]
    chats_left: i64,
    /// Shows that someone turned encryption off (`drusite_e2ee::proof`).
    #[serde(default)]
    proof: Option<String>,
    /// The server passes such proofs on (from 0.14).
    #[serde(default)]
    passes_proofs: bool,
    /// It says which files are really in a document (from 0.14.1).
    #[serde(default)]
    checks_files: bool,
}

/// Asked for with where converting is up to: this app seals a file only where it's really from
/// (servers from 0.14.1 tell an older one nothing while a workspace is being encrypted, so that it
/// leaves that to the others).
const STATUS: &str = "encryption?checks=files";
/// Documents converted at a time.
const BATCH: usize = 20;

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
        self.start_converting(body).await?;
        self.with_core(|c| c.conversion_started("encrypting"))?;
        self.move_chats().await;
        Ok(())
    }

    /// Turns it off again (owners): the same steps, the other way.
    pub async fn stop_encryption(&self) -> Result<(), String> {
        let status: Status = self
            .call("GET", &self.ws_path(STATUS)?, None)
            .await
            .map_err(|f| f.message)?;
        if !status.passes_proofs {
            return Err(
                "Update your Drusite server first: the people in this workspace couldn't tell \
                 that you turned encryption off, and their devices would stop syncing."
                    .to_owned(),
            );
        }
        let body = self.with_core(crate::engine::Core::begin_decryption)?;
        self.start_converting(body).await?;
        self.with_core(|c| c.conversion_started("decrypting"))
    }

    async fn start_converting(&self, body: Value) -> Result<(), String> {
        let started: Result<Value, _> = self
            .call("POST", &self.ws_path("encryption")?, Some(body))
            .await;
        match started {
            Ok(_) => Ok(()),
            Err(f) => {
                self.with_core(crate::engine::Core::conversion_refused)?;
                Err(f.message)
            }
        }
    }

    /// This device's part of converting the open workspace, one batch. Returns how many
    /// documents it converted (0 when there's nothing it can do now).
    pub async fn convert(&self) -> Result<usize, String> {
        let encrypted_here = self.with_core(|c| Ok(c.encrypted_here()))?;
        let converting_here = self.with_core(|c| Ok(c.converting_to()))?;
        let status: Status = match self.call("GET", &self.ws_path(STATUS)?, None).await {
            Ok(s) => s,
            // An older server, or a workspace not on the server: nothing to convert.
            Err(_) => return Ok(0),
        };
        let encrypted = status.encryption == "encrypted";
        // Encryption is off, or on its way there, only if someone in the workspace shows it: until
        // then nothing here changes, whatever the server says.
        if encrypted_here
            && (!encrypted || status.converting.as_deref() == Some("decrypting"))
            && !self.with_core(|c| c.turned_off(status.proof.as_deref()))?
        {
            return Ok(0);
        }
        match status.converting.as_deref() {
            Some(to) => {
                let first = converting_here.as_deref() != Some(to);
                self.with_core(|c| c.conversion_started(to))?;
                if to == "encrypting" && (first || status.chats_left > 0) {
                    self.move_chats().await;
                }
            }
            None => {
                let turning = self.with_core(|c| Ok(c.turning_on()))?;
                if converting_here.is_some()
                    || (encrypted_here && !encrypted)
                    || (encrypted && turning)
                {
                    self.with_core(|c| c.conversion_finished(encrypted))?;
                }
                // This device was away while it was encrypted, or a chat couldn't be moved then.
                if encrypted && status.chats_left > 0 {
                    self.move_chats().await;
                }
                return Ok(0);
            }
        }
        let placed = if status.checks_files {
            let mut placed = Placed::default();
            for asked in self.with_core(|c| c.conversion_questions(BATCH))? {
                let answer: Value = self
                    .call(
                        "POST",
                        &self.ws_path("encryption/files")?,
                        Some(asked.clone()),
                    )
                    .await
                    .map_err(|f| f.message)?;
                placed.take(&asked, &answer);
            }
            Some(placed)
        } else {
            None
        };
        let Some(batch) = self.with_core(|c| c.conversion_batch(BATCH, placed.as_ref()))? else {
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
    /// the server, which can't keep them for an encrypted workspace. The server lists the newest
    /// few hundred at a time, so again until none is left; what fails is tried at the next look.
    async fn move_chats(&self) {
        let Ok(ws) = self.with_core(|c| Ok(c.workspace_id())) else {
            return;
        };
        loop {
            let Ok(ids) = self.server_conversations().await else {
                return;
            };
            let mut moved = false;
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
                    // Another workspace was opened meanwhile: its chats aren't this one's.
                    if core.workspace_id() != ws {
                        return Ok(false);
                    }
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
                        return Ok(true);
                    }
                    core.local_chat_add(&c.id, &question, &missing)?;
                    core.local_chat_rename(&c.id, &c.title)?;
                    Ok(true)
                });
                match kept {
                    Ok(true) => moved |= self.forget_server_conversation(&id).await.is_ok(),
                    Ok(false) => return,
                    Err(_) => {}
                }
            }
            if !moved {
                return;
            }
        }
    }
}
