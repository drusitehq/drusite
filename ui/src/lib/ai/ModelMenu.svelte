<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The model menu: a quiet button naming the model, and a list of every model grouped by
  provider, each group saying where it runs (Server, Account, This device). A search box once
  there are more than 8. Keyboard as a select: arrows, Home/End, Enter, Escape; typing filters.
  On phones the list is a bottom sheet.
-->
<script lang="ts">
  import { tick } from "svelte";

  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import { dismissable, placeBelow, portal, stayBy, type Place } from "../ui/floating";
  import { type CatalogGroup, PLACE_LABEL } from "./catalog";

  let {
    groups,
    value,
    valueName = null,
    defaultRef = null,
    note = null,
    onpick,
    onmakedefault,
    onmanage,
    label,
    boxed = false,
    empty = t("No models yet."),
  }: {
    groups: CatalogGroup[];
    /** The model in use, as `place:provider/model`. */
    value: string | null;
    /** What to call `value` when it isn't in `groups` (gone, or on another device). */
    valueName?: string | null;
    defaultRef?: string | null;
    /** Why `value` can't be used here, shown greyed on the button. */
    note?: string | null;
    onpick: (ref: string) => void;
    onmakedefault?: (ref: string) => void;
    onmanage?: () => void;
    label: string;
    boxed?: boolean;
    empty?: string;
  } = $props();

  const uid = `models-${Math.random().toString(36).slice(2, 9)}`;
  let button: HTMLButtonElement;
  let sheet = $state<HTMLElement | null>(null);
  let search = $state<HTMLInputElement | null>(null);
  let list = $state<HTMLElement | null>(null);
  let open = $state(false);
  let query = $state("");
  let active = $state(0);
  let place = $state<Place>({ top: 0, left: 0 });

  const total = $derived(groups.reduce((n, g) => n + g.models.length, 0));
  const searchable = $derived(total > 8);
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return groups;
    return groups
      .map((g) => ({
        ...g,
        models: g.models.filter((m) => m.name.toLowerCase().includes(q) || m.id.toLowerCase().includes(q) || g.name.toLowerCase().includes(q)),
      }))
      .filter((g) => g.models.length > 0);
  });
  const flat = $derived(shown.flatMap((g) => g.models));
  const current = $derived(groups.flatMap((g) => g.models).find((m) => m.ref === value));
  const title = $derived(current?.name ?? valueName ?? (total === 0 ? t("No model") : t("Choose a model")));

  function position() {
    if (sheet) place = placeBelow(button.getBoundingClientRect(), { width: sheet.offsetWidth, height: sheet.offsetHeight });
  }

  async function show() {
    open = true;
    query = "";
    active = Math.max(0, flat.findIndex((m) => m.ref === value));
    await tick();
    if (!sheet) return;
    position();
    (search ?? list)?.focus();
    list?.querySelector(".active")?.scrollIntoView({ block: "nearest" });
  }

  function hide(refocus = true) {
    open = false;
    if (refocus) button.focus();
  }

  $effect(() => {
    if (!open) return;
    const undo = dismissable(() => [button, sheet], (how) => hide(how === "escape"));
    const leave = stayBy(button, position, () => hide(false));
    return () => {
      leave();
      undo();
    };
  });

  // After the list changes (typing), keep the highlight on something that's there.
  $effect(() => {
    if (active >= flat.length) active = Math.max(0, flat.length - 1);
  });

  function pick(ref: string) {
    hide();
    if (ref !== value) onpick(ref);
  }

  function key(e: KeyboardEvent) {
    const last = flat.length - 1;
    if (e.key === "ArrowDown") active = Math.min(last, active + 1);
    else if (e.key === "ArrowUp") active = Math.max(0, active - 1);
    else if (e.key === "Home" && e.target !== search) active = 0;
    else if (e.key === "End" && e.target !== search) active = last;
    else if (e.key === "Enter") {
      const m = flat[active];
      if (m) pick(m.ref);
    } else if (e.key === "Tab") return hide(false);
    else return;
    e.preventDefault();
    void tick().then(() => list?.querySelector(".active")?.scrollIntoView({ block: "nearest" }));
  }

  function buttonKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      void show();
    }
  }

  const indexOf = (ref: string) => flat.findIndex((m) => m.ref === ref);
</script>

<button
  bind:this={button}
  type="button"
  class="model-button"
  class:select={boxed}
  class:boxed
  class:unusable={!!note}
  aria-haspopup="listbox"
  aria-expanded={open}
  aria-controls={open ? uid : undefined}
  aria-label="{label}: {title}"
  title={note ?? undefined}
  onclick={() => (open ? hide() : show())}
  onkeydown={buttonKey}
>
  <span class="model-button-name">{title}{#if note}<span class="model-button-note"> ({note.toLowerCase()})</span>{/if}</span>
  <Icon name="chevron-down" size={boxed ? 14 : 12} />
</button>

{#if open}
  <div
    use:portal
    bind:this={sheet}
    class="popover model-menu"
    style:top="{place.top}px"
    style:left="{place.left}px"
    role="dialog"
    aria-label={label}
    tabindex="-1"
    onkeydown={key}
  >
    {#if searchable}
      <div class="model-menu-search">
        <Icon name="search" size={14} />
        <input
          bind:this={search}
          bind:value={query}
          type="text"
          placeholder={t("Search models")}
          aria-label={t("Search models")}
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
      class="model-menu-list"
      role="listbox"
      tabindex="-1"
      aria-label={label}
      aria-activedescendant={flat[active] ? `${uid}-${active}` : undefined}
    >
      {#each shown as g (g.place + g.provider)}
        <div class="model-menu-group" role="group" aria-label="{g.name}, {PLACE_LABEL[g.place]}">
          <div class="model-menu-head" aria-hidden="true">
            <span class="model-menu-provider">{g.name}</span>
            <span class="model-menu-place">{PLACE_LABEL[g.place]}</span>
          </div>
          {#each g.models as m (m.ref)}
            {@const i = indexOf(m.ref)}
            <div
              id="{uid}-{i}"
              class="menu-item model-menu-item"
              class:active={i === active}
              role="option"
              aria-selected={m.ref === value}
              tabindex="-1"
              onpointermove={(e) => {
                if (e.pointerType !== "touch") active = i;
              }}
              onclick={() => pick(m.ref)}
              onkeydown={() => {}}
            >
              <span class="menu-item-label">{m.name}</span>
              {#if m.ref === defaultRef}<span class="model-menu-default">{t("Default")}</span>{/if}
              {#if m.ref === value}<span class="menu-item-check"><Icon name="check" size={14} /></span>{/if}
            </div>
          {/each}
        </div>
      {:else}
        <p class="model-menu-empty">{query ? t("No model matches.") : empty}</p>
      {/each}
    </div>
    {#if onmakedefault || onmanage}
      <div class="model-menu-foot">
        {#if onmakedefault && flat[active] && flat[active]!.ref !== defaultRef}
          <button type="button" class="btn ghost small" onclick={() => { const m = flat[active]; if (m) { onmakedefault(m.ref); hide(); } }}>
            {t("Make “{name}” the default", { name: flat[active]!.name })}
          </button>
        {/if}
        {#if onmanage}
          <button type="button" class="btn ghost small" onclick={() => { hide(false); onmanage(); }}>{t("Manage models…")}</button>
        {/if}
      </div>
    {/if}
  </div>
{/if}
