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
  import { dismissable, placeBelow, placeOver, portal, visibleLeft, visibleRect, visibleRight, type Place } from "./floating";

  let {
    anchor,
    label,
    onclose,
    width = 280,
    maxWidth = 520,
    cover = false,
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
    children: Snippet;
  } = $props();

  let box: HTMLElement;
  let place = $state<Place>({ top: 0, left: 0 });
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
      shownWidth = Math.round(Math.min(room, Math.max(width, Math.min(rect.width, maxWidth))));
    }
    // Its laid-out size: while it scales in, its box on screen is smaller, and it would be
    // placed past the window's edge.
    const size = { width: cover ? shownWidth : box.offsetWidth, height: box.offsetHeight };
    place = cover ? placeOver(rect, size) : placeBelow(rect, size);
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
    if (box) observer.observe(box);
    // It stays by its anchor as the page, or the table the anchor is in, scrolls.
    let frame = 0;
    const follow = (e: Event) => {
      if (box?.contains(e.target as Node)) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(position);
    };
    window.addEventListener("scroll", follow, true);
    window.addEventListener("resize", follow);
    // The device's Back closes it.
    const dismiss = openLayer(() => onclose());
    return () => {
      dismiss();
      undo();
      observer.disconnect();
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
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div use:portal class="sheet-backdrop" onclick={onclose}></div>
  {/if}
  <div
    use:portal
    bind:this={box}
    class="popover db-popover"
    class:db-sheet={phone}
    class:db-cover={cover && !phone}
    role="dialog"
    aria-label={label}
    tabindex="-1"
    style:top={phone ? null : `${place.top}px`}
    style:left={phone ? null : `${place.left}px`}
    style:width={phone ? null : `${cover ? shownWidth : width}px`}
  >
    {@render children()}
  </div>
</div>
