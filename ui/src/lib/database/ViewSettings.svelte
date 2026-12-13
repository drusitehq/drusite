<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  One view's settings, as Notion's view menu: its name beside its layout's icon, then a row each
  for its layout, the properties it shows, its filter, its sorts and its grouping, each saying
  what's set and opening its own page of the menu (the filter and the sorts open their own
  popovers); then what its layout alone has (a table's wrapping, a calendar's date), and
  Duplicate and Delete. Each change is saved as it's made; every device sees it.
-->
<script lang="ts">
  import { tick } from "svelte";

  import type { CardSize, DateUnit, Layout, PropertyDef, RowGroup, Schema, View } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import { ruleCount } from "./filters";
  import { LAYOUTS, kindIcon } from "./util";

  type Section = "root" | "layout" | "properties" | "group";

  /** A layout's name, as it's shown (util's LAYOUTS keeps the English). */
  const LAYOUT_NAMES: Record<Layout, () => string> = {
    table: () => t("Table"),
    board: () => t("Board"),
    calendar: () => t("Calendar"),
    list: () => t("List"),
    gallery: () => t("Gallery"),
  };

  let {
    schema,
    view,
    groups,
    groupedBy,
    anchor,
    section = "root",
    align = "start",
    onchange,
    onfilter,
    onsort,
    onmove,
    onduplicate,
    ondelete,
    onclose,
  }: {
    schema: Schema;
    view: View;
    /** The groups the view has now, hidden ones too. */
    groups: RowGroup[];
    /** The property it's grouped by: its own choice, or what a board groups by without one. */
    groupedBy: PropertyDef | undefined;
    anchor: HTMLElement;
    section?: Section;
    align?: "start" | "end";
    onchange: (change: Partial<View>) => void;
    /** Opens the filter, and the sorts: they have popovers of their own. */
    onfilter: () => void;
    onsort: () => void;
    /** Moves the view a place left (-1) or right (1) among the tabs. */
    onmove: (by: number) => void;
    onduplicate: () => void;
    ondelete: () => void;
    onclose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let page = $state<Section>(section);
  let confirmDelete = $state(false);
  let body = $state<HTMLElement | null>(null);

  /** Goes to a page of the menu, with the focus on its first control (its Back, or the name). */
  async function go(to: Section) {
    page = to;
    confirmDelete = false;
    await tick();
    (body?.querySelector<HTMLElement>("[data-first]") ?? body?.querySelector<HTMLElement>("button, input"))?.focus({ preventScroll: true });
  }

  const prop = (id: string) => schema.properties.find((p) => p.id === id);
  const layoutIcon = $derived(LAYOUTS.find((l) => l.layout === view.layout)?.icon ?? "table");

  // ---- Name ----
  // svelte-ignore state_referenced_locally
  let name = $state(view.name);
  let nameField = $state<HTMLInputElement | null>(null);
  $effect(() => {
    // Renamed on another device: shown, unless it's being typed.
    const now = view.name;
    if (document.activeElement !== nameField) name = now;
  });
  function rename() {
    const next = name.trim();
    if (!next) name = view.name;
    else if (next !== view.name) onchange({ name: next });
  }
  // A name typed and left (a click outside, Escape) is still the view's name.
  $effect(() => () => {
    const next = name.trim();
    if (next && next !== view.name) onchange({ name: next });
  });

  // ---- Layout ----
  const dates = $derived(schema.properties.filter((p) => ["date", "createdTime", "editedTime"].includes(p.kind.type)));
  function setLayout(layout: Layout) {
    if (layout === view.layout) return;
    const change: Partial<View> = { layout };
    if (layout === "calendar" && !prop(view.dateProperty ?? "")) change.dateProperty = dates[0]?.id ?? null;
    onchange(change);
  }

  // ---- A gallery's cards ----
  /** What's at a card's top: nothing, its row's page cover, or the first picture in a files property. */
  const coverChoice = $derived(view.hideCover ? "" : view.cover.type === "property" && prop(view.cover.property)?.kind.type === "files" ? `property:${view.cover.property}` : "page");
  function setCover(choice: string) {
    if (choice === "") onchange({ hideCover: true });
    else if (choice === "page") onchange({ hideCover: null, cover: { type: "none" } });
    else onchange({ hideCover: null, cover: { type: "property", property: choice.slice("property:".length) } });
  }

  // ---- Properties ----
  const shown = $derived(view.properties.map((vp) => prop(vp.id)).filter((p): p is PropertyDef => !!p));
  const hidden = $derived(schema.properties.filter((p) => !view.properties.some((vp) => vp.id === p.id)));
  function toggleShown(p: PropertyDef) {
    if (view.properties.some((x) => x.id === p.id)) onchange({ properties: view.properties.filter((x) => x.id !== p.id) });
    else onchange({ properties: [...view.properties, { id: p.id, width: null }] });
  }
  function move(id: string, by: number) {
    // Among the properties that still exist: one deleted elsewhere keeps its place.
    const list = [...view.properties];
    const at = list.findIndex((x) => x.id === id);
    let to = at + by;
    while (to >= 0 && to < list.length && !prop(list[to]!.id)) to += by;
    if (at < 0 || to < 0 || to >= list.length) return;
    [list[at], list[to]] = [list[to]!, list[at]!];
    onchange({ properties: list });
  }
  const hideAll = () => onchange({ properties: view.properties.filter((x) => x.id === "title") });
  const showAll = () => onchange({ properties: [...view.properties, ...hidden.map((p) => ({ id: p.id, width: null }))] });

  // ---- Group ----
  const GROUPABLE = ["select", "status", "multiSelect", "checkbox", "people", "relation", "date", "text", "number", "url", "email", "phone", "createdTime", "editedTime", "createdBy", "editedBy", "formula"];
  const groupable = $derived(schema.properties.filter((p) => GROUPABLE.includes(p.kind.type)));
  const byDate = $derived(!!groupedBy && ["date", "createdTime", "editedTime"].includes(groupedBy.kind.type));
  function setGroup(id: string) {
    if (!id) return onchange({ group: null });
    if (id !== view.group?.property) onchange({ group: { property: id, hidden: [], hideEmpty: false, dateUnit: null } });
  }
  /** The grouping to change: the view's own, or the one a board has without one, made its own. */
  const grouping = () => view.group ?? (groupedBy ? { property: groupedBy.id, hidden: [], hideEmpty: false, dateUnit: null } : null);
  function setGrouping(change: { hideEmpty?: boolean; dateUnit?: DateUnit; hidden?: string[] }) {
    const g = grouping();
    if (g) onchange({ group: { ...g, ...change } });
  }
  function toggleGroup(key: string) {
    const g = grouping();
    if (!g) return;
    setGrouping({ hidden: g.hidden.includes(key) ? g.hidden.filter((k) => k !== key) : [...g.hidden, key] });
  }

  // ---- What each row of the menu says is set ----
  const filters = $derived(ruleCount(view.filter));
  const sortSummary = $derived.by(() => {
    const first = view.sorts[0] && prop(view.sorts[0].property);
    if (!view.sorts.length) return t("None");
    return view.sorts.length === 1 && first ? first.name : plural(view.sorts.length, "{n} sort", "{n} sorts");
  });
</script>

{#snippet back(title: string)}
  <div class="view-menu-head">
    <button class="icon-btn" data-first aria-label={t("Back")} onclick={() => go("root")}><Icon name="arrow-left" size={16} /></button>
    <span class="view-menu-title">{title}</span>
  </div>
{/snippet}

{#snippet row(icon: import("../icons/icons").IconName, label: string, value: string, run: () => void, popup = false)}
  <button class="menu-item view-menu-row" aria-haspopup={popup ? "dialog" : undefined} onclick={run}>
    <Icon name={icon} /><span class="menu-item-label">{label}</span><span class="view-menu-value">{value}</span><Icon name="chevron-right" size={14} />
  </button>
{/snippet}

<!-- A gallery's cards: what's at their top, and how big they are. -->
{#snippet gallery()}
  <div class="view-menu-section view-menu-cards">
    <div class="prop-setting">
      <span class="prop-setting-label">{t("Card cover")}</span>
      <Select
        label={t("Card cover")}
        value={coverChoice}
        options={[
          { value: "", label: t("None") },
          { value: "page", label: t("Page cover") },
          ...schema.properties.filter((p) => p.kind.type === "files").map((p) => ({ value: `property:${p.id}`, label: p.name, icon: kindIcon(p.kind) })),
        ]}
        onchange={setCover}
      />
    </div>
    <div class="prop-setting">
      <span class="prop-setting-label">{t("Card size")}</span>
      <Select
        label={t("Card size")}
        value={view.cardSize ?? "medium"}
        options={[
          { value: "small", label: t("Small") },
          { value: "medium", label: t("Medium") },
          { value: "large", label: t("Large") },
        ]}
        onchange={(cardSize: CardSize) => onchange({ cardSize })}
      />
    </div>
  </div>
{/snippet}

<Popover {anchor} label={t("View settings")} {onclose} width={300} {align} heading>
  <div class="view-menu" bind:this={body}>
    {#if page === "root"}
      <div class="prop-form-head">
        <button class="prop-form-icon" aria-label={t("Layout")} title={t("Layout")} onclick={() => go("layout")}><Icon name={layoutIcon} size={16} /></button>
        <input
          bind:this={nameField}
          class="input"
          data-autofocus
          aria-label={t("View name")}
          placeholder={t("View name")}
          autocomplete="off"
          autocorrect="off"
          spellcheck="false"
          bind:value={name}
          onchange={rename}
          onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), rename(), onclose())}
        />
      </div>
      <div class="view-menu-section">
        {@render row(layoutIcon, t("Layout"), LAYOUT_NAMES[view.layout](), () => go("layout"))}
        {@render row("eye", t("Properties"), t("{n} shown", { n: shown.length }), () => go("properties"))}
        {@render row("list-filter", t("Filter"), filters ? plural(filters, "{n} rule", "{n} rules") : t("None"), onfilter, true)}
        {@render row("arrow-up-down", t("Sort"), sortSummary, onsort, true)}
        {@render row("rows-3", t("Group"), groupedBy?.name ?? t("None"), () => go("group"))}
      </div>
      {#if view.layout === "gallery"}
        {@render gallery()}
      {/if}
      {#if view.layout === "table" || view.layout === "calendar"}
        <div class="view-menu-section">
          {#if view.layout === "table"}
            <label class="menu-item view-menu-control" for="view-wrap">
              <Icon name="wrap-text" /><span class="menu-item-label">{t("Wrap cells")}</span>
              <Switch id="view-wrap" checked={view.wrap} onchange={(wrap) => onchange({ wrap })} />
            </label>
          {:else if dates.length}
            <div class="menu-item view-menu-control">
              <Icon name="calendar" /><span class="menu-item-label">{t("Show by")}</span>
              <Select
                label={t("Calendar by")}
                value={prop(view.dateProperty ?? "")?.id ?? dates[0]!.id}
                options={dates.map((d) => ({ value: d.id, label: d.name, icon: kindIcon(d.kind) }))}
                onchange={(dateProperty) => onchange({ dateProperty })}
              />
            </div>
          {:else}
            <p class="prop-form-note view-menu-note">{t("A calendar needs a date property.")}</p>
          {/if}
        </div>
      {/if}
      <div class="view-menu-section">
        {#if schema.views.length > 1}
          {@const at = schema.views.findIndex((v) => v.id === view.id)}
          <button class="menu-item" disabled={at <= 0} onclick={() => onmove(-1)}><Icon name="arrow-left" /><span class="menu-item-label">{t("Move left")}</span></button>
          <button class="menu-item" disabled={at >= schema.views.length - 1} onclick={() => onmove(1)}><Icon name="arrow-right" /><span class="menu-item-label">{t("Move right")}</span></button>
        {/if}
        <button class="menu-item" onclick={onduplicate}><Icon name="copy" /><span class="menu-item-label">{t("Duplicate view")}</span></button>
        {#if confirmDelete}
          <div class="prop-delete-confirm">
            <span>{t("Delete this view?")}</span>
            <span class="button-row">
              <button class="btn small ghost" onclick={() => (confirmDelete = false)}>{t("Cancel")}</button>
              <button class="btn small danger solid" onclick={ondelete}>{t("Delete")}</button>
            </span>
          </div>
        {:else}
          <button
            class="menu-item danger"
            disabled={schema.views.length <= 1}
            title={schema.views.length <= 1 ? t("A database keeps at least one view.") : undefined}
            onclick={() => (confirmDelete = true)}><Icon name="trash-2" /><span class="menu-item-label">{t("Delete view")}</span></button
          >
        {/if}
      </div>
    {:else if page === "layout"}
      {@render back(t("Layout"))}
      <div class="view-menu-section">
        <div class="layout-grid" role="radiogroup" aria-label={t("Layout")}>
          {#each LAYOUTS as l (l.layout)}
            <button role="radio" aria-checked={view.layout === l.layout} class="layout-choice" onclick={() => setLayout(l.layout)}><Icon name={l.icon} size={18} />{LAYOUT_NAMES[l.layout]()}</button>
          {/each}
        </div>
      </div>
    {:else if page === "properties"}
      {@render back(t("Properties"))}
      <div class="view-menu-section view-menu-scroll">
        <div class="view-menu-label">
          <span>{t("Shown")}</span>
          {#if shown.length > 1}<button class="link-btn" onclick={hideAll}>{t("Hide all")}</button>{/if}
        </div>
        <ul class="prop-list" aria-label={t("Shown")}>
          {#each shown as p, i (p.id)}
            <li class="prop-list-row">
              <Icon name={kindIcon(p.kind)} size={14} /><span class="prop-list-name">{p.name}</span>
              <button class="icon-btn prop-move" aria-label={t("Move {name} up", { name: p.name })} disabled={i === 0} onclick={() => move(p.id, -1)}><Icon name="arrow-up" size={14} /></button>
              <button class="icon-btn prop-move" aria-label={t("Move {name} down", { name: p.name })} disabled={i === shown.length - 1} onclick={() => move(p.id, 1)}><Icon name="arrow-down" size={14} /></button>
              <button class="icon-btn" aria-label={t("Hide {name}", { name: p.name })} disabled={p.id === "title"} title={p.id === "title" ? t("The title always shows.") : undefined} onclick={() => toggleShown(p)}><Icon name="eye" size={14} /></button>
            </li>
          {/each}
        </ul>
        {#if hidden.length}
          <div class="view-menu-label">
            <span>{t("Hidden")}</span>
            <button class="link-btn" onclick={showAll}>{t("Show all")}</button>
          </div>
          <ul class="prop-list" aria-label={t("Hidden")}>
            {#each hidden as p (p.id)}
              <li class="prop-list-row hidden-prop">
                <Icon name={kindIcon(p.kind)} size={14} /><span class="prop-list-name">{p.name}</span>
                <button class="icon-btn" aria-label={t("Show {name}", { name: p.name })} onclick={() => toggleShown(p)}><Icon name="eye-off" size={14} /></button>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {:else if page === "group"}
      {@render back(t("Group"))}
      <div class="view-menu-section">
        <div class="prop-setting">
          <span class="prop-setting-label">{t("Group by")}</span>
          <Select
            label={t("Group by")}
            value={groupedBy?.id ?? ""}
            options={[...(view.layout === "board" ? [] : [{ value: "", label: t("None") }]), ...groupable.map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) }))]}
            search={groupable.length > 8 ? t("Search properties…") : undefined}
            onchange={setGroup}
          />
        </div>
        {#if groupedBy}
          {#if byDate}
            <div class="prop-setting">
              <span class="prop-setting-label">{t("Date by")}</span>
              <Select
                label={t("Date grouping")}
                value={view.group?.dateUnit ?? "month"}
                options={[
                  { value: "day", label: t("Day") },
                  { value: "week", label: t("Week") },
                  { value: "month", label: t("Month") },
                  { value: "year", label: t("Year") },
                ]}
                onchange={(dateUnit: DateUnit) => setGrouping({ dateUnit })}
              />
            </div>
          {/if}
          <div class="prop-setting prop-switch">
            <label class="prop-setting-label" for="view-hide-empty">{t("Hide empty groups")}</label>
            <Switch id="view-hide-empty" checked={view.group?.hideEmpty ?? false} onchange={(hideEmpty) => setGrouping({ hideEmpty })} />
          </div>
        {/if}
      </div>
      {#if groupedBy && groups.length}
        <div class="view-menu-section view-menu-scroll">
          <div class="view-menu-label"><span>{t("Groups")}</span></div>
          <ul class="prop-list" aria-label={t("Groups")}>
            {#each groups as g (g.key)}
              <li class="prop-list-row" class:hidden-prop={g.hidden}>
                <span class="prop-list-name"><span class="chip tag-{g.color}">{g.label || t("No value")}</span></span>
                <span class="board-count">{g.rows.length}</span>
                <button class="icon-btn" role="switch" aria-checked={!g.hidden} aria-label={t("Show {name}", { name: g.label || t("No value") })} onclick={() => toggleGroup(g.key)}
                  ><Icon name={g.hidden ? "eye-off" : "eye"} size={14} /></button
                >
              </li>
            {/each}
          </ul>
        </div>
      {/if}
    {/if}
  </div>
</Popover>
