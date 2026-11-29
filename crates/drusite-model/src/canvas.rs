// SPDX-License-Identifier: AGPL-3.0-or-later

//! A canvas: an endless board of shapes. A canvas is a page document with one more root
//! container, `shapes`, holding one map per shape; a shape's text is a block of the page
//! ([`crate::BlockKind::CanvasText`]), so search, Ask, history and Markdown read it as page text.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{PageId, ShapeId};

/// The schema a canvas document is written with: one above [`crate::SCHEMA_VERSION`], so builds
/// from before canvases refuse it rather than show it as a page of loose text.
pub const CANVAS_SCHEMA: u32 = crate::SCHEMA_VERSION + 1;

/// What a shape is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ShapeKind {
    Note,
    Text,
    Rect,
    Ellipse,
    Diamond,
    Triangle,
    Line,
    Connector,
    Ink,
    Frame,
    Image,
    Page,
}

impl ShapeKind {
    pub const ALL: [Self; 12] = [
        Self::Note,
        Self::Text,
        Self::Rect,
        Self::Ellipse,
        Self::Diamond,
        Self::Triangle,
        Self::Line,
        Self::Connector,
        Self::Ink,
        Self::Frame,
        Self::Image,
        Self::Page,
    ];

    /// The name stored in documents.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Text => "text",
            Self::Rect => "rect",
            Self::Ellipse => "ellipse",
            Self::Diamond => "diamond",
            Self::Triangle => "triangle",
            Self::Line => "line",
            Self::Connector => "connector",
            Self::Ink => "ink",
            Self::Frame => "frame",
            Self::Image => "image",
            Self::Page => "page",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// Whether shapes of this kind hold text (a note's, a label).
    pub const fn has_text(self) -> bool {
        matches!(
            self,
            Self::Note
                | Self::Text
                | Self::Rect
                | Self::Ellipse
                | Self::Diamond
                | Self::Triangle
                | Self::Connector
        )
    }
}

/// One end of a connector: a point on a shape (`anchor`, 0–1 across its box), or a free point.
/// `at` is always where the end was last drawn, so an end whose shape is deleted stays put.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct End {
    pub shape: Option<ShapeId>,
    #[specta(type = [u32; 2])]
    pub anchor: [f64; 2],
    #[specta(type = [u32; 2])]
    pub at: [f64; 2],
}

/// How a shape is drawn. Every field is optional: what's missing is the kind's default.
/// Colours are palette names (`yellow`, `blue`…), never values, so the theme decides the paint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ShapeStyle {
    pub color: Option<String>,
    /// `none`, `light` or `solid`.
    pub fill: Option<String>,
    #[specta(type = Option<u32>)]
    pub width: Option<f64>,
    /// `solid`, `dashed` or `dotted`.
    pub dash: Option<String>,
    /// `s`, `m`, `l` or `xl`.
    pub font: Option<String>,
    /// `start`, `middle` or `end`.
    pub align: Option<String>,
    /// `none` or `arrow`.
    pub arrow_start: Option<String>,
    pub arrow_end: Option<String>,
    /// `straight` or `elbow`.
    pub route: Option<String>,
    /// Drawn translucent, under other shapes (the pen's highlighter).
    pub highlight: Option<bool>,
}

impl ShapeStyle {
    /// The keys a style is stored under, in a shape's map.
    pub const KEYS: [&'static str; 10] = [
        "color",
        "fill",
        "width",
        "dash",
        "font",
        "align",
        "arrowStart",
        "arrowEnd",
        "route",
        "highlight",
    ];
}

/// A shape on a canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Shape {
    pub id: ShapeId,
    pub kind: ShapeKind,
    /// Its top-left corner, in canvas units (CSS pixels at 100%); relative to its frame's corner
    /// when it's in one.
    #[specta(type = [u32; 2])]
    pub at: [f64; 2],
    #[specta(type = [u32; 2])]
    pub size: [f64; 2],
    /// Rotation, in radians, about its centre.
    #[specta(type = u32)]
    pub rot: f64,
    /// Stacking order: a fractional index, compared as a string. Ties go by ID.
    pub z: String,
    /// The frame it's in.
    pub frame: Option<ShapeId>,
    /// Shapes with the same group select and move together.
    pub group: Option<String>,
    pub style: ShapeStyle,
    /// Its text: a note's, a shape's or connector's label. Kept in a block of the page; `None`
    /// for kinds without text.
    pub text: Option<String>,
    pub from: Option<End>,
    pub to: Option<End>,
    /// A stroke's points relative to `at`, as `x, y, pressure` triples (pressure 0–1). Also a
    /// line's two points.
    #[specta(type = Option<Vec<u32>>)]
    pub points: Option<Vec<f64>>,
    /// An image: its file in the attachment store, as an attachment block's.
    pub blob: Option<String>,
    pub mime: Option<String>,
    /// A page card's page.
    pub page: Option<PageId>,
    /// A frame's name, or an image's file name.
    pub name: Option<String>,
    pub locked: bool,
}

impl Shape {
    /// A new shape of `kind` at `at`, `size`, with nothing else set.
    pub fn new(kind: ShapeKind, at: [f64; 2], size: [f64; 2]) -> Self {
        Self {
            id: ShapeId::new(),
            kind,
            at,
            size,
            rot: 0.0,
            z: "a0".to_owned(),
            frame: None,
            group: None,
            style: ShapeStyle::default(),
            text: kind.has_text().then(String::new),
            from: None,
            to: None,
            points: None,
            blob: None,
            mime: None,
            page: None,
            name: None,
            locked: false,
        }
    }
}

/// One change to a canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ShapeEdit {
    /// Adds a shape, or changes one to this. Only the fields that differ from what's stored are
    /// written, so concurrent changes to different fields of one shape both apply. Its `text`,
    /// when it differs, is changed by the smallest edit that gets there, so text typed
    /// concurrently elsewhere in it survives.
    Put { shape: Box<Shape> },
    /// Deletes a shape and its text. Deleting one that isn't there does nothing.
    Delete { shape: ShapeId },
}

/// Points for an ink stroke, packed for storing: each coordinate quantised to 1/8 unit and
/// delta-encoded as zig-zag varints, then pressure as one byte. Strokes are written once and
/// never edited, so their size is what the document keeps forever.
pub fn pack_points(points: &[f64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(points.len() * 2);
    let n = points.len() / 3;
    varint(&mut out, n as u64);
    let (mut px, mut py) = (0i64, 0i64);
    for t in points.as_chunks::<3>().0 {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((t[0] * 8.0).round() as i64, (t[1] * 8.0).round() as i64);
        varint(&mut out, zigzag(x - px));
        varint(&mut out, zigzag(y - py));
        (px, py) = (x, y);
    }
    for t in points.as_chunks::<3>().0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        out.push((t[2].clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    out
}

/// The points [`pack_points`] packed; `None` for bytes that aren't a stroke.
pub fn unpack_points(bytes: &[u8]) -> Option<Vec<f64>> {
    let mut at = 0;
    let n = usize::try_from(read_varint(bytes, &mut at)?).ok()?;
    if n > bytes.len() {
        return None;
    }
    let mut out = Vec::with_capacity(n * 3);
    let (mut x, mut y) = (0i64, 0i64);
    for _ in 0..n {
        x += unzigzag(read_varint(bytes, &mut at)?);
        y += unzigzag(read_varint(bytes, &mut at)?);
        #[allow(clippy::cast_precision_loss)]
        out.extend([x as f64 / 8.0, y as f64 / 8.0, 0.0]);
    }
    let pressures = bytes.get(at..at + n)?;
    for (i, p) in pressures.iter().enumerate() {
        out[i * 3 + 2] = f64::from(*p) / 255.0;
    }
    Some(out)
}

const fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

#[allow(clippy::cast_possible_wrap)]
const fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        #[allow(clippy::cast_possible_truncation)]
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    #[allow(clippy::cast_possible_truncation)]
    out.push(v as u8);
}

fn read_varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *bytes.get(*at)?;
        *at += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_round_trip_to_an_eighth() {
        let pts = vec![0.0, 0.0, 0.5, 10.3, -4.06, 1.0, 1000.0, 2000.5, 0.0];
        let back = unpack_points(&pack_points(&pts)).unwrap();
        for (a, b) in pts.iter().zip(&back) {
            assert!((a - b).abs() <= 1.0 / 16.0 + 1.0 / 255.0, "{a} vs {b}");
        }
    }

    #[test]
    fn a_300_point_stroke_is_small() {
        let pts: Vec<f64> = (0..300)
            .flat_map(|i| {
                let t = f64::from(i) / 10.0;
                [t * 3.0, (t).sin() * 20.0, 0.5]
            })
            .collect();
        let bytes = pack_points(&pts);
        assert!(bytes.len() < 1_500, "{} bytes", bytes.len());
    }

    #[test]
    fn garbage_isnt_a_stroke() {
        assert!(unpack_points(&[0xff; 3]).is_none());
        assert!(unpack_points(&[5, 1, 1]).is_none());
    }
}
