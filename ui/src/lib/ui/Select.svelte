<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A select drawn by the app: a button showing the choice, and a listbox popover. Keyboard as a
  native select: arrows, Home/End, Enter or Space to pick, Escape to close, a letter to jump.
  A long list (the time zones) can have a search field over it instead: typing filters, and on
  phones the list is a sheet from the bottom.
-->
<script lang="ts" generics="T extends string | number">
  import { tick } from "svelte";

  import { t } from "../i18n/i18n";
  import Icon from "./Icon.svelte";
  import { dismissable, placeBelow, portal, type Place } from "./floating";

  let {
    value,
    options,
    onchange,
    id,
    label,
    boxed = false,
    disabled = false,
    search,
  }: {
    value: T;
    /** `keywords`: more words a search finds the option by. `swatch`: a colour's class
     * (`tag-blue`), drawn as a small square before the label. */
    options: { value: T; label: string; keywords?: string; swatch?: string }[];
    onchange: (value: T) => void;
    id?: string;
    /** The accessible name, when no <label for={id}> gives one. */
    label?: string;
    /** Drawn as a form field (Settings), not a quiet inline control. */
    boxed?: boolean;
    disabled?: boolean;
    /** A search field over the list, with this placeholder (and name): for long lists. */
    search?: string;
  } = $props();

  const uid = `select-${Math.random().toString(36).slice(2, 9)}`;
  let button: HTMLButtonElement;
  let list = $state<HTMLElement | null>(null);
  let field = $state<HTMLInputElement | null>(null);
  let open = $state(false);
  let active = $state(0);
  let query = $state("");
  let place = $state<Place>({ top: 0, left: 0 });

  const current = $derived(options.find((o) => o.value === value));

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
    open = true;
    query = "";
    active = Math.max(0, options.findIndex((o) => o.value === value));
    await tick();
    if (!list) return;
    const at = button.getBoundingClientRect();
    // Its layout size: the box is still scaling in, so its drawn one is a little smaller.
    const size = { width: list.offsetWidth, height: list.offsetHeight };
    // A searchable list is wider than its button: their right edges line up, as a row's control
    // sits at the right.
    const anchor = search && size.width > at.width ? new DOMRect(at.right - size.width, at.top, size.width, at.height) : at;
    place = placeBelow(anchor, size, !search);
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
    return dismissable(() => [button, list], (how) => hide(how === "escape"));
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

{#snippet option(o: { value: T; label: string; swatch?: string }, i: number)}
  <div
    id="{uid}-{i}"
    class="menu-item"
    class:active={i === active}
    role="option"
    aria-selected={o.value === value}
    tabindex="-1"
    onpointerenter={() => (active = i)}
    onclick={() => pick(i)}
    onkeydown={() => {}}
  >
    {#if o.swatch}<span class="swatch {o.swatch}" aria-hidden="true"></span>{/if}
    <span class="menu-item-label">{o.label}</span>
    {#if o.value === value}<span class="menu-item-check"><Icon name="check" size={14} /></span>{/if}
  </div>
{/snippet}

<button
  bind:this={button}
  {id}
  type="button"
  class="select"
  class:boxed
  aria-haspopup="listbox"
  aria-expanded={open}
  aria-controls={open ? uid : undefined}
  aria-label={label}
  {disabled}
  onclick={() => (open ? hide() : show())}
  onkeydown={buttonKey}
>
  {#if current?.swatch}<span class="swatch {current.swatch}" aria-hidden="true"></span>{/if}
  <span class="select-value">{current?.label ?? ""}</span>
  <Icon name="chevron-down" size={14} />
</button>

{#if open && search}
  <div
    use:portal
    bind:this={list}
    class="popover select-menu"
    role="dialog"
    tabindex="-1"
    aria-label={label ?? search}
    style:top="{place.top}px"
    style:left="{place.left}px"
    style:min-width={place.minWidth ? `${place.minWidth}px` : undefined}
    onkeydown={key}
  >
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
{:else if open}
  <div
    use:portal
    bind:this={list}
    id={uid}
    class="popover"
    role="listbox"
    tabindex="-1"
    aria-label={label}
    aria-activedescendant="{uid}-{active}"
    style:top="{place.top}px"
    style:left="{place.left}px"
    style:min-width={place.minWidth ? `${place.minWidth}px` : undefined}
    onkeydown={key}
  >
    {#each options as o, i (o.value)}
      {@render option(o, i)}
    {/each}
  </div>
{/if}
