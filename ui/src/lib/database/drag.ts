// SPDX-License-Identifier: AGPL-3.0-or-later

// Dragging cards (a board's, a calendar's) with the pointer, so it works with a mouse, a pen and
// a finger alike. A drag starts after the pointer moves a few pixels (or, on touch, after a short
// press, so a swipe still scrolls); a ghost of the card follows it; dropping asks `ondrop` with
// the target under the pointer: the nearest `[data-drop]` element, and the card it lands before.

export interface Drop {
  /** The `data-drop` value of the target (a group's key, a day). */
  target: string;
  /** The card it lands before in that target (its `data-card`), or null for the end. */
  before: string | null;
  /** The target it was taken from (a row with several tags is a card in several groups). */
  source: string | null;
}

const MOVE = 4;
const PRESS_MS = 220;
/** How close to a scroller's edge a held card makes it scroll, and how fast at the very edge. */
const EDGE = 48;
const SPEED = 18;

/** The nearest ancestor that scrolls along `axis`: a board's columns, a long page. */
function scrollerOf(node: HTMLElement, axis: "x" | "y"): HTMLElement | null {
  for (let el = node.parentElement; el; el = el.parentElement) {
    const style = getComputedStyle(el);
    const overflow = axis === "x" ? style.overflowX : style.overflowY;
    const room = axis === "x" ? el.scrollWidth > el.clientWidth : el.scrollHeight > el.clientHeight;
    if (room && (overflow === "auto" || overflow === "scroll")) return el;
  }
  return null;
}

/** How far to scroll this frame for a pointer at `at` between `low` and `high`: none outside the
 *  edges, more the closer it gets (a phone's board column fills the screen, so its neighbour is
 *  only reached by holding a card at the edge). */
function step(at: number, low: number, high: number): number {
  if (at < low + EDGE) return -Math.ceil(((low + EDGE - at) / EDGE) * SPEED);
  if (at > high - EDGE) return Math.ceil(((at - (high - EDGE)) / EDGE) * SPEED);
  return 0;
}

/** While a card is held (or a box drawn over cards), no text anywhere is selected. A card itself can't be, but WebKit (the
 *  Mac and iOS apps) still starts a selection in the text around a press on one and stretches it
 *  over the column heads and counts the pointer passes, so the whole page stops selecting for
 *  the drag and anything already selected by it is let go. */
function noSelect(e: Event) {
  e.preventDefault();
}
export function holdSelection(on: boolean) {
  document.documentElement.classList.toggle("holding-card", on);
  if (on) document.addEventListener("selectstart", noSelect, true);
  else document.removeEventListener("selectstart", noSelect, true);
  window.getSelection()?.removeAllRanges();
}

export interface Dragging {
  id: string;
  ondrop: (id: string, drop: Drop) => void;
  /** Stays where it is (a calendar by a date nobody sets). */
  disabled?: boolean;
  /** The node is a handle (a button) that drags something bigger: `source` is what's being
   *  dragged, dimmed while it is, and the ghost is a small card saying `label`. */
  source?: () => HTMLElement | null;
  label?: string;
  /** Whether where it lands among the target's cards counts (not in a sorted view): a line
   *  shows the place. */
  place?: boolean;
  /** Let go outside every target, it lands in the one it came from: first if above its cards,
   *  else last. For a list in a scrolling sheet, where holding it by the edge scrolls the list
   *  out from under the pointer (a property's options on a phone). */
  home?: boolean;
  /** A card held on a touch screen and let go where it was: its menu, rather than a drop. */
  onhold?: (node: HTMLElement) => void;
}

export function draggable(node: HTMLElement, params: Dragging) {
  let p = params;
  let start: { x: number; y: number } | null = null;
  let ghost: HTMLElement | null = null;
  let pressTimer: ReturnType<typeof setTimeout> | undefined;
  let armed = false;
  /** Whether a picked-up card has moved from where it was picked up. */
  let travelled = false;
  let over: HTMLElement | null = null;
  let last = { x: 0, y: 0 };
  let frame = 0;
  let scrollers: { x: HTMLElement | null; y: HTMLElement | null } = { x: null, y: null };

  /** What's being dragged: the node, or what its handle drags. */
  const dragged = () => p.source?.() ?? node;
  /** The card a line is drawn by, to show where the dragged one lands. */
  let marked: HTMLElement | null = null;

  function targetAt(x: number, y: number): { el: HTMLElement; before: string | null; beforeEl: HTMLElement | null; last: HTMLElement | null } | null {
    // The target under the pointer, or around what's under it: a table's rows are in a
    // `<tbody>`, which isn't itself among the elements at a point.
    let hit: HTMLElement | null = null;
    for (const e of document.elementsFromPoint(x, y)) {
      hit = e.closest<HTMLElement>("[data-drop]");
      if (hit) break;
    }
    if (!hit) return null;
    const cards = [...hit.querySelectorAll<HTMLElement>("[data-card]")].filter((c) => c !== dragged());
    const before = cards.find((c) => {
      const r = c.getBoundingClientRect();
      return y < r.top + r.height / 2;
    });
    return { el: hit, before: before?.dataset.card ?? null, beforeEl: before ?? null, last: cards.at(-1) ?? null };
  }

  /** Where it lands: the target under the pointer, or (with `home`) the end of the one it came
   *  from that's nearest the pointer. */
  function landing(x: number, y: number): ReturnType<typeof targetAt> {
    const t = targetAt(x, y);
    if (t || !p.home || !home) return t;
    const cards = [...home.querySelectorAll<HTMLElement>("[data-card]")].filter((c) => c !== dragged());
    const first = cards[0];
    const above = !!first && y < first.getBoundingClientRect().top;
    return { el: home, before: above ? first.dataset.card! : null, beforeEl: above ? first : null, last: cards.at(-1) ?? null };
  }

  function unmark() {
    marked?.classList.remove("drop-before", "drop-after");
    marked = null;
  }

  /** Where the card was taken from. */
  let source: string | null = null;
  let home: HTMLElement | null = null;

  function begin(x: number, y: number) {
    const r = node.getBoundingClientRect();
    home = dragged().closest<HTMLElement>("[data-drop]");
    source = home?.dataset.drop ?? null;
    if (p.source) {
      ghost = document.createElement("div");
      ghost.className = "card drag-label";
      ghost.textContent = p.label ?? "";
    } else {
      ghost = node.cloneNode(true) as HTMLElement;
      ghost.style.width = `${r.width}px`;
    }
    ghost.classList.add("drag-ghost");
    ghost.style.left = `${r.left}px`;
    ghost.style.top = `${r.top}px`;
    document.body.append(ghost);
    dragged().classList.add("dragging");
    start = { x: x - r.left, y: y - r.top };
    window.addEventListener("keydown", escape, true);
    scrollers = { x: scrollerOf(node, "x"), y: scrollerOf(node, "y") };
    // A phone's board snaps to its columns, which would undo each small step of autoscroll; it
    // snaps again once the card is dropped.
    for (const el of [scrollers.x, scrollers.y]) if (el) el.style.scrollSnapType = "none";
  }

  function unsnap() {
    for (const el of [scrollers.x, scrollers.y]) if (el) el.style.scrollSnapType = "";
    scrollers = { x: null, y: null };
  }

  function hover(x: number, y: number) {
    const t = landing(x, y);
    if (over !== t?.el) {
      over?.classList.remove("drop-over");
      over = t?.el ?? null;
      over?.classList.add("drop-over");
    }
    // A line where it would land: over the card it lands before, or under the last one.
    unmark();
    if (!p.place || !t) return;
    marked = t.beforeEl ?? t.last;
    marked?.classList.add(t.beforeEl ? "drop-before" : "drop-after");
  }

  // Held near an edge, the board (or page) scrolls under the card, frame by frame.
  function autoscroll() {
    frame = 0;
    if (!ghost) return;
    let moved = false;
    const { x: sx, y: sy } = scrollers;
    if (sx) {
      const r = sx.getBoundingClientRect();
      const dx = step(last.x, Math.max(r.left, 0), Math.min(r.right, window.innerWidth));
      if (dx) {
        const before = sx.scrollLeft;
        sx.scrollLeft += dx;
        moved ||= sx.scrollLeft !== before;
      }
    }
    if (sy) {
      const r = sy.getBoundingClientRect();
      const dy = step(last.y, Math.max(r.top, 0), Math.min(r.bottom, window.innerHeight));
      if (dy) {
        const before = sy.scrollTop;
        sy.scrollTop += dy;
        moved ||= sy.scrollTop !== before;
      }
    }
    if (moved) {
      hover(last.x, last.y);
      frame = requestAnimationFrame(autoscroll);
    }
  }

  function move(e: PointerEvent) {
    if (!ghost && start && armed) {
      const dx = Math.abs(e.clientX - (start.x as number));
      const dy = Math.abs(e.clientY - (start.y as number));
      // Held by where it was pressed, not where the pointer is once it has moved a little.
      if (e.pointerType !== "touch" && dx + dy > MOVE) begin(start.x, start.y);
    }
    if (!ghost || !start) return;
    e.preventDefault();
    travelled ||= Math.abs(e.clientX - start.x) + Math.abs(e.clientY - start.y) > MOVE * 2;
    ghost.style.left = `${e.clientX - start.x}px`;
    ghost.style.top = `${e.clientY - start.y}px`;
    last = { x: e.clientX, y: e.clientY };
    hover(e.clientX, e.clientY);
    if (!frame) frame = requestAnimationFrame(autoscroll);
  }

  /** Escape puts the card back where it was. */
  function escape(e: KeyboardEvent) {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    end(new PointerEvent("pointercancel"));
  }

  function end(e: PointerEvent) {
    clearTimeout(pressTimer);
    window.removeEventListener("keydown", escape, true);
    cancelAnimationFrame(frame);
    frame = 0;
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", end);
    window.removeEventListener("pointercancel", end);
    if (armed) holdSelection(false);
    armed = false;
    over?.classList.remove("drop-over");
    over = null;
    unmark();
    if (!ghost) {
      start = null;
      return;
    }
    ghost.remove();
    ghost = null;
    if (e.pointerType === "touch" && e.type === "pointerup" && !travelled && p.onhold) {
      // Held and let go: the card's menu (iOS sends no contextmenu for a press and hold).
      document.querySelectorAll(".dragging").forEach((el) => el.classList.remove("dragging"));
      unsnap();
      start = null;
      const swallow = (ev: Event) => {
        ev.stopPropagation();
        ev.preventDefault();
      };
      window.addEventListener("click", swallow, { capture: true, once: true });
      setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
      p.onhold(node);
      return;
    }
    // Where it landed, before the board snaps back to a column and moves under the pointer.
    const t = e.type === "pointercancel" ? null : landing(e.clientX, e.clientY);
    unsnap();
    document.querySelectorAll(".dragging").forEach((el) => el.classList.remove("dragging"));
    start = null;
    // The click that follows a drag isn't a click.
    const swallow = (ev: Event) => {
      ev.stopPropagation();
      ev.preventDefault();
    };
    window.addEventListener("click", swallow, { capture: true, once: true });
    setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
    if (t) p.ondrop(p.id, { target: t.el.dataset.drop!, before: t.before, source });
  }

  function down(e: PointerEvent) {
    // A card isn't dragged by a control inside it; a handle is itself a button.
    if (p.disabled || e.button !== 0 || (!p.source && (e.target as HTMLElement).closest("input, button, a, textarea"))) return;
    armed = true;
    travelled = false;
    start = { x: e.clientX, y: e.clientY };
    holdSelection(true);
    window.addEventListener("pointermove", move, { passive: false });
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
    if (e.pointerType === "touch") {
      // A press and hold picks the card up; a swipe before then scrolls as usual.
      pressTimer = setTimeout(() => {
        if (armed) begin(e.clientX, e.clientY);
      }, PRESS_MS);
    }
  }

  // On touch, once a card is picked up the page mustn't scroll under the finger.
  function touchMove(e: TouchEvent) {
    if (ghost) e.preventDefault();
  }

  // Android's press and hold opens a menu while the card is held up: the card's own, once let
  // go where it was (onhold), or none, as it's being moved.
  function contextMenu(e: Event) {
    if (!ghost) return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }

  node.addEventListener("pointerdown", down);
  node.addEventListener("touchmove", touchMove, { passive: false });
  node.addEventListener("contextmenu", contextMenu, true);
  return {
    update(next: typeof params) {
      p = next;
    },
    destroy() {
      node.removeEventListener("pointerdown", down);
      node.removeEventListener("touchmove", touchMove);
      node.removeEventListener("contextmenu", contextMenu, true);
      window.removeEventListener("keydown", escape, true);
      cancelAnimationFrame(frame);
      unsnap();
      if (armed) holdSelection(false);
      ghost?.remove();
    },
  };
}
