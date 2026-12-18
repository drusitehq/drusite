<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A canvas you draw on: shapes on a 2D canvas, their text as DOM over it, and the tools.
  Pointer Events throughout: two fingers always pan and zoom, a pen always draws, and the
  wheel pans (⌘/Ctrl-wheel and pinch zoom).
-->
<script lang="ts">
  import { flushSync, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { End, PageId, PageInfo, Shape, ShapeId, ShapeKind } from "../../core/types";
  import { attachmentUrl, clipboardPicture, pastedFiles, pastesNothing, portable } from "../../editor/attachments";
  import Icon from "./CanvasIcon.svelte";
  import PageIcon from "../page/PageIcon.svelte";
  import Menu, { type MenuItem } from "../ui/Menu.svelte";
  import { locale, plural, t } from "../i18n/i18n";
  import type { IconName } from "../icons/icons";
  import type { CanvasIconName } from "./icons";
  import type { CanvasDoc } from "./doc.svelte";
  import { COLORS, COLOR_NAMES, type ColorName, NOTE_DEFAULT, type Paint, draw, noteFill, outlineBox, readPaint } from "./draw";
  import {
    type Camera,
    type Point,
    type Rect,
    Grid,
    FLOAT,
    between,
    bounds,
    box,
    centre,
    clampZoom,
    connectable,
    endPoint,
    fit,
    grow,
    overlaps,
    portPoint,
    ports,
    route,
    simplify,
    toScreen,
    toWorld,
    topAt,
    visible,
    zoomAt,
  } from "./geometry";
  import {
    type Tool,
    SIZES,
    boundsOf,
    bottomZ,
    copies,
    describe,
    fromClipboard,
    hasText,
    make,
    moved,
    newShapeId,
    placeInFrame,
    readingOrder,
    resized,
    snap,
    toClipboard,
    topZ,
  } from "./shapes";

  let {
    client,
    doc,
    canvas,
    title,
    pages,
    readOnly = false,
    focusShape = null,
    onopenpage,
    onerror,
  }: {
    client: CoreClient;
    doc: CanvasDoc;
    /** This canvas's page. */
    canvas: PageId;
    title: string;
    pages: PageInfo[];
    readOnly?: boolean;
    /** A shape to zoom to when the board opens (from a search hit). */
    focusShape?: ShapeId | null;
    onopenpage: (id: PageId) => void;
    onerror: (e: unknown) => void;
  } = $props();

  const phone = window.matchMedia?.("(max-width: 700px)").matches ?? false;
  const coarse = window.matchMedia?.("(pointer: coarse)").matches ?? false;
  const PEN_KEY = "drusite.canvas.penDraws";
  const VIEW_KEY = (id: string) => `drusite.canvas.view.${id}`;

  let host = $state<HTMLDivElement>(null!);
  let surface = $state<HTMLCanvasElement>(null!);
  let width = $state(0);
  let height = $state(0);
  let dpr = $state(window.devicePixelRatio || 1);
  let camera = $state<Camera>({ x: 0, y: 0, zoom: 1 });
  let tool = $state<Tool>("select");
  let color = $state<ColorName>("default");
  let noteColor = $state<ColorName>(NOTE_DEFAULT);
  let selected = $state<Set<ShapeId>>(new Set());
  let hover = $state<ShapeId | null>(null);
  /** A shape's connection points, shown while a connector's end is over it; `lit` is where it goes. */
  let portsOn = $state<{ shape: ShapeId; lit: number } | null>(null);
  /** The shapes to add, connected: beside a quick arrow, or at the loose end of a connector drawn from one. */
  let picker = $state<{ at: Point; from: ShapeId; dir: Dir; connector: ShapeId | null; drop: Point | null; hovered: boolean } | null>(null);
  let editing = $state<ShapeId | null>(null);
  let marquee = $state<Rect | null>(null);
  let guides = $state<{ x: number[]; y: number[] } | null>(null);
  let spaceHeld = $state(false);
  let penDraws = $state(localStorage.getItem(PEN_KEY) === "1");
  let menuAt = $state<HTMLElement | null>(null);
  let shapeMenu = $state<{ anchor: HTMLElement } | null>(null);
  let framesOpen = $state(false);
  let picking = $state(false);
  let pickQuery = $state("");
  let images = new Map<string, HTMLImageElement>();
  let paint = $state.raw<Paint | null>(null);
  let grid: Grid | null = null;
  let gridVersion = -1;
  let frameRequested = false;
  let live = $state("");

  const all = () => doc.shapes;
  const shapes = $derived.by(() => {
    void doc.version;
    return doc.ordered;
  });
  const frames = $derived(shapes.filter((s) => s.kind === "frame"));
  const effectiveTool = $derived<Tool>(spaceHeld ? "hand" : tool);
  const pageTitle = (id: PageId) => pages.find((p) => p.id === id)?.title ?? null;
  /** A new frame's name: the `n`th on the board. */
  const frameName = (n: number) => t("Frame {n}", { n });

  /** What's on screen (plus a screen's margin), for drawing and for the text layer. */
  const shown = $derived.by(() => {
    void doc.version;
    if (!grid || gridVersion !== doc.version) {
      grid = new Grid(doc.ordered, doc.shapes);
      gridVersion = doc.version;
    }
    const v = visible(camera, width, height);
    const near = grow(v, Math.max(v.w, v.h) * 0.5);
    const ids = grid.query(near);
    return doc.ordered.filter((s) => ids.has(s.id));
  });
  const texts = $derived(shown.filter((s) => (hasText(s.kind) && (s.text || editing === s.id)) || s.kind === "page"));

  // ---- Drawing ----

  function invalidate() {
    if (frameRequested) return;
    frameRequested = true;
    requestAnimationFrame(() => {
      frameRequested = false;
      render();
    });
  }

  /** The browser tests' frame budget reads how long each draw took, when they ask. */
  const timings = (window as { drusiteCanvasFrames?: number[] }).drusiteCanvasFrames;

  function render() {
    if (!surface) return;
    const ctx = surface.getContext("2d");
    if (!ctx) return;
    const t0 = timings ? performance.now() : 0;
    paint ??= readPaint(host);
    draw(ctx, shown, all(), paint, {
      camera,
      dpr,
      width,
      height,
      selected,
      hover,
      images,
      marquee,
      guides: guides ?? undefined,
    });
    timings?.push(performance.now() - t0);
  }

  $effect(() => {
    void [shown, camera, selected, hover, marquee, guides, width, height, dpr];
    invalidate();
  });

  // Images load once each; the board redraws as they arrive.
  $effect(() => {
    for (const s of shown) {
      if (s.kind !== "image" || !s.blob || images.has(s.blob)) continue;
      const img = new Image();
      images.set(s.blob, img);
      img.onload = invalidate;
      attachmentUrl(s.blob, s.mime ?? "image/png").then(
        (url) => (img.src = url),
        () => images.delete(s.blob!),
      );
    }
  });

  // The theme can change under the board.
  onMount(() => {
    const obs = new MutationObserver(() => {
      paint = null;
      invalidate();
    });
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    const media = window.matchMedia?.("(prefers-color-scheme: dark)");
    const theme = () => {
      paint = null;
      invalidate();
    };
    media?.addEventListener("change", theme);
    const ro = new ResizeObserver(() => {
      const r = host.getBoundingClientRect();
      width = r.width;
      height = r.height;
      dpr = window.devicePixelRatio || 1;
    });
    ro.observe(host);
    const r = host.getBoundingClientRect();
    width = r.width;
    height = r.height;
    // Where this device last looked, or the whole board.
    const saved = localStorage.getItem(VIEW_KEY(canvas));
    const focus = focusShape ? doc.get(focusShape) : undefined;
    if (focus) {
      camera = fit(box(focus, all()), width, height, 120, 1);
      selected = new Set([focus.id]);
    } else if (saved) {
      try {
        camera = JSON.parse(saved) as Camera;
      } catch {
        camera = fit(boundsOf(shapes, all()), width, height);
      }
    } else camera = fit(boundsOf(shapes, all()), width, height);
    const keepView = () => localStorage.setItem(VIEW_KEY(canvas), JSON.stringify(camera));
    window.addEventListener("pagehide", keepView);
    return () => {
      keepView();
      window.removeEventListener("pagehide", keepView);
      obs.disconnect();
      media?.removeEventListener("change", theme);
      ro.disconnect();
    };
  });

  // ---- Pointers ----

  type Drag =
    | { kind: "pan"; from: Point; camera: Camera }
    | { kind: "pinch"; d0: number; mid0: Point; camera: Camera }
    | { kind: "move"; from: Point; start: Map<ShapeId, Shape>; moved: boolean }
    | { kind: "resize"; id: ShapeId; corner: [number, number]; start: Shape; startBox: Rect }
    | { kind: "rotate"; id: ShapeId; centre: Point; start: Shape; a0: number }
    | { kind: "marquee"; from: Point; add: boolean; base: Set<ShapeId> }
    | { kind: "create"; shape: Shape; from: Point }
    | { kind: "ink"; shape: Shape; pts: number[] }
    | { kind: "erase"; gone: Set<ShapeId> }
    | { kind: "connect"; shape: Shape; end: "from" | "to"; quick?: boolean }
    | { kind: "quick"; from: ShapeId; dir: Dir; start: Point };

  const pointers = new Map<number, { x: number; y: number; type: string }>();
  let drag: Drag | null = null;
  /** Bumped as each gesture ends, for what's hidden while one's under way (the style bar). */
  let settled = $state(0);
  let penDown = false;

  function local(e: PointerEvent | MouseEvent | WheelEvent): Point {
    const r = host.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  }

  const slop = () => (coarse ? 10 : 4) / camera.zoom;

  function shapeAt(p: Point, pick: (s: Shape) => boolean = (s) => !s.locked): Shape | null {
    return topAt(shown, all(), p, slop(), pick);
  }

  function pinchState(): { d: number; mid: Point } | null {
    const ps = [...pointers.values()].filter((p) => p.type === "touch");
    if (ps.length < 2) return null;
    const [a, b] = ps;
    if (!a || !b) return null;
    return { d: Math.hypot(a.x - b.x, a.y - b.y), mid: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } };
  }

  /** Drops what a gesture was doing: an unfinished shape is dropped, a move is kept. */
  function cancelGesture() {
    if (drag && drag.kind !== "create" && drag.kind !== "ink" && drag.kind !== "pan" && drag.kind !== "pinch" && drag.kind !== "marquee") doc.end();
    drag = null;
    marquee = null;
    guides = null;
    inkPreview = null;
  }

  let inkPreview = $state<Shape | null>(null);

  function down(e: PointerEvent) {
    if (e.button !== 0 && e.button !== 1 && e.pointerType === "mouse") return;
    const p = local(e);
    // Palm rejection: while a pen is down, and once a pen has been used, touches pan.
    if (e.pointerType === "touch" && penDown) return;
    pointers.set(e.pointerId, { ...p, type: e.pointerType });
    host.setPointerCapture?.(e.pointerId);
    host.focus({ preventScroll: true });
    if (editing) finishEditing();
    if (picker) closePicker();
    const pinch = pinchState();
    if (pinch) {
      // A second finger: whatever the first started becomes a pan and zoom.
      cancelGesture();
      drag = { kind: "pinch", d0: pinch.d, mid0: pinch.mid, camera: { ...camera } };
      return;
    }
    const w = toWorld(camera, p);
    if (e.button === 1 || effectiveTool === "hand") {
      drag = { kind: "pan", from: p, camera: { ...camera } };
      return;
    }
    if (e.pointerType === "pen") {
      penDown = true;
      if (!penDraws) {
        penDraws = true;
        localStorage.setItem(PEN_KEY, "1");
      }
    }
    if (readOnly) {
      drag = { kind: "pan", from: p, camera: { ...camera } };
      return;
    }
    const drawing = e.pointerType === "pen" && tool !== "eraser" && tool !== "select" ? true : e.pointerType === "pen" && tool === "select" && !shapeAt(w);
    const t: Tool = drawing ? (tool === "highlighter" ? "highlighter" : "pen") : e.pointerType === "touch" && penDraws && tool !== "select" ? "hand" : tool;
    if (t === "hand") {
      drag = { kind: "pan", from: p, camera: { ...camera } };
      return;
    }
    if (t === "select") return selectDown(e, p, w);
    if (t === "pen" || t === "highlighter") {
      const s = make("ink", w, [0, 0], topZ(shapes));
      s.style.color = color;
      s.style.width = t === "highlighter" ? 6 : 3;
      if (t === "highlighter") s.style.highlight = true;
      drag = { kind: "ink", shape: s, pts: [0, 0, e.pointerType === "pen" ? e.pressure || 0.5 : 0.5] };
      inkPreview = { ...s, points: drag.pts.slice() };
      return;
    }
    if (t === "eraser") {
      drag = { kind: "erase", gone: new Set() };
      erase(w);
      return;
    }
    if (t === "connector" || t === "line") {
      const s = make(t, w, [0, 0], topZ(shapes));
      s.style.color = color;
      if (t === "connector") {
        s.from = endAt(w, null).end;
        s.to = { shape: null, anchor: FLOAT, at: [w.x, w.y] };
        s.text = "";
      } else s.points = [0, 0, 0.5, 0, 0, 0.5];
      drag = { kind: "connect", shape: s, end: "to" };
      doc.change([s], [], false);
      return;
    }
    if (t === "page") {
      pickAt = w;
      picking = true;
      return;
    }
    if (t === "image") {
      pickAt = w;
      pickImage();
      return;
    }
    // A shape from a click (its default size) or a drag.
    const kind = t as ShapeKind;
    // No size until it's dragged out: a click gets the default size, centred where it was.
    const s = make(kind, w, [0, 0], kind === "frame" ? bottomZ(shapes) : topZ(shapes));
    if (kind === "note") s.style.color = noteColor;
    else if (kind !== "frame" && kind !== "text") s.style.color = color;
    else if (kind === "text" && color !== "default") s.style.color = color;
    if (kind === "frame") s.name = frameName(frames.length + 1);
    drag = { kind: "create", shape: s, from: w };
  }

  function selectDown(e: PointerEvent, p: Point, w: Point) {
    const handle = handleAt(p);
    if (handle) return startHandle(handle, p);
    const hit = shapeAt(w);
    if (hit) {
      const group = groupOf(hit);
      if (e.shiftKey || e.metaKey) {
        const next = new Set(selected);
        const on = !next.has(hit.id);
        for (const id of group) on ? next.add(id) : next.delete(id);
        selected = next;
        return;
      }
      if (!selected.has(hit.id)) selected = new Set(group);
      const start = new Map<ShapeId, Shape>();
      for (const id of selected) {
        const s = doc.get(id);
        if (s) start.set(id, s);
      }
      // A connector dragged by itself lets go of the shapes it was on, from where it's drawn;
      // one dragged with its shapes stays on them.
      for (const [id, s] of start) {
        if (s.kind !== "connector") continue;
        const pts = route(s, all());
        const loose = (e: End | null, p: Point | undefined): End | null =>
          e?.shape && !start.has(e.shape) && p ? { shape: null, anchor: FLOAT, at: [p.x, p.y] } : e;
        start.set(id, { ...s, from: loose(s.from, pts[0]), to: loose(s.to, pts[pts.length - 1]) });
      }
      drag = { kind: "move", from: w, start, moved: false };
      return;
    }
    if (e.pointerType === "touch") {
      // One finger on empty board pans; a marquee is a long press, then a drag.
      drag = { kind: "pan", from: p, camera: { ...camera } };
      longPress = setTimeout(() => {
        if (drag?.kind === "pan") drag = { kind: "marquee", from: w, add: false, base: new Set() };
      }, 450);
      return;
    }
    drag = { kind: "marquee", from: w, add: e.shiftKey, base: e.shiftKey ? new Set(selected) : new Set() };
    if (!e.shiftKey) selected = new Set();
  }

  let longPress: ReturnType<typeof setTimeout> | undefined;

  /** The shape and its group's other members. */
  function groupOf(s: Shape): ShapeId[] {
    if (!s.group) return [s.id];
    return shapes.filter((x) => x.group === s.group).map((x) => x.id);
  }

  /** The connection point of `s` within reach of `w`, if one is. */
  function portNear(s: Shape, w: Point): number {
    const reach = (coarse ? 22 : 12) / camera.zoom;
    let best = -1;
    let bd = reach;
    ports(s.kind).forEach((a, i) => {
      const p = portPoint(s, all(), a);
      const d = Math.hypot(p.x - w.x, p.y - w.y);
      if (d <= bd) {
        bd = d;
        best = i;
      }
    });
    return best;
  }

  /** A shape under `w` a connector's end can go on (or near enough to one of its points). */
  function connectTarget(w: Point, skip: ShapeId | null): Shape | null {
    const ok = (x: Shape) => !x.locked && connectable(x) && x.id !== skip && x.kind !== "frame";
    const hit = shapeAt(w, ok);
    if (hit) return hit;
    // Just outside a shape, by one of its points.
    for (let i = shown.length - 1; i >= 0; i--) {
      const x = shown[i]!;
      if (ok(x) && portNear(x, w) >= 0) return x;
    }
    return null;
  }

  /**
   * Where a connector's end dropped at `w` goes: on a point of the shape under it when it's near
   * one, else floating on that shape (meeting it on the side facing the other end), else loose
   * where it is. `other` is the shape the other end is on: a loose drop on it again is no end.
   */
  function endAt(w: Point, other: ShapeId | null, self: ShapeId | null = null): { end: End; target: Shape | null; port: number } {
    const target = connectTarget(w, self);
    const port = target ? portNear(target, w) : -1;
    if (!target || (target.id === other && port < 0)) return { end: { shape: null, anchor: FLOAT, at: [w.x, w.y] }, target: null, port: -1 };
    const anchor = port >= 0 ? ports(target.kind)[port]! : FLOAT;
    return { end: { shape: target.id, anchor, at: [w.x, w.y] }, target, port };
  }

  function move(e: PointerEvent) {
    const p = local(e);
    if (pointers.has(e.pointerId)) pointers.set(e.pointerId, { ...p, type: e.pointerType });
    const w = toWorld(camera, p);
    if (!drag) {
      if (e.pointerType === "mouse" && effectiveTool === "select") {
        hover = shapeAt(w)?.id ?? null;
        hoverQuick(p);
      }
      if (e.pointerType !== "touch" && effectiveTool === "connector") {
        // Where a connector would start: the shape's points, lit when one's in reach.
        const { target, port } = endAt(w, null);
        hover = target?.id ?? null;
        portsOn = target ? { shape: target.id, lit: port } : null;
      }
      return;
    }
    switch (drag.kind) {
      case "pan": {
        if (Math.hypot(p.x - drag.from.x, p.y - drag.from.y) > 6) clearTimeout(longPress);
        camera = { ...drag.camera, x: drag.camera.x - (p.x - drag.from.x) / camera.zoom, y: drag.camera.y - (p.y - drag.from.y) / camera.zoom };
        break;
      }
      case "pinch": {
        const s = pinchState();
        if (!s) break;
        const z = clampZoom(drag.camera.zoom * (s.d / Math.max(1, drag.d0)));
        // The world point under the first midpoint stays under the fingers.
        const w0 = toWorld(drag.camera, drag.mid0);
        camera = { zoom: z, x: w0.x - s.mid.x / z, y: w0.y - s.mid.y / z };
        break;
      }
      case "move": {
        let d = { x: w.x - drag.from.x, y: w.y - drag.from.y };
        if (!drag.moved && Math.hypot(d.x, d.y) * camera.zoom < 3) break;
        drag.moved = true;
        const start = drag.start;
        const startAll = new Map(all());
        for (const [id, s] of start) startAll.set(id, s);
        const moving = boundsOf(start.values(), startAll);
        if (moving && !e.metaKey && !e.ctrlKey) {
          const shifted = { ...moving, x: moving.x + d.x, y: moving.y + d.y };
          const others = shown.filter((s) => !start.has(s.id) && s.kind !== "ink" && s.kind !== "connector").map((s) => box(s, all()));
          const sn = snap(shifted, others, 6 / camera.zoom);
          d = { x: d.x + sn.d.x, y: d.y + sn.d.y };
          guides = sn.guides.x.length || sn.guides.y.length ? sn.guides : null;
        }
        // A shape in a frame that's moving with it stays put relative to the frame.
        const next = [...start.values()].filter((s) => !(s.frame && start.has(s.frame))).map((s) => moved(s, d));
        doc.change(next, [], false);
        break;
      }
      case "resize": {
        const b = drag.startBox;
        const [cx, cy] = drag.corner;
        let x0 = cx === 0 ? w.x : b.x;
        let x1 = cx === 1 ? w.x : b.x + b.w;
        let y0 = cy === 0 ? w.y : b.y;
        let y1 = cy === 1 ? w.y : b.y + b.h;
        if (e.shiftKey && b.w > 0 && b.h > 0) {
          const ratio = b.w / b.h;
          const nw = Math.abs(x1 - x0);
          const nh = nw / ratio;
          if (cy === 0) y0 = y1 - nh;
          else y1 = y0 + nh;
        }
        const r = { x: Math.min(x0, x1), y: Math.min(y0, y1), w: Math.max(8, Math.abs(x1 - x0)), h: Math.max(8, Math.abs(y1 - y0)) };
        doc.change([resized(drag.start, r, all())], [], false);
        break;
      }
      case "rotate": {
        let a = drag.start.rot + Math.atan2(w.y - drag.centre.y, w.x - drag.centre.x) - drag.a0;
        if (e.shiftKey) a = Math.round(a / (Math.PI / 12)) * (Math.PI / 12);
        doc.change([{ ...drag.start, rot: Math.abs(a) < 0.01 ? 0 : a }], [], false);
        break;
      }
      case "marquee": {
        const r = { x: Math.min(drag.from.x, w.x), y: Math.min(drag.from.y, w.y), w: Math.abs(w.x - drag.from.x), h: Math.abs(w.y - drag.from.y) };
        marquee = r;
        const next = new Set(drag.base);
        for (const s of shown) {
          if (s.locked) continue;
          const b = s.kind === "connector" || s.kind === "line" || s.kind === "ink" ? outlineBox(s, all()) : box(s, all());
          if (b.x >= r.x && b.y >= r.y && b.x + b.w <= r.x + r.w && b.y + b.h <= r.y + r.h) next.add(s.id);
        }
        selected = next;
        break;
      }
      case "create": {
        const f = drag.from;
        drag.shape = { ...drag.shape, at: [Math.min(f.x, w.x), Math.min(f.y, w.y)], size: [Math.abs(w.x - f.x), Math.abs(w.y - f.y)] };
        if (drag.shape.size[0] * camera.zoom > 4) doc.change([drag.shape], [], false);
        break;
      }
      case "ink": {
        const s = drag.shape;
        const events = e.getCoalescedEvents?.() ?? [e];
        for (const ev of events) {
          const q = toWorld(camera, local(ev));
          drag.pts.push(q.x - s.at[0], q.y - s.at[1], ev.pointerType === "pen" ? ev.pressure || 0.5 : 0.5);
        }
        inkPreview = { ...s, points: drag.pts.slice() };
        doc.change([], [], false);
        invalidateInk();
        break;
      }
      case "erase":
        erase(w);
        break;
      case "quick": {
        // Dragged off its arrow: a connector from the shape, its loose end under the pointer.
        if (Math.hypot(p.x - drag.start.x, p.y - drag.start.y) < 6) break;
        const src = doc.get(drag.from);
        if (!src) break;
        closePicker();
        const c = make("connector", w, [0, 0], topZ(shapes));
        c.from = { shape: src.id, anchor: FLOAT, at: [w.x, w.y] };
        c.to = { shape: null, anchor: FLOAT, at: [w.x, w.y] };
        c.text = "";
        doc.change([c], [], false);
        drag = { kind: "connect", shape: c, end: "to", quick: true };
        break;
      }
      case "connect": {
        const s = drag.shape;
        if (s.kind === "line") {
          const pts = s.points!.slice();
          pts[3] = w.x - s.at[0];
          pts[4] = w.y - s.at[1];
          if (e.shiftKey) {
            // 45° steps.
            const a = Math.round(Math.atan2(pts[4]!, pts[3]!) / (Math.PI / 4)) * (Math.PI / 4);
            const len = Math.hypot(pts[3]!, pts[4]!);
            pts[3] = Math.cos(a) * len;
            pts[4] = Math.sin(a) * len;
          }
          drag.shape = { ...s, points: pts, size: [Math.abs(pts[3]!), Math.abs(pts[4]!)] };
        } else {
          const other = (drag.end === "to" ? s.from : s.to)?.shape ?? null;
          const { end, target, port } = endAt(w, other, s.id);
          drag.shape = { ...s, [drag.end]: end };
          hover = target?.id ?? null;
          portsOn = target ? { shape: target.id, lit: port } : null;
        }
        doc.change([drag.shape], [], false);
        break;
      }
    }
  }

  // A stroke being drawn is drawn over the board, without waiting for the document.
  let inkFrame = false;
  function invalidateInk() {
    if (inkFrame) return;
    inkFrame = true;
    requestAnimationFrame(() => {
      inkFrame = false;
      render();
      if (!inkPreview || !surface || !paint) return;
      const ctx = surface.getContext("2d");
      if (!ctx) return;
      const m = new Map(all());
      m.set(inkPreview.id, inkPreview);
      draw(ctx, [...shown, inkPreview], m, paint, { camera, dpr, width, height, selected, hover: null, images });
    });
  }

  function erase(w: Point) {
    if (drag?.kind !== "erase") return;
    const hit = shapeAt(w, (s) => !s.locked && (s.kind === "ink" || s.kind === "line"));
    if (hit && !drag.gone.has(hit.id)) {
      drag.gone.add(hit.id);
      doc.change([], [hit.id], false);
    }
  }

  function up(e: PointerEvent) {
    pointers.delete(e.pointerId);
    if (e.pointerType === "pen") penDown = false;
    clearTimeout(longPress);
    if (!drag) return;
    const d = drag;
    if (d.kind === "pinch") {
      // One finger lifted: the other carries on panning.
      const rest = [...pointers.values()][0];
      drag = rest ? { kind: "pan", from: rest, camera: { ...camera } } : null;
      return;
    }
    drag = null;
    settled++;
    guides = null;
    marquee = null;
    switch (d.kind) {
      case "move": {
        if (!d.moved) {
          // A click on a selected shape with text starts editing it, as a second click would.
          break;
        }
        // Shapes land in the frame they're dropped over (or leave theirs).
        const out: Shape[] = [];
        for (const id of d.start.keys()) {
          const s = doc.get(id);
          if (!s || (s.frame && d.start.has(s.frame))) continue;
          const placed = placeInFrame(s, all(), frames.filter((f) => !d.start.has(f.id)));
          if (placed !== s) out.push(placed);
        }
        if (out.length) doc.change(out, [], false);
        doc.end();
        announce(plural(d.start.size, "Moved {n} item", "Moved {n} items"));
        break;
      }
      case "resize":
      case "rotate":
      case "erase":
        doc.end();
        break;
      case "create": {
        let s = d.shape;
        if (s.size[0] * camera.zoom < 6 || s.size[1] * camera.zoom < 6) {
          // A click: the default size, centred where it was clicked.
          const size = SIZES[s.kind] ?? [160, 100];
          s = { ...s, at: [d.from.x - size[0] / 2, d.from.y - size[1] / 2], size: [size[0], size[1]] };
          if (s.kind === "text") s.at = [d.from.x, d.from.y - 16];
        }
        s = placeInFrame(s, all(), frames);
        doc.commit([s]);
        selected = new Set([s.id]);
        if (s.kind !== "frame") tool = "select";
        if (hasText(s.kind) && s.kind !== "connector") void edit(s.id);
        break;
      }
      case "ink": {
        inkPreview = null;
        const s = d.shape;
        const pts = simplify(d.pts, 0.5 / camera.zoom);
        // Points relative to the stroke's own corner.
        let x0 = Infinity;
        let y0 = Infinity;
        let x1 = -Infinity;
        let y1 = -Infinity;
        for (let i = 0; i < pts.length; i += 3) {
          x0 = Math.min(x0, pts[i]!);
          y0 = Math.min(y0, pts[i + 1]!);
          x1 = Math.max(x1, pts[i]!);
          y1 = Math.max(y1, pts[i + 1]!);
        }
        const rel = pts.map((v, i) => (i % 3 === 0 ? v - x0 : i % 3 === 1 ? v - y0 : v));
        const stroke: Shape = { ...s, at: [s.at[0] + x0, s.at[1] + y0], size: [Math.max(1, x1 - x0), Math.max(1, y1 - y0)], points: rel };
        doc.commit([placeInFrame(stroke, all(), frames)]);
        break;
      }
      case "quick":
        // A click on an arrow: a copy of the shape that way, connected.
        clearTimeout(quickTimer);
        addConnected(d.from, d.dir, null);
        break;
      case "connect": {
        hover = null;
        portsOn = null;
        const s = doc.get(d.shape.id) ?? d.shape;
        const len =
          s.kind === "line" ? Math.hypot(s.points?.[3] ?? 0, s.points?.[4] ?? 0) : Math.hypot((s.to?.at[0] ?? 0) - (s.from?.at[0] ?? 0), (s.to?.at[1] ?? 0) - (s.from?.at[1] ?? 0));
        if (len * camera.zoom < 6 && !(s.kind === "connector" && s.to?.shape && s.to.shape !== s.from?.shape)) {
          doc.change([], [s.id]);
          doc.end();
          break;
        }
        doc.end();
        selected = new Set([s.id]);
        tool = "select";
        if (d.quick && s.kind === "connector" && !s.to?.shape && s.from?.shape) {
          // Dropped on nothing: pick what goes there.
          const at = local(e);
          picker = { at, from: s.from.shape, dir: dirToward(s.from.shape, toWorld(camera, at)), connector: s.id, drop: toWorld(camera, at), hovered: false };
        }
        break;
      }
      case "pan":
      case "marquee":
        if (selected.size) announce(plural(selected.size, "{n} selected", "{n} selected"));
        break;
    }
  }

  function dblclick(e: MouseEvent) {
    if (readOnly) {
      const s = shapeAt(toWorld(camera, local(e)), () => true);
      if (s?.kind === "page" && s.page) onopenpage(s.page);
      return;
    }
    const w = toWorld(camera, local(e));
    const s = shapeAt(w);
    if (s?.kind === "page" && s.page) return onopenpage(s.page);
    if (s && hasText(s.kind)) return void edit(s.id);
    if (s?.kind === "frame") return void renameFrame(s);
    if (!s && tool === "select") {
      // A new note where the empty board was double-clicked.
      const size = SIZES.note!;
      const n = make("note", { x: w.x - size[0] / 2, y: w.y - size[1] / 2 }, [size[0], size[1]], topZ(shapes));
      n.style.color = noteColor;
      const placed = placeInFrame(n, all(), frames);
      doc.commit([placed]);
      selected = new Set([placed.id]);
      void edit(placed.id);
    }
  }

  function wheel(e: WheelEvent) {
    e.preventDefault();
    // The picker stays by its arrow, so it goes when the board moves under it.
    if (picker) closePicker();
    const p = local(e);
    if (e.ctrlKey || e.metaKey) {
      // A trackpad's pinch, or ⌘-wheel.
      camera = zoomAt(camera, camera.zoom * Math.exp(-e.deltaY * 0.01), p);
    } else {
      const k = e.deltaMode === 1 ? 16 : 1;
      camera = { ...camera, x: camera.x + (e.deltaX * k) / camera.zoom, y: camera.y + (e.deltaY * k) / camera.zoom };
    }
  }

  // ---- Handles (selection box corners, rotation, connector ends) ----

  type Handle = { kind: "corner"; corner: [number, number] } | { kind: "rotate" } | { kind: "end"; end: "from" | "to" } | { kind: "quick"; dir: Dir };

  const single = $derived.by(() => {
    void doc.version;
    if (selected.size !== 1 || readOnly) return null;
    const s = doc.get([...selected][0]!);
    return s && !s.locked ? s : null;
  });

  const handles = $derived.by(() => {
    void camera;
    const s = single;
    if (!s) return [] as { h: Handle; at: Point }[];
    if (s.kind === "connector") {
      // At the ends as drawn: a floating end is on its shape's outline, not its centre.
      const pts = route(s, all());
      const at = { from: pts[0], to: pts[pts.length - 1] };
      return (["from", "to"] as const).filter((k) => s[k]).map((k) => ({ h: { kind: "end", end: k } as Handle, at: toScreen(camera, at[k] ?? endPoint(s[k]!, all())) }));
    }
    if (s.kind === "line") return [];
    const b = box(s, all());
    const c = { x: b.x + b.w / 2, y: b.y + b.h / 2 };
    const rot = (p: Point) => {
      if (!s.rot) return p;
      const cos = Math.cos(s.rot);
      const sin = Math.sin(s.rot);
      return { x: c.x + (p.x - c.x) * cos - (p.y - c.y) * sin, y: c.y + (p.x - c.x) * sin + (p.y - c.y) * cos };
    };
    const out = (
      [
        [0, 0],
        [1, 0],
        [0, 1],
        [1, 1],
      ] as [number, number][]
    ).map((k) => ({ h: { kind: "corner", corner: k } as Handle, at: toScreen(camera, rot({ x: b.x + b.w * k[0], y: b.y + b.h * k[1] })) }));
    // Rotation is off the top-right corner, out of the way of the arrow above.
    const off = 18 / camera.zoom;
    if (s.kind !== "frame" && s.kind !== "page") out.push({ h: { kind: "rotate" }, at: toScreen(camera, rot({ x: b.x + b.w + off, y: b.y - off })) });
    // Shown while it's typed in too: type, then an arrow for the next, and type in that.
    if (quickable(s)) {
      const r = bounds(s, all());
      const tl = toScreen(camera, { x: r.x, y: r.y });
      const br = toScreen(camera, { x: r.x + r.w, y: r.y + r.h });
      const g = coarse ? 30 : 24;
      const mx = (tl.x + br.x) / 2;
      const my = (tl.y + br.y) / 2;
      const at: Record<Dir, Point> = { up: { x: mx, y: tl.y - g }, right: { x: br.x + g, y: my }, down: { x: mx, y: br.y + g }, left: { x: tl.x - g, y: my } };
      for (const dir of DIRS) out.push({ h: { kind: "quick", dir }, at: at[dir] });
    }
    return out;
  });

  /** The connection points of the shape a connector's end is over, on screen. */
  const portDots = $derived.by(() => {
    void camera;
    void doc.version;
    const on = portsOn;
    const s = on ? doc.get(on.shape) : undefined;
    if (!on || !s) return [] as { at: Point; lit: boolean }[];
    return ports(s.kind).map((a, i) => ({ at: toScreen(camera, portPoint(s, all(), a)), lit: i === on.lit }));
  });

  function handleAt(p: Point): Handle | null {
    for (const { h, at } of handles) {
      const r = h.kind === "quick" ? (coarse ? 20 : 13) : coarse ? 18 : 8;
      if (Math.hypot(p.x - at.x, p.y - at.y) <= r) return h;
    }
    return null;
  }

  function startHandle(h: Handle, p: Point) {
    const s = single!;
    if (h.kind === "quick") {
      clearTimeout(quickTimer);
      drag = { kind: "quick", from: s.id, dir: h.dir, start: p };
      // A long press is the shapes to pick from, as hovering is with a mouse.
      quickTimer = setTimeout(() => {
        if (drag?.kind !== "quick") return;
        drag = null;
        openPicker(s.id, h.dir, false);
      }, 450);
      return;
    }
    doc.begin([s.id]);
    if (h.kind === "corner") {
      drag = { kind: "resize", id: s.id, corner: h.corner, start: s, startBox: box(s, all()) };
    } else if (h.kind === "rotate") {
      const b = box(s, all());
      const centre = { x: b.x + b.w / 2, y: b.y + b.h / 2 };
      drag = { kind: "rotate", id: s.id, centre, start: s, a0: -Math.PI / 2 };
    } else {
      drag = { kind: "connect", shape: s, end: h.end };
    }
  }

  // ---- Adding connected shapes (the arrows round a selected shape) ----

  type Dir = "up" | "right" | "down" | "left";
  const DIRS: Dir[] = ["up", "right", "down", "left"];
  const STEP: Record<Dir, Point> = { up: { x: 0, y: -1 }, right: { x: 1, y: 0 }, down: { x: 0, y: 1 }, left: { x: -1, y: 0 } };
  /** The space between a shape and the one added beside it. */
  const GAP = 80;
  let quickTimer: ReturnType<typeof setTimeout> | undefined;
  let quickHover = $state<Dir | null>(null);

  /** Whether a shape gets the arrows that add a connected one. */
  const quickable = (s: Shape) => connectable(s) && s.kind !== "frame" && !readOnly;

  /** Which way from shape `id` board point `w` is, as one of the four arrows. */
  function dirToward(id: ShapeId, w: Point): Dir {
    const s = doc.get(id);
    const c = s ? centre(s, all()) : w;
    const dx = w.x - c.x;
    const dy = w.y - c.y;
    return Math.abs(dx) >= Math.abs(dy) ? (dx >= 0 ? "right" : "left") : dy >= 0 ? "down" : "up";
  }

  /** With a mouse, resting on an arrow shows what it can add. */
  function hoverQuick(p: Point) {
    const h = handleAt(p);
    const dir = h?.kind === "quick" ? h.dir : null;
    if (picker?.hovered && !dir && picker.connector === null) {
      // Moved well away from the arrow: the shapes go.
      if (Math.hypot(p.x - picker.at.x, p.y - picker.at.y) > 90) closePicker();
    }
    if (dir === quickHover) return;
    quickHover = dir;
    clearTimeout(quickTimer);
    if (dir && single) {
      const id = single.id;
      quickTimer = setTimeout(() => openPicker(id, dir, true), 500);
    }
  }

  function openPicker(from: ShapeId, dir: Dir, hovered: boolean) {
    const h = handles.find((x) => x.h.kind === "quick" && x.h.dir === dir);
    if (!h) return;
    const d = STEP[dir];
    picker = { at: { x: h.at.x + d.x * 22, y: h.at.y + d.y * 22 }, from, dir, connector: null, drop: null, hovered };
  }

  /** The picker's size as drawn, to keep it on the board. */
  let pickerW = $state(120);
  let pickerH = $state(82);

  /** Where the picker goes: off its arrow's point `at` the way `dir` points, kept on the board. */
  function pickerPlace(at: Point, dir: Dir): Point {
    const m = 8;
    const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(v, Math.max(lo, hi)));
    const x = dir === "left" ? clamp(at.x, pickerW + m, width - m) : dir === "right" ? clamp(at.x, m, width - pickerW - m) : clamp(at.x, pickerW / 2 + m, width - pickerW / 2 - m);
    const y = dir === "up" ? clamp(at.y, pickerH + m, height - m) : dir === "down" ? clamp(at.y, m, height - pickerH - m) : clamp(at.y, pickerH / 2 + m, height - pickerH / 2 - m);
    return { x, y };
  }

  function closePicker() {
    clearTimeout(quickTimer);
    picker = null;
  }

  /** The kinds the picker offers, the shape's own first. */
  const PICKS: { kind: ShapeKind; icon: IconName | CanvasIconName; label: string }[] = [
    { kind: "rect", icon: "square", label: t("Rectangle") },
    { kind: "ellipse", icon: "circle", label: t("Ellipse") },
    { kind: "diamond", icon: "diamond", label: t("Diamond") },
    { kind: "triangle", icon: "triangle", label: t("Triangle") },
    { kind: "note", icon: "sticky-note", label: t("Sticky note") },
    { kind: "text", icon: "type", label: t("Text") },
  ];

  /**
   * Adds a shape beside `fromId` (`dir` of it, or centred on `drop`) and connects the two: a
   * copy of it, or a new `kind`. A connector already drawn (`connector`) gets the new shape at
   * its loose end; otherwise a new one joins them. One step of undo.
   */
  function addConnected(fromId: ShapeId, dir: Dir, kind: ShapeKind | null, connector: ShapeId | null = null, drop: Point | null = null) {
    closePicker();
    const src = doc.get(fromId);
    if (!src || readOnly) return;
    const k = kind ?? src.kind;
    const size: [number, number] = k === src.kind ? [src.size[0], src.size[1]] : (SIZES[k] ?? [160, 100]);
    const b = box(src, all());
    const c = { x: b.x + b.w / 2, y: b.y + b.h / 2 };
    const d = STEP[dir];
    let at: Point;
    if (drop) at = { x: drop.x - size[0] / 2, y: drop.y - size[1] / 2 };
    else {
      // Beside it, centred on it across; further along while something's already there.
      const along = d.x !== 0 ? b.w / 2 + GAP + size[0] / 2 : b.h / 2 + GAP + size[1] / 2;
      const step = d.x !== 0 ? size[0] + GAP / 2 : size[1] + GAP / 2;
      let mid = { x: c.x + d.x * along, y: c.y + d.y * along };
      for (let i = 0; i < 12; i++) {
        const r = { x: mid.x - size[0] / 2, y: mid.y - size[1] / 2, w: size[0], h: size[1] };
        if (!shown.some((x) => x.id !== src.id && x.kind !== "frame" && x.kind !== "connector" && overlaps(grow(r, 8), bounds(x, all())))) break;
        mid = { x: mid.x + d.x * step, y: mid.y + d.y * step };
      }
      at = { x: mid.x - size[0] / 2, y: mid.y - size[1] / 2 };
    }
    let n = make(k, at, size, topZ(shapes));
    if (k === src.kind) {
      n.style = { ...src.style };
      if (k === "page") n.page = null;
    } else if (k === "note") n.style.color = noteColor;
    else if (k !== "text") n.style.color = color;
    if (k === "text") n.at = [at.x, at.y + size[1] / 2 - 16];
    n = placeInFrame(n, all(), frames);
    const end: End = { shape: n.id, anchor: FLOAT, at: [at.x + size[0] / 2, at.y + size[1] / 2] };
    const existing = connector ? doc.get(connector) : undefined;
    let line: Shape;
    if (existing) line = { ...existing, to: end };
    else {
      line = make("connector", c, [0, 0], topZ(shapes));
      line.from = { shape: src.id, anchor: FLOAT, at: [c.x, c.y] };
      line.to = end;
      line.text = "";
    }
    // The new shape under the connector, so the arrowhead shows on its edge.
    line = { ...line, z: between(n.z, null) };
    doc.commit([n, line]);
    selected = new Set([n.id]);
    tool = "select";
    // Brought into view when it's gone past the edge (a phone's narrow board, mostly).
    reveal(n);
    announce(t("Added a connected shape"));
    // Ready to type in, where there's a keyboard that won't cover it.
    if (hasText(n.kind) && !coarse) void edit(n.id);
  }

  // ---- Text ----

  let editor = $state<HTMLTextAreaElement | null>(null);

  async function edit(id: ShapeId) {
    if (readOnly) return;
    const s = doc.get(id);
    if (!s || !hasText(s.kind)) return;
    editing = id;
    selected = new Set([id]);
    doc.begin([id]);
    // The editor is drawn and focused now, inside the tap or click: phones open the keyboard
    // only for a focus the person's own gesture made.
    flushSync();
    editor?.focus();
    editor?.setSelectionRange(editor.value.length, editor.value.length);
  }

  function typed(e: Event) {
    const s = editing ? doc.get(editing) : undefined;
    if (!s) return;
    const ta = e.currentTarget as HTMLTextAreaElement;
    const next: Shape = { ...s, text: ta.value };
    // Notes and text grow to fit what's typed.
    if (s.kind === "note" || s.kind === "text") {
      // The field may be drawn scaled down (see the template): its own height is that much more.
      const k = coarse ? Math.min(1, fontSize(s) / 16) : 1;
      const need = (ta.scrollHeight * k) / camera.zoom;
      const min = s.kind === "note" ? 200 : 32;
      if (need > s.size[1] + 1 || (s.kind === "text" && Math.abs(need - s.size[1]) > 1)) next.size = [s.size[0], Math.max(min, need)];
    }
    doc.change([next], [], false);
  }

  function finishEditing() {
    if (!editing) return;
    const s = doc.get(editing);
    editing = null;
    // An empty free text is gone once you leave it.
    if (s && s.kind === "text" && !s.text?.trim()) doc.change([], [s.id]);
    doc.end();
    host?.focus({ preventScroll: true });
  }

  function editorKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      finishEditing();
    } else if (e.key === "Tab" && editing && doc.get(editing)?.kind === "note") {
      // Tab makes the next note beside this one.
      e.preventDefault();
      const s = doc.get(editing)!;
      finishEditing();
      const n = make("note", { x: s.at[0] + s.size[0] + 24, y: s.at[1] }, [200, 200], topZ(shapes));
      n.style = { ...s.style };
      n.frame = s.frame;
      doc.commit([n]);
      void edit(n.id);
    }
  }

  async function renameFrame(f: Shape) {
    const name = window.prompt(t("Frame name"), f.name ?? "");
    if (name === null) return;
    doc.commit([{ ...f, name: name.trim() || null }]);
  }

  /** The font size a shape's text is drawn at, in canvas units. */
  function fontSize(s: Shape): number {
    const k = s.style.font ?? (s.kind === "note" ? "m" : s.kind === "text" ? "m" : "s");
    return { s: 14, m: 18, l: 26, xl: 40 }[k] ?? 18;
  }

  function textBox(s: Shape): Rect {
    if (s.kind === "connector") {
      const pts = route(s, all());
      const mid = pts.length ? pts[Math.floor((pts.length - 1) / 2)]! : { x: 0, y: 0 };
      const next = pts[Math.floor((pts.length - 1) / 2) + 1] ?? mid;
      const c = { x: (mid.x + next.x) / 2, y: (mid.y + next.y) / 2 };
      return { x: c.x - 80, y: c.y - 14, w: 160, h: 28 };
    }
    return box(s, all());
  }

  // ---- Keyboard ----

  function key(e: KeyboardEvent) {
    if (editing) return;
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === " " && !e.repeat) {
      spaceHeld = true;
      e.preventDefault();
      return;
    }
    if (mod && e.key.toLowerCase() === "z") {
      e.preventDefault();
      if (readOnly) return;
      const ids = e.shiftKey ? doc.redo() : doc.undo();
      selected = new Set(ids);
      return;
    }
    if (mod && e.key.toLowerCase() === "y") {
      e.preventDefault();
      if (!readOnly) selected = new Set(doc.redo());
      return;
    }
    if (mod && e.key.toLowerCase() === "a") {
      e.preventDefault();
      selected = new Set(shapes.map((s) => s.id));
      return;
    }
    if (mod && e.key.toLowerCase() === "d" && !readOnly) {
      e.preventDefault();
      duplicate();
      return;
    }
    if (mod && (e.key === "=" || e.key === "+")) {
      e.preventDefault();
      zoomBy(1.25);
      return;
    }
    if (mod && e.key === "-") {
      e.preventDefault();
      zoomBy(0.8);
      return;
    }
    if (mod && e.key === "0") {
      e.preventDefault();
      camera = zoomAt(camera, 1, { x: width / 2, y: height / 2 });
      return;
    }
    if (e.shiftKey && e.code === "Digit1") return zoomToFit();
    if (e.shiftKey && e.code === "Digit2") return zoomToSelection();
    if ((e.key === "Delete" || e.key === "Backspace") && selected.size && !readOnly) {
      e.preventDefault();
      remove();
      return;
    }
    if (e.key === "Escape" && picker) {
      closePicker();
      return;
    }
    if (e.key === "Escape") {
      selected = new Set();
      tool = "select";
      return;
    }
    if (e.key === "Enter" && single && hasText(single.kind)) {
      e.preventDefault();
      void edit(single.id);
      return;
    }
    if (e.key === "Tab") {
      // Through shapes in reading order.
      const order = readingOrder(shapes, all());
      if (!order.length) return;
      e.preventDefault();
      const at = single ? order.findIndex((s) => s.id === single!.id) : -1;
      const next = order[(at + (e.shiftKey ? -1 : 1) + order.length) % order.length]!;
      selected = new Set([next.id]);
      reveal(next);
      announce(describe(next, all(), pageTitle));
      return;
    }
    if (e.altKey && e.key.startsWith("Arrow") && single && quickable(single)) {
      // Alt and an arrow: a copy of the shape that way, connected, as its arrow does.
      e.preventDefault();
      const dir: Record<string, Dir> = { ArrowUp: "up", ArrowRight: "right", ArrowDown: "down", ArrowLeft: "left" };
      addConnected(single.id, dir[e.key]!, null);
      return;
    }
    if (e.key.startsWith("Arrow") && selected.size && !readOnly) {
      e.preventDefault();
      const step = e.shiftKey ? 10 : 1;
      const d = { x: e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0, y: e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0 };
      const out = [...selected].map((id) => doc.get(id)).filter((s): s is Shape => !!s && !(s.frame && selected.has(s.frame)));
      doc.commit(out.map((s) => moved(s, d)));
      return;
    }
    if (e.key === "]" && selected.size && !readOnly) return restack(mod ? "front" : "forward");
    if (e.key === "[" && selected.size && !readOnly) return restack(mod ? "back" : "backward");
    if (mod || e.altKey || readOnly) return;
    const tools: Record<string, Tool> = {
      v: "select",
      h: "hand",
      n: "note",
      t: "text",
      r: "rect",
      o: "ellipse",
      d: "diamond",
      a: "connector",
      l: "line",
      p: "pen",
      e: "eraser",
      f: "frame",
    };
    const t = tools[e.key.toLowerCase()];
    if (t) {
      choose(e.shiftKey && t === "pen" ? "highlighter" : t);
      e.preventDefault();
    }
  }

  function keyUp(e: KeyboardEvent) {
    if (e.key === " ") spaceHeld = false;
  }

  function reveal(s: Shape) {
    const b = box(s, all());
    const v = visible(camera, width, height);
    if (b.x >= v.x && b.y >= v.y && b.x + b.w <= v.x + v.w && b.y + b.h <= v.y + v.h) return;
    camera = { ...camera, x: b.x + b.w / 2 - width / 2 / camera.zoom, y: b.y + b.h / 2 - height / 2 / camera.zoom };
  }

  function announce(text: string) {
    live = "";
    queueMicrotask(() => (live = text));
  }

  // ---- Commands ----

  function selectedShapes(): Shape[] {
    return [...selected].map((id) => doc.get(id)).filter((s): s is Shape => !!s);
  }

  function remove() {
    const ids = new Set(selected);
    // A frame takes what's in it.
    for (const s of shapes) if (s.frame && ids.has(s.frame)) ids.add(s.id);
    doc.commit([], [...ids]);
    announce(plural(ids.size, "Deleted {n} item", "Deleted {n} items"));
    selected = new Set();
  }

  function duplicate() {
    const src = selectedShapes();
    if (!src.length) return;
    const inFrames = shapes.filter((s) => s.frame && selected.has(s.frame) && !selected.has(s.id));
    let z = topZ(shapes);
    const out = copies([...src, ...inFrames], { x: 24, y: 24 }, () => (z = between(z, null)));
    doc.commit(out);
    selected = new Set(out.slice(0, src.length).map((s) => s.id));
  }

  function restack(how: "front" | "back" | "forward" | "backward") {
    const sel = selectedShapes().sort((a, b) => (a.z < b.z ? -1 : 1));
    if (!sel.length) return;
    const rest = shapes.filter((s) => !selected.has(s.id));
    let out: Shape[] = [];
    if (how === "front" || how === "back") {
      let z = how === "front" ? topZ(shapes) : bottomZ(shapes);
      const lowest = how === "back" ? between(null, rest[0]?.z ?? null) : null;
      if (lowest) z = lowest;
      out = sel.map((s) => {
        const next = { ...s, z };
        z = how === "front" ? between(z, null) : between(z, rest[0]?.z ?? null);
        return next;
      });
    } else {
      // One step past the next shape above (or below) the selection that overlaps it.
      const b = boundsOf(sel, all());
      const over = rest.filter((s) => b && overlaps(box(s, all()), b));
      if (how === "forward") {
        const above = over.find((s) => s.z > sel[sel.length - 1]!.z);
        if (!above) return;
        const after = shapes.find((s) => s.z > above.z && !selected.has(s.id));
        let z = between(above.z, after?.z ?? null);
        out = sel.map((s) => {
          const n = { ...s, z };
          z = between(z, after?.z ?? null);
          return n;
        });
      } else {
        const below = [...over].reverse().find((s) => s.z < sel[0]!.z);
        if (!below) return;
        const before = [...shapes].reverse().find((s) => s.z < below.z && !selected.has(s.id));
        let z = between(before?.z ?? null, below.z);
        out = [...sel].reverse().map((s) => {
          const n = { ...s, z };
          z = between(before?.z ?? null, z);
          return n;
        });
      }
    }
    doc.commit(out);
  }

  function setStyle(change: Partial<Shape["style"]>) {
    const out = selectedShapes().map((s) => ({ ...s, style: { ...s.style, ...change } }));
    if (out.length) doc.commit(out);
  }

  function pickColor(c: ColorName) {
    const sel = selectedShapes();
    if (sel.length) setStyle({ color: c });
    if (!sel.length || sel.every((s) => s.kind === "note")) noteColor = c === "default" ? NOTE_DEFAULT : c;
    if (!sel.length || sel.some((s) => s.kind !== "note")) color = c;
  }

  function group() {
    const sel = selectedShapes();
    if (sel.length < 2) return;
    const g = sel.every((s) => s.group && s.group === sel[0]!.group) ? null : newShapeId();
    doc.commit(sel.map((s) => ({ ...s, group: g })));
  }

  function lock() {
    const sel = selectedShapes();
    const on = !sel.every((s) => s.locked);
    doc.commit(sel.map((s) => ({ ...s, locked: on })));
    if (on) selected = new Set();
  }

  function zoomBy(k: number) {
    const z = clampZoom(camera.zoom * k);
    camera = zoomAt(camera, z, { x: width / 2, y: height / 2 });
  }

  function zoomToFit() {
    camera = fit(boundsOf(shapes, all()), width, height, 48, 1);
  }

  function zoomToSelection() {
    const r = boundsOf(selectedShapes(), all());
    if (r) camera = fit(r, width, height, 80, 2);
  }

  function zoomTo(s: Shape) {
    camera = fit(box(s, all()), width, height, 64, 2);
    framesOpen = false;
  }

  // ---- Clipboard, drops, images, page cards ----

  function copy(e: ClipboardEvent) {
    if (editing || !selected.size) return;
    const sel = selectedShapes();
    const inFrames = shapes.filter((s) => s.frame && selected.has(s.frame) && !selected.has(s.id));
    e.clipboardData?.setData("text/plain", toClipboard([...sel, ...inFrames]));
    e.preventDefault();
  }

  function cut(e: ClipboardEvent) {
    if (editing || !selected.size || readOnly) return;
    copy(e);
    remove();
  }

  function paste(e: ClipboardEvent) {
    if (editing || readOnly) return;
    const files = pastedFiles(e.clipboardData).filter((f) => f.type.startsWith("image/"));
    const center = toWorld(camera, { x: width / 2, y: height / 2 });
    if (files.length) {
      e.preventDefault();
      void addImages(files, center);
      return;
    }
    // A picture the webview left out of the paste (a Mac's HEIC screenshot), from the app.
    if (pastesNothing(e.clipboardData)) {
      e.preventDefault();
      void clipboardPicture().then((file) => file && addImages([file], center));
      return;
    }
    const text = e.clipboardData?.getData("text/plain") ?? "";
    if (!text) return;
    e.preventDefault();
    const shapesIn = fromClipboard(text);
    let z = topZ(shapes);
    const nextZ = () => (z = between(z, null));
    if (shapesIn) {
      const out = copies(shapesIn, { x: 24, y: 24 }, nextZ);
      doc.commit(out);
      selected = new Set(out.map((s) => s.id));
      return;
    }
    const id = text.trim();
    if (pages.some((p) => p.id === id)) return void addPageCard(id as PageId, center);
    // Plain text: a note for each paragraph.
    const paras = text
      .split(/\n\s*\n/)
      .map((t) => t.trim())
      .filter(Boolean)
      .slice(0, 50);
    const out = paras.map((t, i) => {
      const n = make("note", { x: center.x - 100 + (i % 5) * 224, y: center.y - 100 + Math.floor(i / 5) * 224 }, [200, 200], nextZ());
      n.text = t;
      n.style.color = noteColor;
      return n;
    });
    doc.commit(out);
    selected = new Set(out.map((s) => s.id));
  }

  function dragOver(e: DragEvent) {
    if (readOnly) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
  }

  function drop(e: DragEvent) {
    if (readOnly) return;
    e.preventDefault();
    const w = toWorld(camera, local(e));
    const files = pastedFiles(e.dataTransfer, false).filter((f) => f.type.startsWith("image/"));
    if (files.length) return void addImages(files, w);
    const id = e.dataTransfer?.getData("text/plain")?.trim();
    if (id && pages.some((p) => p.id === id)) addPageCard(id as PageId, w);
  }

  let pickAt: Point | null = null;
  let filePicker = $state<HTMLInputElement>(null!);

  function pickImage() {
    filePicker.value = "";
    filePicker.click();
  }

  function picked() {
    const files = [...(filePicker.files ?? [])];
    const at = pickAt ?? toWorld(camera, { x: width / 2, y: height / 2 });
    pickAt = null;
    tool = "select";
    if (files.length) void addImages(files, at);
  }

  async function addImages(files: File[], at: Point) {
    const out: Shape[] = [];
    let z = topZ(shapes);
    for (const [i, picked] of files.entries()) {
      try {
        const f = await portable(picked);
        const bytes = new Uint8Array(await f.arrayBuffer());
        let bin = "";
        for (let j = 0; j < bytes.length; j += 0x8000) bin += String.fromCharCode(...bytes.subarray(j, j + 0x8000));
        const kind = await client.addAttachment(f.name, f.type, btoa(bin));
        if (kind.type !== "attachment") continue;
        const url = await attachmentUrl(kind.blob, kind.mime);
        const img = new Image();
        img.src = url;
        await img.decode().catch(() => {});
        images.set(kind.blob, img);
        const k = Math.min(1, 480 / Math.max(img.naturalWidth || 480, img.naturalHeight || 360));
        const size: [number, number] = [(img.naturalWidth || 480) * k, (img.naturalHeight || 360) * k];
        const s = make("image", { x: at.x - size[0] / 2 + i * 24, y: at.y - size[1] / 2 + i * 24 }, size, z);
        z = between(z, null);
        s.blob = kind.blob;
        s.mime = kind.mime;
        s.name = kind.name;
        out.push(placeInFrame(s, all(), frames));
      } catch (e) {
        onerror(e);
      }
    }
    if (out.length) {
      doc.commit(out);
      selected = new Set(out.map((s) => s.id));
    }
  }

  function addPageCard(page: PageId, at: Point) {
    const size = SIZES.page!;
    const s = make("page", { x: at.x - size[0] / 2, y: at.y - size[1] / 2 }, [size[0], size[1]], topZ(shapes));
    s.page = page;
    const placed = placeInFrame(s, all(), frames);
    doc.commit([placed]);
    selected = new Set([placed.id]);
    tool = "select";
  }

  async function newPageCard() {
    picking = false;
    try {
      const p = await client.createPage(canvas, "");
      addPageCard(p.id, pickAt ?? toWorld(camera, { x: width / 2, y: height / 2 }));
    } catch (e) {
      onerror(e);
    }
    pickAt = null;
  }

  const pickable = $derived(
    pages
      .filter((p) => p.id !== canvas && p.title.toLowerCase().includes(pickQuery.trim().toLowerCase()))
      .slice(0, 30),
  );

  // Page cards' first lines, loaded once each while they're on screen and big enough to read.
  let excerpts = $state<Record<string, string[]>>({});
  const loading = new Set<string>();
  $effect(() => {
    if (camera.zoom < 0.4) return;
    for (const s of texts) {
      if (s.kind !== "page" || !s.page || excerpts[s.page] || loading.has(s.page) || !pageTitle(s.page)) continue;
      const id = s.page;
      loading.add(id);
      void client
        .openPage(id)
        .then(async (view) => {
          excerpts = { ...excerpts, [id]: view.blocks.map((b) => b.spans.map((x) => x.text).join("")).filter((t) => t.trim()).slice(0, 6) };
          await client.closePage(id);
        })
        .catch(() => {});
    }
  });

  // ---- Toolbar ----

  const TOOLS: { tool: Tool; icon: IconName | CanvasIconName; label: string; key: string; phone?: boolean }[] = [
    { tool: "select", icon: "mouse-pointer-2", label: t("Select"), key: "V", phone: true },
    { tool: "hand", icon: "hand", label: t("Hand"), key: "H", phone: true },
    { tool: "note", icon: "sticky-note", label: t("Sticky note"), key: "N", phone: true },
    { tool: "text", icon: "type", label: t("Text"), key: "T" },
    { tool: "rect", icon: "square", label: t("Rectangle"), key: "R", phone: true },
    { tool: "ellipse", icon: "circle", label: t("Ellipse"), key: "O" },
    { tool: "diamond", icon: "diamond", label: t("Diamond"), key: "D" },
    { tool: "triangle", icon: "triangle", label: t("Triangle"), key: "" },
    { tool: "connector", icon: "spline", label: t("Connector"), key: "A" },
    { tool: "line", icon: "move-up-right", label: t("Line"), key: "L" },
    { tool: "pen", icon: "pen-line", label: t("Pen"), key: "P", phone: true },
    { tool: "highlighter", icon: "highlighter", label: t("Highlighter"), key: "⇧P" },
    { tool: "eraser", icon: "eraser", label: t("Eraser"), key: "E" },
    { tool: "frame", icon: "frame", label: t("Frame"), key: "F" },
    { tool: "page", icon: "file-text", label: t("Page"), key: "" },
    { tool: "image", icon: "image", label: t("Image"), key: "" },
  ];
  const mainTools = $derived(phone ? TOOLS.filter((t) => t.phone) : TOOLS);
  const moreTools = $derived(phone ? TOOLS.filter((t) => !t.phone) : []);
  let moreAt = $state<HTMLElement | null>(null);

  function choose(t: Tool) {
    tool = t;
    portsOn = null;
    closePicker();
    if (t !== "select" && t !== "hand") selected = new Set();
    if (t === "image") {
      pickAt = null;
      pickImage();
    } else if (t === "page") {
      pickAt = null;
      picking = true;
    }
  }

  function boardMenu(): MenuItem[] {
    return [
      { label: t("Zoom to fit"), icon: "maximize-2", hint: "⇧1", run: zoomToFit },
      { label: t("Frames"), icon: "table-of-contents", run: () => (framesOpen = true) },
      { label: penDraws ? t("Fingers draw too") : t("Fingers pan, pen draws"), icon: "square-pen", run: () => togglePen() },
      { label: t("Export as SVG"), icon: "download", group: true, run: () => void exportAs("svg") },
      { label: t("Export as PNG"), icon: "download", run: () => void exportAs("png") },
    ];
  }

  function togglePen() {
    penDraws = !penDraws;
    localStorage.setItem(PEN_KEY, penDraws ? "1" : "0");
  }

  function shapeItems(): MenuItem[] {
    const sel = selectedShapes();
    const locked = sel.length > 0 && sel.every((s) => s.locked);
    return [
      { label: t("Bring to front"), icon: "arrow-up", hint: "⌘]", run: () => restack("front") },
      { label: t("Send to back"), icon: "arrow-down-wide-narrow", hint: "⌘[", run: () => restack("back") },
      ...(sel.length > 1 ? [{ label: sel.every((s) => s.group && s.group === sel[0]!.group) ? t("Ungroup") : t("Group"), icon: "layout-grid", run: group } as MenuItem] : []),
      { label: locked ? t("Unlock") : t("Lock"), icon: "lock", run: lock },
      { label: t("Duplicate"), icon: "copy", hint: "⌘D", run: duplicate },
      { label: t("Export selection as PNG"), icon: "download", run: () => void exportAs("png", true) },
      { label: t("Delete"), icon: "trash-2", danger: true, group: true, run: remove },
    ];
  }

  // ---- Export ----

  async function exportAs(kind: "svg" | "png", onlySelected = false) {
    const { toSvg } = await import("./export");
    const list = onlySelected ? selectedShapes() : shapes;
    paint ??= readPaint(host);
    const svg = toSvg(list, all(), paint, images);
    if (!svg) return;
    const name = `${title || t("Canvas")}.${kind}`;
    if (kind === "svg") return download(new Blob([svg.text], { type: "image/svg+xml" }), name);
    const img = new Image();
    img.src = URL.createObjectURL(new Blob([svg.text], { type: "image/svg+xml" }));
    await img.decode();
    const c = document.createElement("canvas");
    c.width = svg.width * 2;
    c.height = svg.height * 2;
    const ctx = c.getContext("2d")!;
    ctx.scale(2, 2);
    ctx.drawImage(img, 0, 0);
    URL.revokeObjectURL(img.src);
    c.toBlob((b) => b && download(b, name), "image/png");
  }

  function download(b: Blob, name: string) {
    const a = document.createElement("a");
    a.href = URL.createObjectURL(b);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  const styleBarAt = $derived.by(() => {
    void camera;
    void doc.version;
    void settled;
    // Not over the shapes being picked to add, nor, on a phone, over the shape being typed in:
    // the keyboard leaves room for little else.
    if (!selected.size || readOnly || drag || picker || (phone && editing)) return null;
    const r = boundsOf(selectedShapes(), all());
    if (!r) return null;
    const top = toScreen(camera, { x: r.x + r.w / 2, y: r.y });
    const bottom = toScreen(camera, { x: r.x + r.w / 2, y: r.y + r.h });
    const x = Math.min(Math.max(top.x, 180), width - 180);
    // Above the selection when there's room under the zoom controls, below it otherwise.
    // Clear of the arrows that add a connected shape, when they're there.
    const gap = single && quickable(single) ? 44 : 12;
    return top.y - gap > 140 ? { x, y: top.y - gap, above: true } : { x, y: Math.min(bottom.y + gap, height - 140), above: false };
  });
  const selKinds = $derived.by(() => {
    void doc.version;
    return new Set(selectedShapes().map((s) => s.kind));
  });
  const anyText = $derived([...selKinds].some((k) => hasText(k)));
  const anyGeom = $derived([...selKinds].some((k) => k === "rect" || k === "ellipse" || k === "diamond" || k === "triangle"));
  const anyLine = $derived([...selKinds].some((k) => k === "connector" || k === "line" || k === "ink" || anyGeom));
  const anyConnector = $derived(selKinds.has("connector") || selKinds.has("line"));
  const cursor = $derived(
    effectiveTool === "hand" ? ((drag as Drag | null)?.kind === "pan" ? "grabbing" : "grab") : effectiveTool === "select" ? (quickHover ? "pointer" : hover ? "move" : "default") : "crosshair",
  );
  const zoomLabel = $derived((Math.round(camera.zoom * 100) / 100).toLocaleString(locale(), { style: "percent" }));
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class="canvas-board"
  class:phone
  bind:this={host}
  role="region"
  aria-label={title || t("Canvas")}
  aria-roledescription="canvas"
  tabindex="0"
  style:cursor
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={up}
  onpointerleave={(e) => {
    if (e.pointerType !== "mouse" || drag) return;
    hover = null;
    portsOn = null;
  }}
  ondblclick={dblclick}
  onwheel={wheel}
  onkeydown={key}
  onkeyup={keyUp}
  oncopy={copy}
  oncut={cut}
  onpaste={paste}
  ondragover={dragOver}
  ondrop={drop}
  oncontextmenu={(e) => {
    if (selected.size && !readOnly) {
      e.preventDefault();
      shapeMenu = { anchor: e.currentTarget as HTMLElement };
    }
  }}
>
  <canvas
    bind:this={surface}
    class="canvas-surface"
    width={Math.round(width * dpr)}
    height={Math.round(height * dpr)}
    style:width="{width}px"
    style:height="{height}px"
    aria-hidden="true"
  ></canvas>

  <!-- Text, laid out in board units under one transform, so panning moves one layer. -->
  <div class="canvas-text" style:transform="translate({-camera.x * camera.zoom}px, {-camera.y * camera.zoom}px) scale({camera.zoom})" aria-hidden="true">
    {#each texts as s (s.id)}
      {@const b = textBox(s)}
      {#if s.kind === "page"}
        {@const name = s.page ? pageTitle(s.page) : null}
        <div class="canvas-card" style:left="{b.x}px" style:top="{b.y}px" style:width="{b.w}px" style:height="{b.h}px">
          {#if name !== null}
            <div class="canvas-card-title"><PageIcon icon={pages.find((p) => p.id === s.page)?.icon} size={16} /> {name || t("Untitled")}</div>
            {#if camera.zoom >= 0.4}
              {#each excerpts[s.page!] ?? [] as line, i (i)}<p>{line}</p>{/each}
            {/if}
          {:else}
            <div class="canvas-card-title muted"><Icon name="lock" size={16} /> {t("No access")}</div>
          {/if}
        </div>
      {:else if editing !== s.id}
        <div
          class="canvas-label kind-{s.kind}"
          class:center={s.kind !== "text" && s.kind !== "note"}
          style:left="{b.x}px"
          style:top="{b.y}px"
          style:width="{b.w}px"
          style:height={s.kind === "text" ? "auto" : `${b.h}px`}
          style:font-size="{fontSize(s)}px"
          style:text-align={s.style.align === "middle" ? "center" : s.style.align === "end" ? "right" : undefined}
          style:transform={s.rot && s.kind !== "connector" ? `rotate(${s.rot}rad)` : undefined}
          style:color={s.kind === "text" && s.style.color && s.style.color !== "default" ? `var(--ink-${s.style.color})` : undefined}
        >
          <span>{s.text}</span>
        </div>
      {/if}
    {/each}
    {#if editing && doc.get(editing)}
      {@const s = doc.get(editing)!}
      {@const b = textBox(s)}
      <!-- On a touch screen the field's text is 16px at least, scaled down to the shape's size:
           iOS zooms the whole app into a field with smaller text, and stays zoomed. -->
      {@const k = coarse ? Math.min(1, fontSize(s) / 16) : 1}
      {@const turn = s.rot && s.kind !== "connector" ? `translate(${b.w / 2}px, ${b.h / 2}px) rotate(${s.rot}rad) translate(${-b.w / 2}px, ${-b.h / 2}px)` : ""}
      <textarea
        bind:this={editor}
        class="canvas-editor kind-{s.kind}"
        style:left="{b.x}px"
        style:top="{b.y}px"
        style:width="{b.w / k}px"
        style:height={s.kind === "text" ? "auto" : `${b.h / k}px`}
        style:font-size="{fontSize(s) / k}px"
        style:background={s.kind === "note" && paint ? noteFill(s, paint) : undefined}
        style:transform-origin="0 0"
        style:transform={turn || k !== 1 ? `${turn} scale(${k})` : undefined}
        value={s.text ?? ""}
        aria-label={t("Text")}
        oninput={typed}
        onkeydown={editorKey}
        onblur={finishEditing}
        onpointerdown={(e) => e.stopPropagation()}
      ></textarea>
    {/if}
  </div>

  {#each handles as { h, at }, i (i)}
    {#if h.kind === "quick"}
      <div
        class="canvas-quick"
        class:on={quickHover === h.dir || (picker?.dir === h.dir && picker.connector === null)}
        data-dir={h.dir}
        style:left="{at.x}px"
        style:top="{at.y}px"
        style:--turn="{DIRS.indexOf(h.dir) * 90 - 90}deg"
        aria-hidden="true"
      >
        <svg viewBox="0 0 16 16"><path d="M1.5 6h7.5V2.2L15 8l-6 5.8V10H1.5z" /></svg>
      </div>
    {:else}
      <div class="canvas-handle" class:rotate={h.kind === "rotate"} class:end={h.kind === "end"} style:left="{at.x}px" style:top="{at.y}px" aria-hidden="true"></div>
    {/if}
  {/each}
  {#each portDots as d, i (i)}
    <div class="canvas-port" class:lit={d.lit} style:left="{d.at.x}px" style:top="{d.at.y}px" aria-hidden="true"></div>
  {/each}

  <!-- For screen readers: the board as a list, in reading order. -->
  <ul class="visually-hidden" aria-label={t("Items on this canvas")}>
    {#each readingOrder(shapes, all()) as s (s.id)}
      <li>{selected.has(s.id) ? t("{item} (selected)", { item: describe(s, all(), pageTitle) }) : describe(s, all(), pageTitle)}</li>
    {/each}
  </ul>
  <div class="visually-hidden" role="status" aria-live="polite">{live}</div>
</div>

<input bind:this={filePicker} type="file" accept="image/*" multiple hidden onchange={picked} />

{#if !readOnly}
  <div class="canvas-toolbar" role="toolbar" aria-label={t("Canvas tools")} class:phone>
    {#each mainTools as t (t.tool)}
      <button
        type="button"
        class="canvas-tool"
        class:on={tool === t.tool}
        aria-pressed={tool === t.tool}
        aria-label={t.label}
        title={t.key ? `${t.label} (${t.key})` : t.label}
        onclick={() => choose(t.tool)}><Icon name={t.icon} size={phone ? 20 : 18} /></button
      >
    {/each}
    {#if moreTools.length}
      <button type="button" class="canvas-tool" aria-label={t("More tools")} onclick={(e) => (moreAt = e.currentTarget)}><Icon name="plus" size={20} /></button>
    {/if}
  </div>
{/if}

<div class="canvas-zoom" class:phone>
  {#if !readOnly}
    <button type="button" class="canvas-tool" aria-label={t("Undo")} title={t("Undo (⌘Z)")} disabled={!doc.canUndo} onclick={() => (selected = new Set(doc.undo()))}><Icon name="undo-2" /></button>
    <button type="button" class="canvas-tool" aria-label={t("Redo")} title={t("Redo (⇧⌘Z)")} disabled={!doc.canRedo} onclick={() => (selected = new Set(doc.redo()))}><Icon name="redo-2" /></button>
  {/if}
  <button type="button" class="canvas-tool" aria-label={t("Zoom out")} onclick={() => zoomBy(0.8)}><Icon name="zoom-out" /></button>
  <button type="button" class="canvas-zoom-level" aria-label={t("Zoom to 100%")} onclick={() => (camera = zoomAt(camera, 1, { x: width / 2, y: height / 2 }))}>{zoomLabel}</button>
  <button type="button" class="canvas-tool" aria-label={t("Zoom in")} onclick={() => zoomBy(1.25)}><Icon name="zoom-in" /></button>
  <button type="button" class="canvas-tool" aria-label={t("Canvas options")} onclick={(e) => (menuAt = e.currentTarget)}><Icon name="ellipsis" /></button>
</div>

{#if picker}
  {@const p = picker}
  {@const src = doc.get(p.from)}
  {@const own = PICKS.find((x) => x.kind === src?.kind)}
  {@const place = pickerPlace(p.at, p.dir)}
  <div
    class="canvas-picker"
    data-dir={p.dir}
    role="menu"
    tabindex="-1"
    aria-label={t("Add a connected shape")}
    style:left="{place.x}px"
    style:top="{place.y}px"
    bind:clientWidth={pickerW}
    bind:clientHeight={pickerH}
    onpointerdown={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        closePicker();
        host.focus({ preventScroll: true });
      }
    }}
  >
    {#each own ? [own, ...PICKS.filter((x) => x !== own)] : PICKS as pick (pick.kind)}
      <button type="button" role="menuitem" class="canvas-tool" aria-label={pick.label} title={pick.label} onclick={() => addConnected(p.from, p.dir, pick.kind, p.connector, p.drop)}>
        <Icon name={pick.icon} size={18} />
      </button>
    {/each}
  </div>
{/if}

{#if styleBarAt}
  <div class="canvas-style" class:above={styleBarAt.above} role="toolbar" aria-label={t("Style")} style:left="{styleBarAt.x}px" style:top="{styleBarAt.y}px" class:phone>
    <div class="canvas-colors">
      {#each COLORS as c (c)}
        <button
          type="button"
          class="canvas-color"
          aria-label={COLOR_NAMES[c]}
          style:--swatch={selKinds.has("note") && selKinds.size === 1 ? `var(--tag-${c})` : `var(--ink-${c})`}
          onclick={() => pickColor(c)}
        ></button>
      {/each}
    </div>
    {#if anyGeom}
      <span class="canvas-sep"></span>
      {#each [["none", t("Outline")], ["light", t("Light fill")], ["solid", t("Solid fill")]] as [f, label] (f)}
        <button type="button" class="canvas-tool small" aria-label={label} title={label} onclick={() => setStyle({ fill: f })}><span class="fill-{f}"></span></button>
      {/each}
    {/if}
    {#if anyLine}
      <span class="canvas-sep"></span>
      {#each [[1, t("Thin")], [2, t("Medium")], [4, t("Thick")]] as [w, label] (w)}
        <button type="button" class="canvas-tool small" aria-label={String(label)} title={String(label)} onclick={() => setStyle({ width: Number(w) })}
          ><span class="stroke" style:height="{w}px"></span></button
        >
      {/each}
      <button type="button" class="canvas-tool small" aria-label={t("Dashed")} title={t("Dashed")} onclick={() => setStyle({ dash: selectedShapes()[0]?.style.dash === "dashed" ? null : "dashed" })}
        ><span class="stroke dashed"></span></button
      >
    {/if}
    {#if anyText}
      <span class="canvas-sep"></span>
      {#each ["s", "m", "l", "xl"] as f (f)}
        <button type="button" class="canvas-tool small text-size" aria-label={t("Text size {size}", { size: f.toUpperCase() })} onclick={() => setStyle({ font: f })}>{f.toUpperCase()}</button>
      {/each}
    {/if}
    {#if anyConnector}
      <span class="canvas-sep"></span>
      <button type="button" class="canvas-tool small" aria-label={t("Straight")} title={t("Straight")} onclick={() => setStyle({ route: null })}><Icon name="move-up-right" size={14} /></button>
      <button type="button" class="canvas-tool small" aria-label={t("Elbow")} title={t("Elbow")} onclick={() => setStyle({ route: "elbow" })}><Icon name="spline" size={14} /></button>
      <button type="button" class="canvas-tool small" aria-label={t("Arrow at the start")} title={t("Arrow at the start")} onclick={() => setStyle({ arrowStart: selectedShapes()[0]?.style.arrowStart === "arrow" ? null : "arrow" })}
        ><Icon name="arrow-left" size={14} /></button
      >
      <button type="button" class="canvas-tool small" aria-label={t("Arrow at the end")} title={t("Arrow at the end")} onclick={() => setStyle({ arrowEnd: selectedShapes()[0]?.style.arrowEnd === "none" ? "arrow" : "none" })}
        ><Icon name="arrow-right" size={14} /></button
      >
    {/if}
    <span class="canvas-sep"></span>
    <button type="button" class="canvas-tool small" aria-label={t("More")} onclick={(e) => (shapeMenu = { anchor: e.currentTarget })}><Icon name="ellipsis" size={14} /></button>
  </div>
{/if}

{#if menuAt}
  <Menu anchor={menuAt} items={boardMenu()} label={t("Canvas options")} onclose={() => (menuAt = null)} />
{/if}
{#if moreAt}
  <Menu
    anchor={moreAt}
    items={moreTools.map((t) => ({ label: t.label, run: () => choose(t.tool) }))}
    label={t("More tools")}
    onclose={() => (moreAt = null)}
  />
{/if}
{#if shapeMenu}
  <Menu anchor={shapeMenu.anchor} items={shapeItems()} label={t("Shape options")} onclose={() => (shapeMenu = null)} />
{/if}

{#if framesOpen}
  <div class="canvas-panel" role="dialog" aria-label={t("Frames")}>
    <div class="canvas-panel-head">
      <span>{t("Frames")}</span>
      <button type="button" class="canvas-tool small" aria-label={t("Close")} onclick={() => (framesOpen = false)}><Icon name="x" size={14} /></button>
    </div>
    {#each readingOrder(frames, all()) as f (f.id)}
      <button type="button" class="canvas-panel-row" onclick={() => zoomTo(f)}><Icon name="frame" size={14} /> {f.name || t("Frame")}</button>
    {:else}
      <p class="canvas-panel-empty">{t("No frames yet. Draw one with the Frame tool (F).")}</p>
    {/each}
  </div>
{/if}

{#if picking}
  <div class="canvas-panel picker" role="dialog" aria-label={t("Put a page on the canvas")}>
    <div class="canvas-panel-head">
      <span>{t("Put a page on the canvas")}</span>
      <button type="button" class="canvas-tool small" aria-label={t("Close")} onclick={() => ((picking = false), (tool = "select"))}><Icon name="x" size={14} /></button>
    </div>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="input" placeholder={t("Search pages")} bind:value={pickQuery} autofocus autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" />
    <button type="button" class="canvas-panel-row" onclick={newPageCard}><Icon name="plus" size={14} /> {t("New page")}</button>
    {#each pickable as p (p.id)}
      <button
        type="button"
        class="canvas-panel-row"
        onclick={() => {
          picking = false;
          addPageCard(p.id, pickAt ?? toWorld(camera, { x: width / 2, y: height / 2 }));
          pickAt = null;
        }}><PageIcon icon={p.icon} kind={p.kind} size={14} /> {p.title || t("Untitled")}</button
      >
    {/each}
  </div>
{/if}
