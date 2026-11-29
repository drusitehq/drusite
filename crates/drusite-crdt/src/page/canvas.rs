// SPDX-License-Identifier: AGPL-3.0-or-later

//! A canvas's shapes, in the page document's `shapes` root map: one `LoroMap` per shape, keyed
//! by its ID, holding plain values. A shape's position and size are each one value (`[x, y]`),
//! so a concurrent move never mixes one device's x with another's y; every other field is its
//! own key, so a move and a recolour made at once both apply. A shape's text is the text of a
//! [`BlockKind::CanvasText`] block of the page, typed and merged as page text is.

use std::collections::HashMap;

use drusite_model::canvas::{
    End, Shape, ShapeEdit, ShapeKind, ShapeStyle, pack_points, unpack_points,
};
use drusite_model::{BlockId, BlockKind, CANVAS_SCHEMA, PageId, ShapeId};
use loro::{LoroMap, LoroValue, ValueOrContainer};

use super::{Inner, Page, Patch};
use crate::{Error, Result, attrs};

const SHAPES: &str = "shapes";

/// What a batch of shape edits changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShapePatch {
    /// Shapes that are new or changed (their text included).
    pub updated: Vec<ShapeId>,
    pub removed: Vec<ShapeId>,
    /// What the edits did to the page's blocks (shapes' text blocks).
    pub blocks: Patch,
}

impl Page {
    /// Creates a new, empty canvas.
    pub fn create_canvas() -> Result<Self> {
        let page = Self::create()?;
        page.inner
            .doc
            .get_map("meta")
            .insert("schema", i64::from(CANVAS_SCHEMA))?;
        page.inner.doc.commit();
        Ok(page)
    }

    /// Whether this document is a canvas.
    pub fn is_canvas(&self) -> bool {
        attrs::get_int(&self.inner.doc.get_map("meta"), "schema") >= i64::from(CANVAS_SCHEMA)
    }

    /// Every shape, in no particular order (the UI sorts by `z`).
    pub fn shapes(&self) -> Result<Vec<Shape>> {
        self.guard.run(|| self.inner.shapes())
    }

    /// One shape, if it's there.
    pub fn shape(&self, id: ShapeId) -> Result<Option<Shape>> {
        self.guard.run(|| {
            let Some(map) = self.inner.shape_map(id) else {
                return Ok(None);
            };
            let text = self.inner.text_of(id)?;
            Ok(read_shape(id, &map, text))
        })
    }

    /// Applies `edits`, in order. Each shape's fields and text are written as the smallest
    /// change that gets there.
    pub fn edit_shapes(&mut self, edits: &[ShapeEdit]) -> Result<ShapePatch> {
        if self.is_poisoned() {
            return Err(Error::Poisoned);
        }
        let mut out = ShapePatch::default();
        let result = self.apply_shape_edits(edits, &mut out);
        // One change for the whole batch (text edits inside it commit as they go, and take
        // what's pending with them).
        self.guard.run(|| {
            self.inner.commit();
            Ok(())
        })?;
        result?;
        out.updated.retain(|id| !out.removed.contains(id));
        out.updated.dedup();
        Ok(out)
    }

    fn apply_shape_edits(&mut self, edits: &[ShapeEdit], out: &mut ShapePatch) -> Result<()> {
        for edit in edits {
            match edit {
                ShapeEdit::Put { shape } => {
                    let blocks = self.put_shape(shape)?;
                    merge_patch(&mut out.blocks, blocks);
                    out.updated.push(shape.id);
                }
                ShapeEdit::Delete { shape } => {
                    let block = self.guard.run(|| Ok(self.inner.block_of(*shape)))?;
                    if self.inner.shape_map(*shape).is_none() && block.is_none() {
                        continue;
                    }
                    if let Some(block) = block {
                        let patch = self.delete_block(block)?;
                        merge_patch(&mut out.blocks, patch);
                        if let Some(map) = self.inner.shape_blocks.borrow_mut().as_mut() {
                            map.remove(shape);
                        }
                    }
                    self.guard.run(|| {
                        self.inner.doc.get_map(SHAPES).delete(&shape.to_string())?;
                        Ok(())
                    })?;
                    out.removed.push(*shape);
                }
            }
        }
        Ok(())
    }

    fn put_shape(&mut self, shape: &Shape) -> Result<Patch> {
        self.guard.run(|| {
            let inner = &self.inner;
            let shapes = inner.doc.get_map(SHAPES);
            let key = shape.id.to_string();
            let map = match shapes.get(&key) {
                Some(ValueOrContainer::Container(c)) => c
                    .into_map()
                    .map_err(|_| Error::Loro("a shape isn't a map".into()))?,
                _ => shapes.insert_container(&key, LoroMap::new())?,
            };
            write_fields(&map, shape)?;
            Ok(())
        })?;
        let Some(text) = &shape.text else {
            return Ok(Patch::default());
        };
        let found = self.guard.run(|| Ok(self.inner.block_of(shape.id)))?;
        let Some(block) = found else {
            let last = self.inner.layout.body_last();
            let (b, mut patch) =
                self.insert_block_after(last, BlockKind::CanvasText { shape: shape.id })?;
            if !text.is_empty() {
                merge_patch(&mut patch, self.insert_text(b, 0, text)?);
            }
            if let Some(map) = self.inner.shape_blocks.borrow_mut().as_mut() {
                map.insert(shape.id, b);
            }
            return Ok(patch);
        };
        // The text as stored, without its marks: a move never reads more than it needs.
        let now: String = self
            .guard
            .run(|| self.inner.raw_text(block))?
            .chars()
            .filter(|&c| c != crate::MARKER)
            .collect();
        if &now == text {
            return Ok(Patch::default());
        }
        self.set_text_minimal(block, &now, text)
    }

    /// Changes block `id`'s text from `old` to `new` by deleting and inserting only the middle
    /// that differs, in UTF-16 units.
    fn set_text_minimal(&mut self, id: BlockId, old: &str, new: &str) -> Result<Patch> {
        let a: Vec<u16> = old.encode_utf16().collect();
        let b: Vec<u16> = new.encode_utf16().collect();
        if a == b {
            return Ok(Patch::default());
        }
        let mut start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        // Never split a surrogate pair.
        while start > 0 && (0xDC00..0xE000).contains(&a.get(start).copied().unwrap_or(0)) {
            start -= 1;
        }
        let mut end = 0;
        while end < a.len() - start
            && end < b.len() - start
            && a[a.len() - 1 - end] == b[b.len() - 1 - end]
        {
            end += 1;
        }
        while end > 0 && (0xDC00..0xE000).contains(&a[a.len() - end]) {
            end -= 1;
        }
        let mut patch = Patch::default();
        let gone = a.len() - start - end;
        if gone > 0 {
            merge_patch(&mut patch, self.delete_text(id, start, gone)?);
        }
        let added = String::from_utf16_lossy(&b[start..b.len() - end]);
        if !added.is_empty() {
            merge_patch(&mut patch, self.insert_text(id, start, &added)?);
        }
        Ok(patch)
    }

    /// The shapes as they are now, for comparing after an import.
    pub(super) fn shape_snapshot(&self) -> HashMap<ShapeId, Shape> {
        if self.inner.doc.get_map(SHAPES).is_empty() {
            return HashMap::new();
        }
        self.inner
            .shapes()
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.id, s))
            .collect()
    }

    /// The pages page cards on this canvas show.
    pub fn card_pages(&self) -> Vec<PageId> {
        self.inner
            .shapes()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|s| s.page)
            .collect()
    }
}

/// Fills in which shapes an import changed, from the shapes before it.
pub(super) fn diff_shapes(page: &Page, before: &HashMap<ShapeId, Shape>, patch: &mut Patch) {
    let after = page.shape_snapshot();
    for (id, s) in &after {
        if before.get(id) != Some(s) {
            patch.shapes.push(*id);
        }
    }
    patch.shapes_removed = before
        .keys()
        .filter(|id| !after.contains_key(id))
        .copied()
        .collect();
    patch.shapes.sort_unstable();
    patch.shapes_removed.sort_unstable();
}

fn merge_patch(into: &mut Patch, from: Patch) {
    into.updated.extend(from.updated);
    into.removed.extend(from.removed);
    into.order_changed |= from.order_changed;
    into.shapes.extend(from.shapes);
    into.shapes_removed.extend(from.shapes_removed);
}

impl Inner {
    fn shape_map(&self, id: ShapeId) -> Option<LoroMap> {
        self.doc
            .get_map(SHAPES)
            .get(&id.to_string())?
            .into_container()
            .ok()?
            .into_map()
            .ok()
    }

    /// Which block holds each shape's text, from the page's `CanvasText` blocks. Two blocks
    /// for one shape (each device made one at once): the first shown wins.
    fn find_shape_blocks(&self) -> HashMap<ShapeId, BlockId> {
        let mut out = HashMap::new();
        for id in self.layout.display_iter() {
            if let BlockKind::CanvasText { shape } =
                attrs::read_kind(self.attrs_map_opt(id).as_ref())
            {
                out.entry(shape).or_insert(id);
            }
        }
        out
    }

    /// The block holding `shape`'s text, from the cache when it still holds there.
    fn block_of(&self, shape: ShapeId) -> Option<BlockId> {
        let holds = |b: BlockId| {
            self.layout.body_at(b).is_some()
                && attrs::read_kind(self.attrs_map_opt(b).as_ref())
                    == BlockKind::CanvasText { shape }
        };
        if let Some(map) = self.shape_blocks.borrow().as_ref() {
            match map.get(&shape) {
                Some(&b) if holds(b) => return Some(b),
                None => return None,
                // A block that's gone or changed: look again.
                Some(_) => {}
            }
        }
        let map = self.find_shape_blocks();
        let found = map.get(&shape).copied();
        self.shape_blocks.replace(Some(map));
        found
    }

    fn text_of(&self, shape: ShapeId) -> Result<Option<String>> {
        match self.block_of(shape) {
            Some(b) => Ok(Some(self.block(b)?.text())),
            None => Ok(None),
        }
    }

    fn shapes(&self) -> Result<Vec<Shape>> {
        let shapes = self.doc.get_map(SHAPES);
        let mut out = Vec::with_capacity(shapes.len());
        shapes.for_each(|key, value| {
            let (Ok(id), ValueOrContainer::Container(c)) = (key.parse::<ShapeId>(), value) else {
                return;
            };
            if let Ok(map) = c.into_map()
                && let Some(s) = read_shape(id, &map, self.text_of(id).ok().flatten())
            {
                out.push(s);
            }
        });
        out.sort_by(|a, b| a.z.cmp(&b.z).then(a.id.cmp(&b.id)));
        Ok(out)
    }
}

fn pair(v: [f64; 2]) -> LoroValue {
    LoroValue::List(vec![v[0].into(), v[1].into()].into())
}

fn read_pair(v: Option<&LoroValue>) -> Option<[f64; 2]> {
    let LoroValue::List(l) = v? else { return None };
    let num = |v: &LoroValue| match v {
        LoroValue::Double(d) => Some(*d),
        #[allow(clippy::cast_precision_loss)]
        LoroValue::I64(i) => Some(*i as f64),
        _ => None,
    };
    Some([num(l.first()?)?, num(l.get(1)?)?])
}

fn end_value(end: &End) -> LoroValue {
    let mut m = HashMap::new();
    if let Some(s) = end.shape {
        m.insert("shape".to_owned(), s.to_string().into());
    }
    m.insert("anchor".to_owned(), pair(end.anchor));
    m.insert("at".to_owned(), pair(end.at));
    LoroValue::Map(m.into())
}

fn read_end(v: Option<&LoroValue>) -> Option<End> {
    let LoroValue::Map(m) = v? else { return None };
    Some(End {
        shape: match m.get("shape") {
            Some(LoroValue::String(s)) => s.parse().ok(),
            _ => None,
        },
        anchor: read_pair(m.get("anchor")).unwrap_or([0.5, 0.5]),
        at: read_pair(m.get("at"))?,
    })
}

/// Writes `value` under `key` unless `now` (the map's values, read once) already has it;
/// `None` deletes the key.
fn put_value(
    map: &LoroMap,
    now: &HashMap<String, LoroValue>,
    key: &str,
    value: Option<LoroValue>,
) -> loro::LoroResult<()> {
    let was = now.get(key);
    match value {
        Some(v) if was != Some(&v) => map.insert(key, v),
        None if was.is_some() => map.delete(key),
        _ => Ok(()),
    }
}

fn write_fields(map: &LoroMap, s: &Shape) -> loro::LoroResult<()> {
    let now: HashMap<String, LoroValue> = match map.get_value() {
        LoroValue::Map(m) => m.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        _ => HashMap::new(),
    };
    let put = |key: &str, value: Option<LoroValue>| put_value(map, &now, key, value);
    put("type", Some(s.kind.name().into()))?;
    put("at", Some(pair(s.at)))?;
    put("size", Some(pair(s.size)))?;
    put("rot", (s.rot != 0.0).then(|| s.rot.into()))?;
    put("z", Some(s.z.as_str().into()))?;
    put("frame", s.frame.map(|f| f.to_string().into()))?;
    put("group", s.group.as_deref().map(Into::into))?;
    let st = &s.style;
    let text = |v: &Option<String>| v.as_deref().map(LoroValue::from);
    put("color", text(&st.color))?;
    put("fill", text(&st.fill))?;
    put("width", st.width.map(Into::into))?;
    put("dash", text(&st.dash))?;
    put("font", text(&st.font))?;
    put("align", text(&st.align))?;
    put("arrowStart", text(&st.arrow_start))?;
    put("arrowEnd", text(&st.arrow_end))?;
    put("route", text(&st.route))?;
    put("highlight", st.highlight.filter(|h| *h).map(Into::into))?;
    put("from", s.from.as_ref().map(end_value))?;
    put("to", s.to.as_ref().map(end_value))?;
    put(
        "ink",
        s.points
            .as_ref()
            .map(|p| LoroValue::Binary(pack_points(p).into())),
    )?;
    put("blob", text(&s.blob))?;
    put("mime", text(&s.mime))?;
    put("page", s.page.map(|p| p.to_string().into()))?;
    put("name", text(&s.name))?;
    put("locked", s.locked.then(|| true.into()))
}

fn read_shape(id: ShapeId, map: &LoroMap, text: Option<String>) -> Option<Shape> {
    let get = |k: &str| match map.get(k) {
        Some(ValueOrContainer::Value(v)) => Some(v),
        _ => None,
    };
    let string = |k: &str| match get(k) {
        Some(LoroValue::String(s)) => Some(s.to_string()),
        _ => None,
    };
    let number = |k: &str| match get(k) {
        Some(LoroValue::Double(d)) => Some(d),
        #[allow(clippy::cast_precision_loss)]
        Some(LoroValue::I64(i)) => Some(i as f64),
        _ => None,
    };
    let kind = ShapeKind::from_name(&string("type")?)?;
    Some(Shape {
        id,
        kind,
        at: read_pair(get("at").as_ref()).unwrap_or([0.0, 0.0]),
        size: read_pair(get("size").as_ref()).unwrap_or([0.0, 0.0]),
        rot: number("rot").unwrap_or(0.0),
        z: string("z").unwrap_or_else(|| "a0".to_owned()),
        frame: string("frame").and_then(|f| f.parse().ok()),
        group: string("group"),
        style: ShapeStyle {
            color: string("color"),
            fill: string("fill"),
            width: number("width"),
            dash: string("dash"),
            font: string("font"),
            align: string("align"),
            arrow_start: string("arrowStart"),
            arrow_end: string("arrowEnd"),
            route: string("route"),
            highlight: matches!(get("highlight"), Some(LoroValue::Bool(true))).then_some(true),
        },
        text: kind.has_text().then(|| text.unwrap_or_default()),
        from: read_end(get("from").as_ref()),
        to: read_end(get("to").as_ref()),
        points: match get("ink") {
            Some(LoroValue::Binary(b)) => unpack_points(&b),
            _ => None,
        },
        blob: string("blob"),
        mime: string("mime"),
        page: string("page").and_then(|p| p.parse().ok()),
        name: string("name"),
        locked: matches!(get("locked"), Some(LoroValue::Bool(true))),
    })
}
