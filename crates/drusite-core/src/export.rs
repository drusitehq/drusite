// SPDX-License-Identifier: AGPL-3.0-or-later

//! Exporting the open workspace from this device (docs/phase11.md §14, item 7): leaving Drusite
//! never needs the server to read anything, so an encrypted workspace exports like any other.
//!
//! The zip is laid out as Notion's own Markdown & CSV export (see `database::notion`), so Notion
//! and other tools that read Notion exports take it, and Drusite imports it back:
//!
//! - a page is `Title <32 hex>.md`, starting `# Title`; its subpages and files are in the folder
//!   `Title` beside it;
//! - a database is `Title <hex>.csv`, title column first, values as they're shown; its rows are
//!   pages in the folder `Title`, each listing its values as `Name: value` lines under its title;
//! - links between pages are relative paths to their files.
//!
//! Every page this device has is in it: the workspace's, and the private and shared ones it can
//! read. A file that isn't on this device yet is fetched for next time and listed as missing.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use drusite_markdown::{Frontmatter, Resolver};
use drusite_model::database::{TITLE, Value};
use drusite_model::{PageId, PageKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::api::{ApiError, ErrorCode};
use crate::bridge::PAGE_LINK;
use crate::bridge::paths::{children_dir, file_name, layout, relative};
use crate::engine::Core;

/// What an export held.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub pages: u32,
    pub databases: u32,
    pub files: u32,
    /// Files that aren't on this device yet, by name: they're being fetched, so exporting again
    /// in a moment includes them.
    pub missing: Vec<String>,
}

fn hex(id: PageId) -> String {
    id.as_uuid().simple().to_string()
}

/// A path as a Markdown link target: what would end the link is escaped, as Notion does.
fn href(path: &str) -> String {
    path.replace('%', "%25")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
}

struct Links<'a> {
    from: &'a str,
    /// Where this page's files go.
    folder: String,
    files: &'a HashMap<PageId, String>,
    /// Every page's title, for links to pages shown as blocks and mentions.
    titles: &'a HashMap<PageId, String>,
    /// Attachments it names: blob → path in the zip.
    out: RefCell<Vec<(String, String)>>,
    taken: RefCell<HashSet<String>>,
}

impl Resolver for Links<'_> {
    fn page_title(&self, page: PageId) -> Option<String> {
        self.titles.get(&page).cloned()
    }

    fn link_out(&self, target: &str) -> String {
        if let Some(id) = target
            .strip_prefix(PAGE_LINK)
            .and_then(|s| s.parse::<PageId>().ok())
            && let Some(path) = self.files.get(&id)
        {
            return href(&relative(self.from, path));
        }
        target.to_owned()
    }

    fn attachment_out(&self, blob: &str, name: &str) -> String {
        let base = file_name(name);
        let mut path = format!("{}/{base}", self.folder);
        let mut n = 2;
        while !self.taken.borrow_mut().insert(path.to_lowercase()) {
            path = format!("{}/{n} {base}", self.folder);
            n += 1;
        }
        self.out.borrow_mut().push((blob.to_owned(), path.clone()));
        href(&relative(self.from, &path))
    }

    fn block_ids(&self) -> bool {
        false
    }
}

/// One CSV field, quoted when it must be.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// A cell as Notion shows it in an export.
fn shown(cell: &drusite_db::compute::Cell) -> String {
    match &cell.value {
        Some(Value::Checkbox(b)) => (if *b { "Yes" } else { "No" }).to_owned(),
        Some(Value::Relation(_)) => cell
            .pages
            .iter()
            .map(|p| p.title.clone())
            .collect::<Vec<_>>()
            .join(", "),
        _ => cell.text.replace('\n', " "),
    }
}

impl Core {
    /// The open workspace as a zip in Notion's Markdown & CSV layout, made on this device.
    pub fn export_zip(&mut self) -> Result<(Vec<u8>, ExportReport), ApiError> {
        let nodes = self.workspace.pages()?;
        let titles: HashMap<PageId, String> =
            nodes.iter().map(|n| (n.id, n.title.clone())).collect();
        // Folders as the Markdown bridge names them (deduplicated among siblings, no IDs).
        let dirs = layout(&nodes);
        let folder_of = |id: PageId| children_dir(&dirs[&id]).to_owned();
        let mut files: HashMap<PageId, String> = HashMap::new();
        for n in &nodes {
            let dir = n
                .parent
                .map(|p| format!("{}/", folder_of(p)))
                .unwrap_or_default();
            let ext = if n.kind == PageKind::Database {
                "csv"
            } else {
                "md"
            };
            files.insert(
                n.id,
                format!("{dir}{} {}.{ext}", file_name(&n.title), hex(n.id)),
            );
        }

        let clock = crate::database::Clock::utc();
        let dbs = crate::database::compute::Db::new(&self.workspace, clock.now, clock.utc_offset);
        let mut zip = ZipWriter::default();
        let mut report = ExportReport::default();
        let mut taken: HashSet<String> = HashSet::new();
        let mut attachments: Vec<(String, String)> = Vec::new();
        for n in &nodes {
            let path = &files[&n.id];
            if n.kind == PageKind::Database {
                let schema = self.workspace.schema(n.id)?;
                let columns: Vec<_> = schema
                    .properties
                    .iter()
                    .filter(|d| d.id == TITLE)
                    .chain(schema.properties.iter().filter(|d| d.id != TITLE))
                    .collect();
                let mut csv = columns
                    .iter()
                    .map(|d| csv_field(&d.name))
                    .collect::<Vec<_>>()
                    .join(",");
                csv.push_str("\r\n");
                for row in &n.children {
                    let Some((_, view)) = dbs.row(*row) else {
                        continue;
                    };
                    let line: Vec<String> = columns
                        .iter()
                        .map(|d| {
                            if d.id == TITLE {
                                return csv_field(&view.title);
                            }
                            view.cells
                                .iter()
                                .find(|c| c.property == d.id)
                                .map(|c| csv_field(&shown(c)))
                                .unwrap_or_default()
                        })
                        .collect();
                    csv.push_str(&line.join(","));
                    csv.push_str("\r\n");
                }
                // Notion's exports start with a byte-order mark, so spreadsheets read UTF-8.
                zip.add(path, format!("\u{feff}{csv}").as_bytes())?;
                report.databases += 1;
                continue;
            }
            let (blocks, _) = self.bridge_page(n.id)?;
            let links = Links {
                from: path,
                folder: folder_of(n.id),
                files: &files,
                titles: &titles,
                out: RefCell::new(Vec::new()),
                taken: RefCell::new(std::mem::take(&mut taken)),
            };
            let body = drusite_markdown::write(&Frontmatter::default(), &blocks, &links);
            let mut text = format!("# {}\n\n", n.title.trim());
            // A row's values, under its title.
            if let Some((schema, view)) = dbs.row(n.id) {
                for d in schema.properties.iter().filter(|d| d.id != TITLE) {
                    if let Some(c) = view.cells.iter().find(|c| c.property == d.id) {
                        let v = shown(c);
                        if !v.is_empty() {
                            text.push_str(&format!("{}: {v}\n", d.name));
                        }
                    }
                }
                text.push('\n');
            }
            // The page's own properties (a journal day's), the same way.
            for p in &n.properties {
                let v = match &p.value {
                    drusite_model::PropertyValue::Text(t) => t.clone(),
                    drusite_model::PropertyValue::Number(x) => x.to_string(),
                    drusite_model::PropertyValue::Checkbox(b) => {
                        (if *b { "Yes" } else { "No" }).to_owned()
                    }
                    drusite_model::PropertyValue::Date(d) => d.to_string(),
                };
                text.push_str(&format!("{}: {v}\n", p.name));
            }
            let tagged = !n.tags.is_empty() && !self.workspace.tags_name_taken(n.id);
            if tagged {
                let tags: Vec<&str> = n.tags.iter().map(|t| t.name.as_str()).collect();
                text.push_str(&format!("Tags: {}\n", tags.join(", ")));
            }
            if !n.properties.is_empty() || tagged {
                text.push('\n');
            }
            text.push_str(&body);
            zip.add(path, text.as_bytes())?;
            report.pages += 1;
            attachments.extend(links.out.take());
            taken = links.taken.take();
        }
        drop(dbs);

        let mut written: HashSet<String> = HashSet::new();
        for (blob, path) in attachments {
            if !written.insert(path.clone()) {
                continue;
            }
            match self.store.blob(&blob)? {
                Some(bytes) => {
                    zip.add(&path, &bytes)?;
                    report.files += 1;
                }
                None => {
                    self.wanted_blobs.insert(blob);
                    report
                        .missing
                        .push(path.rsplit('/').next().unwrap_or(&path).to_owned());
                }
            }
        }
        Ok((zip.finish()?, report))
    }
}

/// CRC-32 (IEEE), as zip entries carry.
fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    });
    let mut c = !0u32;
    for b in data {
        c = table[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// A zip written in memory: deflated entries, UTF-8 names.
#[derive(Default)]
struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u16,
}

fn too_big() -> ApiError {
    ApiError::new(
        ErrorCode::Invalid,
        "this workspace is too big to export as one zip (over 4 GB)",
    )
}

impl ZipWriter {
    fn add(&mut self, name: &str, data: &[u8]) -> Result<(), ApiError> {
        let crc = crc32(data);
        let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
        let (method, body): (u16, &[u8]) = if packed.len() < data.len() {
            (8, &packed)
        } else {
            (0, data)
        };
        let small = |n: usize| u32::try_from(n).map_err(|_| too_big());
        let offset = small(self.out.len())?;
        let (size, packed_size) = (small(data.len())?, small(body.len())?);
        let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;
        self.count = self.count.checked_add(1).ok_or_else(too_big)?;
        // Version 2.0, UTF-8 names (bit 11), no time (1980-01-01).
        let common = |v: &mut Vec<u8>| {
            v.extend_from_slice(&20u16.to_le_bytes());
            v.extend_from_slice(&0x0800u16.to_le_bytes());
            v.extend_from_slice(&method.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
            v.extend_from_slice(&0x21u16.to_le_bytes());
            v.extend_from_slice(&crc.to_le_bytes());
            v.extend_from_slice(&packed_size.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&name_len.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
        };
        self.out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut self.out);
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(body);
        self.central
            .extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        common(&mut self.central);
        // Comment, disk, internal and external attributes, then the entry's offset.
        self.central.extend_from_slice(&[0; 2 + 2 + 2 + 4]);
        self.central.extend_from_slice(&offset.to_le_bytes());
        self.central.extend_from_slice(name.as_bytes());
        Ok(())
    }

    /// The zip's offsets are 32-bit (no Zip64): one past 4 GB is refused here.
    fn finish(mut self) -> Result<Vec<u8>, ApiError> {
        let at = u32::try_from(self.out.len()).map_err(|_| too_big())?;
        let len = u32::try_from(self.central.len()).map_err(|_| too_big())?;
        self.out.append(&mut self.central);
        self.out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.out.extend_from_slice(&[0; 4]);
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&len.to_le_bytes());
        self.out.extend_from_slice(&at.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
