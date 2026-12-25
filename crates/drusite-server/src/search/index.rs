// SPDX-License-Identifier: AGPL-3.0-or-later

//! The indexer: takes documents from `search_queue` a moment after they change and brings their
//! rows in `search_blocks` and `search_embeddings` up to date.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::Ordering;
use std::time::Duration;

use drusite_crdt::{Page, Workspace};
use drusite_model::{BlockKind, WorkspaceId};
use futures_util::FutureExt as _;
use uuid::Uuid;

use super::{TITLE_BLOCK, vector_literal};
use crate::app::AppState;
use crate::sync::store;

/// How long a document waits after its last change before it's indexed.
const SETTLE: &str = "2 seconds";
/// Documents taken per round.
const BATCH: i64 = 8;
/// A document that keeps failing is given up after this many tries; the next sweep queues it
/// again if it still has no vectors.
const MAX_ATTEMPTS: i32 = 8;
/// How often the indexer looks for documents that aren't indexed (or have no vectors from the
/// current model), say after the embedding model was down for longer than the retries last.
const SWEEP: Duration = Duration::from_secs(10 * 60);

/// Runs the indexer until the server stops. Every node runs one; `SKIP LOCKED` shares the work.
pub fn spawn_indexer(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut swept = tokio::time::Instant::now();
        loop {
            if swept.elapsed() >= SWEEP {
                swept = tokio::time::Instant::now();
                match queue_missing(&state, false).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(documents = n, "queued again for search indexing"),
                    Err(error) => tracing::warn!(%error, "looking for documents to index"),
                }
            }
            match round(&state).await {
                Ok(0) => tokio::time::sleep(Duration::from_secs(1)).await,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "search indexer");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    })
}

/// Queues every document that isn't indexed yet (or has no vector from the current model), so
/// a server that turns search on, or changes model, catches up. Run at startup.
pub async fn backfill(state: &AppState) -> anyhow::Result<u64> {
    queue_missing(state, true).await
}

/// Queues the documents with nothing indexed or no vectors from the current model, and every
/// workspace document if `workspaces` (titles are cheap, and a page's place in the tree may have
/// changed while the server was down).
async fn queue_missing(state: &AppState, workspaces: bool) -> anyhow::Result<u64> {
    if !state.config().search.enabled {
        return Ok(0);
    }
    let model = state.embedder().map(|e| e.model_id().to_owned());
    let mut tx = state.db().as_system().await?;
    let queued = sqlx::query(
        "INSERT INTO search_queue (doc_id, workspace_id)
         SELECT d.id, d.workspace_id FROM documents d
         WHERE NOT d.encrypted
           AND (($2 AND d.kind = 'workspace')
            OR NOT EXISTS (SELECT 1 FROM search_blocks b
                           WHERE b.workspace_id = d.workspace_id AND b.page_id = d.id)
            OR ($1::text IS NOT NULL AND NOT EXISTS (
                SELECT 1 FROM search_embeddings e
                WHERE e.workspace_id = d.workspace_id AND e.page_id = d.id AND e.model = $1)))
         ON CONFLICT (doc_id) DO NOTHING",
    )
    .bind(model)
    .bind(workspaces)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(queued)
}

/// When the embedding model changed: drops the vectors (and vector indexes) of every other
/// model. They can't be compared with the new model's, so they'd only take room and reveal what
/// the notes were about. The new model's are made in the background ([`backfill`]); until it's
/// done, semantic search finds less and full-text search carries on. Run at startup.
pub async fn forget_other_models(state: &AppState) -> anyhow::Result<u64> {
    let Some(embedder) = state.embedder() else {
        return Ok(0);
    };
    let model = embedder.model_id();
    let mut tx = state.db().as_system().await?;
    let gone = sqlx::query("DELETE FROM search_embeddings WHERE model <> $1")
        .bind(model)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    let indexes: Vec<(String, String)> = sqlx::query_as(
        "SELECT indexname, indexdef FROM pg_indexes
         WHERE tablename = 'search_embeddings' AND indexname LIKE 'search_embeddings_hnsw_%'",
    )
    .fetch_all(state.db().pool())
    .await?;
    let ours = format!("(model = {}::text)", quote_literal(model));
    for (name, definition) in indexes {
        if !definition.contains(&ours)
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP INDEX IF EXISTS {name}")))
                .execute(state.db().pool())
                .await?;
        }
    }
    Ok(gone)
}

/// Takes the documents that are due and indexes them. Returns how many it took.
async fn round(state: &AppState) -> anyhow::Result<usize> {
    // Taken and committed at once, so a push re-queueing a document never waits on indexing.
    let mut tx = state.db().as_system().await?;
    let due: Vec<(Uuid, i32)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "DELETE FROM search_queue WHERE doc_id IN (
             SELECT doc_id FROM search_queue WHERE queued_at <= now() - interval '{SETTLE}'
             ORDER BY queued_at LIMIT {BATCH} FOR UPDATE SKIP LOCKED)
         RETURNING doc_id, attempts"
    )))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    if !state.config().search.enabled {
        return Ok(due.len());
    }
    for (doc, attempts) in &due {
        // A document this can't get through must not end the indexing of every other one.
        let indexed = AssertUnwindSafe(index_doc(state, *doc))
            .catch_unwind()
            .await;
        let indexed = indexed.unwrap_or_else(|_| Err(anyhow::anyhow!("indexing it panicked")));
        if let Err(error) = indexed {
            let attempts = attempts + 1;
            if attempts >= MAX_ATTEMPTS {
                tracing::error!(%doc, %error, "giving up indexing a document");
                continue;
            }
            tracing::warn!(%doc, %error, attempts, "indexing a document; will retry");
            let backoff = i64::from(attempts * attempts * 10);
            let mut tx = state.db().as_system().await?;
            // A newer change may have queued it again meanwhile; that one stands.
            sqlx::query(
                "INSERT INTO search_queue (doc_id, workspace_id, queued_at, attempts)
                 SELECT id, workspace_id, now() + make_interval(secs => $2), $3
                 FROM documents WHERE id = $1 AND NOT encrypted
                 ON CONFLICT (doc_id) DO NOTHING",
            )
            .bind(doc)
            .bind(backoff as f64)
            .bind(attempts)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
    }
    Ok(due.len())
}

/// The rows a document contributes: (page, block, text).
fn rows_of(doc: &store::OpenedDoc, id: Uuid) -> anyhow::Result<Vec<(Uuid, Uuid, String)>> {
    let parts = doc.parts();
    Ok(match doc.kind.as_str() {
        // A restricted tree lists its pages' titles as the workspace document does.
        "workspace" | "tree" => {
            let ws = Workspace::load_all(&parts)?;
            let values = row_values(&ws)?;
            ws.pages()?
                .into_iter()
                .map(|p| {
                    // A database row is found by its values too: they go with its title.
                    let text = match values.get(&p.id) {
                        Some(v) => format!("{}\n{v}", p.title),
                        None => p.title,
                    };
                    (*p.id.as_uuid(), TITLE_BLOCK, text)
                })
                .collect()
        }
        _ => Page::load_all(&parts)?
            .blocks()?
            .into_iter()
            .filter(|b| !matches!(b.kind, BlockKind::Divider | BlockKind::Query { .. }))
            // A mention is one placeholder character here: the page's title isn't at hand.
            .map(|b| (id, *b.id.as_uuid(), b.plain_text()))
            .filter(|(_, _, t)| !t.trim().is_empty())
            .collect(),
    })
}

/// The most text one row's values are indexed by, in bytes: PostgreSQL refuses to index a text
/// of more than about a megabyte.
const ROW_TEXT: usize = 500_000;
/// And all the rows' of one document.
const ROWS_TEXT: usize = 64 << 20;

/// Each database row's values as one line ("Status: Done · Priority: High"). Every row of every
/// database is computed here, in the server's own process, so what that may cost is bounded:
/// rows and values past it are found by their titles alone.
pub fn row_values(ws: &Workspace) -> anyhow::Result<HashMap<drusite_model::PageId, String>> {
    use drusite_db::compute::{Db, utc_now};
    let db = Db::new(ws, utc_now(), 0).on_server();
    let mut room = ROWS_TEXT;
    let mut out = HashMap::new();
    for p in ws
        .pages()?
        .iter()
        .filter(|p| p.kind == drusite_model::PageKind::Database)
    {
        let Some(schema) = db.schema(p.id) else {
            continue;
        };
        for row in db.all_rows(p.id) {
            let mut line = String::new();
            for c in &row.cells {
                let Some(name) = schema
                    .property(&c.property)
                    .filter(|p| p.id != drusite_model::database::TITLE && !c.text.is_empty())
                    .map(|p| &p.name)
                else {
                    continue;
                };
                if line.len() + name.len() + c.text.len() > ROW_TEXT.min(room) {
                    continue;
                }
                if !line.is_empty() {
                    line.push_str(" · ");
                }
                line.push_str(name);
                line.push_str(": ");
                line.push_str(&c.text);
            }
            room = room.saturating_sub(line.len());
            if !line.is_empty() {
                out.insert(row.id, line);
            }
        }
    }
    Ok(out)
}

type Key = (Uuid, Uuid);

/// Whether `doc` is still here and not end-to-end encrypted, held so until the transaction ends:
/// encrypting a document waits for it, and then deletes what was indexed.
async fn still_readable(conn: &mut sqlx::PgConnection, doc: Uuid) -> Result<bool, sqlx::Error> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM documents WHERE id = $1 AND NOT encrypted FOR SHARE")
            .bind(doc)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(found.is_some())
}

async fn index_doc(state: &AppState, doc: Uuid) -> anyhow::Result<()> {
    let config = &state.config().search;
    let mut tx = state.db().as_system().await?;
    let Some(opened) = store::load(state, &mut tx, doc).await? else {
        return Ok(()); // deleted
    };
    let ws = opened.workspace;
    let tree = (opened.kind == "tree").then_some(doc);
    let titles = opened.kind == "workspace" || tree.is_some();
    let mut rows = rows_of(&opened, doc)?;
    if titles {
        // Only the pages that are listed here: which page a place in the tree names is up to
        // whoever edits it, and one of another tree's isn't this document's to index.
        let named: Vec<Uuid> = rows.iter().map(|(p, _, _)| *p).collect();
        let here: HashSet<Uuid> = sqlx::query_scalar(
            "SELECT id FROM documents WHERE id = ANY($1) AND workspace_id = $2
               AND kind = 'page' AND tree_id IS NOT DISTINCT FROM $3",
        )
        .bind(&named)
        .bind(ws)
        .bind(tree)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        rows.retain(|(p, _, _)| here.contains(p));
    }
    let key = state
        .keys()
        .current(&mut tx, WorkspaceId::from_uuid(ws))
        .await?;
    let hashing = key.derive("drusite 2026 search text hash");
    let hash = |text: &str| {
        blake3::keyed_hash(&hashing, text.as_bytes())
            .as_bytes()
            .to_vec()
    };

    // What's indexed now: titles (for the workspace document) or this page's blocks.
    let existing: Vec<(Uuid, Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT page_id, block_id, content_hash FROM search_blocks
         WHERE workspace_id = $1 AND (CASE
             -- A tree's titles: its own pages'. The workspace's: every page not in a tree.
             WHEN $2 AND $5 THEN block_id = $3
                 AND page_id IN (SELECT id FROM documents WHERE tree_id = $4)
             WHEN $2 THEN block_id = $3
                 AND page_id NOT IN (SELECT id FROM documents WHERE tree_id IS NOT NULL)
             ELSE page_id = $4 AND block_id <> $3 END)",
    )
    .bind(ws)
    .bind(titles)
    .bind(TITLE_BLOCK)
    .bind(doc)
    .bind(opened.kind == "tree")
    .fetch_all(&mut *tx)
    .await?;
    let existing: HashMap<Key, Vec<u8>> =
        existing.into_iter().map(|(p, b, h)| ((p, b), h)).collect();
    let mut wanted: HashMap<Key, (String, Vec<u8>)> = HashMap::new();
    for (page, block, text) in rows {
        let h = hash(&text);
        wanted.insert((page, block), (text, h));
    }

    if titles {
        // Pages back in the tree (restored from the trash) need their blocks indexed again.
        let back: Vec<Uuid> = wanted
            .keys()
            .filter(|k| !existing.contains_key(k))
            .map(|(p, _)| *p)
            .collect();
        sqlx::query(
            "INSERT INTO search_queue (doc_id, workspace_id)
             SELECT id, workspace_id FROM documents
             WHERE id = ANY($1) AND workspace_id = $2 AND NOT encrypted
             ON CONFLICT (doc_id) DO UPDATE SET queued_at = now(), attempts = 0",
        )
        .bind(&back)
        .bind(ws)
        .execute(&mut *tx)
        .await?;
    } else {
        // A new page can be indexed after the document that lists it was, which left it out then:
        // that one again, for its title.
        sqlx::query(
            "INSERT INTO search_queue (doc_id, workspace_id)
             SELECT l.id, l.workspace_id FROM documents d
             JOIN documents l ON l.id = coalesce(d.tree_id, d.workspace_id) AND NOT l.encrypted
             WHERE d.id = $1 AND NOT EXISTS (
                 SELECT 1 FROM search_blocks b
                 WHERE b.workspace_id = $2 AND b.page_id = $1 AND b.block_id = $3)
             ON CONFLICT (doc_id) DO NOTHING",
        )
        .bind(doc)
        .bind(ws)
        .bind(TITLE_BLOCK)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    // What's queued above is committed first: nothing else is waited for while the document is
    // held.
    let mut tx = state.db().as_system().await?;
    if !still_readable(&mut tx, doc).await? {
        return Ok(());
    }
    for ((page, block), (text, h)) in &wanted {
        if existing.get(&(*page, *block)) == Some(h) {
            continue;
        }
        sqlx::query(
            "INSERT INTO search_blocks (workspace_id, page_id, block_id, content_hash, config, tsv)
             VALUES ($1, $2, $3, $4, $5::regconfig, to_tsvector($5::regconfig, $6))
             ON CONFLICT (workspace_id, page_id, block_id) DO UPDATE
                 SET content_hash = excluded.content_hash, config = excluded.config,
                     tsv = excluded.tsv, updated_at = now()",
        )
        .bind(ws)
        .bind(page)
        .bind(block)
        .bind(h)
        .bind(&config.text_config)
        .bind(text)
        .execute(&mut *tx)
        .await?;
    }
    let gone: Vec<Key> = existing
        .keys()
        .filter(|k| !wanted.contains_key(k))
        .copied()
        .collect();
    if !gone.is_empty() {
        let (pages, blocks): (Vec<Uuid>, Vec<Uuid>) = gone.iter().copied().unzip();
        for table in ["search_blocks", "search_embeddings"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE workspace_id = $1
                 AND (page_id, block_id) IN (SELECT * FROM unnest($2::uuid[], $3::uuid[]))"
            )))
            .bind(ws)
            .bind(&pages)
            .bind(&blocks)
            .execute(&mut *tx)
            .await?;
        }
    }
    if titles {
        // Pages no longer in the tree (deleted, or in the trash): everything indexed for them
        // goes. Pages of the workspace's other trees are those trees' to index.
        let live: Vec<Uuid> = wanted.keys().map(|(p, _)| *p).collect();
        for table in ["search_blocks", "search_embeddings"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE workspace_id = $1 AND NOT (page_id = ANY($2))
                   AND (CASE WHEN $3::uuid IS NULL
                        THEN page_id NOT IN (SELECT id FROM documents WHERE tree_id IS NOT NULL
                                               AND workspace_id = $1)
                        ELSE page_id IN (SELECT id FROM documents WHERE tree_id = $3) END)"
            )))
            .bind(ws)
            .bind(&live)
            .bind(tree)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;

    if let Some(embedder) = state.embedder() {
        // Vectors another model made for these blocks (another node, mid-rollout, or before a
        // restart dropped them all) can't be compared with this model's.
        let mut tx = state.db().as_system().await?;
        sqlx::query(
            "DELETE FROM search_embeddings WHERE workspace_id = $1 AND model <> $5
               AND (CASE WHEN $2 THEN block_id = $3 ELSE page_id = $4 AND block_id <> $3 END)",
        )
        .bind(ws)
        .bind(titles)
        .bind(TITLE_BLOCK)
        .bind(doc)
        .bind(embedder.model_id())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        embed(state, embedder, ws, doc, titles, &wanted).await?;
    }
    Ok(())
}

/// Embeds the rows whose text has no vector from the current model yet.
async fn embed(
    state: &AppState,
    embedder: &super::Embedder,
    ws: Uuid,
    doc: Uuid,
    titles: bool,
    wanted: &HashMap<Key, (String, Vec<u8>)>,
) -> anyhow::Result<()> {
    let model = embedder.model_id().to_owned();
    let mut tx = state.db().as_system().await?;
    let have: Vec<(Uuid, Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT page_id, block_id, content_hash FROM search_embeddings
         WHERE workspace_id = $1 AND model = $5
           AND (CASE WHEN $2 THEN block_id = $3 ELSE page_id = $4 AND block_id <> $3 END)",
    )
    .bind(ws)
    .bind(titles)
    .bind(TITLE_BLOCK)
    .bind(doc)
    .bind(&model)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let have: HashSet<(Uuid, Uuid, Vec<u8>)> = have.into_iter().collect();
    let todo: Vec<(&Key, &(String, Vec<u8>))> = wanted
        .iter()
        .filter(|((p, b), (_, h))| !have.contains(&(*p, *b, h.clone())))
        .collect();
    let batch = state
        .config()
        .search
        .embeddings
        .as_ref()
        .map_or(64, |e| e.batch);
    for chunk in todo.chunks(batch) {
        let texts: Vec<String> = chunk.iter().map(|(_, (t, _))| t.clone()).collect();
        let call = crate::ask::audit::Call {
            workspace: Some(ws),
            user: None,
            feature: "index",
            provider: embedder.provider(),
            model: &model,
            blocks: serde_json::json!([doc]),
            items: texts.len(),
            chars: texts.iter().map(|t| t.chars().count()).sum(),
        };
        let vectors = match embedder.embed(&texts).await {
            Ok(v) => {
                crate::ask::audit::record(state, &call, "ok").await;
                v
            }
            Err(e) => {
                crate::ask::audit::record(state, &call, crate::ask::audit::outcome_of(&e)).await;
                return Err(e.into());
            }
        };
        if let Some(first) = vectors.first() {
            ensure_ann_index(state, embedder, &model, first.len()).await;
        }
        let mut tx = state.db().as_system().await?;
        // The provider took its time: the document may have been encrypted, or deleted, since.
        if !still_readable(&mut tx, doc).await? {
            return Ok(());
        }
        for (((page, block), (_, h)), v) in chunk.iter().zip(vectors) {
            let Some(literal) = vector_literal(&v) else {
                tracing::warn!(%page, %block, "the embedding model returned a vector that isn't finite");
                continue;
            };
            sqlx::query(
                "INSERT INTO search_embeddings
                     (workspace_id, page_id, block_id, model, content_hash, embedding)
                 VALUES ($1, $2, $3, $4, $5, $6::vector)
                 ON CONFLICT (workspace_id, page_id, block_id, model) DO UPDATE
                     SET content_hash = excluded.content_hash, embedding = excluded.embedding,
                         updated_at = now()",
            )
            .bind(ws)
            .bind(page)
            .bind(block)
            .bind(&model)
            .bind(h)
            .bind(literal)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

/// An HNSW index for this model's vectors. pgvector indexes vectors of one size, so it's a
/// partial index per model on the vectors cast to that size; searches use the same expression.
async fn ensure_ann_index(state: &AppState, embedder: &super::Embedder, model: &str, dims: usize) {
    if embedder.ann_index.load(Ordering::Relaxed) || dims == 0 || dims > 2000 {
        // pgvector's HNSW takes up to 2,000 dimensions; beyond that, searches scan.
        return;
    }
    let name = format!(
        "search_embeddings_hnsw_{}",
        &blake3::hash(format!("{model}/{dims}").as_bytes()).to_hex()[..12]
    );
    let sql = format!(
        "CREATE INDEX IF NOT EXISTS {name} ON search_embeddings
         USING hnsw ((embedding::vector({dims})) vector_cosine_ops) WHERE model = {}",
        quote_literal(model)
    );
    match sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(state.db().pool())
        .await
    {
        Ok(_) => embedder.ann_index.store(true, Ordering::Relaxed),
        Err(error) => tracing::warn!(%error, model, "making the vector index"),
    }
}

/// A SQL string literal.
pub(super) fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use drusite_model::database::{PropertyDef, PropertyKind};

    use super::*;

    /// A workspace anyone can make holds whatever they put in it. It's indexed without what can't
    /// be computed, and again after every restart, so it must not take the server down.
    #[test]
    fn a_database_that_asks_for_too_much_is_indexed_by_the_rest() {
        let mut ws = Workspace::create().unwrap();
        let db = ws.create_database(None, "Rows", false).unwrap().0.id();
        let mega = "repeat(repeat(\"x\", 1000), 1000)";
        let deep = format!("{}1{}", "(".repeat(20_000), ")".repeat(20_000));
        let long = format!("1{}", "+1".repeat(500_000));
        for (name, expression) in [
            ("Replaced", format!("replaceAll({mega}, \"x\", {mega})")),
            ("Joined", format!("join(split({mega}, \"\"), {mega})")),
            (
                "Doubled",
                format!(
                    "lets(a, {mega}, b, a+a, c, b+b, d, c+c, e, d+d, f, e+e, g, f+f, h, g+g, h+h)"
                ),
            ),
            (
                "Mapped",
                format!("map(split(repeat(\"x\", 10000), \"\"), {mega})"),
            ),
            ("Long", mega.to_owned()),
            ("Deep", deep),
            ("Chain", long),
            ("Far", "dateAdd(now(), 1e300, \"weeks\")".to_owned()),
            ("Sum", "1 + 2".to_owned()),
        ] {
            let def = PropertyDef {
                id: name.to_lowercase(),
                name: name.to_owned(),
                kind: PropertyKind::Formula { expression },
                options: Vec::new(),
                position: 1.0,
                description: None,
            };
            ws.put_property(db, &def).unwrap();
        }
        let rows: Vec<_> = (0..200)
            .map(|i| ws.create_page(Some(db), &format!("Row {i}")).unwrap().id())
            .collect();
        // On as much stack as a worker thread of the server has.
        let values = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || row_values(&ws).unwrap())
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(values[&rows[0]], "Sum: 3");
        assert!(values.values().map(String::len).sum::<usize>() < 10_000);
    }
}
