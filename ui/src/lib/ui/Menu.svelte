<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A popover menu of actions, opened from `anchor`. Arrow keys move, Enter runs, Escape closes.
  It opens with nothing lit, as native menus do: the pointer or the first arrow key lights one.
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
  import { dismissable, placeBelow, portal, type Place } from "./floating";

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
  let place = $state<Place>({ top: 0, left: 0 });

  // The anchor as it was when the menu opened: the prop can go away once the menu closes.
  // svelte-ignore state_referenced_locally
  const from = anchor;

  onMount(() => {
    let open = true;
    void tick().then(() => {
      if (!open || !menu) return;
      place = placeBelow(from.getBoundingClientRect(), menu.getBoundingClientRect(), wide);
      menu.focus();
    });
    const undo = dismissable(() => [menu, from], close);
    // The device's Back closes it.
    const dismiss = openLayer(() => onclose());
    return () => {
      open = false;
      dismiss();
      undo();
    };
  });

  function close() {
    onclose();
    from.focus();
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

<!-- The menu moves to <body>; this stays, so a block holding it ends where it should (see `portal`). -->
<div class="portal-home" hidden>
  <div
    use:portal
    bind:this={menu}
    class="popover"
    role="menu"
    aria-label={label}
    tabindex="-1"
    style:top="{place.top}px"
    style:left="{place.left}px"
    style:min-width={place.minWidth ? `${place.minWidth}px` : null}
    onkeydown={key}
  >
    {#if header}{@render header()}<div class="menu-sep" role="separator"></div>{/if}
    {#each items as item, i (item.label)}
      {#if item.group && i > 0}<div class="menu-sep" role="separator"></div>{/if}
      <button
        class="menu-item"
        class:active={i === active}
        class:danger={item.danger}
        role={item.checked === undefined ? "menuitem" : "menuitemcheckbox"}
        aria-checked={item.checked}
        tabindex="-1"
        onpointerenter={() => (active = i)}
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
