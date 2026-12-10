<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  One view's settings, as Notion's view menu has them: its name and layout, which properties it
  shows, its filter (conditions joined by "and"), its sorts, how it groups, and a calendar's
  date property. Each change is saved as it's made; every device sees it.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { Filter, FilterCondition, FilterOp, FilterValue, Layout, PropertyDef, Schema, View } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import Select from "../ui/Select.svelte";
  import { LAYOUTS, kindIcon, todayIso } from "./util";
  import { t } from "../i18n/i18n";

  /** A layout's name, as it's shown (util's LAYOUTS keeps the English). */
  const LAYOUT_NAMES: Record<Layout, string> = {
    table: t("Table"),
    board: t("Board"),
    calendar: t("Calendar"),
    list: t("List"),
    gallery: t("Gallery"),
  };

  let {
    client,
    schema,
    view,
    anchor,
    section = "view",
    onclose,
    onerror,
    onsaved,
  }: {
    client: CoreClient;
    schema: Schema;
    view: View;
    anchor: HTMLElement;
    section?: "view" | "filter" | "sort" | "properties" | "group";
    onclose: () => void;
    onerror: (e: unknown) => void;
    onsaved: (schema: Schema) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let v = $state<View>(structuredClone($state.snapshot(view)) as View);
  // svelte-ignore state_referenced_locally
  let tab = $state(section);
  let confirmDelete = $state(false);

  async function save() {
    try {
      onsaved(await client.putView(schema.database, $state.snapshot(v) as View));
    } catch (e) {
      onerror(e);
    }
  }

  const prop = (id: string) => schema.properties.find((p) => p.id === id);

  // ---- Properties ----
  const shownIds = $derived(v.properties.map((p) => p.id));
  function toggleShown(p: PropertyDef) {
    if (shownIds.includes(p.id)) v.properties = v.properties.filter((x) => x.id !== p.id);
    else v.properties = [...v.properties, { id: p.id, width: null }];
    void save();
  }
  function move(i: number, by: number) {
    const j = i + by;
    if (j < 0 || j >= v.properties.length) return;
    const list = [...v.properties];
    [list[i], list[j]] = [list[j]!, list[i]!];
    v.properties = list;
    void save();
  }

  // ---- Filter: conditions joined by "and" ----
  const conditions = $derived.by((): FilterCondition[] | null => {
    const f = v.filter;
    if (!f) return [];
    if (f.type === "condition") return [f];
    if (f.type === "and" && f.filters.every((x) => x.type === "condition")) return f.filters.map((x) => x as FilterCondition & { type: "condition" });
    return null;
  });

  function setConditions(list: FilterCondition[]) {
    v.filter = list.length === 0 ? null : { type: "and", filters: list.map((c): Filter => ({ type: "condition", ...c })) };
    void save();
  }

  function opsFor(p: PropertyDef | undefined): { value: FilterOp; label: string }[] {
    const type = p?.kind.type;
    if (type === "number" || type === "uniqueId")
      return [
        { value: "equals", label: "=" },
        { value: "notEquals", label: "≠" },
        { value: "greater", label: ">" },
        { value: "less", label: "<" },
        { value: "greaterOrEqual", label: "≥" },
        { value: "lessOrEqual", label: "≤" },
        { value: "isEmpty", label: t("is empty") },
        { value: "isNotEmpty", label: t("is not empty") },
      ];
    if (type === "checkbox") return [{ value: "equals", label: t("is") }];
    if (type === "date" || type === "createdTime" || type === "editedTime")
      return [
        { value: "equals", label: t("is") },
        { value: "before", label: t("is before") },
        { value: "after", label: t("is after") },
        { value: "onOrBefore", label: t("is on or before") },
        { value: "onOrAfter", label: t("is on or after") },
        { value: "pastWeek", label: t("is within the past week") },
        { value: "nextWeek", label: t("is within the next week") },
        { value: "thisWeek", label: t("is this week") },
        { value: "isEmpty", label: t("is empty") },
        { value: "isNotEmpty", label: t("is not empty") },
      ];
    if (type === "select" || type === "status")
      return [
        { value: "equals", label: t("is") },
        { value: "notEquals", label: t("is not") },
        { value: "isEmpty", label: t("is empty") },
        { value: "isNotEmpty", label: t("is not empty") },
      ];
    if (type === "multiSelect" || type === "people" || type === "relation")
      return [
        { value: "contains", label: t("contains") },
        { value: "notContains", label: t("does not contain") },
        { value: "isEmpty", label: t("is empty") },
        { value: "isNotEmpty", label: t("is not empty") },
      ];
    return [
      { value: "contains", label: t("contains") },
      { value: "notContains", label: t("does not contain") },
      { value: "equals", label: t("is") },
      { value: "notEquals", label: t("is not") },
      { value: "startsWith", label: t("starts with") },
      { value: "endsWith", label: t("ends with") },
      { value: "isEmpty", label: t("is empty") },
      { value: "isNotEmpty", label: t("is not empty") },
    ];
  }

  const NO_VALUE: FilterOp[] = ["isEmpty", "isNotEmpty", "pastWeek", "pastMonth", "pastYear", "nextWeek", "nextMonth", "nextYear", "thisWeek"];

  function defaultValue(p: PropertyDef | undefined): FilterValue | null {
    const t = p?.kind.type;
    if (t === "checkbox") return { type: "checkbox", value: true };
    if (t === "number") return { type: "number", value: 0 };
    if (t === "date" || t === "createdTime" || t === "editedTime") return { type: "relative", value: "today" };
    if ((t === "select" || t === "status" || t === "multiSelect") && p!.options[0]) return { type: "id", value: p!.options[0].id };
    return { type: "text", value: "" };
  }

  function addCondition() {
    const p = schema.properties.find((x) => x.kind.type !== "title") ?? schema.properties[0]!;
    const op = opsFor(p)[0]!.value;
    setConditions([...(conditions ?? []), { property: p.id, op, value: defaultValue(p) }]);
  }

  function update(i: number, c: FilterCondition) {
    const list = [...(conditions ?? [])];
    list[i] = c;
    setConditions(list);
  }

  // ---- Sorts ----
  function addSort() {
    const p = schema.properties.find((x) => !v.sorts.some((s) => s.property === x.id));
    if (p) {
      v.sorts = [...v.sorts, { property: p.id, descending: false }];
      void save();
    }
  }

  // ---- Group ----
  const groupable = $derived(
    schema.properties.filter((p) => ["select", "status", "multiSelect", "checkbox", "people", "relation", "date", "text"].includes(p.kind.type)),
  );
  const dates = $derived(schema.properties.filter((p) => ["date", "createdTime", "editedTime"].includes(p.kind.type)));

  async function deleteView() {
    try {
      onsaved(await client.deleteView(schema.database, v.id));
      onclose();
    } catch (e) {
      onerror(e);
    }
  }

  const TABS: { id: typeof tab; label: string; icon: "sliders-horizontal" | "list-filter" | "arrow-up-down" | "eye" | "rows-3" }[] = [
    { id: "view", label: t("Layout"), icon: "sliders-horizontal" },
    { id: "properties", label: t("Properties"), icon: "eye" },
    { id: "filter", label: t("Filter"), icon: "list-filter" },
    { id: "sort", label: t("Sort"), icon: "arrow-up-down" },
    { id: "group", label: t("Group"), icon: "rows-3" },
  ];
</script>

<Popover {anchor} label={t("View settings")} {onclose} width={360}>
  <div class="view-tabs" role="tablist" aria-label={t("View settings")}>
    {#each TABS as item (item.id)}
      <button role="tab" class="view-tab" aria-selected={tab === item.id} onclick={() => (tab = item.id)}><Icon name={item.icon} size={14} />{item.label}</button>
    {/each}
  </div>

  {#if tab === "view"}
    <label class="prop-form-row">
      <span>{t("Name")}</span>
      <input class="input" aria-label={t("View name")} bind:value={v.name} onchange={save} />
    </label>
    <div class="layout-grid" role="radiogroup" aria-label={t("Layout")}>
      {#each LAYOUTS as l (l.layout)}
        <button
          role="radio"
          aria-checked={v.layout === l.layout}
          class="layout-choice"
          onclick={() => {
            v.layout = l.layout;
            if (l.layout === "calendar" && !v.dateProperty) v.dateProperty = dates[0]?.id ?? null;
            void save();
          }}><Icon name={l.icon} size={18} />{LAYOUT_NAMES[l.layout]}</button
        >
      {/each}
    </div>
    {#if v.layout === "calendar"}
      <label class="prop-form-row">
        <span>{t("Show by")}</span>
        <Select
          label={t("Calendar by")}
          value={v.dateProperty ?? ""}
          options={dates.map((d) => ({ value: d.id, label: d.name }))}
          onchange={(d) => ((v.dateProperty = d), void save())}
        />
      </label>
    {/if}
    {#if v.layout === "table"}
      <label class="date-toggle"><input type="checkbox" class="checkbox" bind:checked={v.wrap} onchange={save} /> {t("Wrap cells")}</label>
    {/if}
    <div class="form-actions">
      {#if confirmDelete}
        <button class="btn small danger solid" onclick={deleteView}>{t("Delete view")}</button>
      {:else}
        <button class="btn small ghost danger" disabled={schema.views.length <= 1} onclick={() => (confirmDelete = true)}>{t("Delete view")}</button>
      {/if}
    </div>
  {:else if tab === "properties"}
    <ul class="prop-list">
      {#each v.properties as vp, i (vp.id)}
        {@const p = prop(vp.id)}
        {#if p}
          <li class="prop-list-row">
            <Icon name={kindIcon(p.kind)} size={14} /><span class="prop-list-name">{p.name}</span>
            <button class="icon-btn" aria-label={t("Move {name} up", { name: p.name })} onclick={() => move(i, -1)}><Icon name="chevron-left" size={14} /></button>
            <button class="icon-btn" aria-label={t("Move {name} down", { name: p.name })} onclick={() => move(i, 1)}><Icon name="chevron-right" size={14} /></button>
            {#if p.id !== "title"}<button class="icon-btn" aria-label={t("Hide {name}", { name: p.name })} onclick={() => toggleShown(p)}><Icon name="eye" size={14} /></button>{/if}
          </li>
        {/if}
      {/each}
      {#each schema.properties.filter((p) => !shownIds.includes(p.id)) as p (p.id)}
        <li class="prop-list-row hidden-prop">
          <Icon name={kindIcon(p.kind)} size={14} /><span class="prop-list-name">{p.name}</span>
          <button class="icon-btn" aria-label={t("Show {name}", { name: p.name })} onclick={() => toggleShown(p)}><Icon name="eye-off" size={14} /></button>
        </li>
      {/each}
    </ul>
  {:else if tab === "filter"}
    {#if conditions === null}
      <p class="prop-form-note">{t("This view's filter has nested groups (from Notion). It still applies.")}</p>
      <button class="btn small ghost" onclick={() => setConditions([])}>{t("Clear the filter")}</button>
    {:else}
      {#each conditions as c, i (i)}
        {@const p = prop(c.property)}
        <div class="filter-row">
          <Select
            label={t("Property")}
            value={c.property}
            options={schema.properties.map((x) => ({ value: x.id, label: x.name }))}
            onchange={(id) => update(i, { property: id, op: opsFor(prop(id))[0]!.value, value: defaultValue(prop(id)) })}
          />
          <Select label={t("Condition")} value={c.op} options={opsFor(p)} onchange={(op) => update(i, { ...c, op })} />
          {#if !NO_VALUE.includes(c.op)}
            {#if p && (p.kind.type === "select" || p.kind.type === "status" || p.kind.type === "multiSelect")}
              <Select
                label={t("Option")}
                value={c.value?.type === "id" ? c.value.value : ""}
                options={p.options.map((o) => ({ value: o.id, label: o.name }))}
                onchange={(id) => update(i, { ...c, value: { type: "id", value: id } })}
              />
            {:else if p?.kind.type === "checkbox"}
              <Select
                label={t("Value")}
                value={c.value?.type === "checkbox" && c.value.value ? "yes" : "no"}
                options={[
                  { value: "yes", label: t("Checked") },
                  { value: "no", label: t("Unchecked") },
                ]}
                onchange={(x) => update(i, { ...c, value: { type: "checkbox", value: x === "yes" } })}
              />
            {:else if p && (p.kind.type === "date" || p.kind.type === "createdTime" || p.kind.type === "editedTime")}
              <Select
                label={t("Day")}
                value={c.value?.type === "relative" ? c.value.value : "exact"}
                options={[
                  { value: "today", label: t("Today") },
                  { value: "tomorrow", label: t("Tomorrow") },
                  { value: "yesterday", label: t("Yesterday") },
                  { value: "oneWeekAgo", label: t("One week ago") },
                  { value: "oneWeekFromNow", label: t("One week from now") },
                  { value: "exact", label: t("Exact date") },
                ]}
                onchange={(x) =>
                  update(i, { ...c, value: x === "exact" ? { type: "date", value: todayIso() } : { type: "relative", value: x as never } })}
              />
              {#if c.value?.type === "date"}
                <input class="input" type="date" aria-label={t("Date")} value={c.value.value} onchange={(e) => update(i, { ...c, value: { type: "date", value: (e.currentTarget as HTMLInputElement).value } })} />
              {/if}
            {:else}
              <input
                class="input"
                aria-label={t("Value")}
                inputmode={p?.kind.type === "number" ? "decimal" : undefined}
                value={c.value && "value" in c.value ? String(c.value.value) : ""}
                onchange={(e) => {
                  const raw = (e.currentTarget as HTMLInputElement).value;
                  update(i, { ...c, value: p?.kind.type === "number" ? { type: "number", value: Number(raw) || 0 } : { type: "text", value: raw } });
                }}
              />
            {/if}
          {/if}
          <button class="icon-btn" aria-label={t("Remove condition")} onclick={() => setConditions((conditions ?? []).filter((_, j) => j !== i))}><Icon name="x" size={14} /></button>
        </div>
      {/each}
      <button class="btn small ghost" onclick={addCondition}><Icon name="plus" size={14} /> {t("Add a filter")}</button>
    {/if}
  {:else if tab === "sort"}
    {#each v.sorts as s, i (i)}
      <div class="filter-row">
        <Select
          label={t("Sort by")}
          value={s.property}
          options={schema.properties.map((x) => ({ value: x.id, label: x.name }))}
          onchange={(id) => ((v.sorts[i]!.property = id), void save())}
        />
        <Select
          label={t("Direction")}
          value={s.descending ? "desc" : "asc"}
          options={[
            { value: "asc", label: t("Ascending") },
            { value: "desc", label: t("Descending") },
          ]}
          onchange={(d) => ((v.sorts[i]!.descending = d === "desc"), void save())}
        />
        <button class="icon-btn" aria-label={t("Remove sort")} onclick={() => ((v.sorts = v.sorts.filter((_, j) => j !== i)), void save())}><Icon name="x" size={14} /></button>
      </div>
    {/each}
    <button class="btn small ghost" onclick={addSort}><Icon name="plus" size={14} /> {t("Add a sort")}</button>
  {:else if tab === "group"}
    <label class="prop-form-row">
      <span>{t("Group by")}</span>
      <Select
        label={t("Group by")}
        value={v.group?.property ?? ""}
        options={[{ value: "", label: t("None") }, ...groupable.map((p) => ({ value: p.id, label: p.name }))]}
        onchange={(id) => {
          v.group = id ? { property: id, hidden: [], hideEmpty: false, dateUnit: null } : null;
          void save();
        }}
      />
    </label>
    {#if v.group}
      <label class="date-toggle"
        ><input type="checkbox" class="checkbox" checked={v.group.hideEmpty} onchange={(e) => ((v.group!.hideEmpty = (e.currentTarget as HTMLInputElement).checked), void save())} /> {t("Hide empty groups")}</label
      >
      {#if prop(v.group.property)?.kind.type === "date"}
        <label class="prop-form-row">
          <span>{t("By")}</span>
          <Select
            label={t("Date grouping")}
            value={v.group.dateUnit ?? "month"}
            options={[
              { value: "day", label: t("Day") },
              { value: "week", label: t("Week") },
              { value: "month", label: t("Month") },
              { value: "year", label: t("Year") },
            ]}
            onchange={(u) => ((v.group!.dateUnit = u), void save())}
          />
        </label>
      {/if}
    {/if}
  {/if}
</Popover>
