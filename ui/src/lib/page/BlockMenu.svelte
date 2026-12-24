<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The block menu, opened from a block's handle (editor/handle.ts): what can be done to the block,
  by what it is, as Notion's and Flowplan's. A field at its top searches every action, those in
  its submenus too. ↑ ↓ move, → opens a submenu and ← closes it, ↵ runs, Escape closes. Submenus
  open beside their row; on a phone the menu is a sheet, and a submenu takes its place, with a way
  back.
-->
<script lang="ts">
  import { onMount, tick } from "svelte";

  import type { BlockMenuItem } from "./block-menu";

  import { openLayer } from "../back";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import { dismissable, isPhone, placeBelow, placeBeside, portal, stayBy, visibleBottom, visibleLeft, visibleTop, wholeSize } from "../ui/floating";

  let {
    anchor,
    title,
    items,
    onclose,
    focus = true,
    side = "left",
    label,
  }: {
    anchor: HTMLElement;
    /** What the block is ("Task list"), heading the actions. */
    title: string;
    items: BlockMenuItem[];
    onclose: () => void;
    /** Put the focus in its search field: not when a touch opened it, so a phone's keyboard stays down. */
    focus?: boolean;
    /** Beside its anchor on the left (a block's handle), or below it (a row's). */
    side?: "left" | "below";
    /** The menu's name, where it isn't `title` ("Row actions"). */
    label?: string;
  } = $props();

  const phone = isPhone();
  let menu = $state<HTMLElement>(null!);
  let sub = $state<HTMLElement | null>(null);
  let search = $state<HTMLInputElement | null>(null);
  let query = $state("");
  /** The row lit in the menu, and in the submenu open (-1: none). */
  let active = $state(-1);
  let subActive = $state(-1);
  /** The row whose submenu is open. */
  let open = $state<number | null>(null);
  let place = $state<{ top: number; left: number; maxHeight?: number }>({ top: 0, left: 0 });
  let subPlace = $state<{ top: number; left: number }>({ top: 0, left: 0 });

  /** What a search finds: every action, a submenu's under its row's name. */
  const found = $derived.by((): BlockMenuItem[] => {
    const q = query.trim().toLowerCase();
    if (!q) return [];
    const out: BlockMenuItem[] = [];
    const visit = (list: BlockMenuItem[], path: string) => {
      for (const item of list) {
        const name = path ? `${path} › ${item.label}` : item.label;
        if (item.items) visit(item.items, name);
        else if (!item.disabled && `${name} ${item.keywords ?? ""}`.toLowerCase().includes(q)) out.push({ ...item, label: name, group: false });
      }
    };
    visit(items, "");
    return out;
  });
  const shown = $derived(query.trim() ? found : items);
  const subItems = $derived(open !== null && !query.trim() ? (items[open]?.items ?? null) : null);

  // svelte-ignore state_referenced_locally
  const from = anchor;

  function position() {
    if (phone || !menu) return;
    const a = from.getBoundingClientRect();
    const size = wholeSize(menu);
    // Left of the handle, its top at the block's, as Notion's; below it where there's no room.
    const room = visibleBottom() - visibleTop() - 16;
    const height = Math.min(size.height, room);
    if (side === "left" && a.left - 8 - size.width >= visibleLeft() + 8) {
      place = { top: Math.max(visibleTop() + 8, Math.min(a.top - 8, visibleBottom() - 8 - height)), left: a.left - 8 - size.width, maxHeight: room };
    } else {
      place = placeBelow(a, size, false, { from, fit: true });
    }
  }

  onMount(() => {
    let alive = true;
    void tick().then(() => {
      if (!alive || !menu) return;
      position();
      if (focus) search?.focus({ preventScroll: true });
      else menu.focus({ preventScroll: true });
    });
    const undo = dismissable(() => [menu, sub, from], close);
    const dismiss = openLayer(() => onclose());
    const leave = phone
      ? undefined
      : stayBy(
          from,
          () => {
            position();
            void tick().then(positionSub);
          },
          onclose,
        );
    return () => {
      alive = false;
      leave?.();
      dismiss();
      undo();
    };
  });

  function close() {
    onclose();
  }

  async function openSub(i: number, light = false) {
    const item = items[i];
    if (!item?.items || item.disabled) return;
    open = i;
    subActive = light ? 0 : -1;
    await tick();
    positionSub();
  }

  /** The submenu by its row. */
  function positionSub() {
    if (!sub || phone || open === null) return;
    const row = menu.querySelectorAll<HTMLElement>(".menu-item")[open];
    if (!row) return;
    const r = row.getBoundingClientRect();
    const beside = placeBeside(new DOMRect(menu.getBoundingClientRect().left, r.top - 5, menu.offsetWidth, r.height), { width: sub.offsetWidth, height: sub.offsetHeight });
    subPlace = beside ?? { top: r.bottom, left: r.left };
  }

  function run(item: BlockMenuItem | undefined, i: number, inSub: boolean) {
    if (!item || item.disabled) return;
    if (item.items && !inSub) {
      // A finger lights nothing (a tap picks); the keyboard lights the first row.
      void openSub(i, !phone && document.activeElement !== null && menu.contains(document.activeElement));
      return;
    }
    onclose();
    item.run?.();
  }

  function key(e: KeyboardEvent) {
    const inSub = subItems !== null && subActive >= 0;
    const list = inSub ? subItems! : shown;
    const step = (at: number, by: number) => {
      const n = list.length;
      for (let k = 1; k <= n; k++) {
        const next = (((at < 0 ? (by > 0 ? -1 : 0) : at) + by * k) % n + n) % n;
        if (!list[next]?.disabled) return next;
      }
      return at;
    };
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const by = e.key === "ArrowDown" ? 1 : -1;
      if (inSub) subActive = step(subActive, by);
      else {
        active = step(active, by);
        open = null;
      }
    } else if (e.key === "ArrowRight" && !inSub && active >= 0 && shown[active]?.items) {
      void openSub(active, true);
    } else if (e.key === "ArrowLeft" && subItems) {
      open = null;
      subActive = -1;
    } else if (e.key === "Enter") {
      if (inSub) run(subItems![subActive], subActive, true);
      else run(shown[active] ?? (query.trim() ? shown[0] : undefined), active, false);
    } else if (e.key === "Escape") {
      if (subItems) {
        open = null;
        subActive = -1;
      } else close();
    } else if (e.key === "Tab") {
      close();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }

  function swatchStyle(s: BlockMenuItem["swatch"]): string {
    return `${s?.color ? `color:${s.color};` : ""}${s?.background ? `background:${s.background};` : ""}`;
  }
</script>

{#snippet row(item: BlockMenuItem, i: number, inSub: boolean, lit: boolean)}
  {#if item.group && i > 0}<div class="menu-sep" role="separator"></div>{/if}
  <button
    type="button"
    class="menu-item"
    class:active={lit}
    class:danger={item.danger}
    class:open={!inSub && open === i}
    role={item.checked === undefined ? "menuitem" : "menuitemradio"}
    aria-checked={item.checked}
    aria-haspopup={item.items ? "menu" : undefined}
    aria-expanded={item.items ? !inSub && open === i : undefined}
    aria-disabled={item.disabled}
    disabled={item.disabled}
    tabindex="-1"
    onmousedown={(e) => e.preventDefault()}
    onpointermove={(e) => {
      if (e.pointerType === "touch") return;
      if (inSub) subActive = i;
      else {
        active = i;
        if (item.items && !phone) {
          if (open !== i) void openSub(i);
        } else if (!phone) open = null;
      }
    }}
    onclick={() => run(item, i, inSub)}
  >
    {#if item.swatch}<span class="block-menu-swatch" style={swatchStyle(item.swatch)} aria-hidden="true">A</span>
    {:else if item.icon}<Icon name={item.icon} />{/if}
    <span class="menu-item-label">{item.label}</span>
    {#if item.hint}<kbd>{item.hint}</kbd>{/if}
    {#if item.checked}<Icon name="check" size={14} />{/if}
    {#if item.items}<Icon name="chevron-right" size={14} />{/if}
  </button>
{/snippet}

<div class="portal-home" hidden>
  {#if phone}<div use:portal class="sheet-backdrop pick-backdrop" aria-hidden="true"></div>{/if}
  <div
    use:portal
    bind:this={menu}
    class="popover block-menu"
    class:pick-sheet={phone}
    role="menu"
    aria-label={label ?? title}
    tabindex="-1"
    style:top={phone ? null : `${place.top}px`}
    style:left={phone ? null : `${place.left}px`}
    style:max-height={!phone && place.maxHeight ? `${place.maxHeight}px` : null}
    onkeydown={key}
  >
    {#if phone && subItems}
      <button type="button" class="menu-item block-menu-back" onclick={() => (open = null)}>
        <Icon name="chevron-left" />
        <span class="menu-item-label">{items[open!]?.label}</span>
      </button>
      <div class="menu-sep" role="separator"></div>
      {#each subItems as item, i (`${i}:${item.label}`)}{@render row(item, i, true, i === subActive)}{/each}
    {:else}
      <label class="select-search block-menu-search">
        <Icon name="search" size={14} />
        <input
          bind:this={search}
          bind:value={query}
          placeholder={t("Search actions…")}
          aria-label={t("Search actions")}
          oninput={() => {
            active = query.trim() ? 0 : -1;
            open = null;
          }}
        />
      </label>
      {#if !query.trim()}<div class="menu-label">{title}</div>{/if}
      {#each shown as item, i (`${i}:${item.label}`)}{@render row(item, i, false, i === active)}{/each}
      {#if query.trim() && shown.length === 0}<div class="block-menu-none">{t("No actions found")}</div>{/if}
    {/if}
  </div>
  {#if !phone && subItems}
    <div
      use:portal
      bind:this={sub}
      class="popover block-menu block-submenu"
      role="menu"
      aria-label={items[open!]?.label}
      tabindex="-1"
      style:top={`${subPlace.top}px`}
      style:left={`${subPlace.left}px`}
      onkeydown={key}
    >
      {#each subItems as item, i (`${i}:${item.label}`)}{@render row(item, i, true, i === subActive)}{/each}
    </div>
  {/if}
</div>
