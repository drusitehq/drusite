// SPDX-License-Identifier: AGPL-3.0-or-later

//! The encrypted local store: SQLite with SQLCipher, one file per workspace.
//!
//! Each document (the workspace document and every page) is kept as an **update log plus
//! compacted snapshots**:
//!
//! - every edit appends its Loro update to `updates`, in one transaction, so a crash loses at
//!   most the edit being written and never leaves half of one;
//! - once enough updates pile up, the document is written whole to `snapshots` and the updates it
//!   covers are dropped, in one transaction, so a crash during compaction leaves either the old
//!   state or the new one.
//!
//! Loading a document is its newest snapshot plus the updates logged after it.
//!
//! The database runs in WAL mode with `synchronous = FULL`: a committed edit survives the app
//! being killed and the machine losing power.

use std::path::Path;

use drusite_crdt::{Page, VersionVector, Workspace};
use drusite_model::{PageId, WorkspaceId};
use rusqlite::{Connection, OptionalExtension, params};

use crate::key::StoreKey;
use crate::{Error, Result};

/// The store's file name inside a data directory.
pub const STORE_FILE: &str = "workspace.drusite";

/// The layout of the database itself (not of the documents in it).
const STORE_SCHEMA: i32 = 20;

/// A vector as kept: page, block, the hash of its text, its scale and its int8 parts.
pub type VectorRow = (String, String, Vec<u8>, f32, Vec<u8>);

/// A token the person made for an agent on this computer (the token itself isn't kept).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTokenRow {
    pub id: String,
    pub name: String,
    /// `drusite_mcp::Access`, as JSON.
    pub access: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// An AI provider set up on this device.
#[derive(Clone, PartialEq, Eq)]
pub struct AiProviderRow {
    pub id: String,
    /// `drusite_ai::Kind`, as its config name (`openai-compatible`, …).
    pub kind: String,
    pub name: String,
    pub base_url: Option<String>,
    pub api_key: Option<zeroize::Zeroizing<String>>,
    pub created_at: i64,
    /// The models it shows in Ask, as JSON (`[AiModel]`).
    pub models: String,
}

impl std::fmt::Debug for AiProviderRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiProviderRow")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "…"))
            .finish_non_exhaustive()
    }
}

fn ai_provider_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiProviderRow> {
    Ok(AiProviderRow {
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        base_url: r.get(3)?,
        api_key: r.get::<_, Option<String>>(4)?.map(zeroize::Zeroizing::new),
        created_at: r.get(5)?,
        models: r.get(6)?,
    })
}

/// One agent call that changed something, on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentActivityRow {
    pub id: String,
    pub agent: String,
    pub tool: String,
    pub summary: String,
    /// `Vec<drusite_mcp::Effect>`, as JSON.
    pub effects: String,
    /// Unix milliseconds.
    pub at: i64,
    pub undone_at: Option<i64>,
}

/// What [`Store::agent_activity_page`] keeps: one agent's calls, between two times, undone or not.
#[derive(Debug, Default, Clone, Copy)]
pub struct AgentActivityFilter<'a> {
    pub agent: Option<&'a str>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub undone: Option<bool>,
}

fn activity_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AgentActivityRow> {
    Ok(AgentActivityRow {
        id: r.get(0)?,
        agent: r.get(1)?,
        tool: r.get(2)?,
        summary: r.get(3)?,
        effects: r.get(4)?,
        at: r.get(5)?,
        undone_at: r.get(6)?,
    })
}

/// A meeting this device asked the server to work on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingJob {
    pub page: String,
    /// The recording to transcribe, if that was asked.
    pub blob: Option<String>,
    /// Whether a summary was asked for.
    pub summary: bool,
    /// Its answer is in the page already.
    pub written: bool,
}

/// Compact a document after this many logged updates…
pub const COMPACT_AFTER_UPDATES: u64 = 500;
/// …or once its logged updates add up to this many bytes.
pub const COMPACT_AFTER_BYTES: u64 = 1024 * 1024;

/// How many digits of an attachment's ID name its folder in the Markdown folder: enough that
/// nobody finds one by trying.
pub const BLOB_PREFIX: usize = 16;

/// What kind of document a stored document is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Workspace,
    Page,
    /// A restricted tree of the open workspace: stored as a workspace-format document that
    /// belongs to the workspace (a workspace document belongs to itself).
    Tree,
}

impl DocKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Workspace | Self::Tree => "workspace",
            Self::Page => "page",
        }
    }
}

/// What the Markdown bridge last wrote for a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeFile {
    pub page: String,
    /// Relative to the folder, with `/` between parts.
    pub path: String,
    /// The page's version the file was written from (a Loro version vector).
    pub version: Vec<u8>,
    /// BLAKE3 of the file's bytes as written.
    pub hash: String,
    /// BLAKE3 of the file's path and frontmatter, to notice a rename or a property change.
    pub meta: String,
    /// The file's modification time (Unix nanoseconds) and size when written, to skip reading
    /// files nobody touched.
    pub mtime: i64,
    pub size: i64,
}

/// A stored document, ready to load: its newest snapshot and the updates after it.
#[derive(Debug, Clone)]
pub struct StoredDoc {
    pub snapshot: Vec<u8>,
    pub updates: Vec<Vec<u8>>,
    /// The sequence number of the last update logged (or that the snapshot covers).
    pub last_seq: u64,
    /// The bytes of the updates since the snapshot.
    pub pending_bytes: u64,
}

impl StoredDoc {
    pub fn parts(&self) -> Vec<&[u8]> {
        std::iter::once(self.snapshot.as_slice())
            .chain(self.updates.iter().map(Vec::as_slice))
            .collect()
    }

    /// Whether this document has logged enough updates to be worth compacting.
    pub fn wants_compaction(&self) -> bool {
        self.updates.len() as u64 >= COMPACT_AFTER_UPDATES
            || self.pending_bytes >= COMPACT_AFTER_BYTES
    }
}

#[derive(Debug)]
pub struct Store {
    conn: Connection,
    /// The workspace the store is working in: new documents belong to it, and the lists of
    /// pages and the Markdown folder are its. See [`Self::set_current`].
    current: Option<String>,
    /// Files to send again, asked since their last upload began, as `(workspace, file)`: the end of
    /// that upload doesn't count for them.
    ask_again: std::collections::HashSet<(String, String)>,
}

impl Store {
    /// Opens (or creates) the store at `path`, encrypted with `key`. A wrong key is
    /// [`Error::WrongKey`]; nothing is written in that case.
    pub fn open(path: &Path, key: &StoreKey) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(&format!("PRAGMA key = {};", key.pragma_value().as_str()))?;
        // Reading anything checks the key: a wrong one reads as "not a database".
        if let Err(err) = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            return Err(match err {
                rusqlite::Error::SqliteFailure(e, _)
                    if e.code == rusqlite::ErrorCode::NotADatabase =>
                {
                    Error::WrongKey
                }
                other => other.into(),
            });
        }
        conn.execute_batch(
            "PRAGMA cipher_memory_security = ON;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;",
        )?;
        // Browsers' OPFS VFS has no shared memory, so no WAL: a rollback journal, and the one
        // connection holds the lock (several tabs share it through one of them).
        #[cfg(not(target_family = "wasm"))]
        conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        #[cfg(target_family = "wasm")]
        conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; PRAGMA journal_mode = DELETE;")?;
        let mut store = Self {
            conn,
            current: None,
            ask_again: std::collections::HashSet::new(),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > STORE_SCHEMA {
            return Err(Error::NewerStore {
                found: version,
                supported: STORE_SCHEMA,
            });
        }
        if version < 1 {
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE docs (
                     id   TEXT PRIMARY KEY,
                     kind TEXT NOT NULL CHECK (kind IN ('workspace', 'page'))
                 ) STRICT;
                 CREATE TABLE snapshots (
                     doc   TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
                     seq   INTEGER NOT NULL,
                     bytes BLOB NOT NULL,
                     PRIMARY KEY (doc, seq)
                 ) STRICT;
                 CREATE TABLE updates (
                     doc   TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
                     seq   INTEGER NOT NULL,
                     bytes BLOB NOT NULL,
                     PRIMARY KEY (doc, seq)
                 ) STRICT;
                 PRAGMA user_version = 1;",
            )?;
            tx.commit()?;
        }
        if version < 2 {
            // What each document's server has: the last log entry imported from it, and every
            // version it is known to hold (imported from it, or pushed and acknowledged).
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE sync_state (
                     doc        TEXT PRIMARY KEY REFERENCES docs(id) ON DELETE CASCADE,
                     server_seq INTEGER NOT NULL DEFAULT 0,
                     server_vv  BLOB,
                     on_server  INTEGER NOT NULL DEFAULT 0
                 ) STRICT;
                 PRAGMA user_version = 2;",
            )?;
            tx.commit()?;
        }
        if version < 3 {
            // The server this device syncs with, and its refresh token while signed in. The
            // server stays after signing out, so signing in to another one later knows to forget
            // what the old one had.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE account (
                     id            INTEGER PRIMARY KEY CHECK (id = 1),
                     server        TEXT NOT NULL,
                     refresh_token TEXT,
                     email         TEXT
                 ) STRICT;
                 PRAGMA user_version = 3;",
            )?;
            tx.commit()?;
        }
        if version < 4 {
            // Attachments: files on pages, by the BLAKE3 hash of their content, and whether the
            // server has each one yet.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE blobs (
                     id       TEXT PRIMARY KEY,
                     bytes    BLOB NOT NULL,
                     uploaded INTEGER NOT NULL DEFAULT 0
                 ) STRICT;
                 PRAGMA user_version = 4;",
            )?;
            tx.commit()?;
        }
        if version < 5 {
            // The Markdown bridge, on this device only: its folder, and for each page the file
            // it was last written to, from which version, and what the file held then.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE bridge (
                     id     INTEGER PRIMARY KEY CHECK (id = 1),
                     folder TEXT NOT NULL
                 ) STRICT;
                 CREATE TABLE bridge_files (
                     page    TEXT PRIMARY KEY,
                     path    TEXT NOT NULL UNIQUE,
                     version BLOB NOT NULL,
                     hash    TEXT NOT NULL,
                     meta    TEXT NOT NULL,
                     mtime   INTEGER NOT NULL,
                     size    INTEGER NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 5;",
            )?;
            tx.commit()?;
        }
        if version < 6 {
            // Agents on this computer: whether the local MCP endpoint is on and where, the
            // tokens the person made for agents (only their hashes), and what agents did.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE local_agents (
                     id      INTEGER PRIMARY KEY CHECK (id = 1),
                     enabled INTEGER NOT NULL,
                     port    INTEGER NOT NULL
                 ) STRICT;
                 CREATE TABLE agent_tokens (
                     id           TEXT PRIMARY KEY,
                     name         TEXT NOT NULL,
                     token_hash   BLOB NOT NULL UNIQUE,
                     access       TEXT NOT NULL,
                     created_at   INTEGER NOT NULL,
                     last_used_at INTEGER
                 ) STRICT;
                 CREATE TABLE agent_activity (
                     id        TEXT PRIMARY KEY,
                     agent     TEXT NOT NULL,
                     tool      TEXT NOT NULL,
                     summary   TEXT NOT NULL,
                     effects   TEXT NOT NULL,
                     at        INTEGER NOT NULL,
                     undone_at INTEGER
                 ) STRICT;
                 PRAGMA user_version = 6;",
            )?;
            tx.commit()?;
        }
        if version < 7 {
            // AI providers on this device, their keys included (the store is encrypted, and
            // never synced), and which provider and model each feature uses.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE ai_providers (
                     id         TEXT PRIMARY KEY,
                     kind       TEXT NOT NULL,
                     name       TEXT NOT NULL,
                     base_url   TEXT,
                     api_key    TEXT,
                     created_at INTEGER NOT NULL
                 ) STRICT;
                 CREATE TABLE ai_features (
                     feature  TEXT PRIMARY KEY,
                     provider TEXT NOT NULL REFERENCES ai_providers (id) ON DELETE CASCADE,
                     model    TEXT NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 7;",
            )?;
            tx.commit()?;
        }
        if version < 8 {
            // Secrets this device keeps for services it talks to (a Notion integration's token),
            // where the operating system's key store can't hold them itself.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE secrets (
                     name  TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 8;",
            )?;
            tx.commit()?;
        }
        if version < 9 {
            // A provider offers many models, and each shows in Ask or doesn't. The one model
            // typed for "Chat" before becomes that provider's first shown model; nothing else
            // changes (Ask still starts with the server's model).
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "ALTER TABLE ai_providers ADD COLUMN models TEXT NOT NULL DEFAULT '[]';
                 UPDATE ai_providers SET models = (
                     SELECT json_array(json_object(
                         'id', f.model, 'name', NULL, 'embeddings', json('false'),
                         'usedFor', 'chat', 'manual', json('true')))
                     FROM ai_features f
                     WHERE f.feature = 'chat' AND f.provider = ai_providers.id)
                 WHERE id IN (SELECT provider FROM ai_features WHERE feature = 'chat');
                 PRAGMA user_version = 9;",
            )?;
            tx.commit()?;
        }
        if version < 10 {
            // History: who each writer (a Loro peer) of each document is. Peers this device
            // wrote as are kept as `own`; others as the server named them.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS peers (
                     doc    TEXT NOT NULL,
                     peer   TEXT NOT NULL,
                     author TEXT NOT NULL,
                     PRIMARY KEY (doc, peer)
                 ) STRICT;
                 PRAGMA user_version = 10;",
            )?;
            tx.commit()?;
        }
        if version < 11 {
            // Several workspaces: every document belongs to one (the one workspace a store held
            // until now, for what's already here), the store remembers which is open, and the
            // Markdown folder is set per workspace.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "ALTER TABLE docs ADD COLUMN workspace TEXT;
                 UPDATE docs SET workspace = (SELECT id FROM docs WHERE kind = 'workspace' LIMIT 1);
                 CREATE INDEX docs_workspace ON docs (workspace, kind);
                 CREATE TABLE IF NOT EXISTS device (
                     key   TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 ) STRICT;
                 INSERT OR IGNORE INTO device (key, value)
                     SELECT 'workspace', id FROM docs WHERE kind = 'workspace' LIMIT 1;
                 CREATE TABLE bridge_folders (
                     workspace TEXT PRIMARY KEY,
                     folder    TEXT NOT NULL
                 ) STRICT;
                 INSERT INTO bridge_folders (workspace, folder)
                     SELECT (SELECT id FROM docs WHERE kind = 'workspace' LIMIT 1), folder
                     FROM bridge WHERE id = 1
                       AND EXISTS (SELECT 1 FROM docs WHERE kind = 'workspace');
                 CREATE TABLE account_workspaces (
                     id   TEXT PRIMARY KEY,
                     name TEXT NOT NULL,
                     role TEXT NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 11;",
            )?;
            tx.commit()?;
        }
        if version < 12 {
            // The restricted trees of each workspace this person can reach, as the server last
            // listed them: their role, and whether only they have it (Private) or every member
            // does (a workspace page also shared with guests).
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS trees (
                     id        TEXT PRIMARY KEY,
                     workspace TEXT NOT NULL,
                     role      TEXT NOT NULL,
                     private   INTEGER NOT NULL,
                     everyone  INTEGER NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 12;",
            )?;
            tx.commit()?;
        }
        if version < 13 {
            // Page views this device saw, for analytics: kept until the server has them (at
            // most 7 days), and for 30 minutes after, so a page isn't counted twice in that time.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS views (
                     id        INTEGER PRIMARY KEY,
                     workspace TEXT NOT NULL,
                     page      TEXT NOT NULL,
                     at        INTEGER NOT NULL,
                     sent      INTEGER NOT NULL DEFAULT 0
                 ) STRICT;
                 CREATE INDEX IF NOT EXISTS views_page ON views (page, at);
                 PRAGMA user_version = 13;",
            )?;
            tx.commit()?;
        }
        if version < 14 {
            // End-to-end encryption: this device's keys and the account's (see `crate::e2ee`).
            // Forgotten on sign-out.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS e2ee (
                     name  TEXT PRIMARY KEY,
                     value BLOB NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 14;",
            )?;
            tx.commit()?;
        }
        if version < 15 {
            // Search by meaning on the device, in end-to-end encrypted workspaces (see
            // `crate::meaning`): one int8 vector per block and model, with a hash of the text it
            // was made from.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS vectors (
                     workspace TEXT NOT NULL,
                     page      TEXT NOT NULL,
                     block     TEXT NOT NULL,
                     model     TEXT NOT NULL,
                     hash      BLOB NOT NULL,
                     scale     REAL NOT NULL,
                     data      BLOB NOT NULL,
                     PRIMARY KEY (workspace, model, page, block)
                 ) STRICT;
                 PRAGMA user_version = 15;",
            )?;
            tx.commit()?;
        }
        if version < 16 {
            // What agents changed, a page at a time (DRU-23): newest first, then by ID.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS agent_activity_recent ON agent_activity (at DESC, id DESC);
                 PRAGMA user_version = 16;",
            )?;
            tx.commit()?;
        }
        if version < 17 {
            // Coming back from a lost server (DRU-30). Files belong to workspaces: one goes up to
            // each workspace that shows it, open or not. (Before, a file went to whichever was
            // open.) With one workspace, they're all its; with several, the pages say
            // (`Core::place_files`). And documents changed since the server last had all of them,
            // so workspaces that aren't open go up too. And
            // what the Markdown bridge wrote, per workspace: with a folder each, a round of one
            // forgot the other's files, and two files of one name couldn't both be kept.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS blob_places (
                     workspace TEXT NOT NULL,
                     blob      TEXT NOT NULL REFERENCES blobs(id) ON DELETE CASCADE,
                     uploaded  INTEGER NOT NULL DEFAULT 0,
                     PRIMARY KEY (workspace, blob)
                 ) STRICT, WITHOUT ROWID;
                 INSERT OR IGNORE INTO blob_places (workspace, blob, uploaded)
                     SELECT w.id, b.id, b.uploaded FROM blobs b, docs w
                     WHERE w.kind = 'workspace' AND (w.workspace IS NULL OR w.workspace = w.id)
                       AND (SELECT count(*) FROM docs o WHERE o.kind = 'workspace'
                              AND (o.workspace IS NULL OR o.workspace = o.id)) = 1;
                 ALTER TABLE sync_state ADD COLUMN unsent INTEGER NOT NULL DEFAULT 1;
                 CREATE TABLE bridge_files_by_workspace (
                     workspace TEXT NOT NULL,
                     page      TEXT PRIMARY KEY,
                     path      TEXT NOT NULL,
                     version   BLOB NOT NULL,
                     hash      TEXT NOT NULL,
                     meta      TEXT NOT NULL,
                     mtime     INTEGER NOT NULL,
                     size      INTEGER NOT NULL,
                     UNIQUE (workspace, path)
                 ) STRICT;
                 INSERT OR IGNORE INTO bridge_files_by_workspace
                     SELECT coalesce(d.workspace, (SELECT workspace FROM bridge_folders), ''),
                            f.page, f.path, f.version, f.hash, f.meta, f.mtime, f.size
                     FROM bridge_files f LEFT JOIN docs d ON d.id = f.page AND d.kind = 'page';
                 DROP TABLE bridge_files;
                 ALTER TABLE bridge_files_by_workspace RENAME TO bridge_files;
                 PRAGMA user_version = 17;",
            )?;
            tx.commit()?;
        }
        if version < 18 {
            // When the server last got something written here, to tell whether whoever deleted a
            // page elsewhere could have known of it (`Core::keep_written`).
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "ALTER TABLE sync_state ADD COLUMN sent_at INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 18;",
            )?;
            tx.commit()?;
        }
        if version < 19 {
            // Lines two devices answered differently that another device should part first
            // (`Core::sync_settle`).
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE clashes_waiting (doc TEXT PRIMARY KEY, pairs TEXT NOT NULL) STRICT;
                 PRAGMA user_version = 19;",
            )?;
            tx.commit()?;
        }
        if version < 20 {
            // A document is read and deleted only as its own workspace's, so each must have one.
            // With one workspace here, any without are its; with several, `Core::place_docs` asks
            // their trees. And the meetings this device asked the server to work on, so only an
            // answer it asked for is written, into the page it asked about.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "UPDATE docs SET workspace = id
                     WHERE workspace IS NULL AND kind = 'workspace';
                 UPDATE docs SET workspace = (SELECT id FROM docs WHERE kind = 'workspace' AND workspace = id)
                     WHERE workspace IS NULL
                       AND (SELECT count(*) FROM docs WHERE kind = 'workspace' AND workspace = id) = 1;
                 CREATE TABLE IF NOT EXISTS meeting_jobs (
                     workspace TEXT NOT NULL,
                     job       TEXT NOT NULL,
                     page      TEXT NOT NULL,
                     blob      TEXT,
                     summary   INTEGER NOT NULL,
                     written   INTEGER NOT NULL DEFAULT 0,
                     PRIMARY KEY (workspace, job)
                 ) STRICT, WITHOUT ROWID;
                 PRAGMA user_version = 20;",
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The hashes of the texts `page`'s vectors were made from, by block.
    pub fn vector_hashes(
        &self,
        workspace: &str,
        model: &str,
        page: &str,
    ) -> Result<std::collections::HashMap<String, Vec<u8>>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT block, hash FROM vectors WHERE workspace = ?1 AND model = ?2 AND page = ?3",
        )?;
        let rows = stmt.query_map(params![workspace, model, page], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Keeps vectors for `model`.
    pub fn put_vectors(
        &mut self,
        workspace: &str,
        model: &str,
        vectors: &[VectorRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO vectors (workspace, model, page, block, hash, scale, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (workspace, model, page, block) DO UPDATE
                     SET hash = excluded.hash, scale = excluded.scale, data = excluded.data",
            )?;
            for (page, block, hash, scale, data) in vectors {
                stmt.execute(params![
                    workspace,
                    model,
                    page,
                    block,
                    hash,
                    f64::from(*scale),
                    data
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets the vectors of `page`'s blocks not in `keep` (all of them, for an empty `keep`).
    pub fn drop_vectors(
        &mut self,
        workspace: &str,
        page: &str,
        keep: &std::collections::HashSet<String>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let blocks: Vec<String> = {
            let mut stmt = tx.prepare_cached(
                "SELECT DISTINCT block FROM vectors WHERE workspace = ?1 AND page = ?2",
            )?;
            stmt.query_map(params![workspace, page], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        for b in blocks.iter().filter(|b| !keep.contains(*b)) {
            tx.execute(
                "DELETE FROM vectors WHERE workspace = ?1 AND page = ?2 AND block = ?3",
                params![workspace, page, b],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The pages with vectors.
    pub fn vector_pages(&self, workspace: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT page FROM vectors WHERE workspace = ?1")?;
        Ok(stmt
            .query_map(params![workspace], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?)
    }

    /// Every vector of `model`, as `(page, block, scale, data)`, for `each` to compare.
    pub fn each_vector(
        &self,
        workspace: &str,
        model: &str,
        mut each: impl FnMut(&str, &str, f32, &[u8]),
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT page, block, scale, data FROM vectors WHERE workspace = ?1 AND model = ?2",
        )?;
        let mut rows = stmt.query(params![workspace, model])?;
        while let Some(r) = rows.next()? {
            let page: String = r.get(0)?;
            let block: String = r.get(1)?;
            let scale: f64 = r.get(2)?;
            let data = r.get_ref(3)?.as_blob().map_err(rusqlite::Error::from)?;
            #[allow(clippy::cast_possible_truncation)]
            each(&page, &block, scale as f32, data);
        }
        Ok(())
    }

    /// Who each known writer of `doc` is, as JSON (`own` for this device's), by peer.
    pub fn peers(&self, doc: &str) -> Result<std::collections::HashMap<u64, String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT peer, author FROM peers WHERE doc = ?1")?;
        let rows = stmt.query_map(params![doc], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (peer, author) = row?;
            if let Ok(p) = peer.parse() {
                out.insert(p, author);
            }
        }
        Ok(out)
    }

    /// Who one writer of `doc` is, as [`Self::peers`] has it.
    pub fn peer(&self, doc: &str, peer: u64) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT author FROM peers WHERE doc = ?1 AND peer = ?2")?;
        Ok(stmt
            .query_row(params![doc, peer.to_string()], |r| r.get(0))
            .optional()?)
    }

    /// Whether this device has written `doc` as `peer`.
    pub fn is_own_peer(&self, doc: &str, peer: u64) -> bool {
        self.peer(doc, peer)
            .is_ok_and(|author| author.is_some_and(|a| a == "own"))
    }

    /// Records that this device writes `doc` as `peer`, however it does (an import, the Markdown
    /// folder): what it wrote is known from what others did.
    fn own_writer(&mut self, doc: &str, peer: u64) -> Result<()> {
        let known = self
            .conn
            .prepare_cached("SELECT 1 FROM peers WHERE doc = ?1 AND peer = ?2 AND author = 'own'")?
            .exists(params![doc, peer.to_string()])?;
        if !known {
            self.set_peers(doc, &[(peer, "own".to_owned())])?;
        }
        Ok(())
    }

    /// Records who writers of `doc` are. An `own` peer stays own: the server can't rename it.
    pub fn set_peers(&mut self, doc: &str, peers: &[(u64, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO peers (doc, peer, author) VALUES (?1, ?2, ?3)
                 ON CONFLICT (doc, peer) DO UPDATE SET author = excluded.author
                 WHERE peers.author <> 'own'",
            )?;
            for (peer, author) in peers {
                stmt.execute(params![doc, peer.to_string(), author])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Checks the database and its encryption for damage. Returns the problems found.
    pub fn integrity_problems(&self) -> Result<Vec<String>> {
        let mut problems = Vec::new();
        for pragma in ["PRAGMA integrity_check", "PRAGMA cipher_integrity_check"] {
            let mut stmt = self.conn.prepare(pragma)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for row in rows {
                let row = row?;
                if row != "ok" {
                    problems.push(row);
                }
            }
        }
        Ok(problems)
    }

    /// Stores a new document, starting from `snapshot` (its creation).
    pub fn create_doc(&mut self, id: &str, kind: DocKind, snapshot: &[u8]) -> Result<()> {
        // A workspace document belongs to itself; anything else to the workspace open now.
        let workspace = match kind {
            DocKind::Workspace => Some(id.to_owned()),
            DocKind::Page | DocKind::Tree => self.current.clone(),
        };
        if self.is_elsewhere(id)? {
            return Err(Error::Corrupt(format!(
                "document {id} belongs to another workspace on this device"
            )));
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO docs (id, kind, workspace) VALUES (?1, ?2, ?3)",
            params![id, kind.as_str(), workspace],
        )?;
        tx.execute(
            "INSERT INTO snapshots (doc, seq, bytes) VALUES (?1, 0, ?2)",
            params![id, snapshot],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Appends one update to a document's log and returns its sequence number.
    pub fn append(&mut self, id: &str, update: &[u8]) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let last = last_seq(&tx, id)?.ok_or_else(|| Error::UnknownDoc(id.to_owned()))?;
        let seq = last + 1;
        tx.execute(
            "INSERT INTO updates (doc, seq, bytes) VALUES (?1, ?2, ?3)",
            params![id, seq_sql(seq), update],
        )?;
        tx.commit()?;
        Ok(seq)
    }

    /// Replaces everything logged for a document up to `through_seq` with `snapshot`, which
    /// must contain all of it. The previous snapshot is kept too, as a fallback.
    pub fn compact(&mut self, id: &str, snapshot: &[u8], through_seq: u64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let through = seq_sql(through_seq);
        tx.execute(
            "INSERT OR REPLACE INTO snapshots (doc, seq, bytes) VALUES (?1, ?2, ?3)",
            params![id, through, snapshot],
        )?;
        tx.execute(
            "DELETE FROM updates WHERE doc = ?1 AND seq <= ?2",
            params![id, through],
        )?;
        // Keep the newest two snapshots.
        tx.execute(
            "DELETE FROM snapshots WHERE doc = ?1 AND seq < (
                 SELECT min(seq) FROM (SELECT seq FROM snapshots WHERE doc = ?1 ORDER BY seq DESC LIMIT 2)
             )",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether this device has document `id` at all, in any workspace.
    pub fn has_doc(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM docs WHERE id = ?1")?
            .exists([id])?)
    }

    /// Whether this device has document `id` as one of the open workspace's.
    pub fn is_here(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM docs WHERE id = ?1 AND workspace IS ?2")?
            .exists(params![id, self.current])?)
    }

    /// Whether document `id` is here, and isn't the open workspace's. What a workspace's tree
    /// lists is anyone's who can edit it (or the server's), so a page listed there can be
    /// another workspace's.
    pub fn is_elsewhere(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM docs WHERE id = ?1 AND workspace IS NOT ?2")?
            .exists(params![id, self.current])?)
    }

    /// The documents that say no workspace (see [`crate::Core::place_docs`]).
    pub(crate) fn unplaced_docs(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM docs WHERE workspace IS NULL ORDER BY id")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Notes that document `id`, which said no workspace, is `ws`'s.
    pub(crate) fn place_doc(&mut self, id: &str, ws: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE docs SET workspace = ?2 WHERE id = ?1 AND workspace IS NULL",
            params![id, ws],
        )?;
        Ok(())
    }

    /// Makes document `id` say no workspace, as one from long ago might.
    #[cfg(test)]
    pub(crate) fn lose_place(&self, id: &str) {
        let _ = self
            .conn
            .execute("UPDATE docs SET workspace = NULL WHERE id = ?1", [id]);
    }

    /// A document of the open workspace: its newest snapshot and the updates after it. `None` if
    /// it isn't stored, or is another workspace's.
    pub fn load(&self, id: &str) -> Result<Option<StoredDoc>> {
        if self.is_here(id)? {
            self.load_any(id)
        } else {
            Ok(None)
        }
    }

    /// [`Self::load`], of any workspace.
    fn load_any(&self, id: &str) -> Result<Option<StoredDoc>> {
        let snapshot: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT seq, bytes FROM snapshots WHERE doc = ?1 ORDER BY seq DESC LIMIT 1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((snap_seq, snapshot)) = snapshot else {
            return Ok(None);
        };
        let mut stmt = self
            .conn
            .prepare("SELECT seq, bytes FROM updates WHERE doc = ?1 AND seq > ?2 ORDER BY seq")?;
        let mut updates = Vec::new();
        let mut last_seq = seq_from_sql(snap_seq);
        let mut pending_bytes = 0;
        for row in stmt.query_map(params![id, snap_seq], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })? {
            let (seq, bytes) = row?;
            last_seq = seq_from_sql(seq);
            pending_bytes += bytes.len() as u64;
            updates.push(bytes);
        }
        Ok(Some(StoredDoc {
            snapshot,
            updates,
            last_seq,
            pending_bytes,
        }))
    }

    /// The IDs of every stored document of a kind.
    /// The documents of a kind in the open workspace (every workspace's, for
    /// [`DocKind::Workspace`]).
    pub fn docs(&self, kind: DocKind) -> Result<Vec<String>> {
        if kind == DocKind::Workspace {
            // Workspace documents belong to themselves (a tree belongs to its workspace).
            let mut stmt = self.conn.prepare(
                "SELECT id FROM docs WHERE kind = 'workspace'
                   AND (workspace IS NULL OR workspace = id)
                 ORDER BY id",
            )?;
            let ids = stmt
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            return Ok(ids);
        }
        let sql = match kind {
            DocKind::Workspace => unreachable!("answered above"),
            DocKind::Tree => {
                "SELECT id FROM docs WHERE kind = 'workspace' AND workspace = ?1 AND id <> ?1
                 ORDER BY id"
            }
            DocKind::Page => {
                "SELECT id FROM docs WHERE kind = 'page' AND (?1 IS NULL OR workspace = ?1)
                 ORDER BY id"
            }
        };
        let mut stmt = self.conn.prepare(sql)?;
        let ids = stmt
            .query_map(params![self.current], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Opens workspace `id` here: documents made from now on belong to it, and it's the one
    /// this device opens next time.
    pub fn set_current(&mut self, id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO device (key, value) VALUES ('workspace', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![id],
        )?;
        self.current = Some(id.to_owned());
        Ok(())
    }

    /// Works on workspace `id` for a moment, without making it the one this device opens. Answers
    /// the one before, to put back.
    pub(crate) fn swap_current(&mut self, id: Option<String>) -> Option<String> {
        std::mem::replace(&mut self.current, id)
    }

    /// A fact this device keeps about itself, by name (see [`crate::welcome`] for one).
    pub fn device_value(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM device WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Keeps a fact about this device, or forgets it (`None`).
    pub fn set_device_value(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(v) => self.conn.execute(
                "INSERT INTO device (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, v],
            )?,
            None => self
                .conn
                .execute("DELETE FROM device WHERE key = ?1", params![key])?,
        };
        Ok(())
    }

    /// Every workspace this device holds.
    pub fn workspaces(&self) -> Result<Vec<WorkspaceId>> {
        self.docs(DocKind::Workspace)?
            .iter()
            .map(|id| {
                id.parse()
                    .map_err(|_| Error::Corrupt(format!("bad workspace ID {id:?}")))
            })
            .collect()
    }

    /// Deletes everything this device holds of workspace `id`: its documents, their logs and
    /// sync state, and its Markdown folder setting. The workspace stays on the server.
    pub fn remove_workspace(&mut self, id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM bridge_files WHERE workspace = ?1", params![id])?;
        tx.execute(
            "DELETE FROM peers WHERE doc IN (SELECT id FROM docs WHERE workspace = ?1)",
            params![id],
        )?;
        tx.execute("DELETE FROM docs WHERE workspace = ?1", params![id])?;
        tx.execute("DELETE FROM vectors WHERE workspace = ?1", params![id])?;
        tx.execute("DELETE FROM blob_places WHERE workspace = ?1", params![id])?;
        tx.execute("DELETE FROM meeting_jobs WHERE workspace = ?1", params![id])?;
        tx.execute(
            "DELETE FROM bridge_folders WHERE workspace = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remembers a meeting the server was asked to work on, until its answer is written.
    pub fn put_meeting_job(
        &mut self,
        workspace: &str,
        job: &str,
        asked: &MeetingJob,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meeting_jobs (workspace, job, page, blob, summary, written)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                workspace,
                job,
                asked.page,
                asked.blob,
                i64::from(asked.summary),
                i64::from(asked.written)
            ],
        )?;
        Ok(())
    }

    /// What this device asked for as `job` of the open workspace, if it did.
    pub fn meeting_job(&self, job: &str) -> Result<Option<MeetingJob>> {
        Ok(self
            .conn
            .query_row(
                "SELECT page, blob, summary, written FROM meeting_jobs
                 WHERE workspace = ?1 AND job = ?2",
                params![self.current, job],
                |r| {
                    Ok(MeetingJob {
                        page: r.get(0)?,
                        blob: r.get(1)?,
                        summary: r.get::<_, i64>(2)? != 0,
                        written: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?)
    }

    /// Forgets `job` of `workspace`: it's over, and the server knows.
    pub fn delete_meeting_job(&mut self, workspace: &str, job: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM meeting_jobs WHERE workspace = ?1 AND job = ?2",
            params![workspace, job],
        )?;
        Ok(())
    }

    /// The account's workspaces on the server, as last listed: `(id, name, role)`.
    pub fn account_workspaces(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, role FROM account_workspaces ORDER BY name, id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Notes a view of `page` at `at` (Unix ms), unless it was viewed in the 30 minutes before.
    /// Answers whether it was noted.
    pub fn queue_view(&mut self, page: &str, at: i64) -> Result<bool> {
        const WINDOW: i64 = 30 * 60 * 1000;
        let recent: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM views WHERE page = ?1 AND at > ?2)",
            params![page, at - WINDOW],
            |r| r.get(0),
        )?;
        if recent {
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO views (workspace, page, at) VALUES (?1, ?2, ?3)",
            params![self.current, page, at],
        )?;
        Ok(true)
    }

    /// The open workspace's views not sent yet, oldest first, as `(id, page, at)`. Views older
    /// than 7 days are dropped instead, and sent ones once they're past their 30 minutes.
    pub fn pending_views(&mut self, now: i64) -> Result<Vec<(i64, String, i64)>> {
        const WEEK: i64 = 7 * 24 * 60 * 60 * 1000;
        const WINDOW: i64 = 30 * 60 * 1000;
        self.conn.execute(
            "DELETE FROM views WHERE (sent = 0 AND at < ?1) OR (sent = 1 AND at < ?2)",
            params![now - WEEK, now - WINDOW],
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT id, page, at FROM views WHERE sent = 0 AND workspace = ?1 ORDER BY at LIMIT 500",
        )?;
        let rows = stmt
            .query_map(params![self.current], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The server has these views.
    pub fn views_sent(&mut self, ids: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute("UPDATE views SET sent = 1 WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The open workspace's restricted trees as the server last listed them.
    pub fn tree_access(&self) -> Result<Vec<crate::trees::TreeAccess>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, role, private, everyone FROM trees WHERE workspace = ?1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![self.current], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, role, private, everyone)| {
                Some(crate::trees::TreeAccess {
                    id: id.parse().ok()?,
                    role,
                    private: private != 0,
                    everyone: everyone != 0,
                })
            })
            .collect())
    }

    /// Keeps the open workspace's restricted trees as the server listed them.
    pub fn set_tree_access(&mut self, list: &[crate::trees::TreeAccess]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM trees WHERE workspace = ?1",
            params![self.current],
        )?;
        for t in list {
            tx.execute(
                "INSERT INTO trees (id, workspace, role, private, everyone) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (id) DO UPDATE SET role = excluded.role, private = excluded.private,
                     everyone = excluded.everyone",
                params![
                    t.id.to_string(),
                    self.current,
                    t.role,
                    i64::from(t.private),
                    i64::from(t.everyone)
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Keeps the account's workspaces as the server listed them.
    pub fn set_account_workspaces(&mut self, list: &[(String, String, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM account_workspaces", [])?;
        for (id, name, role) in list {
            tx.execute(
                "INSERT INTO account_workspaces (id, name, role) VALUES (?1, ?2, ?3)",
                params![id, name, role],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---- Sync state ----

    /// What a document's server is known to have.
    pub fn sync_state(&self, id: &str) -> Result<SyncState> {
        let row: Option<(i64, Option<Vec<u8>>, i64)> = self
            .conn
            .query_row(
                "SELECT server_seq, server_vv, on_server FROM sync_state WHERE doc = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((seq, vv, on_server)) = row else {
            return Ok(SyncState::default());
        };
        let server_vv = match vv {
            Some(bytes) => VersionVector::decode(&bytes)
                .map_err(|e| Error::Corrupt(format!("sync state of {id}: {e}")))?,
            None => VersionVector::default(),
        };
        Ok(SyncState {
            server_seq: seq_from_sql(seq),
            server_vv,
            on_server: on_server != 0,
        })
    }

    pub fn set_sync_state(&mut self, id: &str, state: &SyncState) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_state (doc, server_seq, server_vv, on_server) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (doc) DO UPDATE SET server_seq = excluded.server_seq,
                 server_vv = excluded.server_vv, on_server = excluded.on_server",
            params![
                id,
                seq_sql(state.server_seq),
                state.server_vv.encode(),
                i64::from(state.on_server)
            ],
        )?;
        Ok(())
    }

    // ---- Secrets ----

    /// A secret kept on this device, by name.
    pub fn secret(&self, name: &str) -> Result<Option<zeroize::Zeroizing<String>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM secrets WHERE name = ?1",
                params![name],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(zeroize::Zeroizing::new))
    }

    /// Keeps a secret, or forgets it (`None`).
    pub fn set_secret(&mut self, name: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(v) => self.conn.execute(
                "INSERT INTO secrets (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = excluded.value",
                params![name, v],
            )?,
            None => self
                .conn
                .execute("DELETE FROM secrets WHERE name = ?1", params![name])?,
        };
        Ok(())
    }

    // ---- End-to-end encryption ----

    /// A value of `crate::e2ee`'s, by name. The store is encrypted; these are its keys.
    pub fn e2ee(&self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM e2ee WHERE name = ?1",
                params![name],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?)
    }

    /// Keeps a value of `crate::e2ee`'s, or forgets it (`None`).
    pub fn set_e2ee(&mut self, name: &str, value: Option<&[u8]>) -> Result<()> {
        match value {
            Some(v) => self.conn.execute(
                "INSERT INTO e2ee (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = excluded.value",
                params![name, v],
            )?,
            None => self
                .conn
                .execute("DELETE FROM e2ee WHERE name = ?1", params![name])?,
        };
        Ok(())
    }

    // ---- Account ----

    /// The server this device syncs with, if it ever signed in.
    pub fn account(&self) -> Result<Option<StoredAccount>> {
        Ok(self
            .conn
            .query_row(
                "SELECT server, refresh_token, email FROM account WHERE id = 1",
                [],
                |r| {
                    Ok(StoredAccount {
                        server: r.get(0)?,
                        refresh_token: r.get(1)?,
                        email: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Records a sign-in to `server` as `user` (the account's ID there, if the server said).
    /// Unless it's the same account on the same server as last time, what the last one had is
    /// forgotten, so everything here is offered again. A server set up again at its old address
    /// knows the same person under a new ID, so that counts as another one too. Answers whether
    /// it was forgotten.
    pub fn sign_in(
        &mut self,
        server: &str,
        refresh_token: &str,
        user: Option<&str>,
    ) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let previous: Option<String> = tx
            .query_row("SELECT server FROM account WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        let known: Option<String> = tx
            .query_row(
                "SELECT value FROM device WHERE key = ?1",
                params![ACCOUNT_USER],
                |r| r.get(0),
            )
            .optional()?;
        let same =
            previous.as_deref() == Some(server) && user.is_some() && known.as_deref() == user;
        let forgotten = previous.is_some() && !same;
        if forgotten {
            forget_server_in(&tx)?;
        }
        match user {
            Some(u) => tx.execute(
                "INSERT INTO device (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![ACCOUNT_USER, u],
            )?,
            None => tx.execute("DELETE FROM device WHERE key = ?1", params![ACCOUNT_USER])?,
        };
        tx.execute(
            "INSERT INTO account (id, server, refresh_token) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET server = excluded.server,
                 refresh_token = excluded.refresh_token,
                 email = CASE WHEN account.server = excluded.server THEN account.email END",
            params![server, refresh_token],
        )?;
        tx.commit()?;
        Ok(forgotten)
    }

    /// The signed-in account's ID on its server, if this device knows it.
    pub fn account_user(&self) -> Result<Option<String>> {
        self.device_value(ACCOUNT_USER)
    }

    /// Keeps the account's ID on its server.
    pub fn set_account_user(&mut self, user: &str) -> Result<()> {
        self.set_device_value(ACCOUNT_USER, Some(user))
    }

    /// Who is signed in here: by the account, or in a browser, where the page holds the sign-in, as
    /// it last said ([`Self::set_page_account_email`]).
    pub fn signed_in_email(&self) -> Result<Option<String>> {
        match self.account()? {
            Some(account) => Ok(account.email),
            None => self.device_value(ACCOUNT_EMAIL),
        }
    }

    /// Keeps who the page this runs in is signed in as; `None` when it no longer is.
    pub fn set_page_account_email(&mut self, email: Option<&str>) -> Result<()> {
        self.set_device_value(ACCOUNT_EMAIL, email)
    }

    /// Replaces the refresh token `spent` with the one it was refreshed for (each is good once).
    /// Answers `false`, changing nothing, if this device has signed out or in again since it was
    /// spent: the sign-in it belongs to is over.
    pub fn replace_refresh_token(&mut self, spent: &str, refresh_token: &str) -> Result<bool> {
        let replaced = self.conn.execute(
            "UPDATE account SET refresh_token = ?2 WHERE id = 1 AND refresh_token = ?1",
            params![spent, refresh_token],
        )?;
        Ok(replaced > 0)
    }

    /// Whether `refresh_token` is the one this device is signed in with now.
    pub fn is_signed_in_with(&self, refresh_token: &str) -> Result<bool> {
        Ok(self
            .account()?
            .is_some_and(|a| a.refresh_token.as_deref() == Some(refresh_token)))
    }

    pub fn set_account_email(&mut self, email: &str) -> Result<()> {
        self.conn
            .execute("UPDATE account SET email = ?1 WHERE id = 1", params![email])?;
        Ok(())
    }

    /// Forgets everything this device believed its server had: every document and file is
    /// offered again on the next sync. For a server that turns out not to have this device's
    /// workspace (its data was reset or restored, or it's another account), as for a new server.
    pub fn forget_server(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        forget_server_in(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets what the server had of workspace `ws`: see [`Self::forget_server`].
    pub fn forget_workspace(&mut self, ws: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM sync_state WHERE doc IN (SELECT id FROM docs WHERE workspace = ?1 OR id = ?1)",
            params![ws],
        )?;
        tx.execute(
            "UPDATE blob_places SET uploaded = 0 WHERE workspace = ?1",
            params![ws],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets that the server had these documents: they're offered again.
    pub fn forget_docs(&mut self, docs: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for d in docs {
            tx.execute("DELETE FROM sync_state WHERE doc = ?1", params![d])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Everything of workspace `ws` is fetched from its start on the next connection: what's here
    /// already changes nothing.
    pub fn fetch_again(&mut self, ws: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_state SET server_seq = 0
             WHERE doc IN (SELECT id FROM docs WHERE workspace = ?1 OR id = ?1)",
            params![ws],
        )?;
        Ok(())
    }

    /// Documents of workspace `ws` the server may lack something of: ones it never had, and ones
    /// changed here since it was last seen to have everything. The workspace's own first, then
    /// its restricted trees, then pages.
    pub fn unsent_docs(&self, ws: &str) -> Result<Vec<(String, DocKind)>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.id, CASE WHEN d.kind = 'page' THEN 2 WHEN d.id = ?1 THEN 0 ELSE 1 END AS k
             FROM docs d LEFT JOIN sync_state s ON s.doc = d.id
             WHERE (d.workspace = ?1 OR d.id = ?1)
               AND (s.doc IS NULL OR s.on_server = 0 OR s.unsent = 1)
             ORDER BY k, d.id",
        )?;
        let rows = stmt
            .query_map(params![ws], |r| {
                Ok((
                    r.get(0)?,
                    match r.get::<_, i64>(1)? {
                        0 => DocKind::Workspace,
                        1 => DocKind::Tree,
                        _ => DocKind::Page,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The server got something written here in `doc`, at `now` (Unix milliseconds).
    pub fn sent(&mut self, doc: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_state SET sent_at = ?2 WHERE doc = ?1",
            params![doc, now],
        )?;
        Ok(())
    }

    /// Whether `doc` holds writing from here that the server got only after `at` (Unix
    /// milliseconds), or hasn't yet.
    pub fn written_after(&self, doc: &str, at: i64) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT s.doc IS NULL OR s.on_server = 0 OR s.unsent = 1 OR s.sent_at > ?2
                 FROM docs d LEFT JOIN sync_state s ON s.doc = d.id WHERE d.id = ?1",
            )?
            .query_row(params![doc, at], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// The clashes in `doc` that are another device's to part first (`drusite_crdt::Pair`s, as
    /// JSON), so they're not forgotten when the app is closed; `None` for none.
    pub fn set_clashes_waiting(&mut self, doc: &str, pairs: Option<&str>) -> Result<()> {
        match pairs {
            Some(p) => self.conn.execute(
                "INSERT INTO clashes_waiting (doc, pairs) VALUES (?1, ?2)
                 ON CONFLICT (doc) DO UPDATE SET pairs = excluded.pairs",
                [doc, p],
            )?,
            None => self
                .conn
                .execute("DELETE FROM clashes_waiting WHERE doc = ?1", [doc])?,
        };
        Ok(())
    }

    pub fn clashes_waiting(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .conn
            .prepare_cached("SELECT doc, pairs FROM clashes_waiting")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?)
    }

    /// The server has everything this device has of `doc`.
    pub fn all_sent(&mut self, doc: &str) -> Result<()> {
        self.conn
            .execute("UPDATE sync_state SET unsent = 0 WHERE doc = ?1", [doc])?;
        Ok(())
    }

    /// Forgets the refresh token: signed out. The server is kept (see [`Self::sign_in`]). The
    /// encryption keys go: a device signed out holds no keys. Which workspaces are encrypted
    /// stays, so they never go up readable to the next server.
    pub fn sign_out(&mut self) -> Result<()> {
        self.drop_keys()?;
        self.conn
            .execute("UPDATE account SET refresh_token = NULL WHERE id = 1", [])?;
        Ok(())
    }

    /// Forgets every encryption key, and what waited for one. Which workspaces are encrypted
    /// stays.
    pub fn drop_keys(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        let kept: Option<Vec<u8>> = tx
            .query_row(
                "SELECT value FROM e2ee WHERE name = ?1",
                [crate::e2ee::CONTAINERS],
                |r| r.get(0),
            )
            .optional()?
            .and_then(|v: Vec<u8>| crate::e2ee::without_keys(&v));
        tx.execute("DELETE FROM e2ee", [])?;
        if let Some(kept) = kept {
            tx.execute(
                "INSERT INTO e2ee (name, value) VALUES (?1, ?2)",
                params![crate::e2ee::CONTAINERS, kept],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes every document: for a device that hasn't synced yet giving up its own empty
    /// workspace for its account's.
    pub fn clear(&mut self) -> Result<()> {
        match self.current.clone() {
            Some(ws) => self.remove_workspace(&ws),
            None => {
                self.conn.execute("DELETE FROM docs", [])?;
                Ok(())
            }
        }
    }

    /// Removes a document of the open workspace and everything kept about it. Its log, snapshots
    /// and sync state go with it (foreign keys cascade). Another workspace's stays: a tree that
    /// lists it doesn't make it its own.
    pub fn delete_doc(&mut self, id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM docs WHERE id = ?1 AND workspace IS ?2",
            params![id, self.current],
        )?;
        Ok(())
    }

    // ---- Attachments ----

    /// Keeps a file of the open workspace. `uploaded` when it came from the server, so it needn't
    /// go back.
    pub fn put_blob(&mut self, id: &str, bytes: &[u8], uploaded: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO blobs (id, bytes, uploaded) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET uploaded = max(uploaded, excluded.uploaded)",
            rusqlite::params![id, bytes, i64::from(uploaded)],
        )?;
        tx.execute(
            "INSERT INTO blob_places (workspace, blob, uploaded) VALUES (?1, ?2, ?3)
             ON CONFLICT (workspace, blob) DO UPDATE SET uploaded = max(uploaded, excluded.uploaded)",
            rusqlite::params![
                self.current.as_deref().unwrap_or_default(),
                id,
                i64::from(uploaded)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The open workspace shows a file this device has already (pasted from another workspace,
    /// say): it goes up there too.
    pub fn place_blob(&mut self, id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO blob_places (workspace, blob, uploaded)
             SELECT ?1, id, 0 FROM blobs WHERE id = ?2",
            params![self.current.as_deref().unwrap_or_default(), id],
        )?;
        Ok(())
    }

    /// Files kept from before a file had a workspace, in no workspace yet.
    pub fn unplaced_blobs(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM blobs b
             WHERE NOT EXISTS (SELECT 1 FROM blob_places p WHERE p.blob = b.id) ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Puts a file from before files had workspaces in the open one, uploaded or not as it was.
    pub fn adopt_blob(&mut self, id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO blob_places (workspace, blob, uploaded)
             SELECT ?1, id, uploaded FROM blobs WHERE id = ?2",
            params![self.current.as_deref().unwrap_or_default(), id],
        )?;
        Ok(())
    }

    pub fn blob(&self, id: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT bytes FROM blobs WHERE id = ?1", [id], |r| r.get(0))
            .optional()?)
    }

    pub fn has_blob(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM blobs WHERE id = ?1", [id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Whether this device has file `id` as one of the open workspace's.
    pub fn blob_here(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM blob_places WHERE workspace = ?1 AND blob = ?2")?
            .exists(params![self.current.as_deref().unwrap_or_default(), id])?)
    }

    /// Files of the open workspace the server doesn't have yet.
    pub fn blobs_to_upload(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT blob FROM blob_places WHERE workspace = ?1 AND uploaded = 0 ORDER BY blob",
        )?;
        let rows = stmt.query_map([self.current.as_deref().unwrap_or_default()], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Files the server doesn't have yet of workspaces that aren't open, for those the server
    /// has: `(workspace, blob)`.
    pub fn blobs_to_upload_elsewhere(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.workspace, p.blob FROM blob_places p
             JOIN sync_state s ON s.doc = p.workspace AND s.on_server = 1
             WHERE p.uploaded = 0 AND p.workspace <> ?1 ORDER BY p.workspace, p.blob",
        )?;
        let rows = stmt.query_map([self.current.as_deref().unwrap_or_default()], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Sends a file of the open workspace up again (as it's now kept: converted to or from
    /// sealed; or the server lost it).
    pub fn set_blob_pending(&mut self, id: &str) -> Result<()> {
        let ws = self.current.clone().unwrap_or_default();
        self.conn.execute(
            "UPDATE blob_places SET uploaded = 0 WHERE workspace = ?1 AND blob = ?2",
            params![ws, id],
        )?;
        self.ask_again.insert((ws, id.to_owned()));
        Ok(())
    }

    /// An upload of this file of workspace `ws` begins, with the file as it's now kept.
    pub fn blob_uploading(&mut self, ws: &str, id: &str) {
        self.ask_again.remove(&(ws.to_owned(), id.to_owned()));
    }

    /// The server has this file of workspace `ws`, as it was kept when the upload began. If it's to
    /// go up again since ([`Self::set_blob_pending`]), it still is.
    pub fn blob_uploaded(&mut self, ws: &str, id: &str) -> Result<()> {
        if self.ask_again.contains(&(ws.to_owned(), id.to_owned())) {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE blob_places SET uploaded = 1 WHERE workspace = ?1 AND blob = ?2",
            params![ws, id],
        )?;
        Ok(())
    }

    // ---- Agents on this computer ----

    /// Whether the local MCP endpoint is on, and its port.
    pub fn local_agents(&self) -> Result<Option<(bool, u16)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT enabled, port FROM local_agents WHERE id = 1",
                [],
                |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .map(|(on, port)| (on, u16::try_from(port).unwrap_or(0))))
    }

    pub fn set_local_agents(&mut self, enabled: bool, port: u16) -> Result<()> {
        self.conn.execute(
            "INSERT INTO local_agents (id, enabled, port) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled, port = excluded.port",
            params![i64::from(enabled), i64::from(port)],
        )?;
        Ok(())
    }

    pub fn agent_tokens(&self) -> Result<Vec<AgentTokenRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, access, created_at, last_used_at FROM agent_tokens
             ORDER BY created_at",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AgentTokenRow {
                id: r.get(0)?,
                name: r.get(1)?,
                access: r.get(2)?,
                created_at: r.get(3)?,
                last_used_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn add_agent_token(&mut self, row: &AgentTokenRow, hash: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO agent_tokens (id, name, token_hash, access, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![row.id, row.name, hash, row.access, row.created_at],
        )?;
        Ok(())
    }

    pub fn remove_agent_token(&mut self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM agent_tokens WHERE id = ?1", [id])?
            > 0)
    }

    /// The token with this hash, marked as used at `now`.
    pub fn use_agent_token(&mut self, hash: &[u8], now: i64) -> Result<Option<AgentTokenRow>> {
        let row = self
            .conn
            .query_row(
                "UPDATE agent_tokens SET last_used_at = ?2 WHERE token_hash = ?1
                 RETURNING id, name, access, created_at, last_used_at",
                params![hash, now],
                |r| {
                    Ok(AgentTokenRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        access: r.get(2)?,
                        created_at: r.get(3)?,
                        last_used_at: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn add_agent_activity(&mut self, row: &AgentActivityRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO agent_activity (id, agent, tool, summary, effects, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                row.id,
                row.agent,
                row.tool,
                row.summary,
                row.effects,
                row.at
            ],
        )?;
        Ok(())
    }

    /// The newest `limit` calls, newest first.
    /// Agent calls newest first (by time, then ID), after `after`'s and passing the filters, at
    /// most `limit`.
    pub fn agent_activity_page(
        &self,
        filter: &AgentActivityFilter<'_>,
        after: Option<(i64, &str)>,
        limit: u32,
    ) -> Result<Vec<AgentActivityRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, agent, tool, summary, effects, at, undone_at FROM agent_activity
             WHERE (?1 IS NULL OR at < ?1 OR (at = ?1 AND id < ?2))
               AND (?3 IS NULL OR agent = ?3)
               AND (?4 IS NULL OR at >= ?4)
               AND (?5 IS NULL OR at < ?5)
               AND (?6 IS NULL OR (undone_at IS NOT NULL) = ?6)
             ORDER BY at DESC, id DESC LIMIT ?7",
        )?;
        let rows = stmt.query_map(
            params![
                after.map(|(at, _)| at),
                after.map(|(_, id)| id),
                filter.agent,
                filter.since,
                filter.until,
                filter.undone,
                limit
            ],
            activity_row,
        )?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The agents that called anything here, by name.
    pub fn agent_names(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT agent FROM agent_activity ORDER BY agent")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn agent_call(&self, id: &str) -> Result<Option<AgentActivityRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, agent, tool, summary, effects, at, undone_at FROM agent_activity
                 WHERE id = ?1",
                [id],
                activity_row,
            )
            .optional()?)
    }

    pub fn mark_agent_call_undone(&mut self, id: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE agent_activity SET undone_at = ?2 WHERE id = ?1 AND undone_at IS NULL",
            params![id, now],
        )?;
        Ok(())
    }

    // ---- AI providers ----

    pub fn ai_providers(&self) -> Result<Vec<AiProviderRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, name, base_url, api_key, created_at, models FROM ai_providers
             ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map([], ai_provider_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn ai_provider(&self, id: &str) -> Result<Option<AiProviderRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, kind, name, base_url, api_key, created_at, models FROM ai_providers
                 WHERE id = ?1",
                [id],
                ai_provider_row,
            )
            .optional()?)
    }

    /// Adds a provider, or replaces the one with its ID.
    pub fn put_ai_provider(&mut self, row: &AiProviderRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO ai_providers (id, kind, name, base_url, api_key, created_at, models)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, name = excluded.name,
                 base_url = excluded.base_url, api_key = excluded.api_key,
                 models = excluded.models",
            params![
                row.id,
                row.kind,
                row.name,
                row.base_url,
                row.api_key.as_ref().map(|k| k.as_str()),
                row.created_at,
                row.models
            ],
        )?;
        Ok(())
    }

    /// Sets which models a provider shows (JSON); false if there's no such provider.
    pub fn set_ai_provider_models(&mut self, id: &str, models: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE ai_providers SET models = ?2 WHERE id = ?1",
            params![id, models],
        )? > 0)
    }

    /// Removes a provider, and the features that used it.
    pub fn remove_ai_provider(&mut self, id: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM ai_features WHERE provider = ?1", [id])?;
        let removed = tx.execute("DELETE FROM ai_providers WHERE id = ?1", [id])? > 0;
        tx.commit()?;
        Ok(removed)
    }

    /// Each feature's provider and model: `(feature, provider, model)`.
    pub fn ai_features(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT feature, provider, model FROM ai_features ORDER BY feature")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_ai_feature(&mut self, feature: &str, choice: Option<(&str, &str)>) -> Result<()> {
        match choice {
            Some((provider, model)) => self.conn.execute(
                "INSERT INTO ai_features (feature, provider, model) VALUES (?1, ?2, ?3)
                 ON CONFLICT (feature) DO UPDATE SET provider = excluded.provider,
                     model = excluded.model",
                params![feature, provider, model],
            )?,
            None => self
                .conn
                .execute("DELETE FROM ai_features WHERE feature = ?1", [feature])?,
        };
        Ok(())
    }

    // ---- The Markdown bridge ----

    /// The open workspace's Markdown folder.
    pub fn bridge_folder(&self) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT folder FROM bridge_folders WHERE workspace = ?1",
                params![self.current],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Sets the bridge's folder (or turns it off), forgetting every file of the old one.
    pub fn set_bridge_folder(&mut self, folder: Option<&str>) -> Result<()> {
        if let Some(f) = folder {
            let taken: Option<String> = self
                .conn
                .query_row(
                    "SELECT workspace FROM bridge_folders WHERE folder = ?1 AND workspace <> ?2",
                    params![f, self.current],
                    |r| r.get(0),
                )
                .optional()?;
            if taken.is_some() {
                return Err(Error::Corrupt(
                    "another workspace already uses that folder; choose another".into(),
                ));
            }
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM bridge_files WHERE workspace = ?1",
            params![self.current],
        )?;
        match folder {
            Some(f) => tx.execute(
                "INSERT INTO bridge_folders (workspace, folder) VALUES (?1, ?2)
                 ON CONFLICT (workspace) DO UPDATE SET folder = excluded.folder",
                params![self.current, f],
            )?,
            None => tx.execute(
                "DELETE FROM bridge_folders WHERE workspace = ?1",
                params![self.current],
            )?,
        };
        tx.commit()?;
        Ok(())
    }

    /// What the bridge last wrote for the open workspace.
    pub fn bridge_files(&self) -> Result<Vec<BridgeFile>> {
        let mut stmt = self.conn.prepare(
            "SELECT page, path, version, hash, meta, mtime, size FROM bridge_files
             WHERE workspace = ?1",
        )?;
        let rows = stmt.query_map(params![self.current], |r| {
            Ok(BridgeFile {
                page: r.get(0)?,
                path: r.get(1)?,
                version: r.get(2)?,
                hash: r.get(3)?,
                meta: r.get(4)?,
                mtime: r.get(5)?,
                size: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn put_bridge_file(&mut self, f: &BridgeFile) -> Result<()> {
        let tx = self.conn.transaction()?;
        // A path belongs to one page: another that had it has moved on.
        tx.execute(
            "DELETE FROM bridge_files WHERE path = ?1 AND page <> ?2 AND workspace = ?3",
            params![f.path, f.page, self.current],
        )?;
        tx.execute(
            "INSERT INTO bridge_files (page, path, version, hash, meta, mtime, size, workspace)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (page) DO UPDATE SET path = excluded.path, version = excluded.version,
                 hash = excluded.hash, meta = excluded.meta, mtime = excluded.mtime,
                 size = excluded.size, workspace = excluded.workspace",
            params![
                f.page,
                f.path,
                f.version,
                f.hash,
                f.meta,
                f.mtime,
                f.size,
                self.current
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_bridge_file(&mut self, page: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM bridge_files WHERE page = ?1", [page])?;
        Ok(())
    }

    /// The open workspace's attachment whose ID starts with `prefix`, the [`BLOB_PREFIX`] digits
    /// the bridge names its folder by, if exactly one does. Fewer digits could be tried one after
    /// another to find files, so they name nothing.
    pub fn blob_by_prefix(&self, prefix: &str) -> Result<Option<String>> {
        if prefix.len() != BLOB_PREFIX || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare(
            "SELECT blob FROM blob_places WHERE workspace = ?1 AND blob LIKE ?2 || '%' LIMIT 2",
        )?;
        let ids: Vec<String> = stmt
            .query_map(
                params![self.current.as_deref().unwrap_or_default(), prefix],
                |r| r.get(0),
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(match ids.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        })
    }

    // ---- Drusite documents on top of the raw log ----

    /// Saves a newly created page.
    pub fn create_page(&mut self, page: &Page) -> Result<SavePoint> {
        self.create_doc(
            &page.id().to_string(),
            DocKind::Page,
            &page.export_snapshot()?,
        )?;
        self.own_writer(&page.id().to_string(), page.peer())?;
        Ok(SavePoint::created(page.version()))
    }

    /// Loads a page of the open workspace and the save point to continue saving it from. One of
    /// another workspace is as unknown as one that isn't here.
    pub fn load_page(&self, id: PageId) -> Result<(Page, SavePoint)> {
        let stored = self
            .load(&id.to_string())?
            .ok_or_else(|| Error::UnknownDoc(id.to_string()))?;
        let page = Page::load_all(&stored.parts())?;
        if page.id() != id {
            return Err(Error::Corrupt(format!(
                "page {id} holds page {}",
                page.id()
            )));
        }
        let at = SavePoint::loaded(page.version(), &stored);
        Ok((page, at))
    }

    /// Appends whatever changed in `page` since `at`, compacting when the log has grown. Does
    /// nothing if nothing changed.
    pub fn save_page(&mut self, page: &Page, at: &mut SavePoint) -> Result<()> {
        let id = page.id().to_string();
        // Only if it wrote something: most saves are of what came from elsewhere.
        if page.version().get(&page.peer()).is_some_and(|n| *n > 0) {
            self.own_writer(&id, page.peer())?;
        }
        self.save(
            &id,
            at,
            page.version(),
            |since| page.export_updates(since),
            || Ok((page.export_snapshot()?, page.export_pending()?)),
        )
    }

    pub fn create_workspace(&mut self, ws: &Workspace) -> Result<SavePoint> {
        self.create_doc(
            &ws.id().to_string(),
            DocKind::Workspace,
            &ws.export_snapshot()?,
        )?;
        Ok(SavePoint::created(ws.version()))
    }

    /// Loads a workspace's own document, open or not.
    pub fn load_workspace(&self, id: WorkspaceId) -> Result<(Workspace, SavePoint)> {
        let stored = self
            .load_any(&id.to_string())?
            .ok_or_else(|| Error::UnknownDoc(id.to_string()))?;
        let ws = Workspace::load_all(&stored.parts())?;
        if ws.id() != id {
            return Err(Error::Corrupt(format!(
                "workspace {id} holds workspace {}",
                ws.id()
            )));
        }
        let at = SavePoint::loaded(ws.version(), &stored);
        Ok((ws, at))
    }

    /// Stores a restricted tree of the open workspace for the first time.
    pub fn create_tree(&mut self, ws: &Workspace, tree: WorkspaceId) -> Result<SavePoint> {
        self.create_doc(
            &tree.to_string(),
            DocKind::Tree,
            &ws.tree_export_snapshot(tree)?,
        )?;
        Ok(SavePoint::created(ws.tree_version(tree)?))
    }

    /// Saves what changed in a restricted tree since `at`.
    pub fn save_tree(
        &mut self,
        ws: &Workspace,
        tree: WorkspaceId,
        at: &mut SavePoint,
    ) -> Result<()> {
        let id = tree.to_string();
        self.save(
            &id,
            at,
            ws.tree_version(tree)?,
            |since| ws.tree_export_updates(tree, since),
            || {
                Ok((
                    ws.tree_export_snapshot(tree)?,
                    ws.tree_export_pending(tree)?,
                ))
            },
        )
    }

    /// Attaches a stored restricted tree to `ws`; answers where saving it goes on from.
    pub fn load_tree_into(&self, ws: &mut Workspace, tree: &str) -> Result<Option<SavePoint>> {
        let Some(stored) = self.load(tree)? else {
            return Ok(None);
        };
        let mut parts: Vec<&[u8]> = vec![stored.snapshot.as_slice()];
        parts.extend(stored.updates.iter().map(Vec::as_slice));
        let id = tree
            .parse()
            .map_err(|_| Error::Corrupt(format!("a tree stored as {tree:?}")))?;
        ws.attach_tree(id, &parts)?;
        Ok(Some(SavePoint::loaded(ws.tree_version(id)?, &stored)))
    }

    pub fn save_workspace(&mut self, ws: &Workspace, at: &mut SavePoint) -> Result<()> {
        let id = ws.id().to_string();
        self.save(
            &id,
            at,
            ws.version(),
            |since| ws.export_updates(since),
            || Ok((ws.export_snapshot()?, ws.export_pending()?)),
        )
    }

    /// The workspace this device opens: the one open last, or the only one, if there is any.
    pub fn workspace_id(&self) -> Result<Option<WorkspaceId>> {
        let ids = self.docs(DocKind::Workspace)?;
        let last: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM device WHERE key = 'workspace'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let id = match last {
            Some(l) if ids.contains(&l) => Some(l),
            _ => ids.into_iter().next(),
        };
        id.map(|id| {
            id.parse()
                .map_err(|_| Error::Corrupt(format!("bad workspace ID {id:?}")))
        })
        .transpose()
    }

    fn save(
        &mut self,
        id: &str,
        at: &mut SavePoint,
        now: VersionVector,
        updates: impl FnOnce(&VersionVector) -> drusite_crdt::Result<Vec<u8>>,
        // The snapshot, and any updates still waiting for another writer's changes, which a
        // snapshot can't hold.
        snapshot: impl FnOnce() -> drusite_crdt::Result<(Vec<u8>, Option<Vec<u8>>)>,
    ) -> Result<()> {
        if now == at.version {
            return Ok(());
        }
        let bytes = updates(&at.version)?;
        at.seq = self.append(id, &bytes)?;
        // The server may lack it: looked at when its workspace isn't open (`Self::unsent_docs`).
        self.conn
            .prepare_cached("UPDATE sync_state SET unsent = 1 WHERE doc = ?1 AND unsent = 0")?
            .execute([id])?;
        at.version = now;
        at.since_compaction += 1;
        at.bytes_since_compaction += bytes.len() as u64;
        if at.since_compaction >= COMPACT_AFTER_UPDATES
            || at.bytes_since_compaction >= COMPACT_AFTER_BYTES
        {
            let (snapshot, waiting) = snapshot()?;
            self.compact(id, &snapshot, at.seq)?;
            at.since_compaction = 0;
            at.bytes_since_compaction = 0;
            // Kept after the snapshot, so they apply once what they wait for arrives.
            if let Some(waiting) = waiting {
                at.seq = self.append(id, &waiting)?;
                at.since_compaction = 1;
                at.bytes_since_compaction = waiting.len() as u64;
            }
        }
        Ok(())
    }
}

/// The account row: the server, and the refresh token while signed in.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredAccount {
    pub server: String,
    pub refresh_token: Option<String>,
    pub email: Option<String>,
}

impl std::fmt::Debug for StoredAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredAccount")
            .field("server", &self.server)
            .field("signed_in", &self.refresh_token.is_some())
            .field("email", &self.email)
            .finish()
    }
}

/// Where the signed-in account's ID on its server is kept, among the device's own facts.
const ACCOUNT_USER: &str = "account-user";
const ACCOUNT_EMAIL: &str = "account-email";

/// See [`Store::forget_server`].
fn forget_server_in(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute("DELETE FROM sync_state", [])?;
    tx.execute("UPDATE blob_places SET uploaded = 0", [])?;
    tx.execute("UPDATE blobs SET uploaded = 0", [])?;
    Ok(())
}

/// What a document's server is known to have.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncState {
    /// The last server log entry imported.
    pub server_seq: u64,
    /// Every version the server is known to hold.
    pub server_vv: VersionVector,
    /// The server has the document (it was created there, or came from there).
    pub on_server: bool,
}

/// How far a document has been saved: its version and the last sequence number logged.
#[derive(Debug, Clone)]
pub struct SavePoint {
    version: VersionVector,
    seq: u64,
    since_compaction: u64,
    bytes_since_compaction: u64,
}

impl SavePoint {
    fn created(version: VersionVector) -> Self {
        Self {
            version,
            seq: 0,
            since_compaction: 0,
            bytes_since_compaction: 0,
        }
    }

    fn loaded(version: VersionVector, stored: &StoredDoc) -> Self {
        Self {
            version,
            seq: stored.last_seq,
            since_compaction: stored.updates.len() as u64,
            bytes_since_compaction: stored.pending_bytes,
        }
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }
}

fn last_seq(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<Option<u64>> {
    let exists: Option<i64> = tx
        .query_row("SELECT 1 FROM docs WHERE id = ?1", params![id], |r| {
            r.get(0)
        })
        .optional()?;
    if exists.is_none() {
        return Ok(None);
    }
    let last: i64 = tx.query_row(
        "SELECT max(m) FROM (SELECT max(seq) AS m FROM updates WHERE doc = ?1 UNION ALL SELECT max(seq) FROM snapshots WHERE doc = ?1)",
        params![id],
        |r| r.get::<_, Option<i64>>(0).map(Option::unwrap_or_default),
    )?;
    Ok(Some(seq_from_sql(last)))
}

fn seq_sql(seq: u64) -> i64 {
    i64::try_from(seq).unwrap_or(i64::MAX)
}

fn seq_from_sql(seq: i64) -> u64 {
    u64::try_from(seq).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// A new store is made at the newest layout, which this build reads again: a migration that
    /// ends past `STORE_SCHEMA` would lock the app out of its own store on the next start.
    #[test]
    fn a_new_store_is_at_the_newest_layout_and_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let key = StoreKey::generate().unwrap();
        drop(Store::open(&path, &key).unwrap());
        let store = Store::open(&path, &key).unwrap();
        let version: i32 = store
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, STORE_SCHEMA);
    }

    /// An answer to a refresh that comes after signing out, or in again, doesn't undo it.
    #[test]
    fn a_late_refresh_does_not_bring_a_sign_in_back() {
        let dir = tempfile::tempdir().unwrap();
        let key = StoreKey::generate().unwrap();
        let mut store = Store::open(&dir.path().join("store.db"), &key).unwrap();
        store.sign_in("https://a/", "one", Some("me")).unwrap();
        assert!(store.replace_refresh_token("one", "two").unwrap());
        assert!(store.is_signed_in_with("two").unwrap());
        store.sign_out().unwrap();
        assert!(!store.replace_refresh_token("two", "three").unwrap());
        assert!(store.account().unwrap().unwrap().refresh_token.is_none());
        store.sign_in("https://a/", "other", Some("you")).unwrap();
        assert!(!store.replace_refresh_token("two", "three").unwrap());
        assert!(store.is_signed_in_with("other").unwrap());
    }

    /// A store from before providers had models: the one model typed for "Chat" becomes that
    /// provider's first shown model, and nothing else changes.
    #[test]
    fn the_chat_model_becomes_a_shown_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let key = StoreKey::generate().unwrap();
        {
            let store = Store::open(&path, &key).unwrap();
            store
                .conn
                .execute_batch(
                    "ALTER TABLE ai_providers DROP COLUMN models;
                     DROP TABLE peers;
                     DROP INDEX docs_workspace;
                     ALTER TABLE docs DROP COLUMN workspace;
                     DROP TABLE device;
                     DROP TABLE bridge_folders;
                     DROP TABLE account_workspaces;
                     ALTER TABLE sync_state DROP COLUMN unsent;
                     ALTER TABLE sync_state DROP COLUMN sent_at;
                     DROP TABLE clashes_waiting;
                     DROP TABLE meeting_jobs;
                     INSERT INTO ai_providers (id, kind, name, base_url, api_key, created_at)
                         VALUES ('p1', 'openai-compatible', 'Gateway', 'https://x/v1', NULL, 1),
                                ('p2', 'openai', 'OpenAI', NULL, 'sk-x', 2);
                     INSERT INTO ai_features (feature, provider, model)
                         VALUES ('chat', 'p1', 'vendor/model-a'),
                                ('embeddings', 'p2', 'text-embedding-3-small');
                     PRAGMA user_version = 8;",
                )
                .unwrap();
        }
        let store = Store::open(&path, &key).unwrap();
        let rows = store.ai_providers().unwrap();
        let models = |id: &str| {
            let row = rows.iter().find(|r| r.id == id).unwrap();
            serde_json::from_str::<Vec<crate::api::AiModel>>(&row.models).unwrap()
        };
        let p1 = models("p1");
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].id, "vendor/model-a");
        assert_eq!(p1[0].used_for, crate::api::AiUse::Chat);
        assert!(p1[0].manual);
        assert!(models("p2").is_empty());
        // The old choices stay as they were.
        assert_eq!(store.ai_features().unwrap().len(), 2);
    }
}
