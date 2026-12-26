// SPDX-License-Identifier: AGPL-3.0-or-later

//! Page → Markdown → page loses nothing, for random pages of every block kind, mark and
//! nesting, with text built to trip Markdown up. And Markdown → page → Markdown is a fixed
//! point, so a file the bridge reads back doesn't churn.

#![allow(clippy::unwrap_used)]

use drusite_markdown::{BlockRef, Frontmatter, MdBlock, Resolver, normalise_spans, read, write};
use drusite_model::{Block, BlockId, BlockKind, HeadingLevel, Marks, Span};
use proptest::prelude::*;
use uuid::Uuid;

/// Attachments live at `files/<blob>/<name>`.
struct Files;

impl Resolver for Files {
    fn attachment_out(&self, blob: &str, name: &str) -> String {
        format!("files/{blob}/{name}")
    }

    /// Titles built to trip Markdown up too: a mention's text must not matter.
    fn page_title(&self, page: drusite_model::PageId) -> Option<String> {
        match page.as_uuid().as_u128() % 3 {
            0 => None,
            1 => Some("Plans [draft] *v2* ^x".to_owned()),
            _ => Some("Home Lab".to_owned()),
        }
    }

    fn attachment_in(&self, dest: &str, _wiki: bool) -> Option<BlockKind> {
        let rest = dest.strip_prefix("files/")?;
        let (blob, name) = rest.split_once('/')?;
        Some(BlockKind::Attachment {
            blob: blob.to_owned(),
            name: name.to_owned(),
            mime: String::new(),
            size: 0,
            sealed: None,
        })
    }
}

fn text(hostile: bool) -> BoxedStrategy<String> {
    let word = if hostile {
        prop_oneof![
            4 => "[a-zA-Z]{1,8}",
            2 => "[\\\\`*_\\[\\]<>|~#!&^$(){}+=:.,;'\"/%@-]{1,3}",
            1 => "[0-9]{1,3}[.)]",
            1 => Just("&amp;".to_owned()),
            1 => Just("<b>".to_owned()),
            1 => Just("<!-- x -->".to_owned()),
            1 => Just("^abc123".to_owned()),
            1 => Just("[[Page]]".to_owned()),
            1 => Just("[!note]".to_owned()),
            1 => Just("==hi==".to_owned()),
            1 => Just("http://x.y/a_b".to_owned()),
            1 => "[éü日本🙂ß]{1,3}",
        ]
        .boxed()
    } else {
        "[a-zA-Z0-9]{1,8}".boxed()
    };
    let sep = prop_oneof![
        6 => Just(" "),
        1 => Just("  "),
        1 => Just("\t"),
        1 => Just("\n"),
    ];
    (
        prop::collection::vec((word, sep), 0..6),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(words, lead, trail)| {
            let mut s = String::new();
            for (i, (w, sep)) in words.iter().enumerate() {
                if i > 0 {
                    s.push_str(sep);
                }
                s.push_str(w);
            }
            if lead {
                s.insert(0, ' ');
            }
            if trail && !s.is_empty() {
                s.push(' ');
            }
            s
        })
        .boxed()
}

fn marks() -> impl Strategy<Value = Marks> {
    (
        any::<bool>(),
        any::<bool>(),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.1),
        prop::option::weighted(
            0.2,
            prop_oneof![
                Just("https://example.com/a".to_owned()),
                Just("https://example.com/a b?c=(d)".to_owned()),
                Just("Projects/Drusite.md".to_owned()),
            ],
        ),
    )
        .prop_map(
            |(bold, italic, underline, strikethrough, code, math, link)| Marks {
                math,
                bold,
                italic,
                underline,
                strikethrough,
                code,
                link,
            },
        )
}

/// A mention of a page: one character, linked to the page, maybe bold or italic.
fn mention() -> impl Strategy<Value = Span> {
    (any::<u128>(), any::<bool>(), any::<bool>()).prop_map(|(page, bold, italic)| Span {
        text: drusite_model::MENTION_STR.to_owned(),
        marks: Marks {
            bold,
            italic,
            link: Some(format!(
                "{}{}",
                drusite_model::PAGE_LINK,
                Uuid::from_u128(page)
            )),
            ..Marks::default()
        },
    })
}

fn spans() -> impl Strategy<Value = Vec<Span>> {
    let piece = prop_oneof![
        6 => (text(true), marks()).prop_map(|(t, m)| (t, m, None)),
        1 => mention().prop_map(|m| (String::new(), Marks::default(), Some(m))),
    ];
    prop::collection::vec(piece, 0..4).prop_map(|v| {
        v.into_iter()
            .map(|(text, mut marks, mention)| {
                if let Some(m) = mention {
                    return m;
                }
                // A formula is LaTeX on one line, and never code too.
                if marks.math {
                    marks.code = false;
                    return Span {
                        text: latex_of(&text),
                        marks,
                    };
                }
                // A code span can't hold a line break, and an empty one isn't there.
                let text = if marks.code {
                    text.replace('\n', " ")
                } else {
                    text
                };
                if marks.code && text.trim().is_empty() {
                    marks.code = false;
                }
                Span { text, marks }
            })
            .filter(|s| !s.text.is_empty())
            .collect()
    })
}

/// A formula made of `text`'s letters: one line, its braces balanced, as LaTeX that typesets is.
fn latex_of(text: &str) -> String {
    let core: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "^_+=".contains(*c))
        .collect();
    let core = core.trim_matches(['^', '_']).to_owned();
    if core.is_empty() {
        "x".to_owned()
    } else {
        format!("{{{core}}}^2")
    }
}

/// A code block's or a table's caption: none, or text with what has to be escaped in it.
fn caption() -> impl Strategy<Value = String> {
    prop_oneof![3 => Just(String::new()), 1 => "[a-zA-Z0-9 %>`✓-]{1,16}"]
}

fn kind() -> impl Strategy<Value = BlockKind> {
    prop_oneof![
        4 => Just(BlockKind::Paragraph),
        1 => (1i64..=3).prop_map(|l| BlockKind::Heading { level: HeadingLevel::clamped(l) }),
        2 => Just(BlockKind::Bulleted),
        2 => Just(BlockKind::Numbered),
        2 => any::<bool>().prop_map(|checked| BlockKind::Todo { checked }),
        1 => Just(BlockKind::Quote),
        1 => (prop_oneof![Just(""), Just("rust"), Just("js x")], caption())
            .prop_map(|(l, caption)| BlockKind::Code { caption, language: l.to_owned(), wrap: false }),
        1 => Just(BlockKind::Divider),
        1 => prop_oneof![Just("💡"), Just("⚠️"), Just("🦀"), Just("")]
            .prop_map(|i| BlockKind::Callout { variant: None, icon: i.to_owned(), image: None }),
        1 => (prop::sample::select(drusite_model::CalloutVariant::ALL.to_vec()), prop_oneof![Just(""), Just("★"), Just("🦀")])
            .prop_map(|(v, i)| BlockKind::Callout { variant: Some(v), icon: i.to_owned(), image: None }),
        1 => Just(BlockKind::Equation),
        1 => prop_oneof![Just(0u8), 15u8..=85].prop_map(|width| BlockKind::Column { width }),
        1 => Just(BlockKind::Toggle),
        1 => prop_oneof![
            Just(drusite_model::MeetingPart::Summary),
            Just(drusite_model::MeetingPart::Notes),
            Just(drusite_model::MeetingPart::Transcript),
        ]
        .prop_map(|part| BlockKind::MeetingSection { part }),
        1 => prop_oneof![
            Just(r#"{"filter":[],"sort":null}"#),
            Just("```\nnot json"),
        ]
        .prop_map(|q| BlockKind::Query { query: q.to_owned() }),
        1 => (any::<u128>(), prop::option::of("[a-z0-9]{8}")).prop_map(|(d, view)| {
            BlockKind::Database {
                database: drusite_model::PageId::from_uuid(uuid::Uuid::from_u128(d)),
                view,
            }
        }),
        1 => (any::<u128>(), prop::option::of(any::<u128>()), 200u16..=1200).prop_map(|(c, f, height)| {
            BlockKind::Canvas {
                canvas: drusite_model::PageId::from_uuid(uuid::Uuid::from_u128(c)),
                frame: f.map(|f| drusite_model::ShapeId::from_uuid(uuid::Uuid::from_u128(f))),
                height,
            }
        }),
        1 => any::<u128>().prop_map(|p| BlockKind::Page {
            page: drusite_model::PageId::from_uuid(uuid::Uuid::from_u128(p)),
        }),
        1 => ("[0-9a-f]{64}", "[a-zA-Z0-9 ._-]{1,12}\\.png").prop_map(|(blob, name)| {
            BlockKind::Attachment { blob, name, mime: String::new(), size: 0, sealed: None }
        }),
        2 => (any::<bool>(), any::<bool>(), any::<bool>(), prop::collection::vec(prop_oneof![Just(0u16), 48u16..=2000], 0..4), caption()).prop_map(
            |(header_row, header_column, fit_width, mut widths, caption)| {
                // Trailing defaults aren't kept: a column past the end has the default width.
                while widths.last() == Some(&0) {
                    widths.pop();
                }
                BlockKind::Table { caption, header_row, header_column, fit_width, widths }
            }
        ),
    ]
}

/// A table's cells: one to four rows of one to four cells, each any text a block can hold.
fn table() -> impl Strategy<Value = Vec<Span>> {
    (1usize..=4, 1usize..=4)
        .prop_flat_map(|(r, c)| prop::collection::vec(prop::collection::vec(spans(), c), r))
        .prop_map(|rows| drusite_model::table::spans(&rows))
}

fn block() -> impl Strategy<Value = Block> {
    (any::<u128>(), kind(), spans(), 0u8..4, text(true), table()).prop_map(
        |(id, kind, spans, indent, code, cells)| {
            let spans = match &kind {
                BlockKind::Table { .. } => cells,
                // What a page holds for these: code as one plain run, no text at all, or a plain
                // one-line caption.
                BlockKind::Code { .. } => {
                    if code.is_empty() {
                        Vec::new()
                    } else {
                        vec![Span::plain(code)]
                    }
                }
                BlockKind::Divider
                | BlockKind::Query { .. }
                | BlockKind::Database { .. }
                | BlockKind::Canvas { .. }
                | BlockKind::Page { .. }
                | BlockKind::Column { .. }
                | BlockKind::MeetingSection { .. } => Vec::new(),
                // A formula: its LaTeX, one plain run on one line.
                BlockKind::Equation => vec![Span::plain(format!(
                    "\\frac{{{}}}{{2}} + y",
                    latex_of(&code)
                ))],
                BlockKind::Attachment { .. } => {
                    let caption: String = spans.iter().map(|s| s.text.as_str()).collect();
                    let caption = caption.replace(['\n', '\t'], " ").trim().to_owned();
                    if caption.is_empty() {
                        Vec::new()
                    } else {
                        vec![Span::plain(caption)]
                    }
                }
                _ => spans,
            };
            Block {
                style: Default::default(),
                id: BlockId::from_uuid(Uuid::from_u128(id)),
                kind,
                indent,
                spans,
            }
        },
    )
}

/// A page as the editor allows: never more than one level deeper than the block before.
fn page() -> impl Strategy<Value = Vec<Block>> {
    prop::collection::vec(block(), 1..14).prop_map(|mut blocks| {
        let mut prev: Option<u8> = None;
        for (i, b) in blocks.iter_mut().enumerate() {
            b.indent = b.indent.min(prev.map_or(0, |p| p + 1));
            prev = Some(b.indent);
            // Every block's ID is its own.
            let n = b.id.as_uuid().as_u128();
            b.id = BlockId::from_uuid(Uuid::from_u128((n << 8) | i as u128));
        }
        blocks
    })
}

/// What a block means, for comparing.
fn meaning(b: &Block) -> (BlockId, BlockKind, u8, Vec<Span>) {
    (b.id, b.kind.clone(), b.indent, normalise_spans(&b.spans))
}

fn back(md: &MdBlock) -> (BlockId, BlockKind, u8, Vec<Span>) {
    let id = match md.id {
        Some(BlockRef::Block(id)) => id,
        // Compared as the nil ID, so the failure shows the whole page.
        _ => BlockId::from_uuid(Uuid::max()),
    };
    (id, md.kind.clone(), md.indent, normalise_spans(&md.spans))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 3000, ..ProptestConfig::default() })]

    #[test]
    fn pages_survive_markdown(blocks in page()) {
        let md = write(&Frontmatter::default(), &blocks, &Files);
        let read = read(&md, &Files);
        let want: Vec<_> = blocks.iter().map(meaning).collect();
        let got: Vec<_> = read.blocks.iter().map(back).collect();
        prop_assert_eq!(got, want, "\n--- markdown ---\n{}", md);
    }

    #[test]
    fn markdown_written_is_a_fixed_point(blocks in page()) {
        let md = write(&Frontmatter::default(), &blocks, &Files);
        let again: Vec<Block> = read(&md, &Files)
            .blocks
            .iter()
            .map(|b| {
                let (id, kind, indent, _) = back(b);
                Block { style: Default::default(), id, kind, indent, spans: b.spans.clone() }
            })
            .collect();
        let md2 = write(&Frontmatter::default(), &again, &Files);
        prop_assert_eq!(md2, md);
    }
}

#[test]
fn ordinary_prose_stays_clean() {
    let id = |n: u128| BlockId::from_uuid(Uuid::from_u128(n));
    let blocks = vec![
        Block {
            style: Default::default(),
            id: id(1),
            kind: BlockKind::Heading {
                level: HeadingLevel::H1,
            },
            indent: 0,
            spans: vec![Span::plain("Trip to the coast")],
        },
        Block {
            style: Default::default(),
            id: id(2),
            kind: BlockKind::Paragraph,
            indent: 0,
            spans: vec![
                Span::plain("We left early, and the "),
                Span {
                    text: "fog".into(),
                    marks: Marks {
                        italic: true,
                        ..Marks::default()
                    },
                },
                Span::plain(" lifted by nine."),
            ],
        },
        Block {
            style: Default::default(),
            id: id(3),
            kind: BlockKind::Todo { checked: false },
            indent: 0,
            spans: vec![Span::plain("Book the ferry")],
        },
        Block {
            style: Default::default(),
            id: id(4),
            kind: BlockKind::Bulleted,
            indent: 1,
            spans: vec![Span::plain("Ask about bikes")],
        },
        Block {
            style: Default::default(),
            id: id(5),
            kind: BlockKind::Callout {
                variant: None,
                icon: "💡".into(),
                image: None,
            },
            indent: 0,
            spans: vec![Span::plain("Bring a jacket")],
        },
        Block {
            style: Default::default(),
            id: id(6),
            kind: BlockKind::Paragraph,
            indent: 1,
            spans: vec![Span::plain("Even in summer.")],
        },
    ];
    let md = write(&Frontmatter::default(), &blocks, &Files);
    let id = |n: u128| drusite_markdown::encode_block_id(id(n));
    assert_eq!(
        md,
        format!(
            "# Trip to the coast ^{}\n\nWe left early, and the *fog* lifted by nine. ^{}\n\n\
             - [ ] Book the ferry ^{}\n\n  - Ask about bikes ^{}\n\n\
             > [!tip] Bring a jacket ^{}\n>\n> Even in summer. ^{}\n",
            id(1),
            id(2),
            id(3),
            id(4),
            id(5),
            id(6)
        )
    );
}

#[test]
fn hand_written_obsidian_reads() {
    let note = "---\ntags: [journal]\nmood: 4\n---\n# 2026-11-25\n\nMet with [[Alex]] about the ==spike==. See [[Projects/Drusite#Roadmap|the roadmap]].\n\n> [!warning] Careful\n> Callouts are quotes with a marker.\n\n- [ ] follow up ^task1\n- [x] ~~old idea~~ dropped\n3. starts at three\n\n![[diagram.png]]\n\n| a | b |\n|:--|--:|\n| 1 | 2 |\n\nText ending in an escaped \\^ref1\n";
    let page = read(note, &Files);
    assert_eq!(page.front.properties.len(), 2);
    let kinds: Vec<&str> = page.blocks.iter().map(|b| b.kind.name()).collect();
    assert_eq!(
        kinds,
        [
            "heading",
            "paragraph",
            "callout",
            "paragraph",
            "todo",
            "todo",
            "numbered",
            "paragraph",
            "table",
            "paragraph"
        ]
    );
    let b = &page.blocks;
    assert_eq!(b[1].spans[1].marks.link.as_deref(), Some("Alex"));
    assert_eq!(b[1].spans[1].text, "Alex");
    assert_eq!(
        b[2].kind,
        BlockKind::Callout {
            variant: None,
            icon: "⚠️".into(),
            image: None
        }
    );
    assert_eq!(b[2].text(), "Careful");
    assert_eq!(
        (b[3].indent, b[3].text().as_str()),
        (1, "Callouts are quotes with a marker.")
    );
    assert_eq!(b[4].id, Some(BlockRef::Other("task1".into())));
    assert_eq!(b[4].text(), "follow up");
    assert!(b[5].spans[0].marks.strikethrough);
    // An embed Files doesn't know stays a link.
    assert_eq!(b[7].spans[0].marks.link.as_deref(), Some("diagram.png"));
    // A table, its alignment row dropped.
    assert_eq!(
        b[8].kind,
        BlockKind::Table {
            caption: String::new(),
            header_row: true,
            header_column: false,
            fit_width: false,
            widths: Vec::new(),
        }
    );
    assert_eq!(drusite_model::table::readable(&b[8].text()), "a | b\n1 | 2");
    assert_eq!(b[9].id, None);
    assert_eq!(b[9].text(), "Text ending in an escaped ^ref1");
}

/// An alert as GitHub writes it (DRU-27): the marker alone on its line, then paragraphs and a
/// list. Its first line is the callout's text, as GitHub shows it; the rest is in the callout
/// (indent 1, which the editor draws inside its box), the steps numbered from 1. Written back,
/// it reads the same.
#[test]
fn a_github_alert_with_its_marker_alone_keeps_its_text_in_the_box() {
    let note = "> [!WARNING]\n> **An engine older than a restart can't expand.** The replica waits.\n>\n> Scaling to 0 alone doesn't fix it.\n>\n> 1. Pause Argo CD.\n> 2. Scale the Deployment to 0.\n\nAfter.\n";
    let page = read(note, &Files);
    let got: Vec<(&str, u8, String)> = page
        .blocks
        .iter()
        .map(|b| (b.kind.name(), b.indent, b.text()))
        .collect();
    assert_eq!(
        got,
        [
            (
                "callout",
                0,
                "An engine older than a restart can't expand. The replica waits.".to_owned()
            ),
            (
                "paragraph",
                1,
                "Scaling to 0 alone doesn't fix it.".to_owned()
            ),
            ("numbered", 1, "Pause Argo CD.".to_owned()),
            ("numbered", 1, "Scale the Deployment to 0.".to_owned()),
            ("paragraph", 0, "After.".to_owned()),
        ]
    );
    assert!(page.blocks[0].spans[0].marks.bold);
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::Callout {
            variant: Some(drusite_model::CalloutVariant::Warning),
            icon: String::new(),
            image: None
        }
    );
    // A titled callout still takes its first line as its text, and the next as its body.
    let titled = read("> [!WARNING] Careful\n> Body.\n", &Files);
    let parts: Vec<(u8, String)> = titled.blocks.iter().map(|b| (b.indent, b.text())).collect();
    assert_eq!(parts, [(0, "Careful".to_owned()), (1, "Body.".to_owned())]);
    // Written and read again, the alert is as it was.
    let blocks: Vec<Block> = page
        .blocks
        .iter()
        .map(|b| Block {
            id: BlockId::new(),
            kind: b.kind.clone(),
            indent: b.indent,
            spans: b.spans.clone(),
            style: drusite_model::BlockStyle::default(),
        })
        .collect();
    let again = read(&write(&Frontmatter::default(), &blocks, &Files), &Files);
    let back: Vec<(&str, u8, String)> = again
        .blocks
        .iter()
        .map(|b| (b.kind.name(), b.indent, b.text()))
        .collect();
    assert_eq!(back, got);
}

/// What an agent writes inside a container, as GitHub shows it: each comes back with its text in
/// the container and the rest inside it (indent 1), never as an empty block over its own text.
#[test]
fn containers_written_by_hand_keep_their_text_where_github_shows_it() {
    let shape = |md: &str| -> Vec<(&'static str, u8, String)> {
        read(md, &Files)
            .blocks
            .iter()
            .map(|b| (b.kind.name(), b.indent, b.text()))
            .collect()
    };
    let s = |k: &'static str, i: u8, t: &str| (k, i, t.to_owned());
    // A GitHub alert's first paragraph is all its text, however many lines.
    assert_eq!(
        shape("> [!NOTE]\n> line one\n> line two\n"),
        [s("callout", 0, "line one\nline two")]
    );
    // A formula first stays a formula, in the callout.
    assert_eq!(
        shape("> [!NOTE]\n> $$\n> x^2\n> $$\n"),
        [s("callout", 0, ""), s("equation", 1, "x^2")]
    );
    // A list or a heading first is in the callout; its text stays empty.
    assert_eq!(
        shape("> [!TIP]\n> - one\n> - two\n"),
        [
            s("callout", 0, ""),
            s("bulleted", 1, "one"),
            s("bulleted", 1, "two")
        ]
    );
    // A toggle with its marker alone: the next line is its title, the rest its body.
    assert_eq!(
        shape("> [!toggle]-\n> Title line\n> body\n"),
        [s("toggle", 0, "Title line"), s("paragraph", 1, "body")]
    );
    assert_eq!(
        shape("> [!toggle]-\n> Only a title\n"),
        [s("toggle", 0, "Only a title")]
    );
    // A column holds blocks: the line after its marker is its first, not lost in the column.
    assert_eq!(
        shape("> [!column]\n> left\n\n> [!column]\n> - a\n"),
        [
            s("column", 0, ""),
            s("paragraph", 1, "left"),
            s("column", 0, ""),
            s("bulleted", 1, "a")
        ]
    );
    // A quote's later paragraphs, lists and code are in it (drawn inside its bar).
    assert_eq!(
        shape("> First.\n>\n> Second.\n>\n> - a\n>\n> ```sh\n> ls\n> ```\n"),
        [
            s("quote", 0, "First."),
            s("paragraph", 1, "Second."),
            s("bulleted", 1, "a"),
            s("code", 1, "ls")
        ]
    );
    // Lists and code in a list item are its children.
    assert_eq!(
        shape("1. Run:\n\n   ```sh\n   ls\n   ```\n2. Then\n"),
        [
            s("numbered", 0, "Run:"),
            s("code", 1, "ls"),
            s("numbered", 0, "Then")
        ]
    );
}

#[test]
fn subpages_are_embeds_and_mentions_are_titled_links() {
    let id = |n: u128| BlockId::from_uuid(Uuid::from_u128(n));
    let lab = drusite_model::PageId::from_uuid(Uuid::from_u128(2));
    let blocks = vec![
        Block {
            style: Default::default(),
            id: id(1),
            kind: BlockKind::Paragraph,
            indent: 0,
            spans: vec![
                Span::plain("This is in the page "),
                Span {
                    text: drusite_model::MENTION_STR.to_owned(),
                    marks: Marks {
                        link: Some(format!("drusite:page/{lab}")),
                        ..Marks::default()
                    },
                },
                Span::plain("."),
            ],
        },
        Block {
            style: Default::default(),
            id: id(3),
            kind: BlockKind::Page { page: lab },
            indent: 0,
            spans: Vec::new(),
        },
    ];
    let md = write(&Frontmatter::default(), &blocks, &Files);
    let enc = |n: u128| drusite_markdown::encode_block_id(id(n));
    assert_eq!(
        md,
        format!(
            "This is in the page [Home Lab](<drusite:page/{lab}> \"mention\"). ^{}\n\n![Home Lab](<drusite:page/{lab}>) ^{}\n",
            enc(1),
            enc(3)
        )
    );
    let back = read(&md, &Files);
    assert_eq!(back.blocks[0].spans, blocks[0].spans);
    assert_eq!(back.blocks[1].kind, BlockKind::Page { page: lab });
    assert!(back.blocks[1].spans.is_empty());

    // A mention's text is whatever it says in the file: it's the page's title when shown.
    let typed = read(
        &format!("See [anything at all](drusite:page/{lab} \"mention\") here\n"),
        &Files,
    );
    assert_eq!(typed.blocks[0].spans[1].text, drusite_model::MENTION_STR);
    // An embedded page on a line of its own is a block showing it; elsewhere it's a link.
    let embeds = read(
        &format!("![Lab](drusite:page/{lab})\n\nText ![Lab](drusite:page/{lab}) more\n"),
        &Files,
    );
    assert_eq!(embeds.blocks[0].kind, BlockKind::Page { page: lab });
    assert_eq!(embeds.blocks[1].kind, BlockKind::Paragraph);
}

#[test]
fn pipe_tables_keep_their_cells_formatting() {
    let gateway = drusite_model::PageId::from_uuid(Uuid::from_u128(2));
    let md = format!(
        "| Key | For |\n|---|---|\n| `ALPHA_TOKEN` | database URL |\n| `BETA_TOKEN` | search, through [Gateway](<drusite:page/{gateway}> \"mention\") |\n| **bold** and *it* | a \\| pipe<br>two lines |\n"
    );
    let page = read(&md, &Files);
    assert_eq!(page.blocks.len(), 1);
    let t = &page.blocks[0];
    assert_eq!(
        t.kind,
        BlockKind::Table {
            caption: String::new(),
            header_row: true,
            header_column: false,
            fit_width: false,
            widths: Vec::new(),
        }
    );
    let rows = drusite_model::table::rows(&t.spans);
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r.len() == 2));
    assert_eq!(rows[1][0][0].text, "ALPHA_TOKEN");
    assert!(rows[1][0][0].marks.code);
    let mention = rows[2][1].last().unwrap();
    assert_eq!(mention.text, drusite_model::MENTION_STR);
    assert_eq!(
        mention.marks.link.as_deref(),
        Some(format!("drusite:page/{gateway}").as_str())
    );
    assert!(rows[3][0][0].marks.bold);
    let last: String = rows[3][1].iter().map(|s| s.text.as_str()).collect();
    assert_eq!(last, "a | pipe\ntwo lines");

    // Written back with its ID, and read again the same.
    let id = BlockId::from_uuid(Uuid::from_u128(7));
    let block = Block {
        style: Default::default(),
        id,
        kind: BlockKind::Table {
            caption: String::new(),
            header_row: false,
            header_column: true,
            fit_width: true,
            widths: vec![180, 0, 320],
        },
        indent: 1,
        spans: t.spans.clone(),
    };
    let parent = Block {
        style: Default::default(),
        id: BlockId::from_uuid(Uuid::from_u128(8)),
        kind: BlockKind::Bulleted,
        indent: 0,
        spans: vec![Span::plain("Keys")],
    };
    let out = write(&Frontmatter::default(), &[parent, block.clone()], &Files);
    assert!(
        out.contains("<!-- table no-header-row header-column fit-width widths=180,0,320 -->"),
        "{out}"
    );
    assert!(out.contains("  | `ALPHA_TOKEN` | database URL |"), "{out}");
    let back = read(&out, &Files);
    assert_eq!(back.blocks.len(), 2, "{out}");
    assert_eq!(back.blocks[1].id, Some(BlockRef::Block(id)));
    assert_eq!(back.blocks[1].kind, block.kind);
    assert_eq!(back.blocks[1].indent, 1);
    assert_eq!(
        normalise_spans(&back.blocks[1].spans),
        normalise_spans(&block.spans)
    );
}

/// A table with one row far wider than its many others isn't padded, and still loses no cell.
#[test]
fn a_table_too_ragged_to_pad_keeps_every_cell() {
    use drusite_model::table::{self, CELL, ROW};
    let cells = |b: &[drusite_model::Span]| -> Vec<String> {
        table::rows(b)
            .into_iter()
            .flatten()
            .map(|c| c.iter().map(|s| s.text.as_str()).collect::<String>())
            .filter(|t| !t.is_empty())
            .collect()
    };
    let table = |rows: usize, wide: usize| Block {
        style: Default::default(),
        id: BlockId::from_uuid(Uuid::from_u128(7)),
        kind: BlockKind::Table {
            caption: String::new(),
            header_row: true,
            header_column: false,
            fit_width: false,
            widths: Vec::new(),
        },
        indent: 0,
        spans: vec![Span::plain(format!(
            "first{}{ROW}{}last",
            format!("{ROW}row").repeat(rows),
            format!("wide{CELL}").repeat(wide)
        ))],
    };
    let ragged = table(1000, 200);
    let out = write(
        &Frontmatter::default(),
        std::slice::from_ref(&ragged),
        &Files,
    );
    assert!(out.len() < 20_000, "{}", out.len());
    let back = read(&out, &Files);
    assert_eq!(back.blocks.len(), 1);
    assert_eq!(cells(&back.blocks[0].spans), cells(&ragged.spans));
    // Past what a Markdown reader fills in, its text is still in what is written, once.
    let huge = table(20_000, 20_000);
    let out = write(&Frontmatter::default(), &[huge], &Files);
    assert!(out.len() < 800_000, "{}", out.len());
    assert_eq!(out.matches("row").count(), 20_000);
    assert_eq!(out.matches("wide").count(), 20_000);
    let all: String = read(&out, &Files)
        .blocks
        .iter()
        .flat_map(|b| &b.spans)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(all.matches("wide").count(), 20_000);
    // (The reader takes the row it gives up at twice.)
    assert!(all.matches("row").count() >= 20_000);
}
