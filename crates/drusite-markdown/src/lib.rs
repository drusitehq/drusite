// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pages as Markdown, and Markdown as pages: the dialect the Markdown bridge writes and reads,
//! and what importing a folder of notes reads.
//!
//! A page written here and read back is the same page: the same blocks, with the same IDs,
//! kinds, nesting and formatting. That rests on a few conventions, each one there because a
//! property test found the case:
//!
//! - **Every block ends with its ID** as an Obsidian block reference, ` ^id`, or on a line of
//!   its own after a block that can't hold one (code, a divider, a filter). Obsidian links to
//!   blocks the same way, and other tools show it as plain text.
//! - **Nesting** follows Markdown where it can: under a list item by indenting, under a quote,
//!   callout or toggle inside the `>`. A block nested under one that Markdown can't nest under
//!   (a paragraph, say) is written at the top level after `<!-- indent N -->`.
//! - **Escapes** for text Markdown would otherwise read as syntax, `<br>` for a line break inside
//!   a block, `&#32;` for spaces at a block's edges, and `<b>`/`<i>` for emphasis that
//!   CommonMark's rules won't close. Ordinary prose needs none of them.
//! - **Callouts and toggles** are Obsidian callouts: `> [!tip] text`, `> [!toggle]- text`.
//!   **Filter blocks** are fenced as `drusite-query`. **Attachments** are images, `![caption](file)`.
//! - **A block showing another page** (a subpage, or a link to a page) is an embed of that page,
//!   `![Title](page)`, as Obsidian embeds a note. **A mention** of a page is a link titled
//!   `mention`, `[Title](page "mention")`: it reads back as the mention, whatever the text says.
//! - **A table** is a GFM pipe table, its first row the header; `<!-- table no-header-row
//!   header-column fit-width widths=120,0,200 -->` before it says when that isn't so (the
//!   widths are its resized columns', in pixels; 0 is the default). Every `|` in a cell is escaped, code
//!   and link addresses included, as GFM splits rows before reading them.
//! - **Page facts** go in YAML frontmatter: the page's properties by name, and `drusite-id`,
//!   `drusite-kind` and `drusite-title` (when the file name can't carry the title).
//!
//! Hand-written Markdown is a bigger language than a page. Reading it keeps everything as text
//! somewhere; what has no block of its own (footnotes, headings below level 3, a table's
//! column alignment) is flattened, as listed on [`read`].

mod front;
mod ids;
mod read;
mod write;

use drusite_model::{BlockId, BlockKind, PageId, Span};

pub use front::{
    Frontmatter, SchemaFile, SchemaProperty, SchemaView, read_schema, split_frontmatter,
};
pub use ids::{decode_block_id, encode_block_id};
pub use read::{normalise_spans, read};
pub use write::write;

/// A block as a file holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct MdBlock {
    /// The block reference at its end, if it had one.
    pub id: Option<BlockRef>,
    pub kind: BlockKind,
    pub indent: u8,
    pub spans: Vec<Span>,
}

impl MdBlock {
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

/// A block reference (`^ref`) as written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BlockRef {
    /// One of Drusite's own block IDs.
    Block(BlockId),
    /// Any other, such as one Obsidian made (`^37066d`): kept so links to it can be resolved.
    Other(String),
}

/// A page read from a file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MdPage {
    pub front: Frontmatter,
    pub blocks: Vec<MdBlock>,
}

/// What links and attachments become in a file, and what they mean when read back. The
/// default keeps link targets as they are and has no attachments.
pub trait Resolver {
    /// Where a link mark's `href` points, as written in the file.
    fn link_out(&self, href: &str) -> String {
        href.to_owned()
    }

    /// The `href` for a link in the file: an ordinary one (`[text](dest)`) or a wikilink
    /// (`[[dest]]`, `dest` being what's inside, before any `|`).
    fn link_in(&self, dest: &str, wiki: bool) -> String {
        let _ = wiki;
        dest.to_owned()
    }

    /// Where an attachment is, as written in the file.
    fn attachment_out(&self, blob: &str, name: &str) -> String {
        let _ = blob;
        name.to_owned()
    }

    /// The attachment an embedded file is (`![..](dest)` or `![[dest]]`), if it is one; an
    /// embed that isn't stays a link in the text.
    fn attachment_in(&self, dest: &str, wiki: bool) -> Option<BlockKind> {
        let _ = (dest, wiki);
        None
    }

    /// Whether each block carries its ID (`^id`), so edits to the file land on the same
    /// blocks. An export that's never read back leaves them out.
    fn block_ids(&self) -> bool {
        true
    }

    /// A page's title, for a block showing the page or a mention of it; `None` when it isn't
    /// known here (written as "Untitled").
    fn page_title(&self, page: PageId) -> Option<String> {
        let _ = page;
        None
    }
}

/// The resolver that changes nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct Plain;

impl Resolver for Plain {}

/// A caption as one word, for a code fence's info or a table's `<!-- table … -->`: what would
/// end the word or the comment (spaces, `>`, a backtick) and `%` itself are written `%XX`.
pub(crate) fn caption_word(caption: &str) -> String {
    let mut out = String::with_capacity(caption.len());
    for c in caption.chars() {
        if c.is_whitespace() || matches!(c, '%' | '>' | '`' | '-') {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A caption read back from [`caption_word`]'s word.
pub(crate) fn caption_from(word: &str) -> String {
    let bytes = word.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod caption_tests {
    #[test]
    fn a_caption_is_one_word_and_back() {
        for c in [
            "Sales by month",
            "a -->b `x` 100% ✓",
            "",
            "tabs\tand\nlines",
        ] {
            let w = super::caption_word(c);
            assert!(!w.contains(char::is_whitespace) && !w.contains("-->") && !w.contains('`'));
            assert_eq!(super::caption_from(&w), c);
        }
    }
}
