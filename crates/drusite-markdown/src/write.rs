// SPDX-License-Identifier: AGPL-3.0-or-later

//! Page → Markdown.

use drusite_model::{Block, BlockKind, MENTION, MENTION_STR, Marks, PAGE_LINK, Span, linked_page};

use crate::front::Frontmatter;
use crate::ids::encode_block_id;
use crate::{Plain, Resolver};

/// Writes a page as a Markdown file: frontmatter (when there is any), then its blocks.
pub fn write(front: &Frontmatter, blocks: &[Block], r: &dyn Resolver) -> String {
    let mut out = String::new();
    if !front.is_empty() {
        out.push_str("---\n");
        out.push_str(&front.to_yaml());
        out.push_str("---\n");
    }
    let body = write_blocks(blocks, r);
    match body.strip_prefix("---\n") {
        // A file opening with `---` would read as frontmatter; `***` is a divider too.
        Some(rest) if front.is_empty() => {
            out.push_str("***\n");
            out.push_str(rest);
        }
        _ => out.push_str(&body),
    }
    out
}

/// A container a nested block is written inside: what starts each of its lines.
struct Open {
    indent: u8,
    prefix: &'static str,
}

/// The callout types Obsidian knows, and the icon each stands for.
pub(crate) const CALLOUTS: &[(&str, &str)] = &[
    ("note", "📝"),
    ("abstract", "📄"),
    ("info", "ℹ️"),
    ("todo", "☑️"),
    ("tip", "💡"),
    ("success", "✅"),
    ("question", "❓"),
    ("warning", "⚠️"),
    ("failure", "❌"),
    ("danger", "⚡"),
    ("bug", "🐛"),
    ("example", "📋"),
    ("quote", "💬"),
];

/// The fence language a filter block is written as.
pub(crate) const QUERY_LANG: &str = "drusite-query";
/// The fence an inline database block is written in: `database: <id>`, and `view: <id>`.
pub(crate) const DATABASE_LANG: &str = "drusite-database";
/// The fence a canvas block is written in: `canvas: <id>`, `frame: <id>` and `height: <px>`.
pub(crate) const CANVAS_LANG: &str = "drusite-canvas";

pub(crate) fn write_blocks(blocks: &[Block], r: &dyn Resolver) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    for b in blocks {
        while stack.last().is_some_and(|o| o.indent >= b.indent) {
            stack.pop();
        }
        let mut flat_indent = None;
        if b.indent > 0 && stack.last().map(|o| o.indent) != Some(b.indent - 1) {
            // Its parent isn't something Markdown nests under.
            stack.clear();
            flat_indent = Some(b.indent);
        }
        let prefix: String = stack.iter().map(|o| o.prefix).collect();
        if !lines.is_empty() {
            lines.push(prefix.trim_end().to_owned());
        }
        if let Some(n) = flat_indent
            && r.block_ids()
        {
            lines.push(format!("<!-- indent {n} -->"));
        }
        let (own, child_prefix) = block_lines(b, r);
        for line in own {
            if line.is_empty() {
                lines.push(prefix.trim_end().to_owned());
            } else {
                lines.push(format!("{prefix}{line}"));
            }
        }
        if let Some(p) = child_prefix {
            stack.push(Open {
                indent: b.indent,
                prefix: p,
            });
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// A block's own lines, before any container prefix, and the prefix its children's lines get
/// when Markdown can nest under it.
fn block_lines(b: &Block, r: &dyn Resolver) -> (Vec<String>, Option<&'static str>) {
    let id = encode_block_id(b.id);
    let text = block_text(&b.spans, r);
    // An empty block's ID stands where its text would: `- ^id`, never `-  ^id` (the second
    // space would move the item's content column and un-nest its children).
    let ids = r.block_ids();
    let with_id = |lead: &str| {
        if !ids {
            format!("{lead}{text}").trim_end().to_owned()
        } else if text.is_empty() {
            format!("{lead}^{id}")
        } else {
            format!("{lead}{text} ^{id}")
        }
    };
    let id_line = |mut v: Vec<String>| {
        if !ids {
            return v;
        }
        v.push(String::new());
        v.push(format!("^{id}"));
        v
    };
    match &b.kind {
        BlockKind::Paragraph if text.is_empty() && !ids => (vec![String::new()], None),
        BlockKind::Paragraph if text.is_empty() => (vec![format!("<!-- ^{id} -->")], None),
        BlockKind::Paragraph => (vec![with_id("")], None),
        BlockKind::Heading { level } => {
            let hashes = "#".repeat(usize::from(level.number()));
            (vec![with_id(&format!("{hashes} "))], None)
        }
        BlockKind::Bulleted => (vec![with_id("- ")], Some("  ")),
        BlockKind::Numbered => (vec![with_id("1. ")], Some("   ")),
        BlockKind::Todo { checked } => (
            vec![with_id(if *checked { "- [x] " } else { "- [ ] " })],
            Some("  "),
        ),
        BlockKind::Toggle => (vec![with_id("> [!toggle]- ")], Some("> ")),
        // A meeting's tab: a callout of its own kind, titled with the tab's name, holding the
        // tab's blocks.
        BlockKind::MeetingSection { part } => (
            vec![format!(
                "> [!meeting-{}]- {} ^{id}",
                part.name(),
                part.title()
            )],
            Some("> "),
        ),
        BlockKind::Quote => (vec![with_id("> ")], Some("> ")),
        // A callout of a kind: GitHub's alert, in capitals (`[!TIP]`), and the symbol chosen.
        BlockKind::Callout {
            icon,
            variant: Some(v),
            ..
        } => {
            let name = v.name().to_ascii_uppercase();
            let marker = if icon.is_empty() {
                format!("> [!{name}] ")
            } else {
                format!("> [!{name}|{}] ", icon.replace([']', '\n'], ""))
            };
            (vec![with_id(&marker)], Some("> "))
        }
        BlockKind::Callout { icon, .. } => {
            let marker = match CALLOUTS.iter().find(|(_, i)| i == icon) {
                Some((kind, _)) => format!("> [!{kind}] "),
                None if icon.is_empty() => "> [!note|] ".to_owned(),
                None => format!("> [!note|{}] ", icon.replace([']', '\n'], "")),
            };
            (vec![with_id(&marker)], Some("> "))
        }
        BlockKind::Code {
            language, caption, ..
        } => {
            let code: String = b.spans.iter().map(|s| s.text.as_str()).collect();
            let info = if caption.is_empty() {
                language.clone()
            } else {
                format!("{language} caption={}", crate::caption_word(caption))
            };
            (id_line(fenced(&info, &code)), None)
        }
        BlockKind::Query { query } => (id_line(fenced(QUERY_LANG, query)), None),
        BlockKind::Database { database, view } => {
            let mut body = format!("database: {database}");
            if let Some(v) = view {
                body.push_str(&format!("\nview: {v}"));
            }
            (id_line(fenced(DATABASE_LANG, &body)), None)
        }
        BlockKind::Canvas {
            canvas,
            frame,
            height,
        } => {
            let mut body = format!("canvas: {canvas}");
            if let Some(f) = frame {
                body.push_str(&format!("\nframe: {f}"));
            }
            body.push_str(&format!("\nheight: {height}"));
            (id_line(fenced(CANVAS_LANG, &body)), None)
        }
        // A shape's text, on a canvas's (read-only) page: its text as a paragraph.
        BlockKind::CanvasText { .. } if text.is_empty() => (vec![format!("<!-- ^{id} -->")], None),
        BlockKind::CanvasText { .. } => (vec![with_id("")], None),
        BlockKind::Divider => (id_line(vec!["---".to_owned()]), None),
        // A formula: `$$`, its LaTeX, `$$`.
        BlockKind::Equation => {
            let latex: String = b.spans.iter().map(|s| s.text.as_str()).collect();
            let mut v = vec!["$$".to_owned()];
            v.extend(
                latex
                    .split('\n')
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_owned),
            );
            v.push("$$".to_owned());
            (id_line(v), None)
        }
        // A column: a callout of its own kind holding the column's blocks (`|40` its width).
        BlockKind::Column { width } => {
            let marker = if *width == 0 {
                "> [!column]".to_owned()
            } else {
                format!("> [!column|{width}]")
            };
            let line = if ids {
                format!("{marker} ^{id}")
            } else {
                marker
            };
            (vec![line], Some("> "))
        }
        // A table: a GFM pipe table, the first row its header. GFM tables always have one, so a
        // table without a header row, or with a header column, says so in a comment before it.
        BlockKind::Table {
            header_row,
            header_column,
            fit_width,
            widths,
            caption,
        } => {
            let mut v = Vec::new();
            if ids
                && (!*header_row
                    || *header_column
                    || *fit_width
                    || !widths.is_empty()
                    || !caption.is_empty())
            {
                let mut flags = String::from("<!-- table");
                if !*header_row {
                    flags.push_str(" no-header-row");
                }
                if *header_column {
                    flags.push_str(" header-column");
                }
                if *fit_width {
                    flags.push_str(" fit-width");
                }
                if !widths.is_empty() {
                    let list: Vec<String> = widths.iter().map(u16::to_string).collect();
                    flags.push_str(" widths=");
                    flags.push_str(&list.join(","));
                }
                if !caption.is_empty() {
                    flags.push_str(" caption=");
                    flags.push_str(&crate::caption_word(caption));
                }
                flags.push_str(" -->");
                v.push(flags);
            }
            v.extend(table_lines(&b.spans, r));
            (id_line(v), None)
        }
        // Another page: an embed of it, as Obsidian embeds a note (a plain link where IDs are
        // left out, for a file that's only read).
        BlockKind::Page { page } => {
            let title = page_title(r, *page);
            let dest = destination(&r.link_out(&format!("{PAGE_LINK}{page}")));
            let title = escape_text(&title, false);
            if ids {
                (vec![format!("![{title}]({dest}) ^{id}")], None)
            } else {
                (vec![format!("[{title}]({dest})")], None)
            }
        }
        BlockKind::Attachment { blob, name, .. } => {
            let caption: String = b
                .spans
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
                .replace(['\n', '\r'], " ");
            let alt = escape_text(caption.trim(), false);
            let dest = r.attachment_out(blob, name);
            (
                vec![format!("![{alt}]({}) ^{id}", destination(&dest))],
                None,
            )
        }
    }
}

/// A table's rows as GFM: `| a | b |`, with the delimiter row after the first.
pub(crate) fn table_lines(spans: &[Span], r: &dyn Resolver) -> Vec<String> {
    let mut rows = drusite_model::table::rows(spans);
    // A reader drops the cells past the header's last column, so the header is as wide as any
    // row, even in a table too ragged to pad.
    let width = rows.iter().map(Vec::len).max().unwrap_or(1);
    if let Some(header) = rows.first_mut() {
        header.resize_with(width, Vec::new);
    }
    let mut out = Vec::with_capacity(rows.len() + 1);
    for (i, row) in rows.iter().enumerate() {
        let cells: Vec<String> = row.iter().map(|c| table_cell(c, r)).collect();
        out.push(format!("| {} |", cells.join(" | ")));
        if i == 0 {
            out.push(format!("|{}", " --- |".repeat(row.len())));
        }
    }
    out
}

/// One cell's text as inline Markdown. A table's rows are split at its pipes before anything
/// else is read, and a backslash before a pipe is taken off there, wherever it is: in code, in a
/// link's address, or before a pipe already escaped as text. So every pipe gets one.
fn table_cell(spans: &[Span], r: &dyn Resolver) -> String {
    block_text(spans, r).replace('|', "\\|")
}

/// A page's title as written: "Untitled" for none.
fn page_title(r: &dyn Resolver, page: drusite_model::PageId) -> String {
    r.page_title(page)
        .map(|t| t.replace(['\n', '\r'], " ").trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Untitled".to_owned())
}

/// Whether a span is one mention of a page.
fn is_mention(s: &Span) -> bool {
    s.text == MENTION_STR && s.marks.link.as_deref().and_then(linked_page).is_some()
}

/// A fenced code block, with a fence the code can't close.
fn fenced(language: &str, code: &str) -> Vec<String> {
    let tick = if language.contains('`') { '~' } else { '`' };
    let mut fence: String = std::iter::repeat_n(tick, 3).collect();
    while code.contains(&fence) {
        fence.push(tick);
    }
    let language = language.replace(['\n', '\r'], " ");
    let mut v = vec![format!("{fence}{}", language.trim())];
    v.extend(code.split('\n').map(str::to_owned));
    v.push(fence);
    v
}

/// A link destination in angle brackets, which may hold spaces and parentheses.
fn destination(dest: &str) -> String {
    format!(
        "<{}>",
        dest.replace('<', "%3C")
            .replace('>', "%3E")
            .replace('\n', "%0A")
    )
}

const ALWAYS_ESCAPE: &[char] = &[
    '\\', '`', '*', '_', '[', ']', '<', '>', '|', '~', '#', '!', '&', '^', '$',
];

fn escape_text(s: &str, at_block_start: bool) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch == '\n' {
            out.push_str("<br>");
            continue;
        }
        if ch == '\t' {
            out.push_str("&#9;");
            continue;
        }
        if ch == '\r' {
            out.push_str("&#13;");
            continue;
        }
        let start = at_block_start && i == 0;
        if ALWAYS_ESCAPE.contains(&ch) || (start && matches!(ch, '-' | '+' | '=' | ':')) {
            out.push('\\');
        }
        out.push(ch);
    }
    // "1." or "1)" at the start of a block would start an ordered list.
    if at_block_start {
        let digits = out.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && matches!(out[digits..].chars().next(), Some('.' | ')')) {
            out.insert(digits, '\\');
        }
    }
    out
}

fn code_span(s: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in s.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    let pad = s.starts_with('`')
        || s.ends_with('`')
        || (s.starts_with(' ') && s.ends_with(' ') && !s.trim().is_empty());
    // Line breaks can't be in a code span; CommonMark would turn them into spaces.
    let s = s.replace('\n', " ");
    if pad {
        format!("{fence} {s} {fence}")
    } else {
        format!("{fence}{s}{fence}")
    }
}

struct Delims {
    bold: (&'static str, &'static str),
    italic: (&'static str, &'static str),
    strike: (&'static str, &'static str),
}

const MARKDOWN: Delims = Delims {
    bold: ("**", "**"),
    italic: ("*", "*"),
    strike: ("~~", "~~"),
};
const HTML: Delims = Delims {
    bold: ("<b>", "</b>"),
    italic: ("<i>", "</i>"),
    strike: ("<s>", "</s>"),
};

/// Wraps already-escaped text in the delimiters for `marks` (not links).
fn wrap(mut t: String, m: &Marks, d: &Delims) -> String {
    if m.italic {
        t = format!("{}{t}{}", d.italic.0, d.italic.1);
    }
    if m.bold {
        t = format!("{}{t}{}", d.bold.0, d.bold.1);
    }
    if m.strikethrough {
        t = format!("{}{t}{}", d.strike.0, d.strike.1);
    }
    if m.underline {
        t = format!("<u>{t}</u>");
    }
    t
}

/// Inline Markdown for a run of spans. Whitespace at the edges of emphasis moves outside the
/// delimiters: CommonMark won't open `** x` or close `x **`.
fn inline_md(spans: &[Span], r: &dyn Resolver, d: &Delims) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < spans.len() {
        // A mention: its page's title, in a link titled `mention`.
        if is_mention(&spans[i]) {
            let s = &spans[i];
            let href = s.marks.link.clone().unwrap_or_default();
            let page = linked_page(&href)
                .map(|p| page_title(r, p))
                .unwrap_or_default();
            let text = wrap(escape_text(&page, false), &s.marks, d);
            let dest = r.link_out(&href);
            out.push_str(&format!("[{text}]({} \"mention\")", destination(&dest)));
            i += 1;
            continue;
        }
        // Consecutive spans with the same link are one link.
        let link = spans[i].marks.link.clone();
        let mut j = i;
        while j < spans.len() && spans[j].marks.link == link && !is_mention(&spans[j]) {
            j += 1;
        }
        let mut inner = String::new();
        for s in &spans[i..j] {
            if s.text.is_empty() {
                continue;
            }
            let first = out.is_empty() && inner.is_empty() && link.is_none();
            if s.marks.code {
                inner.push_str(&wrap(code_span(&s.text), &s.marks, d));
                continue;
            }
            if s.marks.math {
                let latex = s.text.replace(['\n', '$'], " ");
                inner.push_str(&wrap(format!("${}$", latex.trim()), &s.marks, d));
                continue;
            }
            let lead: String = s.text.chars().take_while(|c| c.is_whitespace()).collect();
            let rest = &s.text[lead.len()..];
            let core = rest.trim_end();
            let trail = &rest[core.len()..];
            let mut t = escape_text(core, first && lead.is_empty());
            if !core.is_empty() {
                t = wrap(t, &s.marks, d);
            }
            inner.push_str(&escape_text(&lead, first));
            inner.push_str(&t);
            inner.push_str(&escape_text(trail, false));
        }
        match link {
            Some(href) => {
                let dest = r.link_out(&href);
                out.push_str(&format!("[{inner}]({})", destination(&dest)));
            }
            None => out.push_str(&inner),
        }
        i = j;
    }
    out
}

/// A block's text as inline Markdown, checked by reading it back; emphasis falls back to HTML
/// tags for a block whose `**`/`*` wouldn't read back the same.
pub(crate) fn block_text(spans: &[Span], r: &dyn Resolver) -> String {
    // Runs with the same marks are one run: `*a**b*` wouldn't read back. Each mention is a run
    // of its own.
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for s in spans.iter().filter(|s| !s.text.is_empty()) {
        for piece in mention_pieces(s) {
            match merged.last_mut() {
                Some(last)
                    if last.marks == piece.marks && !is_mention(last) && !is_mention(&piece) =>
                {
                    last.text.push_str(&piece.text);
                }
                _ => merged.push(piece),
            }
        }
    }
    let spans = merged.as_slice();
    let md = edge_spaces(&inline_md(spans, r, &MARKDOWN));
    // What reading it back should give: the same, with links as the resolver writes them.
    let want = crate::read::normalise(
        &spans
            .iter()
            .map(|s| {
                let mut s = s.clone();
                s.marks.link = s.marks.link.map(|h| r.link_out(&h));
                s
            })
            .collect::<Vec<_>>(),
    );
    let back = crate::read::read_body(&md, &Plain);
    let ok = match back.as_slice() {
        [] => want.is_empty(),
        [b] if b.kind == BlockKind::Paragraph && b.id.is_none() && b.indent == 0 => {
            crate::read::normalise(&b.spans) == want
        }
        _ => false,
    };
    if ok {
        md
    } else {
        edge_spaces(&inline_md(spans, r, &HTML))
    }
}

/// A span split so that each mention in it (a page link's [`MENTION`]) is a span of its own.
fn mention_pieces(s: &Span) -> Vec<Span> {
    if !s.text.contains(MENTION) || s.marks.link.as_deref().and_then(linked_page).is_none() {
        return vec![s.clone()];
    }
    let mut out = Vec::new();
    let mut rest = String::new();
    for ch in s.text.chars() {
        if ch == MENTION {
            if !rest.is_empty() {
                out.push(Span {
                    text: std::mem::take(&mut rest),
                    marks: s.marks.clone(),
                });
            }
            out.push(Span {
                text: MENTION_STR.to_owned(),
                marks: s.marks.clone(),
            });
        } else {
            rest.push(ch);
        }
    }
    if !rest.is_empty() {
        out.push(Span {
            text: rest,
            marks: s.marks.clone(),
        });
    }
    out
}

/// Markdown strips spaces at a block's start and end; those are written as `&#32;`.
fn edge_spaces(md: &str) -> String {
    let core = md.trim_matches(' ');
    if core.len() == md.len() {
        return md.to_owned();
    }
    let lead = md.len() - md.trim_start_matches(' ').len();
    let trail = md.len() - md.trim_end_matches(' ').len();
    if core.is_empty() {
        return "&#32;".repeat(md.len());
    }
    format!("{}{core}{}", "&#32;".repeat(lead), "&#32;".repeat(trail))
}
