// SPDX-License-Identifier: AGPL-3.0-or-later

//! Canvases (whiteboards) as a person draws on them: notes, text, shapes and connectors, page
//! cards and frames, read as a list and changed one shape at a time. Strokes drawn with the pen
//! and pictures are read, and can be moved or taken out, but not drawn.

use std::collections::HashSet;

use drusite_model::canvas::{End, Shape, ShapeEdit, ShapeKind};
use drusite_model::{PageKind, ShapeId};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::tools::{Tools, page_id, quote};
use crate::{Activity, Change, Effect, Notes, ToolError, ToolResult};

/// A shape to add, or what to change in one.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub(crate) struct ShapeSpec {
    /// note, text, rect, ellipse, diamond, triangle, line, connector, frame or page (a card
    /// showing a page).
    pub(crate) kind: Option<String>,
    /// Its left edge, in canvas units (pixels at 100%).
    pub(crate) x: Option<f64>,
    /// Its top edge.
    pub(crate) y: Option<f64>,
    pub(crate) width: Option<f64>,
    pub(crate) height: Option<f64>,
    /// A note's or shape's text, a connector's label.
    pub(crate) text: Option<String>,
    /// yellow, orange, red, pink, purple, blue, teal, green, gray or black.
    pub(crate) color: Option<String>,
    /// none, light or solid.
    pub(crate) fill: Option<String>,
    /// For a page card: the page's ID.
    pub(crate) page: Option<String>,
    /// For a frame: its name.
    pub(crate) name: Option<String>,
    /// For a connector or line: the shape it starts at, by ID. A connector meets each of its
    /// shapes at the side facing the other, and keeps to them as they move.
    pub(crate) from: Option<String>,
    /// For a connector or line: the shape it ends at, by ID.
    pub(crate) to: Option<String>,
    /// The frame it's in, by ID (its x and y are then from the frame's corner).
    pub(crate) frame: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReadCanvas {
    /// The canvas's page ID.
    pub(crate) canvas: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AddCanvasShapes {
    /// The canvas's page ID.
    pub(crate) canvas: String,
    /// The shapes, drawn in this order (later ones on top), at most 5000 at a time.
    #[serde(deserialize_with = "crate::tools::few::<_, _, 5000>")]
    pub(crate) shapes: Vec<ShapeSpec>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct UpdateCanvasShape {
    /// The canvas's page ID.
    pub(crate) canvas: String,
    /// The shape's ID, as read_canvas lists it.
    pub(crate) shape: String,
    /// What to change; what's left out stays.
    #[serde(flatten)]
    pub(crate) change: ShapeSpec,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DeleteCanvasShapes {
    /// The canvas's page ID.
    pub(crate) canvas: String,
    /// The shapes, by ID.
    pub(crate) shapes: Vec<String>,
}

fn shape_id(s: &str) -> ToolResult<ShapeId> {
    s.trim()
        .parse()
        .map_err(|_| ToolError::Invalid(format!("{s:?} isn't a shape ID (read_canvas lists them)")))
}

fn kind(s: &str) -> ToolResult<ShapeKind> {
    let k = ShapeKind::from_name(s.trim().to_ascii_lowercase().as_str()).ok_or_else(|| {
        ToolError::Invalid(format!(
            "no shape kind {}: use note, text, rect, ellipse, diamond, triangle, line, connector, frame or page",
            quote(s)
        ))
    })?;
    if matches!(k, ShapeKind::Ink | ShapeKind::Image) {
        return Err(ToolError::Invalid(
            "pen strokes and pictures are drawn in the app".to_owned(),
        ));
    }
    Ok(k)
}

/// The size a new shape of `kind` has in the app, when none is given.
fn default_size(kind: ShapeKind) -> [f64; 2] {
    match kind {
        ShapeKind::Note => [200.0, 200.0],
        ShapeKind::Text => [240.0, 40.0],
        ShapeKind::Frame => [800.0, 600.0],
        ShapeKind::Page => [320.0, 200.0],
        ShapeKind::Line | ShapeKind::Connector => [0.0, 0.0],
        _ => [160.0, 120.0],
    }
}

/// The digits stacking keys are written in, in the order they sort in (the app's own:
/// `ui/src/lib/canvas/geometry.ts`).
const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// The most of a key that's gone by: any app's is far shorter.
const LONGEST_KEY: usize = 256;

/// `count` stacking keys above `top`, each above the one before. They're all about as long, a
/// few digits more than what they share with `top`, and like every key they don't end in `0`, so
/// that one always fits between two.
fn keys_above(top: &str, count: usize) -> Vec<String> {
    // The start of `top`, with its first digit that isn't the last one raised by one.
    let mut start = String::new();
    let mut raised = '1';
    for c in top.chars().take(LONGEST_KEY) {
        if let Some(d) = DIGITS[1..].iter().find(|d| char::from(**d) > c) {
            raised = char::from(*d);
            break;
        }
        start.push(c);
    }
    start.push(raised);
    if count == 1 {
        return vec![start];
    }
    // Then a number as wide as the largest needs, its last digit from 1.
    let mut width = 1;
    while (DIGITS.len() - 1).saturating_mul(DIGITS.len().saturating_pow(width - 1)) < count {
        width += 1;
    }
    (0..count)
        .map(|i| {
            let mut digits = vec![DIGITS[i % 61 + 1]];
            let mut rest = i / 61;
            for _ in 1..width {
                digits.push(DIGITS[rest % 62]);
                rest /= 62;
            }
            let number = digits.iter().rev().map(|d| char::from(*d));
            start.chars().chain(number).collect()
        })
        .collect()
}

fn center(s: &Shape) -> [f64; 2] {
    [s.at[0] + s.size[0] / 2.0, s.at[1] + s.size[1] / 2.0]
}

/// Applies `spec` to `shape`; `all` are the canvas's shapes, for connector ends and frames.
fn apply(shape: &mut Shape, spec: &ShapeSpec, all: &[Shape]) -> ToolResult<()> {
    if let Some(x) = spec.x {
        shape.at[0] = x;
    }
    if let Some(y) = spec.y {
        shape.at[1] = y;
    }
    if let Some(w) = spec.width {
        shape.size[0] = w.max(1.0);
    }
    if let Some(h) = spec.height {
        shape.size[1] = h.max(1.0);
    }
    if let Some(t) = &spec.text {
        if !shape.kind.has_text() {
            return Err(ToolError::Invalid(format!(
                "a {} has no text",
                shape.kind.name()
            )));
        }
        shape.text = Some(t.clone());
    }
    if let Some(c) = &spec.color {
        shape.style.color = Some(c.trim().to_ascii_lowercase()).filter(|c| !c.is_empty());
    }
    if let Some(f) = &spec.fill {
        let f = f.trim().to_ascii_lowercase();
        if !matches!(f.as_str(), "none" | "light" | "solid") {
            return Err(ToolError::Invalid(
                "fill is none, light or solid".to_owned(),
            ));
        }
        shape.style.fill = Some(f);
    }
    if let Some(n) = &spec.name {
        shape.name = Some(n.trim().to_owned());
    }
    if let Some(p) = &spec.page {
        if shape.kind != ShapeKind::Page {
            return Err(ToolError::Invalid(
                "only a page card shows a page".to_owned(),
            ));
        }
        shape.page = Some(page_id(p)?);
    }
    if let Some(f) = &spec.frame {
        let id = shape_id(f)?;
        if !all.iter().any(|s| s.id == id && s.kind == ShapeKind::Frame) {
            return Err(ToolError::NotFound(
                "no such frame on the canvas".to_owned(),
            ));
        }
        shape.frame = Some(id);
    }
    for (end, which) in [(&spec.from, 0), (&spec.to, 1)] {
        let Some(e) = end else { continue };
        if !matches!(shape.kind, ShapeKind::Connector | ShapeKind::Line) {
            return Err(ToolError::Invalid(
                "only a connector or a line has ends".to_owned(),
            ));
        }
        let id = shape_id(e)?;
        let other = all
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| ToolError::NotFound("no such shape to connect".to_owned()))?;
        let at = center(other);
        let end = End {
            shape: Some(id),
            anchor: [0.5, 0.5],
            at,
        };
        if which == 0 {
            shape.from = Some(end);
        } else {
            shape.to = Some(end);
        }
    }
    // A connector's box spans its ends.
    if let (Some(a), Some(b)) = (&shape.from, &shape.to)
        && matches!(shape.kind, ShapeKind::Connector | ShapeKind::Line)
    {
        shape.at = [a.at[0].min(b.at[0]), a.at[1].min(b.at[1])];
        shape.size = [
            (a.at[0] - b.at[0]).abs().max(1.0),
            (a.at[1] - b.at[1]).abs().max(1.0),
        ];
        if shape.kind == ShapeKind::Connector && shape.style.arrow_end.is_none() {
            shape.style.arrow_end = Some("arrow".to_owned());
        }
    }
    Ok(())
}

/// One shape as read_canvas shows it.
fn line(s: &Shape) -> String {
    let mut out = format!(
        "- {} {} at ({:.0}, {:.0}), {:.0}×{:.0}",
        s.kind.name(),
        s.id,
        s.at[0],
        s.at[1],
        s.size[0],
        s.size[1]
    );
    if let Some(c) = &s.style.color {
        out.push_str(&format!(", {c}"));
    }
    if let Some(f) = s.frame {
        out.push_str(&format!(", in frame {f}"));
    }
    if let Some(n) = &s.name {
        out.push_str(&format!(", named {}", quote(n)));
    }
    if let Some(p) = s.page {
        out.push_str(&format!(", page {p}"));
    }
    if let (Some(a), Some(b)) = (&s.from, &s.to) {
        let id = |e: &End| {
            e.shape
                .map_or_else(|| "a point".to_owned(), |x| x.to_string())
        };
        out.push_str(&format!(", from {} to {}", id(a), id(b)));
    }
    if let Some(t) = s.text.as_deref().filter(|t| !t.is_empty()) {
        out.push_str(&format!(": {}", t.replace('\n', " / ")));
    }
    out.push('\n');
    out
}

impl<N: Notes> Tools<'_, N> {
    async fn canvas(
        &self,
        canvas: &str,
        write: bool,
    ) -> ToolResult<(crate::tools::Located, drusite_crdt::Page)> {
        let at = self.locate(canvas).await?;
        if at.node.kind != PageKind::Canvas {
            return Err(ToolError::Invalid("that page isn't a canvas".to_owned()));
        }
        if write {
            self.may_write(&at.info, Some(&at.node))?;
        }
        let page = self.notes.page(self.agent, at.info.id, at.node.id).await?;
        Ok((at, page))
    }

    async fn edit_canvas(
        &self,
        ws_id: drusite_model::WorkspaceId,
        id: drusite_model::PageId,
        mut page: drusite_crdt::Page,
        edits: &[ShapeEdit],
        tool: &str,
        summary: String,
    ) -> ToolResult<String> {
        let before = page.version();
        page.edit_shapes(edits)?;
        let after = page.version();
        if after == before {
            return Ok("Nothing changed: the canvas has that already.".to_owned());
        }
        let change = Change {
            pages: vec![(id, page.export_updates(&before)?)],
            ..Change::default()
        };
        drop(page);
        let activity = Activity {
            tool: tool.to_owned(),
            summary: summary.clone(),
            effects: vec![Effect::Page {
                page: id,
                before: before.encode(),
                after: after.encode(),
            }],
        };
        self.notes
            .commit(self.agent, ws_id, change, activity)
            .await?;
        Ok(format!("{summary}."))
    }

    pub(crate) async fn read_canvas(&self, a: ReadCanvas) -> ToolResult<String> {
        let (at, page) = self.canvas(&a.canvas, false).await?;
        let mut shapes = page.shapes()?;
        shapes.sort_by(|x, y| x.z.cmp(&y.z).then(x.id.cmp(&y.id)));
        let mut out = format!(
            "# {} (canvas, page {})\n\n{} shapes, bottom to top. Positions are in canvas units; a shape in a frame is placed from the frame's corner.\n\n",
            if at.node.title.is_empty() {
                "Untitled"
            } else {
                &at.node.title
            },
            at.node.id,
            shapes.len()
        );
        for s in &shapes {
            out.push_str(&line(s));
        }
        Ok(out)
    }

    pub(crate) async fn add_canvas_shapes(&self, a: AddCanvasShapes) -> ToolResult<String> {
        if a.shapes.is_empty() {
            return Err(ToolError::Invalid("there are no shapes to add".to_owned()));
        }
        let (at, page) = self.canvas(&a.canvas, true).await?;
        let mut all = page.shapes()?;
        // Each on top of what's there, and of the one before.
        let top = all.iter().map(|s| s.z.as_str()).max().unwrap_or("a0");
        let mut keys = keys_above(top, a.shapes.len()).into_iter();
        let mut seen = HashSet::new();
        let mut edits = Vec::new();
        let mut ids = Vec::new();
        for spec in &a.shapes {
            let k = kind(spec.kind.as_deref().unwrap_or("note"))?;
            let mut shape = Shape::new(k, [0.0, 0.0], default_size(k));
            if k == ShapeKind::Page && spec.page.is_none() {
                return Err(ToolError::Invalid(
                    "a page card needs the page it shows".to_owned(),
                ));
            }
            if let Some(p) = &spec.page
                && seen.insert(p)
            {
                // The page must be one the agent can see.
                self.locate(p).await?;
            }
            apply(&mut shape, spec, &all)?;
            shape.z = keys.next().unwrap_or_default();
            ids.push(shape.id);
            all.push(shape.clone());
            edits.push(ShapeEdit::Put {
                shape: Box::new(shape),
            });
        }
        let n = edits.len();
        let summary = format!(
            "Added {} to {}",
            if n == 1 {
                "a shape".to_owned()
            } else {
                format!("{n} shapes")
            },
            quote(&at.node.title)
        );
        let done = self
            .edit_canvas(
                at.info.id,
                at.node.id,
                page,
                &edits,
                "add_canvas_shapes",
                summary,
            )
            .await?;
        let list: Vec<String> = ids.iter().map(ToString::to_string).collect();
        Ok(format!("{done} Their IDs, in order: {}.", list.join(", ")))
    }

    pub(crate) async fn update_canvas_shape(&self, a: UpdateCanvasShape) -> ToolResult<String> {
        let (at, page) = self.canvas(&a.canvas, true).await?;
        let id = shape_id(&a.shape)?;
        let all = page.shapes()?;
        let mut shape = all
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| ToolError::NotFound("no such shape on the canvas".to_owned()))?;
        if a.change
            .kind
            .as_deref()
            .is_some_and(|k| kind(k).ok() != Some(shape.kind))
        {
            return Err(ToolError::Invalid(
                "a shape keeps its kind; take it out and add another".to_owned(),
            ));
        }
        if shape.locked {
            return Err(ToolError::Invalid(
                "that shape is locked; the person can unlock it in the app".to_owned(),
            ));
        }
        apply(&mut shape, &a.change, &all)?;
        let summary = format!(
            "Changed a {} on {}",
            shape.kind.name(),
            quote(&at.node.title)
        );
        self.edit_canvas(
            at.info.id,
            at.node.id,
            page,
            &[ShapeEdit::Put {
                shape: Box::new(shape),
            }],
            "update_canvas_shape",
            summary,
        )
        .await
    }

    pub(crate) async fn delete_canvas_shapes(&self, a: DeleteCanvasShapes) -> ToolResult<String> {
        if a.shapes.is_empty() {
            return Err(ToolError::Invalid("name the shapes to take out".to_owned()));
        }
        let (at, page) = self.canvas(&a.canvas, true).await?;
        let all = page.shapes()?;
        let mut edits = Vec::new();
        for s in &a.shapes {
            let id = shape_id(s)?;
            if !all.iter().any(|x| x.id == id) {
                return Err(ToolError::NotFound(format!("no shape {id} on the canvas")));
            }
            edits.push(ShapeEdit::Delete { shape: id });
        }
        let n = edits.len();
        let summary = format!(
            "Took {} off {}",
            if n == 1 {
                "a shape".to_owned()
            } else {
                format!("{n} shapes")
            },
            quote(&at.node.title)
        );
        self.edit_canvas(
            at.info.id,
            at.node.id,
            page,
            &edits,
            "delete_canvas_shapes",
            summary,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_above_in_order_and_stay_short() {
        for top in ["a0", "a0VVVV", "z", "zzz", "Zz9", "", "é", "zé", "~", "-a"] {
            for count in [1, 2, 61, 62, 3783, 5000] {
                let keys = keys_above(top, count);
                assert_eq!(keys.len(), count);
                assert!(top < keys[0].as_str(), "{top} {}", keys[0]);
                assert!(keys.is_sorted() && keys.windows(2).all(|k| k[0] != k[1]));
                assert!(
                    keys.iter()
                        .all(|k| k.len() <= top.len() + 4 && !k.ends_with('0'))
                );
            }
        }
        // One call after another, too.
        let mut top = "a0".to_owned();
        for _ in 0..1000 {
            let next = keys_above(&top, 10).pop().unwrap();
            assert!(next > top);
            top = next;
        }
        assert!(top.len() < 30, "{top}");
        assert!(keys_above(&"z".repeat(1 << 20), 3)[0].len() <= LONGEST_KEY + 2);
    }
}
