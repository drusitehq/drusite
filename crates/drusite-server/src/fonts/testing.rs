// SPDX-License-Identifier: AGPL-3.0-or-later

//! Tiny fonts for tests: just the tables a parser needs, built here so no font file has to be
//! checked in.

use std::io::Write as _;

fn be16(out: &mut Vec<u8>, n: u16) {
    out.extend_from_slice(&n.to_be_bytes());
}

fn be32(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_be_bytes());
}

fn len32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn len16(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

fn head() -> Vec<u8> {
    let mut t = Vec::new();
    be32(&mut t, 0x0001_0000); // version
    be32(&mut t, 0x0001_0000); // fontRevision
    be32(&mut t, 0); // checksumAdjustment
    be32(&mut t, 0x5F0F_3CF5); // magicNumber
    be16(&mut t, 0); // flags
    be16(&mut t, 1000); // unitsPerEm
    t.extend_from_slice(&[0; 16]); // created, modified
    t.extend_from_slice(&[0; 8]); // xMin, yMin, xMax, yMax
    be16(&mut t, 0); // macStyle
    be16(&mut t, 8); // lowestRecPPEM
    be16(&mut t, 2); // fontDirectionHint
    be16(&mut t, 0); // indexToLocFormat
    be16(&mut t, 0); // glyphDataFormat
    t
}

fn hhea() -> Vec<u8> {
    let mut t = Vec::new();
    be32(&mut t, 0x0001_0000);
    be16(&mut t, 800); // ascender
    be16(&mut t, 0xFF38); // descender, -200
    t.extend_from_slice(&[0; 24]);
    be16(&mut t, 0); // metricDataFormat
    be16(&mut t, 1); // numberOfHMetrics
    t
}

fn maxp() -> Vec<u8> {
    let mut t = Vec::new();
    be32(&mut t, 0x0000_5000);
    be16(&mut t, 1); // numGlyphs
    t
}

fn hmtx() -> Vec<u8> {
    vec![0x01, 0xF4, 0, 0] // advance 500, lsb 0
}

fn name(family: &str) -> Vec<u8> {
    let s: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut t = Vec::new();
    be16(&mut t, 0); // format
    be16(&mut t, 1); // count
    be16(&mut t, 6 + 12); // stringOffset
    be16(&mut t, 3); // Windows
    be16(&mut t, 1); // Unicode BMP
    be16(&mut t, 0x0409); // English
    be16(&mut t, 1); // family
    be16(&mut t, len16(s.len()));
    be16(&mut t, 0);
    t.extend_from_slice(&s);
    t
}

fn os2() -> Vec<u8> {
    let mut t = vec![0; 78];
    t[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
    t[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
    t
}

/// A TrueType font with no glyphs but `.notdef`, called `family`.
pub fn tiny_ttf(family: &str) -> Vec<u8> {
    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"OS/2", os2()),
        (*b"head", head()),
        (*b"hhea", hhea()),
        (*b"hmtx", hmtx()),
        (*b"maxp", maxp()),
        (*b"name", name(family)),
    ];
    tables.sort_by_key(|(tag, _)| *tag);
    let count = tables.len();
    let mut out = Vec::new();
    be32(&mut out, 0x0001_0000);
    be16(&mut out, len16(count));
    be16(&mut out, 64); // searchRange
    be16(&mut out, 2); // entrySelector
    be16(&mut out, len16(count * 16 - 64)); // rangeShift
    let mut offset = 12 + 16 * count;
    let mut data = Vec::new();
    for (tag, t) in &tables {
        out.extend_from_slice(tag);
        be32(&mut out, 0); // checksum: not checked by parsers
        be32(&mut out, len32(offset));
        be32(&mut out, len32(t.len()));
        let padded = t.len().div_ceil(4) * 4;
        data.extend_from_slice(t);
        data.resize(data.len() + padded - t.len(), 0);
        offset += padded;
    }
    out.extend_from_slice(&data);
    out
}

/// The tables of a font made by [`tiny_ttf`], in order.
fn tables(ttf: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let count = usize::from(u16::from_be_bytes([ttf[4], ttf[5]]));
    (0..count)
        .map(|i| {
            let at = 12 + i * 16;
            let field = |o: usize| {
                usize::try_from(u32::from_be_bytes([
                    ttf[at + o],
                    ttf[at + o + 1],
                    ttf[at + o + 2],
                    ttf[at + o + 3],
                ]))
                .unwrap_or(0)
            };
            let mut tag = [0; 4];
            tag.copy_from_slice(&ttf[at..at + 4]);
            let (offset, length) = (field(8), field(12));
            (tag, ttf[offset..offset + length].to_vec())
        })
        .collect()
}

/// The same font as WOFF 1.0, each table zlib-compressed when that's smaller.
pub fn to_woff(ttf: &[u8]) -> Vec<u8> {
    let tables = tables(ttf);
    let mut packed = Vec::new();
    for (tag, t) in &tables {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(t).unwrap_or_default();
        let z = z.finish().unwrap_or_default();
        packed.push((*tag, t.len(), if z.len() < t.len() { z } else { t.clone() }));
    }
    let mut offset = 44 + 20 * tables.len();
    let mut dir = Vec::new();
    let mut data = Vec::new();
    for (tag, length, p) in &packed {
        dir.extend_from_slice(tag);
        be32(&mut dir, len32(offset));
        be32(&mut dir, len32(p.len()));
        be32(&mut dir, len32(*length));
        be32(&mut dir, 0);
        let padded = p.len().div_ceil(4) * 4;
        data.extend_from_slice(p);
        data.resize(data.len() + padded - p.len(), 0);
        offset += padded;
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"wOFF");
    be32(&mut out, 0x0001_0000);
    be32(&mut out, len32(offset));
    be16(&mut out, len16(tables.len()));
    be16(&mut out, 0);
    be32(&mut out, len32(ttf.len()));
    be16(&mut out, 1);
    be16(&mut out, 0);
    out.extend_from_slice(&[0; 20]); // no metadata or private data
    out.extend_from_slice(&dir);
    out.extend_from_slice(&data);
    out
}

/// The same font as WOFF 2.0, no table transformed.
#[cfg(test)]
pub fn to_woff2(ttf: &[u8]) -> Vec<u8> {
    fn base128(out: &mut Vec<u8>, mut n: u32) {
        let mut bytes = vec![u8::try_from(n & 0x7F).unwrap_or(0)];
        n >>= 7;
        while n > 0 {
            bytes.push(u8::try_from(n & 0x7F).unwrap_or(0) | 0x80);
            n >>= 7;
        }
        bytes.reverse();
        out.extend_from_slice(&bytes);
    }
    let tables = tables(ttf);
    let mut dir = Vec::new();
    let mut stream = Vec::new();
    for (tag, t) in &tables {
        // glyf and loca untransformed are transform version 3; other tables, version 0.
        dir.push(if tag == b"glyf" || tag == b"loca" {
            63 | (3 << 6)
        } else {
            63
        });
        dir.extend_from_slice(tag);
        base128(&mut dir, len32(t.len()));
        stream.extend_from_slice(t);
    }
    let mut compressed = Vec::new();
    {
        let mut w = brotli::CompressorWriter::new(&mut compressed, 4096, 5, 22);
        w.write_all(&stream).unwrap_or_default();
    }
    let length = 48 + dir.len() + compressed.len();
    let mut out = Vec::new();
    out.extend_from_slice(b"wOF2");
    be32(&mut out, 0x0001_0000);
    be32(&mut out, len32(length));
    be16(&mut out, len16(tables.len()));
    be16(&mut out, 0);
    be32(&mut out, len32(ttf.len()));
    be32(&mut out, len32(compressed.len()));
    be16(&mut out, 1);
    be16(&mut out, 0);
    out.extend_from_slice(&[0; 20]);
    out.extend_from_slice(&dir);
    out.extend_from_slice(&compressed);
    out
}
