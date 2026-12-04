// SPDX-License-Identifier: AGPL-3.0-or-later

//! Search by meaning on the device, for end-to-end encrypted workspaces (docs/phase11.md §6.1).
//!
//! The server can't read the blocks, so it can't make their vectors. Each device makes its own
//! with the embedding model chosen in Settings → AI, in the background, and keeps them in the
//! encrypted store: one int8 vector per block (and one per page title), with a hash of the text it
//! was made from, so only what changed is made again. Searching compares every vector with the
//! question's, brute force: 50,000 blocks is a few million multiply-adds.
//!
//! What calls the model is the app's, not the core's: [`Core::vectors_wanted`] says what needs a
//! vector, the app has the model make them, and [`Core::vectors_made`] keeps them.

use std::collections::{HashMap, HashSet};

use drusite_model::{BlockId, BlockKind, PageId};

use crate::api::{ApiError, ErrorCode};
use crate::engine::Core;

/// How a page's title is named among its blocks.
const TITLE: &str = "title";
/// A block's text is cut to this many characters before it's embedded.
const MAX_CHARS: usize = 2_000;
/// Hash bytes kept per vector: enough to tell a changed text.
const HASH_BYTES: usize = 16;

/// A text that needs a vector.
#[derive(Debug, Clone)]
pub struct VectorJob {
    pub page: PageId,
    /// None for the page's title.
    pub block: Option<BlockId>,
    pub text: String,
    hash: Vec<u8>,
}

fn storage(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Storage, e.to_string())
}

fn hash(text: &str) -> Vec<u8> {
    blake3::hash(text.as_bytes()).as_bytes()[..HASH_BYTES].to_vec()
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_CHARS).collect()
}

/// A vector as kept: scaled to length one, then each part to -127..=127. Returns the scale that
/// turns the bytes back into the unit vector's parts.
pub(crate) fn quantise(v: &[f32]) -> (f32, Vec<u8>) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return (0.0, vec![0; v.len()]);
    }
    let max = v.iter().fold(0.0_f32, |m, x| m.max((x / norm).abs()));
    let scale = if max == 0.0 { 0.0 } else { max / 127.0 };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let data = v
        .iter()
        .map(|x| {
            let q = if scale == 0.0 {
                0.0
            } else {
                (x / norm / scale).round()
            };
            (q.clamp(-127.0, 127.0) as i8).cast_unsigned()
        })
        .collect();
    (scale, data)
}

/// The cosine similarity of a kept vector and a unit-length query.
fn similarity(scale: f32, data: &[u8], query: &[f32]) -> f32 {
    if data.len() != query.len() {
        return f32::MIN;
    }
    let dot: f32 = data
        .iter()
        .zip(query)
        .map(|(b, q)| f32::from(b.cast_signed()) * q)
        .sum();
    dot * scale
}

impl Core {
    /// Texts of the open workspace that need a vector from `model` (as the app names it, the
    /// same name every time for the same vector space), at most `max`. Empty when all have one,
    /// and always in a standard workspace, whose vectors the server makes.
    pub fn vectors_wanted(&mut self, model: &str, max: usize) -> Result<Vec<VectorJob>, ApiError> {
        if !self.encrypted_here() {
            return Ok(Vec::new());
        }
        let ws = self.workspace.id().to_string();
        let pages = self.workspace.pages()?;
        let titles: HashMap<PageId, String> =
            pages.iter().map(|p| (p.id, p.title.clone())).collect();
        // Pages gone, or retitled since they were checked.
        self.search
            .vectors_checked
            .retain(|p, t| titles.get(p) == Some(t));
        for gone in self.store.vector_pages(&ws).map_err(storage)? {
            if gone
                .parse::<PageId>()
                .is_ok_and(|p| !titles.contains_key(&p))
            {
                self.store
                    .drop_vectors(&ws, &gone, &HashSet::new())
                    .map_err(storage)?;
            }
        }
        let mut jobs = Vec::new();
        for node in &pages {
            if jobs.len() >= max {
                break;
            }
            if self.search.vectors_checked.contains_key(&node.id)
                || self.workspace.is_trashed(node.id).unwrap_or(true)
            {
                continue;
            }
            let blocks = match self.open.get(&node.id) {
                Some(open) => open.page.blocks(),
                None => match self.store.load_page(node.id) {
                    Ok((p, _)) => p.blocks(),
                    // Not here yet: next time.
                    Err(_) => continue,
                },
            }?;
            let mut texts: Vec<(Option<BlockId>, String)> = Vec::new();
            if !node.title.trim().is_empty() {
                texts.push((None, cut(&node.title)));
            }
            for b in blocks {
                if matches!(b.kind, BlockKind::Divider | BlockKind::Query { .. }) {
                    continue;
                }
                let text = b.text_with(|p| self.mention_title(p));
                if !text.trim().is_empty() {
                    texts.push((Some(b.id), cut(&text)));
                }
            }
            let page = node.id.to_string();
            let have = self
                .store
                .vector_hashes(&ws, model, &page)
                .map_err(storage)?;
            let keep: HashSet<String> = texts
                .iter()
                .map(|(b, _)| b.map_or_else(|| TITLE.to_owned(), |b| b.to_string()))
                .collect();
            if have.keys().any(|b| !keep.contains(b)) {
                self.store
                    .drop_vectors(&ws, &page, &keep)
                    .map_err(storage)?;
            }
            let before = jobs.len();
            for (block, text) in texts {
                let name = block.map_or_else(|| TITLE.to_owned(), |b| b.to_string());
                let h = hash(&text);
                if have.get(&name) != Some(&h) {
                    jobs.push(VectorJob {
                        page: node.id,
                        block,
                        text,
                        hash: h,
                    });
                }
            }
            // Checked once nothing on it needs a vector: after `vectors_made`, the next look.
            if jobs.len() == before {
                self.search
                    .vectors_checked
                    .insert(node.id, node.title.clone());
            }
        }
        jobs.truncate(max);
        Ok(jobs)
    }

    /// Keeps the vectors `model` made for `jobs`, in order.
    pub fn vectors_made(
        &mut self,
        model: &str,
        jobs: &[VectorJob],
        vectors: &[Vec<f32>],
    ) -> Result<(), ApiError> {
        if jobs.len() != vectors.len() {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "the embedding model answered for a different number of texts",
            ));
        }
        let ws = self.workspace.id().to_string();
        let rows: Vec<crate::store::VectorRow> = jobs
            .iter()
            .zip(vectors)
            .map(|(j, v)| {
                let (scale, data) = quantise(v);
                (
                    j.page.to_string(),
                    j.block.map_or_else(|| TITLE.to_owned(), |b| b.to_string()),
                    j.hash.clone(),
                    scale,
                    data,
                )
            })
            .collect();
        self.store.put_vectors(&ws, model, &rows).map_err(storage)
    }

    /// Blocks close in meaning to `query` (a vector from `model`), best first, at most `depth`,
    /// those at least `min_similarity` alike. A title stands for its page (block None).
    pub fn by_meaning(
        &self,
        model: &str,
        query: &[f32],
        depth: usize,
        min_similarity: f32,
    ) -> Result<Vec<(PageId, Option<BlockId>)>, ApiError> {
        let norm = query.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm == 0.0 || !norm.is_finite() {
            return Ok(Vec::new());
        }
        let unit: Vec<f32> = query.iter().map(|x| x / norm).collect();
        let ws = self.workspace.id().to_string();
        let mut found: Vec<(f32, String, String)> = Vec::new();
        self.store
            .each_vector(&ws, model, |page, block, scale, data| {
                let s = similarity(scale, data, &unit);
                if s >= min_similarity {
                    found.push((s, page.to_owned(), block.to_owned()));
                }
            })
            .map_err(storage)?;
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        Ok(found
            .into_iter()
            .filter_map(|(_, page, block)| {
                let page = page.parse().ok()?;
                let block = if block == TITLE {
                    None
                } else {
                    Some(block.parse().ok()?)
                };
                Some((page, block))
            })
            .take(depth)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn int8_vectors_keep_their_cosine() {
        let a = [0.3_f32, -1.2, 0.05, 2.0, 0.0, -0.7];
        let b = [0.25_f32, -1.0, 0.1, 1.8, 0.2, -0.9];
        let exact = {
            let dot: f32 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
            let n = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
            dot / n(&a) / n(&b)
        };
        let (scale, data) = quantise(&a);
        let nb = b.iter().map(|x| x * x).sum::<f32>().sqrt();
        let unit: Vec<f32> = b.iter().map(|x| x / nb).collect();
        assert!((similarity(scale, &data, &unit) - exact).abs() < 0.01);
        assert_eq!(quantise(&[0.0, 0.0]).1, [0, 0]);
        assert_eq!(similarity(scale, &data, &unit[..3]), f32::MIN);
    }
}
