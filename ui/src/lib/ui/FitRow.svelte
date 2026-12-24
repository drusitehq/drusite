<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A row of things there can be any number of (a page's tags): as many as fit in a line or a few,
  then "+N", which opens the rest. What's around it stays where it is, however many there are.
  DESIGN.md §1, "Lists that can be long".
-->
<script lang="ts" generics="T">
  import { onMount, untrack, type Snippet } from "svelte";

  import { plural } from "../i18n/i18n";
  import { fits } from "./fit";

  let {
    items,
    key,
    label,
    item,
    onmore,
    open = false,
    lines = 1,
    phoneLines = lines,
    lead,
    tail,
    class: name = "",
  }: {
    items: T[];
    key: (item: T) => string;
    label: string;
    item: Snippet<[T]>;
    /** "+N" was pressed: show them all, from it. */
    onmore: (anchor: HTMLElement) => void;
    /** What it opens is open. */
    open?: boolean;
    /** The most lines it takes, and on a phone. */
    lines?: number;
    phoneLines?: number;
    /** Before the things, and after them. */
    lead?: Snippet;
    tail?: Snippet;
    class?: string;
  } = $props();

  /** More than ever fit, so a thousand aren't laid out to show ten. */
  const CAP = 80;

  let box: HTMLElement;
  let list: HTMLElement;
  let more = $state<HTMLElement | null>(null);
  /** Their widths, once laid out; none while they're to be measured, which is before they show. */
  let sizes = $state.raw<{ items: number[]; lead: number[]; more: number; tail: number[] } | null>(null);
  let width = $state(0);
  let gap = $state(0);
  let phone = $state(false);

  const laid = $derived(items.slice(0, CAP));
  $effect.pre(() => {
    void laid;
    untrack(() => (sizes = null));
  });
  const shown = $derived.by(() => {
    if (!sizes || sizes.items.length !== laid.length) return laid.length;
    return fits({ ...sizes, width, gap, lines: phone ? phoneLines : lines });
  });
  const rest = $derived(items.length - shown);
  const measuring = $derived(sizes === null);

  $effect(() => {
    if (sizes) return;
    const wide = (els: Element[]) => els.map((el) => el.getBoundingClientRect().width).filter((w) => w > 0);
    const around = [...box.children];
    const at = around.indexOf(list);
    sizes = {
      items: [...list.children].map((el) => el.getBoundingClientRect().width),
      lead: wide(around.slice(0, at)),
      more: more?.getBoundingClientRect().width ?? 0,
      tail: wide(around.slice(at + 1).filter((el) => el !== more)),
    };
  });

  onMount(() => {
    const look = () => {
      width = box.clientWidth;
      gap = parseFloat(getComputedStyle(box).columnGap) || 0;
      phone = window.matchMedia("(max-width: 700px)").matches;
    };
    look();
    const resized = new ResizeObserver(look);
    resized.observe(box);
    // Names are wider or narrower once the page's own font is there.
    let gone = false;
    void document.fonts?.ready.then(() => !gone && (sizes = null));
    return () => {
      gone = true;
      resized.disconnect();
    };
  });
</script>

<div bind:this={box} class="fit-row {name}">
  {@render lead?.()}
  <ul bind:this={list} class="fit-items" aria-label={label}>
    {#each laid.slice(0, shown) as x (key(x))}
      <li>{@render item(x)}</li>
    {/each}
  </ul>
  {#if measuring || rest > 0}
    <button
      bind:this={more}
      type="button"
      class="fit-more"
      aria-label={plural(Math.max(rest, 1), "{n} more", "{n} more")}
      aria-haspopup="dialog"
      aria-expanded={open}
      onclick={(e) => onmore(e.currentTarget)}>+{measuring ? items.length : rest}</button
    >
  {/if}
  {@render tail?.()}
</div>
