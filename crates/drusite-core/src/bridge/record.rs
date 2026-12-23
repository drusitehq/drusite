// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the bridge last wrote, kept in the folder beside the files.
//!
//! The store has the same facts while the bridge is on. This copy is for later: the bridge turned
//! off and on again, or the folder chosen on another device or after a new install. Without it a
//! file that says something else than its page could be newer or older, and old text would go over
//! new.
//!
//! It's in a hidden folder that tells Git to leave it out: it changes with every round, and a
//! tracked file that does would stop every checkout and pull.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use super::write_atomic;
use crate::store::BridgeFile;

const DIR: &str = ".drusite-record";
const FILE: &str = "pages";

/// One file, as a line of JSON.
#[derive(Serialize, Deserialize)]
struct Line {
    page: String,
    path: String,
    hash: String,
    /// The page's version the file was written from (Base64).
    version: String,
    meta: String,
}

/// The record as text: a line per file, by page.
pub(super) fn text(files: &[BridgeFile]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .filter_map(|f| {
            serde_json::to_string(&Line {
                page: f.page.clone(),
                path: f.path.clone(),
                hash: f.hash.clone(),
                version: STANDARD.encode(&f.version),
                meta: f.meta.clone(),
            })
            .ok()
        })
        .collect();
    lines.sort();
    lines.push(String::new());
    lines.join("\n")
}

pub(super) fn is_there(root: &Path) -> bool {
    root.join(DIR).join(FILE).is_file()
}

pub(super) fn write(root: &Path, text: &str) -> std::io::Result<()> {
    let dir = root.join(DIR);
    let ignore = dir.join(".gitignore");
    if !ignore.is_file() {
        write_atomic(&ignore, b"*\n")?;
    }
    write_atomic(&dir.join(FILE), text.as_bytes())?;
    Ok(())
}

/// The files recorded in `root`; none where there's no record. A line that can't be read is left
/// out: its file is then one nothing is known about.
pub(super) fn read(root: &Path) -> Vec<BridgeFile> {
    let Ok(text) = std::fs::read_to_string(root.join(DIR).join(FILE)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| {
            let line: Line = serde_json::from_str(l).ok()?;
            Some(BridgeFile {
                version: STANDARD.decode(&line.version).ok()?,
                page: line.page,
                path: line.path,
                hash: line.hash,
                meta: line.meta,
                // Not known, so the file is read and compared by its hash.
                mtime: 0,
                size: -1,
            })
        })
        .collect()
}
