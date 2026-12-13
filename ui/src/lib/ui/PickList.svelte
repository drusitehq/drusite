<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A list to pick one thing from, opened from `anchor`: rows with an icon and a name, under their
  groups' names, the current one ticked (a property's type). A search box once there are more
  than 8. Keyboard as a select: arrows, Home/End, Enter, Escape; typing filters, or jumps to a
  letter without the box. On phones it's a sheet from the bottom.
-->
<script lang="ts" generics="T extends string">
  import { onMount, tick } from "svelte";

  import { openLayer } from "../back";
  import { t } from "../i18n/i18n";
  import type { IconName } from "../icons/icons";
  import Icon from "./Icon.svelte";
  import { cutMidRow, dismissable, isPhone, placeBelow, portal, type Place } from "./floating";

  let {
    anchor,
    label,
    groups,
    value,
    searchLabel = t("Search"),
    onpick,
    onclose,
  }: {
    anchor: HTMLElement;
    label: string;
    /** The search box's name, its placeholder with "…". */
    searchLabel?: string;
    /** A group's name is left out when there's only one group. */
    groups: { label?: string; options: { value: T; label: string; icon: IconName }[] }[];
    value: T;
    onpick: (value: T) => void;
    onclose: () => void;
  } = $props();

  const uid = `pick-${Math.random().toString(36).slice(2, 9)}`;
  // svelte-ignore state_referenced_locally
  const from = anchor;
  const phone = isPhone();
  // A phone's keyboard would cover the list: there the list has the focus, not the box.
  const touch = phone || (window.matchMedia?.("(pointer: coarse)").matches ?? false);

  let box = $state<HTMLElement | null>(null);
  let list = $state<HTMLElement | null>(null);
  let search = $state<HTMLInputElement | null>(null);
  let query = $state("");
  let active = $state(0);
  let place = $state<Place & { maxHeight?: number }>({ top: 0, left: 0 });

  const searchable = $derived(groups.reduce((n, g) => n + g.options.length, 0) > 8);
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return groups
      .map((g) => ({ ...g, options: q ? g.options.filter((o) => o.label.toLowerCase().includes(q)) : g.options }))
      .filter((g) => g.options.length > 0);
  });
  const flat = $derived(shown.flatMap((g) => g.options));
  const indexOf = (v: T) => flat.findIndex((o) => o.value === v);

  onMount(() => {
    let open = true;
    active = Math.max(0, indexOf(value));
    void tick().then(() => {
      if (!open || !box) return;
      // Its laid-out size, not its box on screen, which is smaller while it scales in. It never
      // covers what opened it ("Add a sort"): with too little room it's shorter, and scrolls.
      if (!phone) {
        const at = placeBelow(from.getBoundingClientRect(), { width: box.offsetWidth, height: box.offsetHeight }, false, { from, fit: true });
        // Cut short, it ends halfway down a row, so it reads as more to scroll to.
        if (at.maxHeight !== undefined && list) at.maxHeight = cutMidRow(box, list, at.maxHeight);
        place = at;
      }
      (touch ? list : (search ?? list))?.focus({ preventScroll: true });
      list?.querySelector(".active")?.scrollIntoView({ block: "nearest" });
    });
    const undo = dismissable(() => [box, from], (how) => close(how === "escape"));
    // The device's Back closes it.
    const dismiss = openLayer(() => onclose());
    return () => {
      open = false;
      dismiss();
      undo();
    };
  });

  function close(refocus = true) {
    onclose();
    if (refocus) from.focus();
  }

  function pick(i: number) {
    const o = flat[i];
    if (!o) return;
    close();
    if (o.value !== value) onpick(o.value);
  }

  function key(e: KeyboardEvent) {
    const last = flat.length - 1;
    const typing = e.target === search;
    if (e.key === "ArrowDown") active = Math.min(last, active + 1);
    else if (e.key === "ArrowUp") active = Math.max(0, active - 1);
    else if (e.key === "Home" && !typing) active = 0;
    else if (e.key === "End" && !typing) active = last;
    else if (e.key === "Enter" || (e.key === " " && !typing)) pick(active);
    else if (e.key === "Tab") close();
    else if (!typing && e.key.length === 1 && !e.metaKey && !e.ctrlKey && !e.altKey) {
      // A letter jumps to the next name starting with it, as in a select.
      const k = e.key.toLowerCase();
      const next = flat.findIndex((o, i) => i > active && o.label.toLowerCase().startsWith(k));
      const at = next >= 0 ? next : flat.findIndex((o) => o.label.toLowerCase().startsWith(k));
      if (at < 0) return;
      active = at;
    } else return;
    e.preventDefault();
    void tick().then(() => list?.querySelector(".active")?.scrollIntoView({ block: "nearest" }));
  }
</script>

<!-- The list (and its backdrop) move to <body>; this stays, so the block around it ends here (see `portal`). -->
<div class="portal-home" hidden>
  {#if phone}
    <!-- A tap here closes the list, and only the list: a form under it stays (Popover.svelte). -->
    <div use:portal class="sheet-backdrop pick-backdrop" aria-hidden="true"></div>
  {/if}
  <div
    use:portal
    bind:this={box}
    class="popover pick-list"
    class:pick-sheet={phone}
    role="dialog"
    aria-label={label}
    tabindex="-1"
    style:top={phone ? null : `${place.top}px`}
    style:left={phone ? null : `${place.left}px`}
    style:max-height={!phone && place.maxHeight ? `${place.maxHeight}px` : undefined}
    onkeydown={key}
  >
    <!-- On a phone, a sheet over a sheet: headed by what it picks ("Sort by"), as every sheet is.
         (The dialog's name says it already.) -->
    {#if phone}<div class="select-sheet-head" aria-hidden="true">{label}</div>{/if}
    {#if searchable}
      <div class="pick-search">
        <Icon name="search" size={14} />
        <input
          bind:this={search}
          bind:value={query}
          oninput={() => (active = 0)}
          type="text"
          placeholder="{searchLabel}…"
          aria-label={searchLabel}
          aria-controls={uid}
          aria-activedescendant={flat[active] ? `${uid}-${active}` : undefined}
          autocomplete="off"
          autocorrect="off"
          autocapitalize="off"
          spellcheck="false"
        />
      </div>
    {/if}
    <div
      bind:this={list}
      id={uid}
      class="pick-options"
      role="listbox"
      tabindex="-1"
      aria-label={label}
      aria-activedescendant={flat[active] ? `${uid}-${active}` : undefined}
    >
      {#each shown as g, gi (g.label ?? gi)}
        <div class="pick-group" role="group" aria-label={g.label}>
          {#if g.label && groups.length > 1}<div class="menu-label" aria-hidden="true">{g.label}</div>{/if}
          {#each g.options as o (o.value)}
            {@const i = indexOf(o.value)}
            <div
              id="{uid}-{i}"
              class="menu-item"
              class:active={i === active}
              role="option"
              aria-selected={o.value === value}
              tabindex="-1"
              onpointermove={(e) => {
                if (e.pointerType !== "touch") active = i;
              }}
              onclick={() => pick(i)}
              onkeydown={() => {}}
            >
              <Icon name={o.icon} />
              <span class="menu-item-label">{o.label}</span>
              {#if o.value === value}<span class="menu-item-check"><Icon name="check" size={14} /></span>{/if}
            </div>
          {/each}
        </div>
      {:else}
        <p class="pick-empty">{t("Nothing matches “{query}”.", { query: query.trim() })}</p>
      {/each}
    </div>
  </div>
</div>
