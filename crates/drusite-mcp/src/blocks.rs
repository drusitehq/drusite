// SPDX-License-Identifier: AGPL-3.0-or-later

//! Editing part of a page: adding blocks at a place, replacing some, a section under a heading,
//! or taking some out, by the block references read_page gives. The rest of the page isn't
//! touched, so an agent needn't send the whole page back as update_page takes it.

use drusite_crdt::merge::{self, Wanted};
use drusite_markdown::decode_block_id;
use drusite_model::{Block, BlockId, BlockKind, PageKind};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::markdown;
use crate::tools::{Tools, quote};
use crate::{Activity, Change, Effect, Notes, ToolError, ToolResult};

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct InsertBlocks {
    /// The page's ID.
    pub(crate) page: String,
    /// What to add, as Markdown. A GFM pipe table makes a table block.
    pub(crate) markdown: String,
    /// The block to add it after, by its reference from read_page (`^01J…`, with or without the
    /// `^`), or "start" for the top of the page. Leave it out to add at the end.
    pub(crate) after: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReplaceBlocks {
    /// The page's ID.
    pub(crate) page: String,
    /// The first block to replace, by its reference from read_page.
    pub(crate) from: String,
    /// The last block to replace (the same as `from`, or after it); just `from` if left out.
    pub(crate) to: Option<String>,
    /// What goes in their place, as Markdown. Blocks in it that keep a reference (` ^01J…`) keep
    /// their identity; empty takes the blocks out. A GFM pipe table makes a table block.
    pub(crate) markdown: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReplaceSection {
    /// The page's ID.
    pub(crate) page: String,
    /// The section's heading: its reference from read_page, or its text ("Next steps").
    pub(crate) heading: String,
    /// The section's new content, as Markdown: everything under the heading, up to the next
    /// heading of the same or a higher level. A GFM pipe table makes a table block.
    pub(crate) markdown: String,
    /// Replace the heading too (the Markdown then starts with the new heading); false if left
    /// out.
    #[serde(default)]
    pub(crate) include_heading: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DeleteBlocks {
    /// The page's ID.
    pub(crate) page: String,
    /// The blocks to take out, by their references from read_page.
    pub(crate) blocks: Vec<String>,
}

fn block_ref(s: &str) -> ToolResult<BlockId> {
    let t = s.trim().trim_start_matches('^');
    decode_block_id(t).ok_or_else(|| {
        ToolError::Invalid(format!(
            "{s:?} isn't a block reference (read_page shows them, as ^01J…)"
        ))
    })
}

fn index_of(blocks: &[Block], id: BlockId) -> ToolResult<usize> {
    blocks.iter().position(|b| b.id == id).ok_or_else(|| {
        ToolError::NotFound("that block isn't on the page (read it again)".to_owned())
    })
}

fn kept(b: &Block) -> Wanted {
    Wanted {
        style: None,
        id: Some(b.id),
        kind: b.kind.clone(),
        indent: b.indent,
        spans: b.spans.clone(),
    }
}

fn level(kind: &BlockKind) -> Option<u8> {
    match kind {
        BlockKind::Heading { level } => Some(level.number()),
        _ => None,
    }
}

impl<N: Notes> Tools<'_, N> {
    /// Makes a page's blocks `wanted` and saves it, recorded as `tool` did `summary`.
    async fn edit_blocks(
        &self,
        page: &str,
        tool: &str,
        edit: impl FnOnce(&[Block]) -> ToolResult<(Vec<Wanted>, String)>,
    ) -> ToolResult<String> {
        let mut at = self.locate(page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        if matches!(at.node.kind, PageKind::Database | PageKind::Canvas) {
            return Err(ToolError::Invalid(format!(
                "that page is a {}; it has no blocks to edit",
                if at.node.kind == PageKind::Database {
                    "database"
                } else {
                    "canvas"
                }
            )));
        }
        let mut doc = self.notes.page(self.agent, at.info.id, at.node.id).await?;
        let blocks = doc.blocks()?;
        let (mut wanted, what) = edit(&blocks)?;
        if wanted.is_empty() {
            wanted.push(Wanted {
                style: None,
                id: None,
                kind: BlockKind::Paragraph,
                indent: 0,
                spans: Vec::new(),
            });
        }
        let before = doc.version();
        merge::apply(&mut doc, &wanted)?;
        let after = doc.version();
        if after == before {
            return Ok("Nothing changed: the page already says that.".to_owned());
        }
        let summary = format!("{what} in {}", quote(&at.node.title));
        let mut change = Change {
            pages: vec![(at.node.id, doc.export_updates(&before)?)],
            ..Change::default()
        };
        let mut effects = vec![Effect::Page {
            page: at.node.id,
            before: before.encode(),
            after: after.encode(),
        }];
        self.touch_content(&mut at.ws, at.node.id, &mut change, &mut effects)?;
        let activity = Activity {
            tool: tool.to_owned(),
            summary: summary.clone(),
            effects,
        };
        self.notes
            .commit(self.agent, at.info.id, change, activity)
            .await?;
        Ok(format!("{summary}."))
    }

    pub(crate) async fn insert_blocks(&self, a: InsertBlocks) -> ToolResult<String> {
        let after = match a.after.as_deref().map(str::trim) {
            None | Some("" | "end") => None,
            Some("start") => Some(None),
            Some(s) => Some(Some(block_ref(s)?)),
        };
        self.edit_blocks(&a.page, "insert_blocks", |blocks| {
            let read = markdown::read(&a.markdown, blocks);
            let new: Vec<Wanted> = markdown::wanted(&read)
                .into_iter()
                .map(|mut w| {
                    w.id = None;
                    w
                })
                .collect();
            if new.is_empty() {
                return Err(ToolError::Invalid("there is nothing to add".to_owned()));
            }
            let mut wanted: Vec<Wanted> = blocks.iter().map(kept).collect();
            // A page that is one empty paragraph is filled, not added to.
            let blank =
                blocks.len() == 1 && crate::tools::is_blank(&blocks[0].kind, &blocks[0].spans);
            let at = match after {
                _ if blank => {
                    wanted.clear();
                    0
                }
                None => wanted.len(),
                Some(None) => 0,
                Some(Some(id)) => index_of(blocks, id)? + 1,
            };
            let n = new.len();
            wanted.splice(at..at, new);
            Ok((
                wanted,
                if n == 1 {
                    "Added a block".to_owned()
                } else {
                    format!("Added {n} blocks")
                },
            ))
        })
        .await
    }

    pub(crate) async fn replace_blocks(&self, a: ReplaceBlocks) -> ToolResult<String> {
        let from = block_ref(&a.from)?;
        let to = a.to.as_deref().map(block_ref).transpose()?.unwrap_or(from);
        self.edit_blocks(&a.page, "replace_blocks", |blocks| {
            let (i, j) = (index_of(blocks, from)?, index_of(blocks, to)?);
            if j < i {
                return Err(ToolError::Invalid(
                    "`to` comes before `from` on the page".to_owned(),
                ));
            }
            let read = markdown::read(&a.markdown, blocks);
            let new = markdown::wanted(&read);
            let n = j - i + 1;
            let mut wanted: Vec<Wanted> = blocks.iter().map(kept).collect();
            wanted.splice(i..=j, new);
            Ok((
                wanted,
                if n == 1 {
                    "Replaced a block".to_owned()
                } else {
                    format!("Replaced {n} blocks")
                },
            ))
        })
        .await
    }

    pub(crate) async fn replace_section(&self, a: ReplaceSection) -> ToolResult<String> {
        self.edit_blocks(&a.page, "replace_section", |blocks| {
            let wanted_heading = a.heading.trim();
            let i = match block_ref(wanted_heading) {
                Ok(id) => index_of(blocks, id)?,
                Err(_) => {
                    let name = wanted_heading.trim_start_matches('#').trim();
                    blocks
                        .iter()
                        .position(|b| {
                            level(&b.kind).is_some()
                                && b.spans
                                    .iter()
                                    .map(|s| s.text.as_str())
                                    .collect::<String>()
                                    .trim()
                                    .eq_ignore_ascii_case(name)
                        })
                        .ok_or_else(|| {
                            ToolError::NotFound(format!("no heading {} on the page", quote(name)))
                        })?
                }
            };
            let Some(top) = level(&blocks[i].kind) else {
                return Err(ToolError::Invalid("that block isn't a heading".to_owned()));
            };
            let end = blocks[i + 1..]
                .iter()
                .position(|b| level(&b.kind).is_some_and(|l| l <= top))
                .map_or(blocks.len(), |k| i + 1 + k);
            let read = markdown::read(&a.markdown, blocks);
            let new = markdown::wanted(&read);
            let start = if a.include_heading { i } else { i + 1 };
            let mut wanted: Vec<Wanted> = blocks.iter().map(kept).collect();
            wanted.splice(start..end, new);
            let name: String = blocks[i].spans.iter().map(|s| s.text.as_str()).collect();
            Ok((
                wanted,
                format!("Rewrote the section {}", quote(name.trim())),
            ))
        })
        .await
    }

    pub(crate) async fn delete_blocks(&self, a: DeleteBlocks) -> ToolResult<String> {
        if a.blocks.is_empty() {
            return Err(ToolError::Invalid("name the blocks to take out".to_owned()));
        }
        let ids = a
            .blocks
            .iter()
            .map(|b| block_ref(b))
            .collect::<ToolResult<Vec<_>>>()?;
        self.edit_blocks(&a.page, "delete_blocks", |blocks| {
            for id in &ids {
                index_of(blocks, *id)?;
            }
            let wanted = blocks
                .iter()
                .filter(|b| !ids.contains(&b.id))
                .map(kept)
                .collect();
            let n = ids.len();
            Ok((
                wanted,
                if n == 1 {
                    "Took out a block".to_owned()
                } else {
                    format!("Took out {n} blocks")
                },
            ))
        })
        .await
    }
}
