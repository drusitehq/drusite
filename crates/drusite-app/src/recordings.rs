// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meeting recordings on this device, made by the native recorders in `tauri-plugin-drusite`
//! and reached from the UI through the `recorder` command (`ui/src/core/tauri.ts`).
//!
//! Each recording is a file in the `recordings` folder of the app's data, with a note beside it
//! (`<id>.json`) saying when it started and what the UI wants back (the meeting's page and the
//! models chosen). The audio is written as it's recorded, so if the app stops before the
//! recording is kept with its page, the file and its note are still there, and the next launch
//! offers it back: "A recording from 14:05 (32 min) wasn't finished".
//!
//! A finished recording goes to the core by its path ([`Command::AttachMeetingRecording`]),
//! never as base64 through the webview; the file and note are deleted once the core has it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use drusite_core::api::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};
use tauri_plugin_drusite::DrusiteExt;
use tauri_plugin_drusite::record;

/// What the UI asks the recorder.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Call {
    /// Whether this platform records natively, and whether it can record the computer's sound.
    Abilities,
    /// Starts recording; `meta` is the UI's, given back with an unfinished recording.
    Start {
        computer_sound: bool,
        meta: String,
    },
    /// Replaces the current recording's `meta`: the page is made once the microphone works.
    Note {
        meta: String,
    },
    Status,
    Pause,
    Resume,
    /// Stops: the file, ready for [`Command::AttachMeetingRecording`].
    Stop,
    Discard,
    /// Recordings left from before, not yet kept with a page.
    Unfinished,
    Delete {
        id: String,
    },
}

/// The note beside each recording.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    /// Milliseconds since 1970.
    started_at: u64,
    meta: String,
}

/// The recordings folder, and the recording being made.
pub(crate) struct Recordings {
    dir: PathBuf,
    current: Mutex<Option<String>>,
}

fn storage(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Storage, e.to_string())
}

fn platform(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Invalid, e.to_string())
}

/// Ids are made here (`meeting-` and digits); anything else is refused, so a path can't be
/// smuggled in.
fn valid_id(id: &str) -> bool {
    id.strip_prefix("meeting-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The recordings folder, only this account's: a recording is plain audio until it's kept with
/// its page. One made by an earlier version is closed to others too.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {
            #[cfg(unix)]
            std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
            Ok(())
        }
        made => made,
    }
}

/// Writes a file only this account can read, from the moment it exists.
fn private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, bytes)
}

impl Recordings {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join("recordings");
        // One an earlier version left open to others, with a recording still in it perhaps.
        if dir.is_dir() {
            let _ = private_dir(&dir);
        }
        Self {
            dir,
            current: Mutex::new(None),
        }
    }

    fn audio(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.{}", record::extension()))
    }

    fn note(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn current(&self) -> Option<String> {
        self.current.lock().ok().and_then(|c| c.clone())
    }

    fn set_current(&self, id: Option<String>) {
        if let Ok(mut c) = self.current.lock() {
            *c = id;
        }
    }

    fn forget(&self, id: &str) {
        let _ = std::fs::remove_file(self.audio(id));
        let _ = std::fs::remove_file(self.note(id));
    }

    /// The id of a recording file in this folder, or an error: the core is only ever handed
    /// files the recorder wrote.
    pub(crate) fn id_of(&self, path: &str) -> Result<String, ApiError> {
        let refused = || {
            ApiError::new(
                ErrorCode::Invalid,
                "Only recordings made by this app can be attached by their path.",
            )
        };
        let path = Path::new(path);
        let dir = self.dir.canonicalize().map_err(|_| refused())?;
        let parent = path
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .ok_or_else(refused)?;
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|id| valid_id(id))
            .ok_or_else(refused)?;
        let extension = path.extension().and_then(|e| e.to_str());
        if parent != dir || extension != Some(record::extension()) {
            return Err(refused());
        }
        Ok(id.to_owned())
    }

    /// Once the core has kept a recording, its file and note go.
    pub(crate) fn kept(&self, id: &str) {
        if self.current().as_deref() != Some(id) {
            self.forget(id);
        }
    }

    pub(crate) async fn call<R: Runtime>(
        &self,
        handle: &AppHandle<R>,
        call: Call,
    ) -> Result<Value, ApiError> {
        let plugin = handle.drusite();
        Ok(match call {
            Call::Abilities => json!({
                "native": true,
                "computerSound": cfg!(desktop),
            }),
            Call::Start {
                computer_sound,
                meta,
            } => {
                private_dir(&self.dir).map_err(storage)?;
                let started_at = now_ms();
                let id = format!("meeting-{started_at}");
                let note = Note { started_at, meta };
                private_file(
                    &self.note(&id),
                    &serde_json::to_vec(&note).map_err(storage)?,
                )
                .map_err(storage)?;
                match plugin
                    .start_recording(&self.audio(&id), computer_sound)
                    .await
                {
                    Ok(started) => {
                        self.set_current(Some(id.clone()));
                        let mut answer = serde_json::to_value(started).map_err(storage)?;
                        answer["id"] = json!(id);
                        answer
                    }
                    Err(e) => {
                        self.forget(&id);
                        return Err(platform(e));
                    }
                }
            }
            Call::Note { meta } => {
                let id = self
                    .current()
                    .ok_or_else(|| platform("Nothing is being recorded."))?;
                let path = self.note(&id);
                let mut note: Note = std::fs::read(&path)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(Note {
                        started_at: now_ms(),
                        meta: String::new(),
                    });
                note.meta = meta;
                private_file(&path, &serde_json::to_vec(&note).map_err(storage)?)
                    .map_err(storage)?;
                Value::Null
            }
            Call::Status => serde_json::to_value(plugin.recording_status().map_err(platform)?)
                .map_err(storage)?,
            Call::Pause => {
                plugin.pause_recording().map_err(platform)?;
                Value::Null
            }
            Call::Resume => {
                plugin.resume_recording().map_err(platform)?;
                Value::Null
            }
            Call::Stop => {
                let finished = plugin.stop_recording().map_err(platform)?;
                let id = self.current().unwrap_or_default();
                self.set_current(None);
                json!({
                    "id": id,
                    "path": finished.path,
                    "seconds": finished.seconds,
                    "mime": record::mime(),
                })
            }
            Call::Discard => {
                plugin.discard_recording().map_err(platform)?;
                if let Some(id) = self.current() {
                    self.forget(&id);
                }
                self.set_current(None);
                Value::Null
            }
            Call::Unfinished => json!(self.unfinished()),
            Call::Delete { id } => {
                if !valid_id(&id) || self.current().as_deref() == Some(id.as_str()) {
                    return Err(platform("that recording can't be deleted"));
                }
                self.forget(&id);
                Value::Null
            }
        })
    }

    /// Recordings left from before, oldest first. Ones with no sound in them are cleared away.
    fn unfinished(&self) -> Vec<Value> {
        let current = self.current();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut found: Vec<(u64, Value)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|id| valid_id(id))
                .map(str::to_owned)
            else {
                continue;
            };
            if path.extension().and_then(|e| e.to_str()) != Some("json")
                || current.as_deref() == Some(id.as_str())
            {
                continue;
            }
            let note: Option<Note> = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            let audio = self.audio(&id);
            let seconds = std::fs::File::open(&audio)
                .ok()
                .and_then(|f| drusite_audio::seconds(f, Some(record::extension())))
                .unwrap_or(0.0);
            let Some(note) = note.filter(|_| seconds >= 1.0) else {
                self.forget(&id);
                continue;
            };
            found.push((
                note.started_at,
                json!({
                    "id": id,
                    "startedAt": note.started_at,
                    "seconds": seconds,
                    "path": audio,
                    "mime": record::mime(),
                    "meta": note.meta,
                }),
            ));
        }
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, v)| v).collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_folder_and_notes_are_only_their_owners() {
        use std::os::unix::fs::PermissionsExt;

        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("app/recordings");
        private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        let note = dir.join("meeting-1.json");
        private_file(&note, b"a longer note").unwrap();
        private_file(&note, b"a note").unwrap();
        assert_eq!(mode(&note), 0o600);
        assert_eq!(std::fs::read(&note).unwrap(), b"a note");
        // One an earlier version made.
        std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o755)).unwrap();
        let _ = Recordings::new(&data.path().join("app"));
        assert_eq!(mode(&dir), 0o700);
        assert!(note.exists());
    }

    #[test]
    fn only_its_own_files_are_attached() {
        let dir = tempfile::tempdir().unwrap();
        let recordings = Recordings::new(dir.path());
        std::fs::create_dir_all(&recordings.dir).unwrap();
        let ours = recordings.audio("meeting-1764338700000");
        std::fs::write(&ours, b"x").unwrap();
        assert_eq!(
            recordings.id_of(&ours.to_string_lossy()).unwrap(),
            "meeting-1764338700000"
        );
        let elsewhere = dir
            .path()
            .join(format!("meeting-1.{}", record::extension()));
        std::fs::write(&elsewhere, b"x").unwrap();
        for path in [
            elsewhere.to_string_lossy().into_owned(),
            recordings
                .dir
                .join("notes.db")
                .to_string_lossy()
                .into_owned(),
            recordings
                .dir
                .join("..")
                .join("recordings")
                .join("meeting-1.json")
                .to_string_lossy()
                .into_owned(),
        ] {
            assert!(recordings.id_of(&path).is_err(), "{path}");
        }
    }

    #[test]
    fn unfinished_recordings_are_listed_and_empty_ones_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let recordings = Recordings::new(dir.path());
        std::fs::create_dir_all(&recordings.dir).unwrap();
        // Five seconds of sound, as a recorder would have left it.
        let mut w = drusite_audio::opus::OpusWriter::new(Vec::new()).unwrap();
        w.push(&vec![1000i16; 16_000 * 5]).unwrap();
        let ogg = w.finish().unwrap();
        let note = |at: u64| {
            serde_json::to_vec(&Note {
                started_at: at,
                meta: "{\"page\":1}".into(),
            })
            .unwrap()
        };
        if record::extension() == "ogg" {
            std::fs::write(recordings.audio("meeting-2"), &ogg).unwrap();
            std::fs::write(recordings.note("meeting-2"), note(2)).unwrap();
        }
        // Nothing recorded before the app stopped.
        std::fs::write(recordings.note("meeting-3"), note(3)).unwrap();

        let found = recordings.unfinished();
        if record::extension() == "ogg" {
            assert_eq!(found.len(), 1);
            assert_eq!(found[0]["id"], "meeting-2");
            assert!((found[0]["seconds"].as_f64().unwrap() - 5.0).abs() < 0.01);
        }
        assert!(!recordings.note("meeting-3").exists());
    }
}
