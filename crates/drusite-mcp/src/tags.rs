// SPDX-License-Identifier: AGPL-3.0-or-later

//! Tags for agents: which there are, putting them on pages, and finding pages by them.

use std::collections::BTreeMap;

use drusite_crdt::PageNode;
use drusite_model::tag::{clean_tag, has_all, tag_key};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::tools::{Tools, quote};
use crate::{Notes, ToolError, ToolResult};

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ListTags {
    /// The workspace's ID; leave it out when there is one.
    pub(crate) workspace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetPageTags {
    /// The page's ID.
    pub(crate) page: String,
    /// Every tag the page should have: those left out come off, and an empty list takes them
    /// all off. A name no page has yet makes a new tag.
    pub(crate) tags: Vec<String>,
}

/// The pages of `nodes` that have every one of `tags`, the newest first.
pub(crate) fn tagged<'a>(nodes: &'a [PageNode], tags: &[String]) -> Vec<&'a PageNode> {
    let mut found: Vec<&PageNode> = nodes.iter().filter(|n| has_all(&n.tags, tags)).collect();
    found.sort_by_key(|n| std::cmp::Reverse(n.id));
    found
}

impl<N: Notes> Tools<'_, N> {
    pub(crate) async fn list_tags(&self, a: ListTags) -> ToolResult<String> {
        let info = self.pick(a.workspace.as_deref()).await?;
        let ws = self.notes.workspace(self.agent, info.id).await?;
        let nodes = ws.pages()?;
        let mut tags: BTreeMap<String, (&str, usize)> = BTreeMap::new();
        for t in nodes.iter().flat_map(|n| &n.tags) {
            tags.entry(tag_key(&t.name)).or_insert((&t.name, 0)).1 += 1;
        }
        if tags.is_empty() {
            return Ok("No page has a tag.".to_owned());
        }
        Ok(tags
            .into_values()
            .map(|(name, n)| format!("- {name} ({n} page{})\n", if n == 1 { "" } else { "s" }))
            .collect())
    }

    pub(crate) async fn set_page_tags(&self, a: SetPageTags) -> ToolResult<String> {
        if let Some(bad) = a.tags.iter().find(|t| clean_tag(t).is_none()) {
            return Err(ToolError::Invalid(format!(
                "{} isn't a tag's name",
                quote(bad)
            )));
        }
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let before = at.ws.version();
        at.ws.set_tags(at.node.id, &a.tags)?;
        let title = quote(&at.node.title);
        let now = at.ws.tags(at.node.id)?;
        let summary = if now.is_empty() {
            format!("Took the tags off {title}")
        } else {
            format!("Tagged {title} {}", now.join(", "))
        };
        self.commit_workspace(at.info.id, at.ws, &before, "set_page_tags", summary)
            .await
    }
}
