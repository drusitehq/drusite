<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import type { CoreClient } from "../core/client";
  import type { PageId, PageInfo, PropertyValue } from "../core/types";
  import { dateOf, dayTitle } from "../journal/dates";
  import { DATE, MOOD, moodOf } from "../journal/mood";
  import { locale, t } from "./i18n/i18n";
  import type { IconName } from "./icons/icons";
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
  } = $props();

  const journal = $derived(page.kind === "journal");
  // A journal entry shows its date and mood in their own row; the rest are listed.
  const listed = $derived(page.properties.filter((p) => !(journal && (p.name === DATE || p.name === MOOD))));

  let adding = $state(false);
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

  async function add(e: SubmitEvent) {
    e.preventDefault();
    const value = parse();
    if (name.trim() === "" || value === null) return;
    await set(name.trim(), value);
    adding = false;
    name = "";
    raw = "";
  }

  // A page's own properties are of four types, named and drawn as a database's are.
  const TYPES = (["text", "number", "checkbox", "date"] as const).map((t) => {
    const k = KINDS.find((k) => k.type === t)!;
    return { value: t, label: k.label, icon: k.icon };
  });
  const ICON = Object.fromEntries(TYPES.map((t) => [t.value, t.icon])) as Record<PropertyValue["type"], IconName>;
  const LABEL = Object.fromEntries(TYPES.map((t) => [t.value, t.label])) as Record<PropertyValue["type"], string>;

  let addButton = $state<HTMLButtonElement | null>(null);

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

{#if !headOnly && (journal || listed.length > 0 || adding)}
  <dl class="properties">
    {#if journal}
      <div class="property journal-mood">
        <dt><Icon name="smile" size={15} /><span class="property-name">{t("Mood")}</span></dt>
        <dd>{@render mood()}</dd>
      </div>
    {/if}
    {#each listed as p (p.name)}
      <div class="property">
        <dt><Icon name={ICON[p.value.type]} size={15} /><span class="property-name">{p.name}</span></dt>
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
            <span class="property-value">{show(p.value)}</span>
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

{#if headOnly || readOnly}
  <!-- A row adds properties as columns, in its own list; a locked page adds none. -->
{:else}
  <button bind:this={addButton} class="property-add" aria-expanded={adding} onclick={() => (adding = !adding)}><Icon name="plus" size={15} />{t("Add a property")}</button>
  {#if adding && addButton}
    <!-- The same form as a database's (PropertyForm), with the value in place of the type's settings. -->
    <Popover anchor={addButton} label={t("New property")} onclose={() => (adding = false)} width={320}>
      <form class="prop-form" aria-label={t("Add a property")} onsubmit={add}>
        <div class="prop-form-body">
          <PropertyHead bind:name types={[{ options: TYPES }]} {type} icon={ICON[type]} typeLabel={LABEL[type]} ontype={setType} />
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
          <button class="btn ghost small" type="button" onclick={() => (adding = false)}>{t("Cancel")}</button>
          <button class="btn primary small" type="submit">{t("Add")}</button>
        </div>
      </form>
    </Popover>
  {/if}
{/if}
