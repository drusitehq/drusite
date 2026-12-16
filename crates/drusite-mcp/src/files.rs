// SPDX-License-Identifier: AGPL-3.0-or-later

//! `read_file`: a picture or file on a page, as read_page names it (`drusite:file/<blob>`).
//!
//! Only a file the page shows can be opened, so an agent reads nothing it couldn't already see
//! named on a page it may read, and nothing of another workspace's.

use drusite_model::{BlockKind, CoverImage, PageFile, PageIcon, SealedFile};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::tools::{Output, Tools, quote};
use crate::{Notes, ToolError, ToolResult};

/// The most a picture can be and still be sent as one: larger ones trouble MCP clients.
pub(crate) const MAX_IMAGE: usize = 5 * 1024 * 1024;
/// The most of a text file sent; the rest is cut, and the agent told.
const MAX_TEXT: usize = 256 * 1024;
/// The longest side of a HEIC picture sent as JPEG: more than agents look at (Claude, for one,
/// scales anything over 1568 down), and well under [`MAX_IMAGE`].
const AGENT_SIDE: u32 = 2048;

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReadFile {
    /// The file, as read_page shows it: `drusite:file/<id>`.
    pub(crate) file: String,
    /// The page it's on: its ID (or a `drusite:page/…` link).
    pub(crate) page: String,
}

/// A file a page shows: what it is called there, and how it is kept.
struct Found {
    /// Its name, or what it is on the page ("the page's cover").
    name: String,
    /// Its media type, as the page says.
    mime: String,
    sealed: Option<SealedFile>,
}

/// The attachment ID in a `drusite:file/…` link (or a bare one).
fn blob_of(link: &str) -> ToolResult<String> {
    let s = link.trim().trim_start_matches('<').trim_end_matches('>');
    let s = s.strip_prefix("drusite:file/").unwrap_or(s);
    let hex = s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if hex {
        Ok(s.to_owned())
    } else {
        Err(ToolError::Invalid(
            "a file is named as read_page shows it: drusite:file/<id>".to_owned(),
        ))
    }
}

fn page_file(file: PageFile, name: &str) -> Found {
    Found {
        name: name.to_owned(),
        mime: file.mime,
        sealed: file.sealed,
    }
}

/// A picture's real type, from its first bytes: one MCP clients can show, or none.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Whether a file of this type and name is text to read.
fn is_text(mime: &str, name: &str) -> bool {
    let mime = mime.to_ascii_lowercase();
    let mime = mime.split(';').next().unwrap_or("").trim();
    if mime.starts_with("text/")
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-javascript"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "application/sql"
                | "application/x-sh"
                | "application/x-tex"
        )
    {
        return true;
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "markdown"
            | "csv"
            | "tsv"
            | "json"
            | "jsonl"
            | "xml"
            | "svg"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "log"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "ts"
            | "tsx"
            | "jsx"
            | "py"
            | "rs"
            | "go"
            | "java"
            | "kt"
            | "swift"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "rb"
            | "php"
            | "sh"
            | "sql"
            | "tex"
    )
}

/// A size in words: "812 bytes", "12.3 KB", "4.1 MB".
fn size(n: usize) -> String {
    let f = n as f64;
    if n < 1024 {
        format!("{n} bytes")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", f / 1024.0)
    } else {
        format!("{:.1} MB", f / (1024.0 * 1024.0))
    }
}

/// What the agent gets for a file's bytes.
fn present(name: &str, mime: &str, bytes: Vec<u8>) -> Output {
    let named = quote(name);
    let len = bytes.len();
    // A Mac's screenshots and an iPhone's photos are HEIC, which MCP clients can't show: sent as
    // a JPEG made from it.
    if drusite_image::is_heif(&bytes) {
        return match drusite_image::heif_to_jpeg(&bytes, AGENT_SIDE) {
            // At 2048 px it's far smaller, but the limit holds for what's sent all the same.
            Ok(jpeg) if jpeg.len() > MAX_IMAGE => Output::Text(format!(
                "{named} is a picture ({mime}, {}), too large to send here (the most is 5 MB).",
                size(len)
            )),
            Ok(jpeg) => Output::Image {
                data: jpeg,
                mime: "image/jpeg".to_owned(),
                about: format!(
                    "{named}, a picture ({mime}, {}), sent as a JPEG.",
                    size(len)
                ),
            },
            Err(e) => Output::Text(format!(
                "{named} is a {mime} picture of {}, but {e}.",
                size(len)
            )),
        };
    }
    if let Some(kind) = image_type(&bytes) {
        if len > MAX_IMAGE {
            return Output::Text(format!(
                "{named} is a picture ({kind}, {}), too large to send here (the most is 5 MB).",
                size(len)
            ));
        }
        return Output::Image {
            data: bytes,
            mime: kind.to_owned(),
            about: format!("{named}, a picture ({kind}, {}).", size(len)),
        };
    }
    if is_text(mime, name) {
        let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        if let Ok(text) = std::str::from_utf8(body) {
            if text.len() <= MAX_TEXT {
                return Output::Text(format!("{named} ({mime}, {}):\n\n{text}", size(len)));
            }
            let mut end = MAX_TEXT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            return Output::Text(format!(
                "{named} ({mime}, {}), its first {}:\n\n{}\n\n[… the rest is cut]",
                size(len),
                size(end),
                &text[..end]
            ));
        }
    }
    Output::Text(format!(
        "{named} is a {mime} file of {}. read_file shows pictures (PNG, JPEG, GIF, WebP, HEIC) \
         and text files, not this one.",
        size(len)
    ))
}

impl<N: Notes> Tools<'_, N> {
    pub(crate) async fn read_file(&self, a: ReadFile) -> ToolResult<Output> {
        let blob = blob_of(&a.file)?;
        // The page must be one the agent may read (its workspace one it sees).
        let at = self.locate(&a.page).await?;
        let ws = at.info.id;
        let icon = match at.ws.icon(at.node.id)? {
            Some(PageIcon::Image { file }) if file.blob == blob => {
                Some(page_file(file, "the page's icon"))
            }
            _ => None,
        };
        let cover = match at.ws.cover(at.node.id)?.map(|c| c.image) {
            Some(CoverImage::Image { file }) if file.blob == blob => {
                Some(page_file(file, "the page's cover"))
            }
            _ => None,
        };
        let found = match icon.or(cover) {
            Some(f) => f,
            None => {
                let page = self.notes.page(self.agent, ws, at.node.id).await?;
                page.blocks()?
                    .into_iter()
                    .find_map(|b| match b.kind {
                        BlockKind::Attachment {
                            blob: id,
                            name,
                            mime,
                            sealed,
                            ..
                        } if id == blob => Some(Found { name, mime, sealed }),
                        BlockKind::Callout {
                            image: Some(file), ..
                        } if file.blob == blob => Some(page_file(file, "a callout's picture")),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        ToolError::NotFound(format!(
                            "that file isn't on {}: name one read_page shows there",
                            quote(&at.node.title)
                        ))
                    })?
            }
        };
        let bytes = self
            .notes
            .file(self.agent, ws, &blob, found.sealed.as_ref())
            .await?;
        Ok(present(&found.name, &found.mime, bytes))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn links_name_files_as_read_page_shows_them() {
        let id = "a".repeat(64);
        assert_eq!(blob_of(&format!("drusite:file/{id}")).unwrap(), id);
        assert_eq!(blob_of(&format!("<drusite:file/{id}>")).unwrap(), id);
        assert_eq!(blob_of(&id).unwrap(), id);
        assert!(blob_of("drusite:file/../etc").is_err());
        assert!(blob_of(&"A".repeat(64)).is_err());
    }

    #[test]
    fn pictures_are_known_by_their_bytes() {
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(image_type(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(image_type(b"GIF89a.."), Some("image/gif"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"<svg xmlns"), None);
    }

    #[test]
    fn text_is_sent_and_other_files_described() {
        let Output::Text(t) = present("notes.md", "text/markdown", b"# Hi".to_vec()) else {
            panic!("not text");
        };
        assert!(t.ends_with("# Hi"), "{t}");
        let Output::Text(t) = present("logo.svg", "image/svg+xml", b"<svg/>".to_vec()) else {
            panic!("not text");
        };
        assert!(t.ends_with("<svg/>"), "{t}");
        let Output::Text(t) = present("a.pdf", "application/pdf", b"%PDF-1.7".to_vec()) else {
            panic!("not text");
        };
        assert!(t.contains("application/pdf file of 8 bytes"), "{t}");
        let big = [b"\x89PNG\r\n\x1a\n".as_slice(), &vec![0; MAX_IMAGE]].concat();
        let Output::Text(t) = present("huge.png", "image/png", big) else {
            panic!("sent a huge picture");
        };
        assert!(t.contains("too large"), "{t}");
    }

    #[test]
    fn heic_pictures_are_sent_as_jpeg() {
        let shot = include_bytes!("../../drusite-image/testdata/shot.heic").to_vec();
        let Output::Image { data, mime, about } = present("Screenshot.heic", "image/heic", shot)
        else {
            panic!("not a picture");
        };
        assert_eq!(mime, "image/jpeg");
        assert!(data.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(
            about.contains("image/heic") && about.contains("JPEG"),
            "{about}"
        );
        let Output::Text(t) = present(
            "broken.heic",
            "image/heic",
            b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec(),
        ) else {
            panic!("sent a broken picture");
        };
        assert!(t.contains("can't be read"), "{t}");
    }
}
