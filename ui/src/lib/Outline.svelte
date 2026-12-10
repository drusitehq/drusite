<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- The page outline: a strip of dashes at the page's right edge, one per heading, which opens into
     a list of the headings on hover or focus. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { Editor } from "../editor/editor";
  import { OUTLINE_MIN, type OutlineItem, currentHeading, isTucked, jumpTo, outlineOf } from "../editor/outline";
  import Icon from "./ui/Icon.svelte";
  import { outline } from "./outline-state.svelte";
  import { t } from "./i18n/i18n";

  let { editor, body }: { editor: Editor; body: HTMLElement } = $props();

  const NAMES = { summary: t("Summary"), notes: t("Notes"), transcript: t("Transcript") } as const;
  /** The strip needs this much clear beside the text column. */
  const ROOM = 48;

  let items = $state<OutlineItem[]>([]);
  let current = $state<string | null>(null);
  let open = $state(false);
  let room = $state(false);
  let right = $state(0);
  let closing: ReturnType<typeof setTimeout> | undefined;
  let card = $state<HTMLElement | null>(null);

  const shown = $derived(outline.enabled && room && items.length >= OUTLINE_MIN);

  function topOffset(): number {
    const bar = document.querySelector<HTMLElement>(".topbar");
    return (bar?.getBoundingClientRect().bottom ?? 44) + 24;
  }

  function refresh() {
    items = outlineOf(editor.view.state);
    outline.items = items;
    track();
  }

  let frame = 0;
  function track() {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      current = currentHeading(editor.view, items, topOffset() - 24);
      outline.current = current;
    });
  }

  function measure() {
    const main = body.closest<HTMLElement>(".main");
    if (!main) return;
    const mainRight = main.getBoundingClientRect().right;
    const bodyRight = body.getBoundingClientRect().right;
    room = window.innerWidth > 700 && mainRight - bodyRight >= ROOM;
    right = Math.max(0, window.innerWidth - mainRight) + 12;
    outline.stripShown = room;
  }

  function jump(item: OutlineItem) {
    jumpTo(editor.view, item, topOffset());
    open = false;
    // The outline changes when a toggle unfolds or a tab switches.
    refresh();
  }

  function enter() {
    clearTimeout(closing);
    open = true;
  }

  function leave() {
    clearTimeout(closing);
    closing = setTimeout(() => (open = false), 300);
  }

  function keys(e: KeyboardEvent) {
    const rows = [...(card?.querySelectorAll<HTMLElement>(".outline-row") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (e.key === "Escape") {
      e.preventDefault();
      open = false;
      (document.querySelector(".page-body .editor") as HTMLElement | null)?.focus();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = e.key === "ArrowDown" ? Math.min(rows.length - 1, at + 1) : Math.max(0, at - 1);
      rows[next]?.focus();
    }
  }

  onMount(() => {
    outline.jump = jump;
    refresh();
    measure();
    const stop = editor.onupdate(refresh);
    // Not in every test environment (jsdom); the window's resize covers most of it there.
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    const main = body.closest<HTMLElement>(".main");
    if (main) observer?.observe(main);
    observer?.observe(body);
    window.addEventListener("scroll", track, { passive: true });
    window.addEventListener("resize", measure);
    return () => {
      stop();
      observer?.disconnect();
      window.removeEventListener("scroll", track);
      window.removeEventListener("resize", measure);
      cancelAnimationFrame(frame);
      clearTimeout(closing);
      outline.items = [];
      outline.current = null;
      outline.stripShown = false;
      if (outline.jump === jump) outline.jump = null;
    };
  });

  function sectionBefore(i: number): string | null {
    const s = items[i]?.section ?? null;
    if (s === null) return null;
    return i === 0 || items[i - 1]?.section !== s ? NAMES[s] : null;
  }
</script>

{#if shown}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <nav
    class="outline"
    class:open
    aria-label={t("Outline")}
    style:right="{right}px"
    style:top="{topOffset()}px"
    onpointerenter={enter}
    onpointerleave={leave}
    onfocusin={enter}
    onfocusout={(e) => {
      if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) leave();
    }}
    onkeydown={keys}
  >
    <div class="outline-strip" aria-hidden="true">
      {#each items as item (item.id)}
        <span class="outline-dash level-{item.level}" class:current={item.id === current} class:tucked={isTucked(item)}></span>
      {/each}
    </div>
    {#if open}
      <div class="outline-card" bind:this={card}>
        {#each items as item, i (item.id)}
          {@const label = sectionBefore(i)}
          {#if label}<div class="outline-section">{label}</div>{/if}
          <a
            href="#{item.id}"
            class="outline-row level-{item.level}"
            class:current={item.id === current}
            class:tucked={isTucked(item)}
            aria-current={item.id === current ? "location" : undefined}
            onclick={(e) => {
              e.preventDefault();
              jump(item);
            }}
          >
            {#if item.folds.length > 0}<Icon name="chevron-right" size={12} />{/if}<span>{item.text}</span>
          </a>
        {/each}
      </div>
    {:else}
      <!-- Reachable with Tab: focusing it opens the list. -->
      <a href="#outline" class="outline-focus" onclick={(e) => (e.preventDefault(), enter())}>{t("Outline")}</a>
    {/if}
  </nav>
{/if}
