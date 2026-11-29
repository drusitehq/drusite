// SPDX-License-Identifier: AGPL-3.0-or-later

//! A published page of an end-to-end encrypted workspace, as its device sends it to be served
//! (docs/phase11.md §6, "Publish to web"): the server can't read the workspace, so the device
//! sends a readable copy of just what the link shows, and the server renders that.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::journal::{PageKind, Property};
use crate::{Block, PageId};

/// What one link shows: its page, and its subpages when the link includes them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PublishedCopy {
    /// The page and, when the link includes them, every page below it that isn't in the trash.
    pub nodes: Vec<CopyNode>,
    /// The blocks and shapes of each page in `nodes`.
    pub pages: Vec<CopyPage>,
    /// The page is in the trash: off the web until it's restored.
    pub trashed: bool,
}

/// A page's place under the link, as the workspace tree has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CopyNode {
    pub id: PageId,
    pub parent: Option<PageId>,
    pub title: String,
    pub children: Vec<PageId>,
    pub kind: PageKind,
    pub properties: Vec<Property>,
}

/// A page's content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CopyPage {
    pub id: PageId,
    pub blocks: Vec<Block>,
    pub shapes: Vec<crate::canvas::Shape>,
}
