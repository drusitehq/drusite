// SPDX-License-Identifier: AGPL-3.0-or-later

//! Checks a font file someone uploads before it's kept: what it says it is (its first bytes),
//! that it unpacks within bounds, and that its tables parse. Font files are a well-worn way in
//! (parsers in browsers and operating systems have had many bugs), so nothing that fails here is
//! kept, and nothing here trusts a length the file states without checking it against the bytes
//! there are.
//!
//! A font's table directory is read here, for every format: TrueType and OpenType directly; WOFF
//! and WOFF2 unpacked (zlib per table, or one Brotli stream), each table bounded. The tables a
//! browser reads first (`head`, `hhea`, `maxp`, `cmap`, `name`, `OS/2`, `post`, `CFF `) are then
//! parsed with `read-fonts` (Google Fonts' fontations, as Chrome uses), and every character
//! mapping walked. WOFF2's transformed `glyf`, `loca` and `hmtx` aren't rebuilt; a browser
//! sanitises the whole file again before it draws with it.

use std::io::Read as _;

use read_fonts::tables::cff::Cff;
use read_fonts::tables::cmap::{Cmap, CmapIterLimits};
use read_fonts::tables::head::{Head, MacStyle};
use read_fonts::tables::hhea::Hhea;
use read_fonts::tables::maxp::Maxp;
use read_fonts::tables::name::Name;
use read_fonts::tables::os2::{Os2, SelectionFlags};
use read_fonts::tables::post::Post;
use read_fonts::types::NameId;
use read_fonts::{FontData, FontRead};

/// A table's tag: four bytes.
type Tag = [u8; 4];

/// The kinds of font file kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Woff2,
    Woff,
    TrueType,
    OpenType,
}

impl Format {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Woff2 => "woff2",
            Self::Woff => "woff",
            Self::TrueType => "ttf",
            Self::OpenType => "otf",
        }
    }
}

/// What a checked font says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontInfo {
    pub format: Format,
    /// Its family, from its `name` table (the typographic family when it has one).
    pub family: Option<String>,
    /// 100 to 900.
    pub weight: u16,
    pub italic: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FontError {
    #[error("This isn't a font file Drusite can use: it takes .woff2, .woff, .ttf and .otf.")]
    NotAFont,
    #[error("Font collections (.ttc) can't be added: add each font in it on its own.")]
    Collection,
    #[error("The font file is damaged or isn't what it says: {0}.")]
    Damaged(&'static str),
}

/// The most bytes a font may unpack to. Generous: a large CJK font is about 20 MB unpacked.
const MAX_UNPACKED: usize = 64 * 1024 * 1024;
/// The most tables a font may have; real ones have a few dozen.
const MAX_TABLES: usize = 256;

fn u16_at(b: &[u8], at: usize) -> Result<u16, FontError> {
    b.get(at..at + 2)
        .map(|s| u16::from_be_bytes([s[0], s[1]]))
        .ok_or(FontError::Damaged("it ends too soon"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, FontError> {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(FontError::Damaged("it ends too soon"))
}

fn tag_at(b: &[u8], at: usize) -> Result<Tag, FontError> {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or(FontError::Damaged("it ends too soon"))
}

fn size(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// Which kind of file `bytes` starts like.
pub fn sniff(bytes: &[u8]) -> Result<Format, FontError> {
    match bytes.get(..4) {
        Some(b"wOF2") => Ok(Format::Woff2),
        Some(b"wOFF") => Ok(Format::Woff),
        Some([0, 1, 0, 0] | b"true") => Ok(Format::TrueType),
        Some(b"OTTO") => Ok(Format::OpenType),
        Some(b"ttcf") => Err(FontError::Collection),
        _ => Err(FontError::NotAFont),
    }
}

/// Checks `bytes` and reads what the font says about itself.
pub fn check(bytes: &[u8]) -> Result<FontInfo, FontError> {
    let format = sniff(bytes)?;
    match format {
        Format::TrueType | Format::OpenType => {
            let tables = sfnt_tables(bytes)?;
            from_tables(format, &tables)
        }
        Format::Woff => {
            let tables = woff_tables(bytes)?;
            from_tables(format, &tables)
        }
        Format::Woff2 => {
            let (stream, tables) = woff2_tables(bytes)?;
            let tables: Vec<(Tag, &[u8])> = tables
                .iter()
                .map(|(tag, range)| (*tag, &stream[range.clone()]))
                .collect();
            from_tables(format, &tables)
        }
    }
}

/// Parses unpacked tables. `head`, `hhea` and `maxp` must be there, as in any font.
fn from_tables<T: AsRef<[u8]>>(format: Format, tables: &[(Tag, T)]) -> Result<FontInfo, FontError> {
    let find = |tag: &Tag| {
        tables
            .iter()
            .find(|(t, _)| t == tag)
            .map(|(_, b)| FontData::new(b.as_ref()))
    };
    let need = |tag: &Tag| find(tag).ok_or(FontError::Damaged("a table every font has is missing"));
    let bad = |what: &'static str| move |_| FontError::Damaged(what);

    let head = Head::read(need(b"head")?).map_err(bad("its header doesn't parse"))?;
    if head.magic_number() != 0x5F0F_3CF5 || !(16..=16384).contains(&head.units_per_em()) {
        return Err(FontError::Damaged("its header is wrong"));
    }
    Hhea::read(need(b"hhea")?).map_err(bad("its metrics don't parse"))?;
    let maxp = Maxp::read(need(b"maxp")?).map_err(bad("its glyph count doesn't parse"))?;
    if maxp.num_glyphs() == 0 {
        return Err(FontError::Damaged("it has no glyphs"));
    }
    if let Some(data) = find(b"cmap") {
        let cmap = Cmap::read(data).map_err(bad("its character map doesn't parse"))?;
        let limits = CmapIterLimits {
            max_char: 0x10_FFFF,
            glyph_count: u32::from(maxp.num_glyphs()),
        };
        for i in 0..cmap.encoding_records().len() {
            let sub = u16::try_from(i)
                .ok()
                .and_then(|i| cmap.subtable(i).ok())
                .ok_or(FontError::Damaged("its character map doesn't parse"))?;
            // Walk every mapping, bounded by Unicode's size, as a browser's lookups would.
            let _ = sub.iter_with_limits(limits).take(0x11_0000).count();
        }
    }
    let mut family = None;
    if let Some(data) = find(b"name") {
        let name = Name::read(data).map_err(bad("its names don't parse"))?;
        let strings = name.string_data();
        let get = |id: NameId| {
            name.name_record()
                .iter()
                .filter(|r| r.name_id() == id && r.is_unicode())
                .find_map(|r| r.string(strings).ok())
                .map(|s| s.chars().take(200).collect::<String>().trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        family = get(NameId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| get(NameId::FAMILY_NAME));
    }
    let (mut weight, mut italic) = (400, head.mac_style().contains(MacStyle::ITALIC));
    if let Some(data) = find(b"OS/2") {
        let os2 = Os2::read(data).map_err(bad("its OS/2 table doesn't parse"))?;
        weight = os2.us_weight_class();
        italic = os2.fs_selection().contains(SelectionFlags::ITALIC);
    }
    if let Some(data) = find(b"post") {
        Post::read(data).map_err(bad("its PostScript table doesn't parse"))?;
    }
    if let Some(data) = find(b"CFF ") {
        Cff::read(data).map_err(bad("its outlines don't parse"))?;
    }
    Ok(FontInfo {
        format,
        family,
        // 1 to 1000 is allowed; old fonts sometimes say 1 to 9 for 100 to 900.
        weight: match weight {
            1..=9 => weight * 100,
            w => w.clamp(100, 900),
        },
        italic,
    })
}

/// TrueType and OpenType: a table directory, each table somewhere in the file. Every table must
/// lie wholly inside it.
fn sfnt_tables(b: &[u8]) -> Result<Vec<(Tag, &[u8])>, FontError> {
    const HEADER: usize = 12;
    const ENTRY: usize = 16;
    let count = usize::from(u16_at(b, 4)?);
    if count == 0 || count > MAX_TABLES {
        return Err(FontError::Damaged("it has too many or no tables"));
    }
    (0..count)
        .map(|i| {
            let at = HEADER + i * ENTRY;
            let tag = tag_at(b, at)?;
            let offset = size(u32_at(b, at + 8)?);
            let length = size(u32_at(b, at + 12)?);
            let table = offset
                .checked_add(length)
                .and_then(|end| b.get(offset..end))
                .ok_or(FontError::Damaged("a table lies outside the file"))?;
            Ok((tag, table))
        })
        .collect()
}

/// WOFF 1.0: a header, a table directory, and each table zlib-compressed (or stored as is).
fn woff_tables(b: &[u8]) -> Result<Vec<(Tag, Vec<u8>)>, FontError> {
    const HEADER: usize = 44;
    const ENTRY: usize = 20;
    if u32_at(b, 4)? == u32::from_be_bytes(*b"ttcf") {
        return Err(FontError::Collection);
    }
    if size(u32_at(b, 8)?) != b.len() {
        return Err(FontError::Damaged("its length is wrong"));
    }
    let count = usize::from(u16_at(b, 12)?);
    if count == 0 || count > MAX_TABLES {
        return Err(FontError::Damaged("it has too many or no tables"));
    }
    let mut total = 0usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = HEADER + i * ENTRY;
        let tag = tag_at(b, at)?;
        let offset = size(u32_at(b, at + 4)?);
        let packed = size(u32_at(b, at + 8)?);
        let length = size(u32_at(b, at + 12)?);
        total = total.saturating_add(length);
        if total > MAX_UNPACKED || packed > length {
            return Err(FontError::Damaged("it unpacks too large"));
        }
        let data = offset
            .checked_add(packed)
            .and_then(|end| b.get(offset..end))
            .ok_or(FontError::Damaged("a table lies outside the file"))?;
        let table = if packed == length {
            data.to_vec()
        } else {
            let mut table = Vec::with_capacity(length);
            flate2::read::ZlibDecoder::new(data)
                .take(length as u64 + 1)
                .read_to_end(&mut table)
                .map_err(|_| FontError::Damaged("a table doesn't unpack"))?;
            if table.len() != length {
                return Err(FontError::Damaged("a table unpacks to the wrong size"));
            }
            table
        };
        out.push((tag, table));
    }
    Ok(out)
}

/// The tags WOFF2 numbers instead of spelling out (its specification's table, in order).
const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm",
    b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern",
    b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar",
    b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty",
    b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

/// WOFF2's variable-length number: at most 5 bytes, no leading zeros, within 32 bits.
fn base128(b: &[u8], at: &mut usize) -> Result<u32, FontError> {
    let mut n: u32 = 0;
    for i in 0..5 {
        let byte = *b.get(*at).ok_or(FontError::Damaged("it ends too soon"))?;
        *at += 1;
        if i == 0 && byte == 0x80 {
            return Err(FontError::Damaged("a number is badly written"));
        }
        if n & 0xFE00_0000 != 0 {
            return Err(FontError::Damaged("a number is too large"));
        }
        n = (n << 7) | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err(FontError::Damaged("a number is too long"))
}

type Woff2Tables = (Vec<u8>, Vec<(Tag, std::ops::Range<usize>)>);

/// WOFF 2.0: a header, a compact table directory, then one Brotli stream holding every table.
/// Returns the unpacked stream and, for each table not transformed, where it is in it.
fn woff2_tables(b: &[u8]) -> Result<Woff2Tables, FontError> {
    const HEADER: usize = 48;
    if u32_at(b, 4)? == u32::from_be_bytes(*b"ttcf") {
        return Err(FontError::Collection);
    }
    if size(u32_at(b, 8)?) != b.len() {
        return Err(FontError::Damaged("its length is wrong"));
    }
    let count = usize::from(u16_at(b, 12)?);
    if count == 0 || count > MAX_TABLES {
        return Err(FontError::Damaged("it has too many or no tables"));
    }
    let compressed = size(u32_at(b, 20)?);
    let mut at = HEADER;
    let mut entries = Vec::with_capacity(count);
    let mut total = 0usize;
    for _ in 0..count {
        let flags = *b.get(at).ok_or(FontError::Damaged("it ends too soon"))?;
        at += 1;
        let tag = match flags & 0x3F {
            63 => {
                let t = tag_at(b, at)?;
                at += 4;
                t
            }
            i => *KNOWN_TAGS[usize::from(i)],
        };
        let version = flags >> 6;
        let length = size(base128(b, &mut at)?);
        // glyf and loca are transformed unless version 3; any other table only if not 0.
        let glyf_or_loca = &tag == b"glyf" || &tag == b"loca";
        let transformed = if glyf_or_loca {
            version != 3
        } else {
            version != 0
        };
        let stored = if transformed {
            size(base128(b, &mut at)?)
        } else {
            length
        };
        total = total.saturating_add(stored);
        if total > MAX_UNPACKED || length > MAX_UNPACKED {
            return Err(FontError::Damaged("it unpacks too large"));
        }
        entries.push((tag, transformed, stored));
    }
    let data = at
        .checked_add(compressed)
        .and_then(|end| b.get(at..end))
        .ok_or(FontError::Damaged(
            "its compressed tables lie outside the file",
        ))?;
    let mut stream = Vec::with_capacity(total);
    brotli_decompressor::Decompressor::new(data, 4096)
        .take(total as u64 + 1)
        .read_to_end(&mut stream)
        .map_err(|_| FontError::Damaged("its tables don't unpack"))?;
    if stream.len() != total {
        return Err(FontError::Damaged("its tables unpack to the wrong size"));
    }
    let mut tables = Vec::with_capacity(count);
    let mut offset = 0;
    for (tag, transformed, stored) in entries {
        if !transformed {
            tables.push((tag, offset..offset + stored));
        }
        offset += stored;
    }
    Ok((stream, tables))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal TrueType font: the tables `ttf-parser` needs, with a family name.
    pub(crate) fn tiny_ttf(family: &str) -> Vec<u8> {
        crate::fonts::testing::tiny_ttf(family)
    }

    #[test]
    fn reads_a_truetype_font() {
        let info = check(&tiny_ttf("Test Sans")).unwrap();
        assert_eq!(info.format, Format::TrueType);
        assert_eq!(info.family.as_deref(), Some("Test Sans"));
        assert_eq!(info.weight, 400);
        assert!(!info.italic);
    }

    #[test]
    fn reads_the_same_font_as_woff() {
        let woff = crate::fonts::testing::to_woff(&tiny_ttf("Test Sans"));
        let info = check(&woff).unwrap();
        assert_eq!(info.format, Format::Woff);
        assert_eq!(info.family.as_deref(), Some("Test Sans"));
    }

    #[test]
    fn reads_the_same_font_as_woff2() {
        let woff2 = crate::fonts::testing::to_woff2(&tiny_ttf("Test Sans"));
        let info = check(&woff2).unwrap();
        assert_eq!(info.format, Format::Woff2);
        assert_eq!(info.family.as_deref(), Some("Test Sans"));
    }

    #[test]
    fn refuses_what_isnt_a_font() {
        assert_eq!(check(b"<svg></svg>"), Err(FontError::NotAFont));
        assert_eq!(check(b""), Err(FontError::NotAFont));
        assert_eq!(check(b"ttcf\0\x01\0\0"), Err(FontError::Collection));
        // A PNG renamed .ttf.
        assert_eq!(check(b"\x89PNG\r\n\x1a\n...."), Err(FontError::NotAFont));
    }

    #[test]
    fn refuses_a_font_with_the_right_magic_and_nothing_else() {
        assert!(matches!(
            check(b"\0\x01\0\0garbage"),
            Err(FontError::Damaged(_))
        ));
        assert!(matches!(check(b"OTTO"), Err(FontError::Damaged(_))));
        assert!(matches!(
            check(b"wOFF\0\x01\0\0"),
            Err(FontError::Damaged(_))
        ));
        assert!(matches!(
            check(b"wOF2\0\x01\0\0"),
            Err(FontError::Damaged(_))
        ));
    }

    #[test]
    fn refuses_every_truncation() {
        let ttf = tiny_ttf("Test Sans");
        let woff = crate::fonts::testing::to_woff(&ttf);
        let woff2 = crate::fonts::testing::to_woff2(&ttf);
        for file in [&ttf, &woff, &woff2] {
            for cut in 0..file.len() {
                assert!(
                    check(&file[..cut]).is_err(),
                    "accepted {cut} of {} bytes",
                    file.len()
                );
            }
        }
    }

    #[test]
    fn refuses_lengths_that_point_outside_the_file() {
        let mut woff = crate::fonts::testing::to_woff(&tiny_ttf("Test Sans"));
        // The first table's offset, far past the end.
        woff[48..52].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(check(&woff), Err(FontError::Damaged(_))));

        let mut woff2 = crate::fonts::testing::to_woff2(&tiny_ttf("Test Sans"));
        // totalCompressedSize, past the end.
        woff2[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(check(&woff2), Err(FontError::Damaged(_))));
    }

    #[test]
    fn refuses_a_zip_bomb() {
        // A WOFF table that says it unpacks to 1 GB.
        let mut woff = crate::fonts::testing::to_woff(&tiny_ttf("Test Sans"));
        woff[56..60].copy_from_slice(&(1u32 << 30).to_be_bytes());
        assert!(matches!(check(&woff), Err(FontError::Damaged(_))));
    }

    #[test]
    fn survives_flipped_bytes() {
        // Every single-byte change either still parses or is refused; none panics.
        for file in [
            tiny_ttf("Test Sans"),
            crate::fonts::testing::to_woff(&tiny_ttf("Test Sans")),
            crate::fonts::testing::to_woff2(&tiny_ttf("Test Sans")),
        ] {
            for i in 0..file.len() {
                for flip in [0x01, 0x80, 0xFF] {
                    let mut f = file.clone();
                    f[i] ^= flip;
                    let _ = check(&f);
                }
            }
        }
    }

    /// Checks every font in `DRUSITE_FONT_DIR` (real ones: `/System/Library/Fonts` on a Mac,
    /// `/usr/share/fonts/truetype` on Linux) that fits the upload limit, and the TrueType and
    /// OpenType ones as WOFF and WOFF2 too, which must get the same answer. Nearly all should
    /// pass; the ones refused are listed (a bitmap-only font without `hhea`, say).
    /// `DRUSITE_FONT_DIR=/System/Library/Fonts cargo test -p drusite-server real_fonts -- --ignored --nocapture`
    #[test]
    #[ignore = "needs DRUSITE_FONT_DIR"]
    fn real_fonts() {
        let dir = std::env::var("DRUSITE_FONT_DIR").unwrap();
        let (mut passed, mut refused) = (0, Vec::new());
        let mut stack = vec![std::path::PathBuf::from(dir)];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !matches!(ext.as_str(), "ttf" | "otf" | "woff" | "woff2") {
                    continue;
                }
                let bytes = std::fs::read(&path).unwrap();
                if bytes.len() > crate::fonts::MAX_BYTES {
                    continue;
                }
                let first = check(&bytes);
                if matches!(sniff(&bytes), Ok(Format::TrueType | Format::OpenType)) {
                    let family = first.as_ref().ok().map(|i| i.family.clone());
                    for (what, packed) in [
                        ("WOFF", crate::fonts::testing::to_woff(&bytes)),
                        ("WOFF2", crate::fonts::testing::to_woff2(&bytes)),
                    ] {
                        let again = check(&packed).ok().map(|i| i.family);
                        assert_eq!(again, family, "{} as {what}", path.display());
                    }
                }
                match first {
                    Ok(_) => passed += 1,
                    Err(e) => refused.push(format!("{}: {e}", path.display())),
                }
            }
        }
        eprintln!("{passed} passed; {} refused:", refused.len());
        for r in &refused {
            eprintln!("  {r}");
        }
        assert!(
            passed > 0 && refused.len() * 20 <= passed,
            "too many refused"
        );
    }
}
