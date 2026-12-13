// SPDX-License-Identifier: AGPL-3.0-or-later

//! Block attributes in a Loro map, and inline marks in Loro text styles.

use drusite_model::{
    BlockKind, BlockStyle, CalloutVariant, HeadingLevel, Hue, MAX_INDENT, Mark, Marks, MeetingPart,
    TextDir,
};
use loro::{
    ExpandType, LoroDoc, LoroMap, LoroResult, LoroValue, StyleConfig, StyleConfigMap,
    ValueOrContainer,
};

/// The style key on a marker character that holds its block's ID.
pub(crate) const BLOCK_STYLE: &str = "block";

/// Every peer must configure the same styles before touching a page's text, or marks merge
/// differently on different devices.
pub(crate) fn configure_styles(doc: &LoroDoc) {
    let mut styles = StyleConfigMap::new();
    for (key, expand) in [
        // Typing at the end of bold text continues it, as in every editor.
        ("bold", ExpandType::After),
        ("italic", ExpandType::After),
        ("underline", ExpandType::After),
        ("strikethrough", ExpandType::After),
        ("code", ExpandType::None),
        ("link", ExpandType::None),
        // A formula ends where it ends: text typed after it is text.
        ("math", ExpandType::None),
        // The block ID belongs to the marker alone, never to text typed next to it.
        (BLOCK_STYLE, ExpandType::None),
    ] {
        styles.insert(key.into(), StyleConfig { expand });
    }
    doc.config_text_style(styles);
}

pub(crate) fn mark_value(mark: &Mark) -> LoroValue {
    match mark {
        Mark::Link { href } => href.as_str().into(),
        _ => true.into(),
    }
}

pub(crate) fn marks_from<S: std::hash::BuildHasher>(
    attributes: Option<&std::collections::HashMap<String, LoroValue, S>>,
) -> Marks {
    let mut marks = Marks::default();
    let Some(attributes) = attributes else {
        return marks;
    };
    let on = |key: &str| matches!(attributes.get(key), Some(LoroValue::Bool(true)));
    marks.bold = on("bold");
    marks.italic = on("italic");
    marks.underline = on("underline");
    marks.strikethrough = on("strikethrough");
    marks.code = on("code");
    marks.math = on("math");
    if let Some(LoroValue::String(href)) = attributes.get("link") {
        marks.link = Some(href.to_string());
    }
    marks
}

/// Writes a block's kind. Attributes another kind used are left alone: they cost nothing, and if
/// a concurrent edit turns the block back, they are still there.
/// A block's caption, under its own key; none is no key, as an app from before captions wrote it.
fn write_caption(map: &LoroMap, caption: &str) -> LoroResult<()> {
    if caption.is_empty() {
        map.delete("caption")
    } else {
        map.insert("caption", caption)
    }
}

pub(crate) fn write_kind(map: &LoroMap, kind: &BlockKind) -> LoroResult<()> {
    map.insert("type", kind.name())?;
    match kind {
        BlockKind::Heading { level } => map.insert("level", i64::from(level.number())),
        BlockKind::Todo { checked } => map.insert("checked", *checked),
        BlockKind::Code {
            language,
            wrap,
            caption,
        } => {
            map.insert("language", language.as_str())?;
            write_caption(map, caption)?;
            if *wrap {
                map.insert("wrap", true)
            } else {
                map.delete("wrap")
            }
        }
        BlockKind::Callout {
            icon,
            image,
            variant,
        } => {
            map.insert("icon", icon.as_str())?;
            match variant {
                Some(v) => map.insert("variant", v.name())?,
                None => map.delete("variant")?,
            }
            match image.as_ref().and_then(|f| serde_json::to_string(f).ok()) {
                Some(json) => map.insert("image", json.as_str()),
                None => map.delete("image"),
            }
        }
        BlockKind::Column { width } => {
            if *width == 0 {
                map.delete("width")
            } else {
                map.insert("width", i64::from(*width))
            }
        }
        BlockKind::Query { query } => map.insert("query", query.as_str()),
        BlockKind::Database { database, view } => {
            map.insert("database", database.to_string())?;
            match view {
                Some(v) => map.insert("view", v.as_str()),
                None => map.delete("view"),
            }
        }
        BlockKind::Attachment {
            blob,
            name,
            mime,
            size,
            sealed,
        } => {
            map.insert("blob", blob.as_str())?;
            map.insert("name", name.as_str())?;
            map.insert("mime", mime.as_str())?;
            match sealed {
                Some(f) => {
                    map.insert("sealedId", f.id.as_str())?;
                    map.insert("sealedKey", f.key.as_str())?;
                }
                None => {
                    map.delete("sealedId")?;
                    map.delete("sealedKey")?;
                }
            }
            map.insert("size", i64::from(*size))
        }
        BlockKind::MeetingSection { part } => map.insert("part", part.name()),
        BlockKind::Canvas {
            canvas,
            frame,
            height,
        } => {
            map.insert("canvas", canvas.to_string())?;
            match frame {
                Some(f) => map.insert("frame", f.to_string())?,
                None => map.delete("frame")?,
            }
            map.insert("height", i64::from(*height))
        }
        BlockKind::CanvasText { shape } => map.insert("shape", shape.to_string()),
        BlockKind::Page { page } => map.insert("page", page.to_string()),
        BlockKind::Table {
            header_row,
            header_column,
            fit_width,
            widths,
            caption,
        } => {
            write_caption(map, caption)?;
            map.insert("headerRow", *header_row)?;
            map.insert("headerColumn", *header_column)?;
            if *fit_width {
                map.insert("fitWidth", true)?;
            } else {
                map.delete("fitWidth")?;
            }
            if widths.is_empty() {
                map.delete("widths")
            } else {
                map.insert("widths", join_widths(widths))
            }
        }
        BlockKind::Paragraph
        | BlockKind::Bulleted
        | BlockKind::Numbered
        | BlockKind::Quote
        | BlockKind::Divider
        | BlockKind::Toggle
        | BlockKind::Equation => Ok(()),
    }
}

/// Reads a block's kind. A missing or unknown type reads as a paragraph, so a block written by a
/// newer build still shows its text.
pub(crate) fn read_kind(map: Option<&LoroMap>) -> BlockKind {
    let Some(map) = map else {
        return BlockKind::Paragraph;
    };
    match get_str(map, "type").as_deref() {
        Some("heading") => BlockKind::Heading {
            level: HeadingLevel::clamped(get_int(map, "level")),
        },
        Some("bulleted") => BlockKind::Bulleted,
        Some("numbered") => BlockKind::Numbered,
        Some("todo") => BlockKind::Todo {
            checked: get_bool(map, "checked"),
        },
        Some("quote") => BlockKind::Quote,
        Some("code") => BlockKind::Code {
            language: get_str(map, "language").unwrap_or_default(),
            wrap: get_bool(map, "wrap"),
            caption: get_str(map, "caption").unwrap_or_default(),
        },
        Some("divider") => BlockKind::Divider,
        Some("callout") => BlockKind::Callout {
            icon: get_str(map, "icon").unwrap_or_default(),
            image: get_str(map, "image").and_then(|j| serde_json::from_str(&j).ok()),
            variant: get_str(map, "variant").and_then(|v| CalloutVariant::from_name(&v)),
        },
        Some("toggle") => BlockKind::Toggle,
        Some("query") => BlockKind::Query {
            query: get_str(map, "query").unwrap_or_default(),
        },
        Some("database") => match get_str(map, "database").and_then(|d| d.parse().ok()) {
            Some(database) => BlockKind::Database {
                database,
                view: get_str(map, "view"),
            },
            None => BlockKind::Paragraph,
        },
        Some("attachment") => BlockKind::Attachment {
            blob: get_str(map, "blob").unwrap_or_default(),
            name: get_str(map, "name").unwrap_or_default(),
            mime: get_str(map, "mime").unwrap_or_default(),
            size: u32::try_from(get_int(map, "size")).unwrap_or(0),
            sealed: match (get_str(map, "sealedId"), get_str(map, "sealedKey")) {
                (Some(id), Some(key)) => Some(drusite_model::SealedFile { id, key }),
                _ => None,
            },
        },
        Some("meetingSection") => {
            match get_str(map, "part").and_then(|p| MeetingPart::from_name(&p)) {
                Some(part) => BlockKind::MeetingSection { part },
                None => BlockKind::Paragraph,
            }
        }
        Some("canvas") => match get_str(map, "canvas").and_then(|c| c.parse().ok()) {
            Some(canvas) => BlockKind::Canvas {
                canvas,
                frame: get_str(map, "frame").and_then(|f| f.parse().ok()),
                height: u16::try_from(get_int(map, "height").clamp(200, 1200)).unwrap_or(360),
            },
            None => BlockKind::Paragraph,
        },
        Some("canvasText") => match get_str(map, "shape").and_then(|s| s.parse().ok()) {
            Some(shape) => BlockKind::CanvasText { shape },
            None => BlockKind::Paragraph,
        },
        Some("page") => match get_str(map, "page").and_then(|p| p.parse().ok()) {
            Some(page) => BlockKind::Page { page },
            None => BlockKind::Paragraph,
        },
        Some("table") => BlockKind::Table {
            header_row: get_bool(map, "headerRow"),
            header_column: get_bool(map, "headerColumn"),
            fit_width: get_bool(map, "fitWidth"),
            widths: get_str(map, "widths")
                .map(|w| split_widths(&w))
                .unwrap_or_default(),
            caption: get_str(map, "caption").unwrap_or_default(),
        },
        Some("equation") => BlockKind::Equation,
        Some("column") => BlockKind::Column {
            width: u8::try_from(get_int(map, "width").clamp(0, 100)).unwrap_or(0),
        },
        _ => BlockKind::Paragraph,
    }
}

/// The keys a block's style is kept under, beside its kind.
pub(crate) const COLOR: &str = "color";
pub(crate) const BACKGROUND: &str = "background";
pub(crate) const DIR: &str = "dir";

/// Reads a block's colours and direction. What this build doesn't know reads as none.
pub(crate) fn read_style(map: Option<&LoroMap>) -> BlockStyle {
    let Some(map) = map else {
        return BlockStyle::default();
    };
    BlockStyle {
        color: get_str(map, COLOR).and_then(|c| Hue::from_name(&c)),
        background: get_str(map, BACKGROUND).and_then(|c| Hue::from_name(&c)),
        dir: get_str(map, DIR).and_then(|d| TextDir::from_name(&d)),
    }
}

/// A table's column widths as they're kept: numbers separated by commas, as the Markdown
/// bridge writes them.
fn join_widths(widths: &[u16]) -> String {
    widths
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// A table's column widths, as [`join_widths`] wrote them; what isn't a width reads as 0 (the
/// default), and nothing is wider than [`drusite_model::table::MAX_WIDTH`].
fn split_widths(text: &str) -> Vec<u16> {
    let mut out: Vec<u16> = text
        .split(',')
        .map(|w| {
            w.trim()
                .parse::<u16>()
                .map_or(0, |w| w.min(drusite_model::table::MAX_WIDTH))
        })
        .collect();
    while out.last() == Some(&0) {
        out.pop();
    }
    out
}

pub(crate) fn read_indent(map: Option<&LoroMap>) -> u8 {
    map.map_or(0, |m| {
        u8::try_from(get_int(m, "indent").clamp(0, i64::from(MAX_INDENT))).unwrap_or(0)
    })
}

pub(crate) fn get_str(map: &LoroMap, key: &str) -> Option<String> {
    match map.get(key) {
        Some(ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

pub(crate) fn get_int(map: &LoroMap, key: &str) -> i64 {
    match map.get(key) {
        Some(ValueOrContainer::Value(LoroValue::I64(i))) => i,
        _ => 0,
    }
}

pub(crate) fn get_bool(map: &LoroMap, key: &str) -> bool {
    matches!(
        map.get(key),
        Some(ValueOrContainer::Value(LoroValue::Bool(true)))
    )
}
