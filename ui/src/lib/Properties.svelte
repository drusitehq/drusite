<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import type { Snippet } from "svelte";

  import type { CoreClient } from "../core/client";
  import type { Cell, PageId, PageInfo, Property, PropertyDef, PropertyValue, RowView, Schema, Value } from "../core/types";
  import { dateOf, dayTitle } from "../journal/dates";
  import { DATE, MOOD, moodOf } from "../journal/mood";
  import { locale, t } from "./i18n/i18n";
  import type { IconName } from "./icons/icons";
  import CellEditor from "./database/CellEditor.svelte";
  import PropertyHead from "./database/PropertyHead.svelte";
  import { KINDS } from "./database/util";
  import MoodPicker from "./MoodPicker.svelte";
  import Icon from "./ui/Icon.svelte";
  import Popover from "./ui/Popover.svelte";

  let {
    client,
    page,
    onerror,
    headOnly = false,
    ensure,
    readOnly = false,
    lead,
  }: {
    client: CoreClient;
    page: PageInfo;
    onerror: (e: unknown) => void;
    /** Only a journal entry's date and mood: a row's other properties are its columns. */
    headOnly?: boolean;
    /** The page's ID, making it first: a journal day not written in yet has none. */
    ensure?: () => Promise<PageId>;
    /** A locked page: its properties show, and nothing changes them. */
    readOnly?: boolean;
    /** The row above the list, given the button that adds a property to put in it. */
    lead?: Snippet<[Snippet | undefined]>;
  } = $props();

  const journal = $derived(page.kind === "journal");
  // A journal entry shows its date and mood in their own row; the rest are listed.
  const listed = $derived(page.properties.filter((p) => !(journal && (p.name === DATE || p.name === MOOD))));

  /** The form's open: from what, and on which property (none for a new one). */
  let form = $state<{ from: HTMLElement; was: Property | null } | null>(null);
  const adding = $derived(form !== null && form.was === null);
  let name = $state("");
  let type = $state<PropertyValue["type"]>("text");
  let raw = $state("");

  async function set(n: string, value: PropertyValue | null) {
    try {
      await client.setProperty(ensure ? await ensure() : page.id, n, value);
    } catch (e) {
      onerror(e);
    }
  }

  function show(v: PropertyValue): string {
    switch (v.type) {
      case "text":
        return v.value;
      case "number":
        return v.value === null ? "" : String(v.value);
      case "checkbox":
        return v.value ? t("Yes") : t("No");
      case "date":
        return dateOf(v.value).toLocaleDateString(locale(), { dateStyle: "medium" });
    }
  }

  function parse(): PropertyValue | null {
    switch (type) {
      case "text":
        return { type, value: raw };
      case "number": {
        const n = Number(raw);
        return raw.trim() === "" || !Number.isFinite(n) ? null : { type, value: n };
      }
      case "checkbox":
        return { type, value: raw === "true" };
      case "date":
        return /^\d{4}-\d{2}-\d{2}$/.test(raw) ? { type, value: raw } : null;
    }
  }

  /** Another of the page's properties has the name typed: saving this one would write over it. */
  const taken = $derived(name.trim() !== form?.was?.name && page.properties.some((p) => p.name === name.trim()));

  /** Opens the form on `was`, or for a new property. */
  function openForm(from: HTMLElement, was: Property | null) {
    if (form?.from === from) return void (form = null);
    form = { from, was };
    name = was?.name ?? "";
    type = was?.value.type ?? "text";
    raw = was && was.value.value !== null ? String(was.value.value) : "";
  }

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    const value = parse();
    const to = name.trim();
    if (to === "" || value === null || taken) return;
    const was = form?.was;
    form = null;
    await set(to, value);
    // Its new name is there before the old one goes: nothing is lost if this stops halfway.
    if (was && was.name !== to) await set(was.name, null);
  }

  // ---- A value, in place ----
  let editing = $state<{ prop: Property; anchor: HTMLElement } | null>(null);
  /** The property as the cells' editor (CellEditor) knows one: a column, and its cell. */
  const asCell = $derived.by(() => {
    if (!editing) return null;
    const { name, value } = editing.prop;
    const def: PropertyDef = { id: name, name, kind: value.type === "number" ? { type: "number", format: "number" } : { type: value.type }, options: [], position: 0, description: null };
    const held = (value.type === "date" ? { type: "date", value: { start: value.value, end: null } } : value) as Value;
    const cell: Cell = { property: name, value: held, computed: null, pages: [], text: show(value), error: null };
    const row: RowView = { id: page.id, title: page.title, cells: [cell] };
    const schema: Schema = { database: page.id, title: "", properties: [def], views: [], inline: false };
    return { def, row, schema };
  });
  function keep(n: string): (value: Value) => Promise<void> {
    return (value) => set(n, value.type === "date" ? { type: "date", value: value.value.start.slice(0, 10) } : (value as PropertyValue));
  }

  // A page's own properties are of four types, named and drawn as a database's are.
  const TYPES = (["text", "number", "checkbox", "date"] as const).map((t) => {
    const k = KINDS.find((k) => k.type === t)!;
    return { value: t, label: k.label, icon: k.icon };
  });
  const ICON = Object.fromEntries(TYPES.map((t) => [t.value, t.icon])) as Record<PropertyValue["type"], IconName>;
  const LABEL = Object.fromEntries(TYPES.map((t) => [t.value, t.label])) as Record<PropertyValue["type"], string>;

  function setType(t: PropertyValue["type"]) {
    type = t;
    raw = t === "checkbox" ? "true" : "";
  }

  const entryDate = $derived.by(() => {
    const v = page.properties.find((p) => p.name === DATE)?.value;
    return v?.type === "date" ? v.value : null;
  });
</script>

{#snippet mood()}
  <MoodPicker disabled={readOnly} score={moodOf(page)?.score ?? null} onpick={(s) => set(MOOD, s === null ? null : { type: "number", value: s })} />
{/snippet}

{#if journal && entryDate && page.title !== dayTitle(entryDate)}
  <p class="journal-date">{dateOf(entryDate).toLocaleDateString(locale(), { dateStyle: "full" })}</p>
{/if}

<!-- An entry's mood is a property row like those under it: its icon and name in the names'
     column, the faces in the values'. In the journal's database (`headOnly`) the rows under it
     are RowProperties', so it's drawn as theirs; otherwise as this list's. -->
{#if journal && headOnly}
  <div class="journal-head">
    <div class="prop-row journal-mood">
      <span class="prop-name"><Icon name="smile" size={16} /><span>{t("Mood")}</span></span>
      <div class="journal-mood-value">{@render mood()}</div>
    </div>
  </div>
{/if}

{#snippet addProperty()}
  <button class="property-add" aria-label={t("Add a property")} aria-expanded={adding} onclick={(e) => openForm(e.currentTarget, null)}><Icon name="plus" size={15} />{t("Property")}</button>
{/snippet}
{@render lead?.(headOnly || readOnly ? undefined : addProperty)}

{#if !headOnly && (journal || listed.length > 0)}
  <dl class="properties">
    {#if journal}
      <div class="property journal-mood">
        <dt><Icon name="smile" size={15} /><span class="property-name">{t("Mood")}</span></dt>
        <dd>{@render mood()}</dd>
      </div>
    {/if}
    {#each listed as p (p.name)}
      <div class="property">
        <dt>
          <button class="property-label" disabled={readOnly} title={readOnly ? undefined : t("Edit property")} aria-expanded={form?.was?.name === p.name} onclick={(e) => openForm(e.currentTarget, p)}
            ><Icon name={ICON[p.value.type]} size={15} /><span class="property-name">{p.name}</span></button
          >
        </dt>
        <dd>
          {#if p.value.type === "checkbox"}
            <input
              class="checkbox"
              type="checkbox"
              checked={p.value.value}
              aria-label={p.name}
              disabled={readOnly}
              onchange={(e) => set(p.name, { type: "checkbox", value: e.currentTarget.checked })}
            />
          {:else}
            {@const text = show(p.value)}
            <button
              class="property-value"
              disabled={readOnly}
              aria-label={t("{name}: {value}", { name: p.name, value: text || t("Empty") })}
              onclick={(e) => (editing = { prop: p, anchor: e.currentTarget })}
              >{#if text}{text}{:else}<span class="prop-empty">{t("Empty")}</span>{/if}</button
            >
          {/if}
          {#if !readOnly}
            <button class="icon-btn property-remove" aria-label={t("Remove {name}", { name: p.name })} title={t("Remove")} onclick={() => set(p.name, null)}>
              <Icon name="x" size={14} />
            </button>
          {/if}
        </dd>
      </div>
    {/each}
  </dl>
{/if}

{#if !headOnly && !readOnly}
  {#if form}
    <!-- The same form as a database's (PropertyForm), with the value in place of the type's settings. -->
    <Popover anchor={form.from} label={form.was ? t("Edit property") : t("New property")} onclose={() => (form = null)} width={320}>
      <form class="prop-form" aria-label={form.was ? t("Edit property") : t("Add a property")} onsubmit={submit}>
        <div class="prop-form-body">
          <PropertyHead bind:name types={[{ options: TYPES }]} {type} icon={ICON[type]} typeLabel={LABEL[type]} ontype={setType} />
          {#if taken}<p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Another property has this name.")}</p>{/if}
          <div class="prop-section">
            <div class="prop-section-label">{t("Value")}</div>
            {#if type === "checkbox"}
              <label class="prop-check">
                <input class="checkbox" type="checkbox" aria-label={t("Property value")} checked={raw === "true"} onchange={(e) => (raw = e.currentTarget.checked ? "true" : "false")} />
                {t("Checked")}
              </label>
            {:else}
              <input
                class="input"
                type={type === "date" ? "date" : type === "number" ? "number" : "text"}
                placeholder={type === "number" ? "0" : t("Empty")}
                aria-label={t("Property value")}
                value={raw}
                oninput={(e) => (raw = e.currentTarget.value)}
              />
              <!-- Not `bind:value`: on a number field that gives a number, where `parse` reads text. -->
            {/if}
          </div>
        </div>
        <div class="form-actions prop-form-foot">
          <button class="btn ghost small" type="button" onclick={() => (form = null)}>{t("Cancel")}</button>
          <button class="btn primary small" type="submit" disabled={taken}>{form.was ? t("Save") : t("Add")}</button>
        </div>
      </form>
    </Popover>
  {/if}
{/if}

{#if editing && asCell}
  {#key editing}
    <CellEditor {client} schema={asCell.schema} prop={asCell.def} row={asCell.row} anchor={editing.anchor} save={keep(editing.prop.name)} onclose={() => (editing = null)} {onerror} />
  {/key}
{/if}
