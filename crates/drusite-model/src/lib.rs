// SPDX-License-Identifier: AGPL-3.0-or-later

//! Drusite's data model, independent of how it is stored: IDs, the block kinds a page is made
//! of, inline formatting, and the schema version.
//!
//! `drusite-crdt` stores this model in Loro documents; the Core API, the editor and the Markdown
//! bridge all speak it.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

pub mod ask;
pub mod canvas;
pub mod database;
pub mod journal;
pub mod meeting;
pub mod own;
pub mod published;
pub mod search;
pub mod table;
pub mod tag;
pub use canvas::CANVAS_SCHEMA;
pub use journal::{
    Comparison, Condition, Day, DayError, Mood, PageKind, PageQuery, Property, PropertyValue, Sort,
};

/// The version of the page and workspace document layout. Stored in every document, so a newer
/// build can migrate an older document and an older build can refuse a newer one.
pub const SCHEMA_VERSION: u32 = 1;

/// How deep blocks can nest (list items, toggle children). Deeper indents are clamped.
pub const MAX_INDENT: u8 = 8;

/// A hash of `parts` in order, each with its length, so no two lists run together.
pub fn derive(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_derive_key("drusite 2026-12-23 the same thing on every device");
    for p in parts {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
    }
    *h.finalize().as_bytes()
}

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// Serialized as the UUID's hyphenated string.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// A new ID: a UUIDv7, so IDs sort by creation time.
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The ID every device works out alike from `parts`: what two devices make for the
            /// same thing without having heard of each other is then one thing. It sorts as
            /// one made at `ms` (Unix milliseconds) does.
            pub fn derived(ms: u64, parts: &[&[u8]]) -> Self {
                let hash = derive(parts);
                let mut bytes = [0; 16];
                bytes[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
                bytes[6..].copy_from_slice(&hash[..10]);
                // Version 7, variant 1, as any other.
                bytes[6] = (bytes[6] & 0x0f) | 0x70;
                bytes[8] = (bytes[8] & 0x3f) | 0x80;
                Self(Uuid::from_bytes(bytes))
            }

            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0.hyphenated(), f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0.hyphenated())
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(s: &str) -> Result<Self, IdError> {
                Uuid::parse_str(s).map(Self).map_err(|_| IdError(s.to_owned()))
            }
        }
    };
}

id_type!(
    /// A block, unique across every page and device.
    BlockId
);
id_type!(
    /// A page.
    PageId
);
id_type!(
    /// A workspace: one page tree and the pages in it.
    WorkspaceId
);
id_type!(
    /// A shape on a canvas.
    ShapeId
);
id_type!(
    /// An account on a Drusite server.
    UserId
);
id_type!(
    /// A device signed in to an account: one app install, with its own key.
    DeviceId
);

/// A string that isn't an ID.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an ID: {0:?}")]
pub struct IdError(pub String);

/// Heading levels 1 to 3, as in Notion. Serialized as `"h1"`, `"h2"`, `"h3"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum HeadingLevel {
    H1,
    H2,
    H3,
}

impl HeadingLevel {
    pub const fn number(self) -> u8 {
        match self {
            Self::H1 => 1,
            Self::H2 => 2,
            Self::H3 => 3,
        }
    }

    /// The level for a number, clamped into 1–3.
    pub const fn clamped(n: i64) -> Self {
        match n {
            ..=1 => Self::H1,
            2 => Self::H2,
            _ => Self::H3,
        }
    }
}

/// An encrypted workspace's file as the server stores it: the ID of the sealed bytes, and the
/// key that opens them (base64url). The key is here, inside the encrypted page, so whoever can read
/// the page can read the file, wherever the page moves.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct SealedFile {
    pub id: String,
    pub key: String,
}

/// A file a page shows above its title (an uploaded icon, or a cover image): an attachment of the
/// page's workspace, as an attachment block names one, with its key in an encrypted workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PageFile {
    /// The attachment ID: the BLAKE3 hash of the file.
    pub blob: String,
    pub mime: String,
    /// Its key, in an end-to-end encrypted workspace, so every device can fetch and open it.
    #[serde(default)]
    pub sealed: Option<SealedFile>,
}

/// A page's icon, shown before its title wherever the page is named: an emoji, or an uploaded
/// image.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PageIcon {
    Emoji { emoji: String },
    Image { file: PageFile },
}

/// An icon saved to the workspace's library, for any page or callout of the workspace (Notion's
/// workspace emoji). It lives in the workspace document, so it syncs to every device; its file is
/// an attachment, sealed with a key of its own in an end-to-end encrypted workspace, as a page's
/// uploaded icon is. A page or callout using it keeps a copy of the file's reference, so it still
/// shows after the icon leaves the library.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceIcon {
    /// Its ID in the library.
    pub id: String,
    /// What it's called, unique in the workspace: lowercase letters, digits, `_` and `-`, as
    /// `:name:` finds it.
    pub name: String,
    pub file: PageFile,
}

/// The longest name a workspace icon has.
pub const MAX_ICON_NAME: usize = 40;

/// A workspace icon's name from what someone typed: trimmed, lowercase, spaces as `_`, and only
/// letters, digits, `_` and `-`. An error says what's wrong with it.
pub fn icon_name(raw: &str) -> Result<String, String> {
    let name: String = raw
        .trim()
        .trim_matches(':')
        .chars()
        .map(|c| {
            if c.is_whitespace() {
                '_'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    if name.is_empty() {
        return Err("an icon needs a name".to_owned());
    }
    if name.chars().count() > MAX_ICON_NAME {
        return Err(format!(
            "an icon's name has at most {MAX_ICON_NAME} characters"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err("an icon's name has only letters, digits, _ and -".to_owned());
    }
    Ok(name)
}

/// The most text a page's description keeps.
pub const MAX_DESCRIPTION: usize = 2000;

/// A page's cover: a banner above its title.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PageCover {
    pub image: CoverImage,
    /// Which part of the image shows when the banner is shorter than it, as a percentage of the
    /// way down: 0 its top, 50 its middle, 100 its bottom.
    pub position: u8,
}

/// What a cover shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CoverImage {
    /// One of the app's own gradients, by name (`ui/src/lib/page/covers.ts`); one this build
    /// doesn't know shows as the first.
    Gradient { name: String },
    /// An uploaded image.
    Image { file: PageFile },
}

impl PageIcon {
    /// Refuses what isn't an icon: an emoji must be short text on one line, and an image must
    /// name an attachment.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Self::Emoji { emoji } => {
                let n = emoji.chars().count();
                if n == 0 || n > 16 || emoji.chars().any(char::is_control) || emoji.trim() != emoji
                {
                    return Err("an icon is one emoji".to_owned());
                }
                Ok(())
            }
            Self::Image { file } => file.check(),
        }
    }
}

impl PageCover {
    /// Refuses what isn't a cover, and keeps its position within 0–100.
    pub fn checked(mut self) -> Result<Self, String> {
        self.position = self.position.min(100);
        match &self.image {
            CoverImage::Gradient { name } => {
                if name.is_empty()
                    || name.len() > 40
                    || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    return Err(format!("no cover gradient {name:?}"));
                }
            }
            CoverImage::Image { file } => file.check()?,
        }
        Ok(self)
    }
}

impl PageFile {
    fn check(&self) -> Result<(), String> {
        let hex = self.blob.len() == 64
            && self
                .blob
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex {
            return Err("not an attachment ID".to_owned());
        }
        if !self.mime.starts_with("image/") || self.mime.len() > 100 {
            return Err("an icon or a cover must be an image".to_owned());
        }
        Ok(())
    }
}

/// What a block is. Changing it is an attribute change on the same block, never a new block, so
/// a concurrent edit to the block's text survives.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BlockKind {
    Paragraph,
    Heading {
        level: HeadingLevel,
    },
    Bulleted,
    Numbered,
    Todo {
        checked: bool,
    },
    Quote,
    /// The block's text is the code; inline formatting is ignored. `language` is as typed after
    /// a fence (`sh`, `Rust`); empty means it's detected when shown. `wrap` wraps long lines
    /// where it's shown, rather than scrolling them sideways; it isn't Markdown, so an export
    /// leaves it out.
    Code {
        language: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wrap: bool,
        /// A line under the block saying what it is (Notion's and Flowplan's caption); empty
        /// (and left out) for none.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        #[specta(optional)]
        caption: String,
    },
    /// Has no text of its own; any text it gets (from a concurrent edit) is kept, not shown.
    Divider,
    /// A note set apart, with an icon before it: an emoji (`icon`), or a picture of one's own
    /// (`image`, from the workspace's icon library or uploaded), which wins when there is one.
    /// An app from before pictures shows the emoji, or its default.
    ///
    /// `variant` makes it one of the five kinds GitHub and Obsidian know (Note, Tip, Important,
    /// Warning, Caution): coloured as that kind, titled with its name, and with its symbol when
    /// `icon` is empty. Without one it is the plain callout it always was.
    Callout {
        icon: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(optional)]
        image: Option<PageFile>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(optional)]
        variant: Option<CalloutVariant>,
    },
    /// Its children are the blocks after it with a deeper indent.
    Toggle,
    /// Lists the pages a query matches. `query` is a [`PageQuery`] as JSON; the block has no
    /// text of its own.
    Query {
        query: String,
    },
    /// A database shown inside the page: `database` is a subpage of kind
    /// [`PageKind::Database`], and `view` the view it opens on. No text of its own.
    Database {
        database: PageId,
        view: Option<String>,
    },
    /// A file stored with the workspace: shown inline when it's an image, as a card otherwise.
    /// The block's text is its caption.
    Attachment {
        /// The file's address in the workspace's attachment store (64 hex digits).
        blob: String,
        /// The file's name, with its extension.
        name: String,
        /// Its media type, such as `image/png`.
        mime: String,
        /// Its size in bytes.
        size: u32,
        /// In an end-to-end encrypted workspace: the file as the server stores it, sealed with
        /// a key of its own (docs/phase11.md §7.1). `None` elsewhere.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed: Option<SealedFile>,
    },
    /// One tab of a meeting's notes: Summary, Notes or Transcript. Its children are the blocks
    /// after it with a deeper indent, as a toggle's are; consecutive sections show as tabs. No
    /// text of its own: the tab's name comes from `part`.
    MeetingSection {
        part: MeetingPart,
    },
    /// A canvas shown inside the page: `canvas` is a subpage of kind [`PageKind::Canvas`],
    /// shown whole or fitted to one of its frames, `height` pixels tall. No text of its own.
    Canvas {
        canvas: PageId,
        frame: Option<ShapeId>,
        height: u16,
    },
    /// The text of one shape on a canvas: a note's, a label. Only canvases have these, and the
    /// canvas shows them in their shapes, not as blocks.
    CanvasText {
        shape: ShapeId,
    },
    /// Another page of the workspace, shown as a line with its icon and current title that
    /// opens it. When `page` is a subpage of this one, this is where the subpage sits in the
    /// text (Notion's sub-page and full-page database blocks); otherwise it's a link to it
    /// (Notion's "Link to page"). No text of its own.
    Page {
        page: PageId,
    },
    /// A table of text, as Notion's simple table (not a database): rows of cells, each holding
    /// formatted text. The block's text is the cells, separated as [`table`] describes.
    /// `headerRow` shows the first row as the column headings, `headerColumn` the first
    /// column as the row headings. `fitWidth` stretches it across the page, its columns sharing
    /// the width (`widths` then only weighs them); off (and left out) by default, so an app from before it reads the table as
    /// it always did.
    #[serde(rename_all = "camelCase")]
    Table {
        header_row: bool,
        header_column: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[specta(optional)]
        fit_width: bool,
        /// Its columns' widths in pixels, first to last, where they were resized (by dragging a
        /// column's edge); a column past the end, or at 0, has the default width. Left out when
        /// none was resized.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[specta(optional)]
        widths: Vec<u16>,
        /// A line under the table saying what it shows; empty (and left out) for none.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        #[specta(optional)]
        caption: String,
    },
    /// A formula on a line of its own: its text is the formula, in LaTeX, shown typeset.
    Equation,
    /// One column of a row of columns: consecutive columns at the same indent sit side by side,
    /// each holding the blocks after it with a deeper indent (as a meeting's tabs do). `width`
    /// is its share of the row in percent; 0 shares what the others leave equally. No text of
    /// its own. An app from before columns shows its blocks one under the other.
    Column {
        #[serde(default, skip_serializing_if = "is_zero")]
        #[specta(optional)]
        width: u8,
    },
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// The five kinds of callout GitHub's and Obsidian's Markdown know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CalloutVariant {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutVariant {
    pub const ALL: [Self; 5] = [
        Self::Note,
        Self::Tip,
        Self::Important,
        Self::Warning,
        Self::Caution,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Tip => "tip",
            Self::Important => "important",
            Self::Warning => "warning",
            Self::Caution => "caution",
        }
    }

    /// Its title, as Markdown's alerts write it (`[!NOTE]`).
    pub const fn title(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|v| v.name().eq_ignore_ascii_case(name))
    }
}

/// The colours a block's text or background can take, as Notion's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum Hue {
    Gray,
    Brown,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    Red,
}

impl Hue {
    pub const ALL: [Self; 9] = [
        Self::Gray,
        Self::Brown,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Red,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Gray => "gray",
            Self::Brown => "brown",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::Red => "red",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.name() == name)
    }
}

/// Which way a block's text runs. A block without one follows its first strong letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TextDir {
    Ltr,
    Rtl,
}

impl TextDir {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "ltr" => Some(Self::Ltr),
            "rtl" => Some(Self::Rtl),
            _ => None,
        }
    }
}

/// How a block looks beyond its kind: the colour of its text and of its background, and which
/// way its text runs. Each is set on its own ([`BlockStyle`]'s edits in the core), so two
/// devices changing different ones both win. None of it is Markdown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BlockStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub color: Option<Hue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub background: Option<Hue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub dir: Option<TextDir>,
}

impl BlockStyle {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// The tabs of a meeting's notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MeetingPart {
    Summary,
    Notes,
    Transcript,
}

impl MeetingPart {
    pub const ALL: [Self; 3] = [Self::Summary, Self::Notes, Self::Transcript];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Notes => "notes",
            Self::Transcript => "transcript",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::Notes => "Notes",
            Self::Transcript => "Transcript",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

impl BlockKind {
    /// The name stored in documents and used by the Core API.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Paragraph => "paragraph",
            Self::Heading { .. } => "heading",
            Self::Bulleted => "bulleted",
            Self::Numbered => "numbered",
            Self::Todo { .. } => "todo",
            Self::Quote => "quote",
            Self::Code { .. } => "code",
            Self::Divider => "divider",
            Self::Callout { .. } => "callout",
            Self::Toggle => "toggle",
            Self::Query { .. } => "query",
            Self::Database { .. } => "database",
            Self::Attachment { .. } => "attachment",
            Self::MeetingSection { .. } => "meetingSection",
            Self::Canvas { .. } => "canvas",
            Self::CanvasText { .. } => "canvasText",
            Self::Page { .. } => "page",
            Self::Table { .. } => "table",
            Self::Equation => "equation",
            Self::Column { .. } => "column",
        }
    }

    /// The page this block shows in the text, if it shows one: a link to a page, an inline
    /// database or a canvas. Such a block is where that page sits when it's a subpage.
    pub const fn shown_page(&self) -> Option<PageId> {
        match self {
            Self::Page { page } => Some(*page),
            Self::Database { database, .. } => Some(*database),
            Self::Canvas { canvas, .. } => Some(*canvas),
            _ => None,
        }
    }

    /// Whether the block has no text of its own to show (whatever text it holds is kept but
    /// not shown).
    pub const fn is_textless(&self) -> bool {
        matches!(
            self,
            Self::Divider
                | Self::Query { .. }
                | Self::Database { .. }
                | Self::Canvas { .. }
                | Self::MeetingSection { .. }
                | Self::Page { .. }
                | Self::Column { .. }
        )
    }
}

/// How a link to a page is written: the page's ID after this.
pub const PAGE_LINK: &str = "drusite:page/";

/// The page a link goes to, if it's a link to a page (or to a block of one:
/// `drusite:page/<page>#<block>`).
pub fn linked_page(href: &str) -> Option<PageId> {
    let rest = href.strip_prefix(PAGE_LINK)?;
    rest.split_once('#')
        .map_or(rest, |(page, _)| page)
        .parse()
        .ok()
}

/// The block a link to a block goes to (`drusite:page/<page>#<block>`), with its page.
pub fn linked_block(href: &str) -> Option<(PageId, BlockId)> {
    let (page, block) = href.strip_prefix(PAGE_LINK)?.split_once('#')?;
    Some((page.parse().ok()?, block.parse().ok()?))
}

/// A mention of a page (Notion's `@Page`): this one character, linked to the page. The apps
/// show it as the page's current title, so it follows renames; Markdown writes it as a link
/// titled `mention` (see `drusite-markdown`).
pub const MENTION: char = '\u{FFFC}';

/// The same, as a string.
pub const MENTION_STR: &str = "\u{FFFC}";

/// Inline formatting on a run of text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: Option<String>,
    /// The text is a formula, in LaTeX, shown typeset in the line. An app from before it shows
    /// the LaTeX.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub math: bool,
}

impl Marks {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// One mark, for adding or removing formatting on a range.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Mark {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Code,
    Link { href: String },
    Math,
}

impl Mark {
    /// The key a mark is stored under.
    pub const fn key(&self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Underline => "underline",
            Self::Strikethrough => "strikethrough",
            Self::Code => "code",
            Self::Link { .. } => "link",
            Self::Math => "math",
        }
    }
}

/// A run of text with the same formatting.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct Span {
    pub text: String,
    pub marks: Marks,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            marks: Marks::default(),
        }
    }
}

/// A block as the editor sees it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct Block {
    pub id: BlockId,
    pub kind: BlockKind,
    /// Nesting depth. Never more than one deeper than the block before it.
    pub indent: u8,
    pub spans: Vec<Span>,
    /// Its colours and text direction; left out when it has none.
    #[serde(default, skip_serializing_if = "BlockStyle::is_plain")]
    #[specta(optional)]
    pub style: BlockStyle,
}

impl Block {
    /// The block's text without formatting, as stored (a table's with its separators).
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    /// The block's text as words to find it by: a table's cells separated by ` | `, a row a
    /// line; mentions left out (their titles aren't at hand).
    pub fn plain_text(&self) -> String {
        let text = self.text().replace(MENTION, "");
        match self.kind {
            BlockKind::Table { .. } => table::readable(&text),
            _ => text,
        }
    }

    /// The block's text, with each mention as its page's title (`title`; "Untitled" when it
    /// gives none), and a table's cells separated by ` | `, a row a line: what a reader sees.
    pub fn text_with(&self, title: impl Fn(PageId) -> Option<String>) -> String {
        let mut out = String::new();
        for s in &self.spans {
            match s.marks.link.as_deref().and_then(linked_page) {
                Some(page) if s.text.contains(MENTION) => {
                    let name = title(page).filter(|t| !t.is_empty());
                    let name = name.as_deref().unwrap_or("Untitled");
                    out.push_str(&s.text.replace(MENTION, name));
                }
                _ => out.push_str(&s.text),
            }
        }
        match self.kind {
            BlockKind::Table { .. } => table::readable(&out),
            _ => out,
        }
    }

    /// The pages this block links to: by a link or a mention in its text, or by showing the page
    /// (a link to a page, an inline database, a canvas). Each once, in order.
    pub fn links(&self) -> Vec<PageId> {
        let mut out: Vec<PageId> = self.kind.shown_page().into_iter().collect();
        for s in &self.spans {
            if let Some(page) = s.marks.link.as_deref().and_then(linked_page)
                && !out.contains(&page)
            {
                out.push(page);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_blocks_name_their_page() {
        let page = PageId::new();
        let block = BlockId::new();
        let href = format!("{PAGE_LINK}{page}#{block}");
        assert_eq!(linked_page(&href), Some(page));
        assert_eq!(linked_block(&href), Some((page, block)));
        assert_eq!(linked_block(&format!("{PAGE_LINK}{page}")), None);
    }

    #[test]
    fn ids_round_trip_through_strings() {
        let id = BlockId::new();
        assert_eq!(id.to_string().parse::<BlockId>().unwrap(), id);
        assert!("not-an-id".parse::<BlockId>().is_err());
    }

    #[test]
    fn ids_are_v7_and_sort_by_creation() {
        let a = PageId::new();
        let b = PageId::new();
        assert_eq!(a.as_uuid().get_version_num(), 7);
        assert!(a < b);
    }

    #[test]
    fn heading_levels_clamp() {
        assert_eq!(HeadingLevel::clamped(0), HeadingLevel::H1);
        assert_eq!(HeadingLevel::clamped(2), HeadingLevel::H2);
        assert_eq!(HeadingLevel::clamped(9), HeadingLevel::H3);
    }
}
