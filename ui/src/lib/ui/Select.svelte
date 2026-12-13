<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A select drawn by the app: a button showing the choice, and a listbox popover. Keyboard as a
  native select: arrows, Home/End, Enter or Space to pick, Escape to close, a letter to jump.
  A long list (the time zones) can have a search field over it instead: typing filters. On
  phones every list is a sheet from the bottom, over a dimmed backdrop.
-->
<script lang="ts" generics="T extends string | number">
  import { tick } from "svelte";

  import { openLayer } from "../back";
  import { t } from "../i18n/i18n";
  import type { IconName } from "../icons/icons";
  import Icon from "./Icon.svelte";
  import { cutMidRow, dismissable, isPhone, placeBelow, portal, type Place } from "./floating";

  let {
    value,
    options,
    onchange,
    id,
    label,
    boxed = false,
    framed = false,
    disabled = false,
    search,
    placeholder,
    autofocus = false,
  }: {
    value: T;
    /** `keywords`: more words a search finds the option by. Before the label, one of: `swatch`,
     * a colour's class (`tag-blue`) drawn as a small square; `icon` (a property's type);
     * `avatar`, a person's initial in a circle. `hint`: a quieter word after the label
     * ("(you)"). `group` starts a new group, under that name. */
    options: Option<T>[];
    onchange: (value: T) => void;
    id?: string;
    /** The accessible name, when no <label for={id}> gives one. */
    label?: string;
    /** Drawn as a form field (Settings), not a quiet inline control. */
    boxed?: boolean;
    /** A field of a row of controls (a filter's rule): a hairline box a row tall, filling its
     * place, the chevron at its end. */
    framed?: boolean;
    disabled?: boolean;
    /** A search field over the list, with this placeholder (and name): for long lists. */
    search?: string;
    /** What the button says while nothing is chosen. */
    placeholder?: string;
    /** Takes the focus when the popover it's in opens (Popover.svelte's `data-autofocus`). */
    autofocus?: boolean;
  } = $props();

  type Option<V> = { value: V; label: string; keywords?: string; swatch?: string; icon?: IconName; avatar?: string; hint?: string; group?: string };

  const uid = `select-${Math.random().toString(36).slice(2, 9)}`;
  /** A framed field's focus ring, `0 0 0 3px var(--focus)` (controls.css). */
  const RING = 3;
  let button: HTMLButtonElement;
  let list = $state<HTMLElement | null>(null);
  let field = $state<HTMLInputElement | null>(null);
  let open = $state(false);
  let active = $state(0);
  let query = $state("");
  let place = $state<Place & { maxHeight?: number }>({ top: 0, left: 0 });
  /** Opened on a phone: a sheet from the bottom, not placed by the button. */
  let phone = $state(false);

  const current = $derived(options.find((o) => o.value === value));
  /** The room every option keeps before its label when any has something there, so the labels
   *  start on one line ("None" among properties with icons): an avatar's 18 px, or 14. */
  const leads = $derived(options.some((o) => o.avatar) ? "avatar" : options.some((o) => o.icon || o.swatch) ? "icon" : null);

  /** Lower case, `_` as a space and `−` as `-`, so "new york" and "+5" find what's listed. */
  const plain = (s: string) => s.toLowerCase().replace(/_/g, " ").replace(/−/g, "-");
  /** The options shown: all of them, or those with every word searched for. */
  const shown = $derived.by(() => {
    const words = plain(query).split(/\s+/).filter(Boolean);
    if (!search || words.length === 0) return options;
    return options.filter((o) => {
      const text = plain(`${o.label} ${o.keywords ?? ""}`);
      return words.every((w) => text.includes(w));
    });
  });

  async function show() {
    if (disabled) return;
    phone = isPhone();
    place = { top: 0, left: 0 };
    open = true;
    query = "";
    active = Math.max(0, options.findIndex((o) => o.value === value));
    await tick();
    if (!list) return;
    if (!phone) {
      const at = button.getBoundingClientRect();
      // Its layout size: the box is still scaling in, so its drawn one is a little smaller.
      const size = { width: list.offsetWidth, height: list.offsetHeight };
      // A list's options start where the button's value does, so the words don't move as it
      // opens: the list reaches past the button on each side by its own padding and an option's,
      // less the button's (4 px), and keeps the menus' row insets. A framed field's searchable
      // list (a rule's property) too, its search field's glyph on the field's: it opens
      // rightwards from the field, as a rule's other lists do (DESIGN.md §7.11). Any other
      // searchable list is wider than its button and sits at the button's right, as a row's
      // control does: reaching past it by as much as a plain list does, so its tick ends under
      // the chevron as theirs does (controls.css), not 8 px short of it.
      const pad = (el: Element | null) => (el ? parseFloat(getComputedStyle(el).paddingLeft) || 0 : 0);
      const row = list.querySelector(".menu-item");
      const out = row ? pad(search ? list.querySelector(".select-options") : list) + pad(row) - pad(button) : 0;
      let anchor = at;
      if (search && framed) anchor = new DOMRect(at.left - out, at.top, size.width, at.height);
      else if (search) anchor = new DOMRect(at.right + out - size.width, at.top, size.width, at.height);
      else anchor = new DOMRect(at.left - out, at.top, at.width + 2 * out, at.height);
      // A framed field open has its focus ring (3 px) round it: the list opens its 4 px from the
      // ring, not from the field, so the two don't touch.
      if (framed) anchor = new DOMRect(anchor.left, anchor.top - RING, anchor.width, anchor.height + 2 * RING);
      const placed = placeBelow(anchor, size, !search, { from: button, fit: true });
      // Cut short, it ends halfway down a row, so it reads as more to scroll to.
      const scroller = search ? list.querySelector<HTMLElement>(".select-options") : list;
      if (placed.maxHeight !== undefined && scroller) placed.maxHeight = cutMidRow(list, scroller, placed.maxHeight);
      place = placed;
    }
    (field ?? list).focus();
    list.querySelector(".active")?.scrollIntoView({ block: search ? "center" : "nearest" });
  }

  function hide(refocus = true) {
    open = false;
    if (refocus) button.focus();
  }

  $effect(() => {
    if (!open) return;
    // Escape puts the focus back on the button, as a native select's does.
    const undo = dismissable(() => [button, list], (how) => hide(how === "escape"));
    // A phone's Back closes its sheet.
    const dismiss = phone ? openLayer(() => hide(false)) : null;
    return () => {
      dismiss?.();
      undo();
    };
  });

  function pick(i: number) {
    const o = shown[i];
    if (!o) return;
    hide();
    if (o.value !== value) onchange(o.value);
  }

  function key(e: KeyboardEvent) {
    const last = shown.length - 1;
    const typing = e.target === field;
    if (e.key === "ArrowDown") active = Math.min(last, active + 1);
    else if (e.key === "ArrowUp") active = Math.max(0, active - 1);
    else if (e.key === "Home" && !typing) active = 0;
    else if (e.key === "End" && !typing) active = last;
    else if (e.key === "Enter" || (e.key === " " && !typing)) pick(active);
    else if (e.key === "Tab") return hide(false);
    else if (e.key.length === 1 && !search) {
      const k = e.key.toLowerCase();
      const from = options.findIndex((o, i) => i > active && o.label.toLowerCase().startsWith(k));
      const at = from >= 0 ? from : options.findIndex((o) => o.label.toLowerCase().startsWith(k));
      if (at >= 0) active = at;
    } else return;
    e.preventDefault();
    list?.querySelector(".active")?.scrollIntoView({ block: "nearest" });
  }

  function buttonKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      void show();
    }
  }

  /** Typing filters from the first match. */
  function typed() {
    active = 0;
    if (list) list.querySelector(".select-options")?.scrollTo({ top: 0 });
  }
</script>

<!-- Before the label: a swatch, an icon or an avatar; among avatars an icon is drawn as one (the
     filter's "Me", a person's glyph in the circle). `reserve`: the room is kept when it has none. -->
{#snippet lead(o: Option<T>, reserve: boolean)}
  {#if o.swatch || o.icon || o.avatar || (reserve && leads)}
    <span class="select-lead" class:wide={leads === "avatar"} aria-hidden="true">
      {#if o.swatch}<span class="swatch {o.swatch}"></span>
      {:else if o.icon && leads === "avatar"}<span class="person-avatar select-avatar"><Icon name={o.icon} size={12} /></span>
      {:else if o.icon}<Icon name={o.icon} size={14} />
      {:else if o.avatar}<span class="person-avatar select-avatar">{o.avatar}</span>{/if}
    </span>
  {/if}
{/snippet}

<!-- The pointer lights an option by moving over it, not by being where the list opened (a phone's
     sheet opens under the finger that tapped the field): the list opens with the chosen one lit.
     A finger lights nothing; it picks. -->
{#snippet option(o: Option<T>, i: number)}
  {#if o.group}<div class="menu-label" aria-hidden="true">{o.group}</div>{/if}
  <div
    id="{uid}-{i}"
    class="menu-item select-option"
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
    {@render lead(o, true)}
    <span class="menu-item-label">{o.label}{#if o.hint}{" "}<span class="select-hint">{o.hint}</span>{/if}</span>
    {#if o.value === value}<span class="menu-item-check"><Icon name="check" size={14} /></span>{/if}
  </div>
{/snippet}

<button
  bind:this={button}
  {id}
  type="button"
  class="select"
  class:boxed
  class:framed
  class:unset={!current}
  aria-haspopup="listbox"
  aria-expanded={open}
  aria-controls={open ? uid : undefined}
  aria-label={label}
  data-autofocus={autofocus ? true : undefined}
  {disabled}
  onclick={() => (open ? hide() : show())}
  onkeydown={buttonKey}
>
  {#if current}{@render lead(current, false)}{/if}
  <span class="select-value">{current?.label ?? placeholder ?? ""}</span>
  <span class="select-chevron"><Icon name="chevron-down" size={14} /></span>
</button>

{#if open}
  <!-- The list (and on a phone its backdrop) move to <body>; this stays, so the block around it
       ends here (see `portal`). -->
  <div class="portal-home" hidden>
    {#if phone}
      <!-- A tap here closes the list, and only the list: a popover under it stays (Popover.svelte). -->
      <div use:portal class="sheet-backdrop pick-backdrop" aria-hidden="true"></div>
    {/if}
    {#if search}
      <div
        use:portal
        bind:this={list}
        class="popover select-menu"
        class:select-menu-field={framed && !phone}
        class:pick-sheet={phone}
        role="dialog"
        tabindex="-1"
        aria-label={label ?? search}
        style:top={phone ? null : `${place.top}px`}
        style:left={phone ? null : `${place.left}px`}
        style:min-width={!phone && place.minWidth ? `${place.minWidth}px` : undefined}
        style:max-height={!phone && place.maxHeight ? `${place.maxHeight}px` : undefined}
        onkeydown={key}
      >
        <!-- On a phone, a sheet over a sheet: headed by what it chooses, as a plain list's is. -->
        {#if phone && label}<div class="select-sheet-head" aria-hidden="true">{label}</div>{/if}
        <div class="select-search">
          <Icon name="search" size={14} />
          <input
            bind:this={field}
            bind:value={query}
            oninput={typed}
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-autocomplete="list"
            aria-label={search}
            aria-controls={uid}
            aria-activedescendant={shown[active] ? `${uid}-${active}` : undefined}
            placeholder={search}
            autocomplete="off"
            autocorrect="off"
            autocapitalize="off"
            spellcheck="false"
          />
        </div>
        <div id={uid} class="select-options" role="listbox" tabindex="-1" aria-label={label}>
          {#each shown as o, i (o.value)}
            {@render option(o, i)}
          {:else}
            <p class="select-empty">{t("Nothing matches.")}</p>
          {/each}
        </div>
      </div>
    {:else}
      <!-- A framed field's list speaks in the field's size, and is wide enough for its tick. -->
      <div
        use:portal
        bind:this={list}
        id={uid}
        class="popover"
        class:select-list-field={framed && !phone}
        class:pick-sheet={phone}
        role="listbox"
        tabindex="-1"
        aria-label={label}
        aria-activedescendant="{uid}-{active}"
        style:top={phone ? null : `${place.top}px`}
        style:left={phone ? null : `${place.left}px`}
        style:min-width={!phone && !framed && place.minWidth ? `${place.minWidth}px` : undefined}
        style:--field-width={!phone && framed && place.minWidth ? `${place.minWidth}px` : undefined}
        style:max-height={!phone && place.maxHeight ? `${place.maxHeight}px` : undefined}
        onkeydown={key}
      >
        <!-- On a phone, a sheet over a sheet: headed by what it chooses, as the sheet under it is.
             (The listbox's name says it already.) -->
        {#if phone && label}<div class="select-sheet-head" aria-hidden="true">{label}</div>{/if}
        {#each options as o, i (o.value)}
          {@render option(o, i)}
        {/each}
      </div>
    {/if}
  </div>
{/if}
