<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A popover menu of actions, opened from `anchor`. Arrow keys move, Enter runs, Escape closes.
  It opens with nothing lit, as native menus do: the pointer or the first arrow key lights one.
  On phones it's a sheet from the bottom over a dimmed backdrop, as every list there is, headed
  by its `label` (or its `header`).
-->
<script lang="ts" module>
  import type { IconName } from "../icons/icons";

  export interface MenuItem {
    label: string;
    icon?: IconName;
    danger?: boolean;
    hint?: string;
    /** A line above it, starting a new group. */
    group?: boolean;
    /** A switch ("Lock page"): on or off, drawn at the row's end. Turning it keeps the menu
     * open, so the switch is seen to move. */
    checked?: boolean;
    run: () => void;
  }
</script>

<script lang="ts">
  import { onMount, tick, type Snippet } from "svelte";

  import { openLayer } from "../back";
  import Icon from "./Icon.svelte";
  import { dismissable, isPhone, placeBelow, portal, stayBy, wholeSize, type Place } from "./floating";

  let {
    anchor,
    items,
    label,
    onclose,
    header,
    wide = false,
  }: {
    anchor: HTMLElement;
    items: MenuItem[];
    label: string;
    onclose: () => void;
    /** Shown above the items, as the account menu's who-and-where. */
    header?: Snippet;
    /** At least as wide as the anchor. */
    wide?: boolean;
  } = $props();

  let menu: HTMLElement;
  /** The item lit, or -1 for none. */
  let active = $state(-1);
  let place = $state<Place & { maxHeight?: number }>({ top: 0, left: 0 });
  const phone = isPhone();

  // The anchor as it was when the menu opened: the prop can go away once the menu closes.
  // svelte-ignore state_referenced_locally
  const from = anchor;

  function position() {
    if (phone || !menu) return;
    place = placeBelow(from.getBoundingClientRect(), wholeSize(menu), wide, { from, fit: true, above: place.above });
  }

  onMount(() => {
    let open = true;
    void tick().then(() => {
      if (!open || !menu) return;
      position();
      menu.focus({ preventScroll: true });
    });
    const undo = dismissable(() => [menu, from], close);
    // The device's Back closes it.
    const dismiss = openLayer(() => onclose());
    const leave = phone ? undefined : stayBy(from, position, onclose);
    return () => {
      open = false;
      leave?.();
      dismiss();
      undo();
    };
  });

  function close() {
    onclose();
    from.focus({ preventScroll: true });
  }

  function run(i: number) {
    const item = items[i];
    if (!item) return;
    if (item.checked !== undefined) return item.run();
    onclose();
    item.run();
  }

  function key(e: KeyboardEvent) {
    // From nothing lit, Down lights the first item and Up the last.
    if (e.key === "ArrowDown") active = (active + 1) % items.length;
    else if (e.key === "ArrowUp") active = active < 0 ? items.length - 1 : (active - 1 + items.length) % items.length;
    else if (e.key === "Enter" || e.key === " ") run(active);
    else if (e.key === "Tab") close();
    else return;
    e.preventDefault();
  }
</script>

<!-- The menu (and on a phone its backdrop) moves to <body>; this stays, so a block holding it ends
     where it should (see `portal`). -->
<div class="portal-home" hidden>
  {#if phone}
    <!-- A tap here closes the menu, and only the menu: a popover under it stays (Popover.svelte). -->
    <div use:portal class="sheet-backdrop pick-backdrop" aria-hidden="true"></div>
  {/if}
  <div
    use:portal
    bind:this={menu}
    class="popover"
    class:pick-sheet={phone}
    role="menu"
    aria-label={label}
    tabindex="-1"
    style:top={phone ? null : `${place.top}px`}
    style:left={phone ? null : `${place.left}px`}
    style:min-width={!phone && place.minWidth ? `${place.minWidth}px` : null}
    style:max-height={!phone && place.maxHeight ? `${place.maxHeight}px` : null}
    onkeydown={key}
  >
    {#if header}{@render header()}<div class="menu-sep" role="separator"></div>
    {:else if phone}
      <!-- On a phone, a sheet headed by what it is ("Row actions"), as every other sheet is. (The
           menu's name says it already.) -->
      <div class="select-sheet-head" aria-hidden="true">{label}</div>
    {/if}
    {#each items as item, i (`${i}:${item.label}`)}
      {#if item.group && i > 0}<div class="menu-sep" role="separator"></div>{/if}
      <button
        class="menu-item"
        class:active={i === active}
        class:danger={item.danger}
        role={item.checked === undefined ? "menuitem" : "menuitemcheckbox"}
        aria-checked={item.checked}
        tabindex="-1"
        onpointermove={(e) => {
          if (e.pointerType !== "touch") active = i;
        }}
        onpointerleave={() => (active = -1)}
        onclick={() => run(i)}
      >
        {#if item.icon}<Icon name={item.icon} />{/if}
        <span class="menu-item-label">{item.label}</span>
        {#if item.hint}<kbd>{item.hint}</kbd>{/if}
        {#if item.checked !== undefined}<span class="switch menu-switch" class:on={item.checked} aria-hidden="true"></span>{/if}
      </button>
    {/each}
  </div>
</div>
