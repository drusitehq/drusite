<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A popover with content of its own (a cell's editor, a property's form), opened from `anchor`:
  below it, or over it (`cover`, as a text cell's editor opens over the cell, at least as wide).
  It lines up with the part of the anchor that shows (a cell of a table scrolled sideways), and
  follows it as the page or the table scrolls. Escape or a click outside closes it. On phones
  it's a sheet from the bottom, as Notion's are.
-->
<script lang="ts">
  import { onMount, tick, type Snippet } from "svelte";

  import { openLayer } from "../back";
  import { t } from "../i18n/i18n";
  import { dismissable, placeBelow, placeBeside, placeOver, portal, visibleBottom, visibleLeft, visibleRect, visibleRight, visibleTop, type Place } from "./floating";

  let {
    anchor,
    label,
    onclose,
    width = 280,
    maxWidth = 520,
    cover = false,
    align = "start",
    heading = false,
    children,
  }: {
    anchor: HTMLElement;
    label: string;
    onclose: () => void;
    width?: number;
    /** With `cover`, how wide it grows to cover a wide anchor. */
    maxWidth?: number;
    /** Over the anchor rather than below it, and at least as wide. */
    cover?: boolean;
    /** Which of its edges lines up with the anchor's: the left, or the right ("end": what
     *  opens from a button at the right end of a bar, and reaches back under the bar). */
    align?: "start" | "end";
    /** As a phone's sheet, it's headed by what it is (`label`) and Done: for a sheet of
     *  settings saved as they're made, which has no Save of its own to close it with. */
    heading?: boolean;
    children: Snippet;
  } = $props();

  let box: HTMLElement;
  let place = $state<Place & { maxHeight?: number }>({ top: 0, left: 0 });
  /** How tall it was when last placed (0: not yet): the page is scrolled to make room for it
   *  only as it opens or grows, never as it follows a page scrolled by hand. */
  let placedHeight = 0;
  /** Cut short: what's in it scrolls under its pinned foot (its hairline and fade: controls.css). */
  let scrolls = $state(false);
  /** Shorter than this, a form (a date's editor: its fields and a month) is too short to use. */
  const FORM_MIN = 320;

  /** The nearest ancestor of `el` that scrolls up and down: the page, mostly. */
  function scrollerOf(el: Element): HTMLElement | null {
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
      const y = getComputedStyle(p).overflowY;
      if ((y === "auto" || y === "scroll") && p.scrollHeight > p.clientHeight) return p;
    }
    // The page itself scrolls (the document), as it does in a window too short for its page.
    const doc = document.scrollingElement as HTMLElement | null;
    return doc && doc.scrollHeight > doc.clientHeight ? doc : null;
  }
  /** With `cover`, how wide its field is with the value it opened with on one line. */
  let natural: number | undefined;

  /** How wide the field in it (a cell's text) is with its longest line unwrapped, its padding
   *  and border with it: 0 when it has none. */
  function lineWidth(): number {
    const f = box.querySelector<HTMLTextAreaElement | HTMLInputElement>("textarea, input");
    const ctx = f?.value ? document.createElement("canvas").getContext("2d") : null;
    if (!f || !ctx) return 0;
    const s = getComputedStyle(f);
    ctx.font = `${s.fontStyle} ${s.fontWeight} ${s.fontSize} ${s.fontFamily}`;
    const text = Math.max(...f.value.split("\n").map((line) => ctx.measureText(line).width));
    const sides = [s.paddingLeft, s.paddingRight, s.borderLeftWidth, s.borderRightWidth].reduce((n, v) => n + (parseFloat(v) || 0), 0);
    // A pixel more: a line measured to the exact width can still wrap on rounding.
    return Math.ceil(text + sides) + 1;
  }

  /** With `cover`, how far up and left of the anchor it's placed so that what the cell showed
   *  stays where it was as the editor opens: measured as it opened. */
  let lift: { x: number; y: number } | undefined;

  /** What marks a value (an option's chip, a person's initial) in a cell and in its editor. */
  const MARK = ".chip, .person-avatar";

  /** `lift`: its first mark onto the cell's, as Notion's chips stay put; with none, its field's
   *  frame onto the cell's, out by its padding. An editor that is its field (a text's) has none. */
  function liftOf(): { x: number; y: number } {
    const s = getComputedStyle(box);
    const pad = { x: parseFloat(s.paddingLeft) || 0, y: parseFloat(s.paddingTop) || 0 };
    const mine = box.querySelector(MARK);
    const theirs = from.querySelector(MARK);
    if (!mine || !theirs) return pad;
    // On screen while it scales in (from its top left): back to its laid-out size.
    const b = box.getBoundingClientRect();
    const scale = box.offsetWidth ? b.width / box.offsetWidth : 1;
    const m = mine.getBoundingClientRect();
    const c = theirs.getBoundingClientRect();
    const f = from.getBoundingClientRect();
    return { x: (m.left - b.left) / scale - (c.left - f.left), y: (m.top - b.top) / scale - (c.top - f.top) };
  }

  // svelte-ignore state_referenced_locally
  let shownWidth = $state(width);
  // svelte-ignore state_referenced_locally
  const from = anchor;
  const phone = window.matchMedia?.("(max-width: 700px)").matches ?? false;

  function position() {
    if (!box || phone) return;
    // The part of the anchor that shows: a cell scrolled partly out of its table lines it up
    // with the table's edge, not somewhere past it.
    const rect = visibleRect(from);
    if (cover) {
      const room = visibleRight() - visibleLeft() - 16;
      // As wide as the cell, or as its value on one line when that's wider (as it opened: typing
      // wraps, as in a cell), up to `maxWidth`: a link a pixel too long for the cell's width
      // isn't broken before its last letter. A web or email address too: one a little wider than
      // its cell is on one line, and one wider than `maxWidth` is the only kind that wraps (a
      // field's text breaks nowhere else, so held to the cell's width it broke inside a word).
      natural ??= lineWidth();
      shownWidth = Math.round(Math.min(room, Math.max(width, Math.min(Math.max(rect.width, natural), maxWidth))));
    }
    // Its laid-out size: while it scales in, its box on screen is smaller, and it would be
    // placed past the window's edge.
    // Its whole height, not what a limit set last time lets show: measured shortened, it would
    // seem to fit, lose the limit, grow past the window and be shortened again.
    const size = { width: cover ? shownWidth : box.offsetWidth, height: Math.max(box.offsetHeight, box.scrollHeight) };
    const by = align === "end" && !cover ? new DOMRect(rect.right - size.width, rect.top, size.width, rect.height) : rect;
    // Below what opened it (or above), never over it, as Notion's editors are: what's being
    // edited stays in sight. Only a `cover` editor (a text's, a number's) opens over its cell.
    lift ??= cover ? liftOf() : { x: 0, y: 0 };
    let at: Place & { maxHeight?: number } = cover
      ? placeOver(new DOMRect(rect.left - lift.x, rect.top - lift.y, rect.width, rect.height), size)
      : placeBelow(by, size, false, { from, fit: true, roomiest: true });
    if (!cover && at.maxHeight !== undefined && at.maxHeight < size.height) {
      // It fits neither above nor below. In turn, the first that does:
      // 1. The page scrolls up enough to fit it whole under what opened it, as Notion's do (the
      //    page has room at its foot for this). As it opens, and again only when what's in it
      //    grows (a date's End date switched on): a page scrolled by hand isn't scrolled back.
      // 2. Whole beside what opened it.
      // 3. The page scrolls what it can, and it's on the side with more room, shorter: what's in
      //    it scrolls under its buttons, pinned to its foot under a hairline and a fade
      //    (controls.css), so it plainly goes on.
      // 4. Never shorter than `FORM_MIN`, too short to use: over its row, as tall as the window.
      const page = scrollerOf(from);
      const need = size.height - (visibleBottom() - 8 - (rect.bottom + 4));
      const room = page ? page.scrollHeight - page.clientHeight - page.scrollTop : 0;
      const beside = placeBeside(rect, size);
      if (page && need > 0 && size.height > placedHeight && (room >= need || (!beside && room > 0))) {
        placedHeight = size.height;
        page.scrollTop += Math.min(need, room);
        // Placed again where the scroll left what opened it.
        return position();
      }
      if (beside) at = beside;
      else if (at.maxHeight !== undefined && at.maxHeight < Math.min(size.height, FORM_MIN)) {
        const top = visibleTop() + 8;
        at = { top, left: at.left, maxHeight: visibleBottom() - 8 - top };
      }
    }
    place = at;
    placedHeight = size.height;
    // Whether what's in it scrolls, as laid out: cut short here, or by its CSS cap.
    void tick().then(() => {
      if (box) scrolls = box.scrollHeight > box.clientHeight + 1;
    });
  }

  onMount(() => {
    void tick().then(() => {
      position();
      // The field it marks (`data-autofocus`), or its first.
      const first = box?.querySelector<HTMLElement>("[data-autofocus]") ?? box?.querySelector<HTMLElement>("input, textarea, button, [tabindex]");
      first?.focus({ preventScroll: true });
    });
    // A select's list or a menu opened from inside it is outside it in the DOM (portalled), but
    // a click there (or on a list's backdrop, on a phone) is still a click inside.
    const undo = dismissable(() => [box, from, ...document.querySelectorAll(".popover:not(.db-popover), .pick-backdrop")], onclose);
    // A frame later: placing it can change its width (`cover`), which is another resize.
    let sized = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(sized);
      sized = requestAnimationFrame(position);
    });
    // Its content too: what's in it can grow (a date's End date and time switched on) while its
    // own box, held by a `max-height`, keeps its size, and it's placed again for the new height.
    const added = new MutationObserver(() => {
      for (const child of box?.children ?? []) observer.observe(child);
    });
    if (box) {
      observer.observe(box);
      for (const child of box.children) observer.observe(child);
      added.observe(box, { childList: true });
    }
    // It stays by its anchor as the page, or the table the anchor is in, scrolls.
    let frame = 0;
    const follow = (e: Event) => {
      // A resize comes from the window, which is no node to look for.
      if (e.target instanceof Node && box?.contains(e.target)) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(position);
    };
    window.addEventListener("scroll", follow, true);
    window.addEventListener("resize", follow);
    // Tab stays in it, as in any dialog: past its last control comes its first.
    const trap = (e: KeyboardEvent) => {
      if (e.key !== "Tab" || !box || !box.contains(document.activeElement)) return;
      const stops = [...box.querySelectorAll<HTMLElement>('button, input, textarea, select, a[href], [tabindex]:not([tabindex="-1"])')].filter(
        (el) => !el.hasAttribute("disabled") && el.tabIndex >= 0 && el.offsetParent !== null,
      );
      if (stops.length === 0) return;
      const first = stops[0]!;
      const last = stops.at(-1)!;
      if (e.shiftKey && document.activeElement === first) (e.preventDefault(), last.focus());
      else if (!e.shiftKey && document.activeElement === last) (e.preventDefault(), first.focus());
    };
    box?.addEventListener("keydown", trap);
    // The device's Back closes it.
    const dismiss = openLayer(() => onclose());
    return () => {
      // The focus goes back to what opened it (a cell, a button), unless it has already gone
      // somewhere else (a click on another control).
      const at = document.activeElement;
      if (from.isConnected && (!at || at === document.body || box?.contains(at))) from.focus({ preventScroll: true });
      dismiss();
      undo();
      observer.disconnect();
      added.disconnect();
      cancelAnimationFrame(frame);
      cancelAnimationFrame(sized);
      window.removeEventListener("scroll", follow, true);
      window.removeEventListener("resize", follow);
    };
  });
</script>

<!-- The popover and its backdrop move to <body>; this stays, so the block around it ends here (see `portal`). -->
<div class="portal-home" hidden>
  {#if phone}
    <!-- A tap here closes the sheet as any pointer going down outside it does (`dismissable`). -->
    <div use:portal class="sheet-backdrop"></div>
  {/if}
  <div
    use:portal
    bind:this={box}
    class="popover db-popover"
    class:db-sheet={phone}
    class:db-cover={cover && !phone}
    class:scrolls={scrolls && !phone}
    role="dialog"
    aria-label={label}
    tabindex="-1"
    style:top={phone ? null : `${place.top}px`}
    style:left={phone ? null : `${place.left}px`}
    style:width={phone ? null : `${cover ? shownWidth : width}px`}
    style:max-height={phone || !place.maxHeight ? null : `${place.maxHeight}px`}
  >
    {#if phone && heading}
      <div class="sheet-heading">
        <span class="sheet-heading-title">{label}</span>
        <button type="button" class="btn small ghost" onclick={onclose}>{t("Done")}</button>
      </div>
    {/if}
    {@render children()}
  </div>
</div>
