// SPDX-License-Identifier: AGPL-3.0-or-later

//! A published canvas: its board as one inline SVG, no JavaScript. Colours are the stylesheet's
//! (`--ink-*`, `--tag-*`), so the page follows light and dark as every published page does; text
//! is HTML in `foreignObject`, which wraps as the app's does.

use std::collections::HashMap;
use std::fmt::Write as _;

use drusite_model::ShapeId;
use drusite_model::canvas::{End, Shape, ShapeKind};

use super::{Links, escape_into};

type ById<'a> = HashMap<ShapeId, &'a Shape>;

fn frame_of<'a>(s: &Shape, all: &ById<'a>) -> Option<&'a Shape> {
    let f = all.get(&s.frame?)?;
    (f.kind == ShapeKind::Frame && f.id != s.id).then_some(*f)
}

fn origin(s: &Shape, all: &ById<'_>) -> (f64, f64) {
    match frame_of(s, all) {
        Some(f) => (f.at[0] + s.at[0], f.at[1] + s.at[1]),
        None => (s.at[0], s.at[1]),
    }
}

/// A shape's box on the board: x, y, w, h.
fn rect(s: &Shape, all: &ById<'_>) -> (f64, f64, f64, f64) {
    let (x, y) = origin(s, all);
    (x, y, s.size[0], s.size[1])
}

fn end_point(e: &End, all: &ById<'_>) -> (f64, f64) {
    match e.shape.and_then(|id| all.get(&id)) {
        Some(s) if s.kind != ShapeKind::Connector => {
            let (x, y, w, h) = rect(s, all);
            let (px, py) = (x + w * e.anchor[0], y + h * e.anchor[1]);
            if s.rot == 0.0 {
                return (px, py);
            }
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let (sin, cos) = s.rot.sin_cos();
            (
                cx + (px - cx) * cos - (py - cy) * sin,
                cy + (px - cx) * sin + (py - cy) * cos,
            )
        }
        _ => (e.at[0], e.at[1]),
    }
}

fn exit(anchor: [f64; 2]) -> bool {
    // Whether the nearest side is left or right (a horizontal exit).
    let [u, v] = anchor;
    u.min(1.0 - u) <= v.min(1.0 - v)
}

fn route(s: &Shape, all: &ById<'_>) -> Vec<(f64, f64)> {
    let (Some(from), Some(to)) = (&s.from, &s.to) else {
        return Vec::new();
    };
    let a = end_point(from, all);
    let b = end_point(to, all);
    if s.style.route.as_deref() != Some("elbow") {
        return vec![a, b];
    }
    let horizontal = match from.shape.filter(|id| all.contains_key(id)) {
        Some(_) => exit(from.anchor),
        None => true,
    };
    if horizontal {
        let mx = f64::midpoint(a.0, b.0);
        vec![a, (mx, a.1), (mx, b.1), b]
    } else {
        let my = f64::midpoint(a.1, b.1);
        vec![a, (a.0, my), (b.0, my), b]
    }
}

fn points(s: &Shape, all: &ById<'_>) -> Vec<(f64, f64)> {
    let (x, y) = origin(s, all);
    s.points
        .as_deref()
        .unwrap_or_default()
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| (x + t[0], y + t[1]))
        .collect()
}

fn bounds(shapes: &[&Shape], all: &ById<'_>) -> Option<(f64, f64, f64, f64)> {
    let mut b: Option<(f64, f64, f64, f64)> = None;
    let mut add = |x: f64, y: f64| {
        b = Some(match b {
            None => (x, y, x, y),
            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        });
    };
    for s in shapes {
        match s.kind {
            ShapeKind::Connector => route(s, all).into_iter().for_each(|(x, y)| add(x, y)),
            ShapeKind::Ink | ShapeKind::Line => {
                points(s, all).into_iter().for_each(|(x, y)| add(x, y));
            }
            _ => {
                let (x, y, w, h) = rect(s, all);
                // A frame's name sits above it.
                add(
                    x,
                    y - if s.kind == ShapeKind::Frame {
                        24.0
                    } else {
                        0.0
                    },
                );
                add(x + w, y + h);
            }
        }
    }
    b.map(|(x0, y0, x1, y1)| (x0, y0, x1 - x0, y1 - y0))
}

fn num(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r == r.trunc() {
        format!("{r:.0}")
    } else {
        format!("{r}")
    }
}

fn path(pts: &[(f64, f64)]) -> String {
    let mut d = String::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        let _ = write!(
            d,
            "{}{} {} ",
            if i == 0 { 'M' } else { 'L' },
            num(*x),
            num(*y)
        );
    }
    d.trim_end().to_owned()
}

/// A palette name, checked: anything else is the default.
fn color(name: Option<&str>) -> &'static str {
    match name {
        Some("gray") => "gray",
        Some("red") => "red",
        Some("orange") => "orange",
        Some("yellow") => "yellow",
        Some("green") => "green",
        Some("blue") => "blue",
        Some("purple") => "purple",
        Some("pink") => "pink",
        _ => "default",
    }
}

fn arrow(out: &mut String, tip: (f64, f64), from: (f64, f64), size: f64, ink: &str) {
    let a = (tip.1 - from.1).atan2(tip.0 - from.0);
    let p1 = (
        tip.0 - size * (a - 0.45).cos(),
        tip.1 - size * (a - 0.45).sin(),
    );
    let p2 = (
        tip.0 - size * (a + 0.45).cos(),
        tip.1 - size * (a + 0.45).sin(),
    );
    let _ = write!(
        out,
        "<path d=\"{}Z\" class=\"if-{ink}\"/>",
        path(&[tip, p1, p2])
    );
}

/// The board as an SVG, sized to what's on it. Page cards link to their page when it's
/// published too; images are shown when this page may serve them.
pub(super) fn svg(shapes: &[Shape], links: &dyn Links) -> String {
    let all: ById<'_> = shapes.iter().map(|s| (s.id, s)).collect();
    let mut ordered: Vec<&Shape> = shapes.iter().collect();
    ordered.sort_by(|a, b| a.z.cmp(&b.z).then(a.id.cmp(&b.id)));
    // Frames under everything, highlighter under the rest.
    ordered.sort_by_key(|s| match s.kind {
        ShapeKind::Frame => 0,
        ShapeKind::Ink if s.style.highlight == Some(true) => 1,
        _ => 2,
    });
    let Some((x, y, w, h)) = bounds(&ordered, &all) else {
        return "<p class=\"muted\">This canvas is empty.</p>".to_owned();
    };
    let pad = 24.0;
    let (vx, vy, vw, vh) = (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0);
    let mut out = String::with_capacity(256 + shapes.len() * 200);
    let _ = write!(
        out,
        "<svg class=\"canvas-board\" xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\" role=\"img\" aria-label=\"Canvas\">",
        num(vx),
        num(vy),
        num(vw),
        num(vh),
        num(vw),
        num(vh)
    );
    for s in &ordered {
        shape(&mut out, s, &all, links);
    }
    out.push_str("</svg>");
    out
}

fn shape(out: &mut String, s: &Shape, all: &ById<'_>, links: &dyn Links) {
    let (x, y, w, h) = rect(s, all);
    let ink = color(s.style.color.as_deref());
    let width = s.style.width.unwrap_or(2.0).clamp(0.5, 40.0);
    let rot = if s.rot != 0.0 && s.kind != ShapeKind::Connector {
        format!(
            " transform=\"rotate({} {} {})\"",
            num(s.rot.to_degrees()),
            num(x + w / 2.0),
            num(y + h / 2.0)
        )
    } else {
        String::new()
    };
    // Published pages allow no inline styles: colours are classes (`is-` ink stroke, `if-` ink
    // fill, `tf-` light fill), sizes are attributes.
    let dash = match s.style.dash.as_deref() {
        Some("dashed") => format!(
            " stroke-dasharray=\"{} {}\"",
            num(width * 4.0),
            num(width * 3.0)
        ),
        Some("dotted") => format!(" stroke-dasharray=\"{} {}\"", num(width), num(width * 2.5)),
        _ => String::new(),
    };
    let fill = match s.style.fill.as_deref() {
        Some("solid") => format!("if-{ink}"),
        Some("light") => format!("tf-{ink}"),
        _ => "nf".to_owned(),
    };
    let stroke = format!(
        "class=\"is-{ink} {fill}\" stroke-width=\"{}\"{dash}",
        num(width)
    );
    match s.kind {
        ShapeKind::Note => {
            let note = color(s.style.color.as_deref().or(Some("yellow")));
            let _ = write!(
                out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"4\" class=\"tf-{note}\"{rot}/>",
                num(x),
                num(y),
                num(w),
                num(h)
            );
        }
        ShapeKind::Rect => {
            let _ = write!(
                out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\" {stroke}{rot}/>",
                num(x),
                num(y),
                num(w),
                num(h),
                num(8f64.min(w / 4.0).min(h / 4.0))
            );
        }
        ShapeKind::Ellipse => {
            let _ = write!(
                out,
                "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" {stroke}{rot}/>",
                num(x + w / 2.0),
                num(y + h / 2.0),
                num(w / 2.0),
                num(h / 2.0)
            );
        }
        ShapeKind::Diamond | ShapeKind::Triangle => {
            let pts = if s.kind == ShapeKind::Diamond {
                vec![
                    (x + w / 2.0, y),
                    (x + w, y + h / 2.0),
                    (x + w / 2.0, y + h),
                    (x, y + h / 2.0),
                ]
            } else {
                vec![(x + w / 2.0, y), (x + w, y + h), (x, y + h)]
            };
            let _ = write!(out, "<path d=\"{}Z\" {stroke}{rot}/>", path(&pts));
        }
        ShapeKind::Line | ShapeKind::Connector => {
            let pts = if s.kind == ShapeKind::Line {
                points(s, all)
            } else {
                route(s, all)
            };
            if pts.len() >= 2 {
                let _ = write!(
                    out,
                    "<path d=\"{}\" class=\"is-{ink} nf\" stroke-width=\"{}\"{dash} stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                    path(&pts),
                    num(width)
                );
                let size = (width * 4.0).max(8.0);
                let end_default = if s.kind == ShapeKind::Connector {
                    "arrow"
                } else {
                    "none"
                };
                if s.style.arrow_end.as_deref().unwrap_or(end_default) == "arrow" {
                    arrow(out, pts[pts.len() - 1], pts[pts.len() - 2], size, ink);
                }
                if s.style.arrow_start.as_deref() == Some("arrow") {
                    arrow(out, pts[0], pts[1], size, ink);
                }
            }
        }
        ShapeKind::Ink => {
            let pts = points(s, all);
            let highlight = s.style.highlight == Some(true);
            let w =
                s.style.width.unwrap_or(3.0).clamp(0.5, 40.0) * if highlight { 4.0 } else { 1.0 };
            let _ = write!(
                out,
                "<path d=\"{}\" class=\"is-{ink} nf\" stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{}/>",
                path(&pts),
                num(w),
                if highlight { " opacity=\"0.35\"" } else { "" }
            );
        }
        ShapeKind::Frame => {
            let _ = write!(
                out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"6\" class=\"canvas-frame\"/><text x=\"{}\" y=\"{}\" class=\"canvas-frame-name\">",
                num(x),
                num(y),
                num(w),
                num(h),
                num(x),
                num(y - 6.0)
            );
            escape_into(out, s.name.as_deref().unwrap_or("Frame"));
            out.push_str("</text>");
        }
        ShapeKind::Image => {
            if let Some(src) = s.blob.as_deref().and_then(|b| links.file(b)) {
                out.push_str("<image href=\"");
                escape_into(out, &src);
                let _ = write!(
                    out,
                    "\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{rot}/>",
                    num(x),
                    num(y),
                    num(w),
                    num(h)
                );
            }
        }
        ShapeKind::Page => {
            let href = s.page.and_then(|p| links.page(p));
            if let Some(h) = &href {
                out.push_str("<a href=\"");
                escape_into(out, h);
                out.push_str("\">");
            }
            let _ = write!(
                out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"10\" class=\"canvas-card\"/>",
                num(x),
                num(y),
                num(w),
                num(h)
            );
            // Only a published page's card says which page it is.
            if href.is_some() {
                text(out, x, y, w, h, "Open page", "canvas-text card", &rot);
            }
            if href.is_some() {
                out.push_str("</a>");
            }
        }
        ShapeKind::Text => {}
    }
    if let Some(t) = s.text.as_deref().filter(|t| !t.trim().is_empty()) {
        let class = match s.kind {
            ShapeKind::Note => "canvas-text note".to_owned(),
            ShapeKind::Text => format!("canvas-text plain ink-{ink}"),
            ShapeKind::Connector => "canvas-text label".to_owned(),
            _ => "canvas-text centre".to_owned(),
        };
        let size = match s.style.font.as_deref() {
            Some("s") => 14,
            Some("l") => 26,
            Some("xl") => 40,
            Some("m") => 18,
            _ if matches!(s.kind, ShapeKind::Note | ShapeKind::Text) => 18,
            _ => 14,
        };
        let (tx, ty, tw, th) = if s.kind == ShapeKind::Connector {
            let pts = route(s, all);
            let i = pts.len().saturating_sub(1) / 2;
            let (a, b) = (pts.get(i).copied(), pts.get(i + 1).copied());
            match (a, b) {
                (Some(a), Some(b)) => {
                    let (cx, cy) = (f64::midpoint(a.0, b.0), f64::midpoint(a.1, b.1));
                    (cx - 80.0, cy - 14.0, 160.0, 28.0)
                }
                _ => return,
            }
        } else {
            (x, y, w, h.max(f64::from(size) * 1.6))
        };
        text(
            out,
            tx,
            ty,
            tw,
            th,
            t,
            &format!("{class} size-{size}"),
            &rot,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn text(out: &mut String, x: f64, y: f64, w: f64, h: f64, t: &str, class: &str, rot: &str) {
    let _ = write!(
        out,
        "<foreignObject x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{rot}><div xmlns=\"http://www.w3.org/1999/xhtml\" class=\"{class}\">",
        num(x),
        num(y),
        num(w),
        num(h)
    );
    escape_into(out, t);
    out.push_str("</div></foreignObject>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use drusite_model::PageId;

    struct NoLinks;
    impl Links for NoLinks {
        fn page(&self, _: PageId) -> Option<String> {
            None
        }
        fn file(&self, _: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn a_board_is_one_svg_with_its_text_escaped() {
        let mut note = Shape::new(ShapeKind::Note, [0.0, 0.0], [200.0, 200.0]);
        note.text = Some("<b>not bold</b>".into());
        note.style.color = Some("javascript:alert(1)".into());
        let frame = {
            let mut f = Shape::new(ShapeKind::Frame, [-50.0, -50.0], [400.0, 400.0]);
            f.name = Some("Ideas & plans".into());
            f
        };
        let html = svg(&[note, frame], &NoLinks);
        assert!(html.starts_with("<svg class=\"canvas-board\""));
        assert!(html.contains("&lt;b&gt;not bold&lt;/b&gt;"));
        assert!(html.contains("Ideas &amp; plans"));
        // An unknown colour is the default, never written as given.
        assert!(!html.contains("javascript"));
        assert!(html.contains("tf-default"));
        // No inline styles: published pages' CSP forbids them.
        assert!(!html.contains("style="));
        // The frame is drawn first, under the note.
        assert!(html.find("canvas-frame").unwrap() < html.find("<rect x=\"0\"").unwrap());
    }

    #[test]
    fn a_page_card_for_an_unpublished_page_says_nothing() {
        let mut card = Shape::new(ShapeKind::Page, [0.0, 0.0], [280.0, 200.0]);
        card.page = Some(PageId::new());
        let html = svg(&[card], &NoLinks);
        assert!(!html.contains("<a "));
        assert!(!html.contains("Open page"));
    }

    #[test]
    fn an_empty_board_says_so() {
        assert!(svg(&[], &NoLinks).contains("empty"));
    }
}
