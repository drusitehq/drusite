<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { type Snippet, tick, untrack } from "svelte";

  import type { CoreClient } from "../core/client";
  import type { Cell, PageId, PageInfo, PageProperty, Person, Property, PropertyDef, PropertyValue, SelectOption, Value } from "../core/types";
  import { openWebLink } from "../editor/links";
  import { dateOf, dayTitle } from "../journal/dates";
  import { DATE, MOOD, moodOf } from "../journal/mood";
  import { locale, t } from "./i18n/i18n";
  import CellEditor from "./database/CellEditor.svelte";
  import CellActions from "./database/CellActions.svelte";
  import CellValue from "./database/CellValue.svelte";
  import OptionsEdit from "./database/OptionsEdit.svelte";
  import { asCell, asRow, hasOptions, isAutomatic, kindFor, kindOf, keepUnseen, ownText, ownValue, pageKindList, pageKinds, propertyKey } from "./database/own";
  import { type Directory, known as knownPeople, samePerson, whoCanOpen } from "./database/people";
  import PropertyHead from "./database/PropertyHead.svelte";
  import { type KindName, kindIcon, parseTyped, statusDefaults } from "./database/util";
  import MoodPicker from "./MoodPicker.svelte";
  import FitRow from "./ui/FitRow.svelte";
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

  async function set(n: string, value: PropertyValue | null) {
    try {
      // Plain: its type and options come from the page as it's shown here.
      await client.setProperty(ensure ? await ensure() : page.id, n, $state.snapshot(value) as PropertyValue | null);
    } catch (e) {
      onerror(e);
    }
  }

  // ---- What other pages have ----
  /** The properties pages have, with the options to choose from; read when something here needs them. */
  let known = $state.raw<PageProperty[]>([]);
  async function learn() {
    try {
      known = await client.pageProperties(page.id || null);
      return true;
    } catch (e) {
      onerror(e);
      return false;
    }
  }
  /** Saves the options `next`, made from those `seen`. */
  async function saveOptions(id: PageId, n: string, next: SelectOption[], seen: ReadonlySet<string>): Promise<SelectOption[]> {
    const now = (await client.pageProperties(id)).find((k) => propertyKey(k.name) === propertyKey(n))?.options ?? [];
    return client.setPropertyOptions(id, n, keepUnseen($state.snapshot(next) as SelectOption[], seen, now));
  }
  const knownAs = (n: string) => known.find((k) => propertyKey(k.name) === propertyKey(n));

  // ---- The form ----
  /** The form's open: from what, and on which property (none for a new one). */
  let form = $state.raw<{ from: HTMLElement; was: Property | null } | null>(null);
  const adding = $derived(form !== null && form.was === null);
  let name = $state("");
  let type = $state<KindName>("text");
  let raw = $state("");
  let options = $state<SelectOption[]>([]);
  let optionsWrong = $state(false);
  /** The options the form was given to change, by ID. */
  let seen = new Set<string>();
  /** The property's options have been read: until then there's nothing right to change or save. */
  let ready = $state(true);
  /** The options are listed to be changed: a new property's own, or asked for. */
  let editOptions = $state(true);
  /** A type was picked here: a name other pages have doesn't change it any more. */
  let picked = $state(false);
  let invalid = $state<string | null>(null);

  const kind = $derived(form?.was && kindOf(form.was.value).type === type ? kindOf(form.was.value) : kindFor(type));
  const typeOf = $derived(pageKinds().find((k) => k.type === type)!);
  const retyped = $derived(!!form?.was && kindOf(form.was.value).type !== type);
  /** What it holds is typed in the form; the rest is picked from the property itself. */
  const typedHere = $derived(["text", "number", "checkbox", "url", "email", "phone"].includes(type) || (type === "date" && (retyped || !form?.was || form.was.value.type === "date" || !ownText(form.was.value))));
  /** Another of the page's properties has the name typed: saving this one would write over it. */
  const taken = $derived(name.trim() !== form?.was?.name && page.properties.some((p) => p.name === name.trim()));

  /** Why the form can't be saved yet. */
  const blocked = $derived(taken || (hasOptions(kind) && (optionsWrong || !ready)));

  /** Other pages' properties whose name goes on as typed: one click takes its type and options. */
  const SUGGESTED = 4;
  const likely = $derived.by(() => {
    if (!adding) return [];
    const q = propertyKey(name);
    return known.filter((k) => propertyKey(k.name) !== q && propertyKey(k.name).includes(q) && !page.properties.some((p) => propertyKey(p.name) === propertyKey(k.name)));
  });

  /** Lists these in the form. */
  function give(o: SelectOption[]) {
    options = o.map((x) => ({ ...x }));
    seen = new Set(o.map((x) => x.id));
  }
  /** The name is one other pages have: it starts as theirs. */
  function takeAfter(k: PageProperty) {
    type = pageKinds().some((x) => x.type === k.kind.type) ? (k.kind.type as KindName) : "text";
    raw = type === "checkbox" ? "true" : "";
    give(k.options);
    editOptions = k.options.length === 0;
    seedStatus();
  }
  function suggest(k: PageProperty) {
    name = k.name;
    picked = false;
    takeAfter(k);
  }
  /** The name whose type and options were taken, so it's done once. */
  let took = "";
  function renamed() {
    const key = propertyKey(name);
    const k = knownAs(name);
    if (!adding || picked || key === took) return;
    if (k) takeAfter(k);
    // Gone on typing past a known name: it's a new property again.
    else if (took) {
      type = "text";
      raw = "";
      give([]);
      editOptions = true;
    }
    took = k ? key : "";
  }
  $effect(() => {
    void name;
    void known;
    untrack(renamed);
  });

  function seedStatus() {
    if (type === "status" && options.length === 0) options = statusDefaults();
  }

  /** Opens the form on `was`, or for a new property. */
  function openForm(from: HTMLElement, was: Property | null) {
    if (form?.from === from) return void (form = null);
    form = { from, was };
    name = was?.name ?? "";
    type = (was ? kindOf(was.value).type : "text") as KindName;
    raw = !was ? "" : was.value.type === "date" ? was.value.value : was.value.type === "checkbox" ? String(was.value.value) : ownText(was.value);
    give([]);
    ready = !was || !hasOptions(kindOf(was.value));
    editOptions = true;
    picked = !!was;
    took = "";
    invalid = null;
    void learn().then((read) => {
      if (!read || ready || form?.was !== was || !was) return;
      give(knownAs(was.name)?.options ?? []);
      ready = true;
    });
  }

  function setType(next: KindName) {
    picked = true;
    invalid = null;
    // Words, a number and a link are typed alike: what's there stays to be read as the new type.
    const alike = ["text", "number", "url", "email", "phone"];
    if (!alike.includes(type) || !alike.includes(next)) raw = next === "checkbox" ? "true" : "";
    type = next;
    const k = knownAs(name);
    if (hasOptions(kindFor(next)) && options.length === 0 && k?.options.length) {
      give(k.options);
      editOptions = false;
    }
    seedStatus();
  }

  /** What was typed, as a value of the type; what's wrong with it is said under the field. */
  function parse(): Value | null | undefined {
    if (type === "checkbox") return { type, value: raw === "true" };
    if (type === "date") return /^\d{4}-\d{2}-\d{2}$/.test(raw) ? { type, value: { start: raw, end: null } } : null;
    const typed = parseTyped(kind, raw);
    if (typed.error === undefined) return typed.value;
    invalid = typed.error;
    return undefined;
  }

  /** The property just added, to be filled in once it's on the page. */
  let fill = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    const to = name.trim();
    const was = form?.was ?? null;
    if (to === "" || blocked) return;
    // As the form has it, before it closes: what it says follows from it being open.
    const typed = typedHere;
    const value = typed ? parse() : null;
    if (value === undefined) return;
    const [keep, retype, chosen] = [kind, !was || retyped, $state.snapshot(options) as SelectOption[]];
    const had = seen;
    form = null;
    try {
      const id = ensure ? await ensure() : page.id;
      if (was && was.name !== to) await client.renameProperty(id, was.name, to);
      if (retype || typed) await client.setProperty(id, to, $state.snapshot(ownValue(keep, value)) as PropertyValue);
      if (hasOptions(keep)) await saveOptions(id, to, chosen, had);
      if (retype && !typed && !isAutomatic(keep)) fill = to;
    } catch (err) {
      onerror(err);
    }
  }

  // ---- A value, in place ----
  let editing = $state.raw<{ prop: Property; anchor: HTMLElement } | null>(null);
  let list = $state<HTMLElement | null>(null);
  $effect(() => {
    const p = fill === null ? undefined : listed.find((x) => x.name === fill);
    if (!p) return;
    fill = null;
    void tick().then(() => {
      const anchor = [...(list?.querySelectorAll<HTMLElement>("[data-prop]") ?? [])].find((el) => el.dataset.prop === p.name);
      if (anchor) edit(p, anchor);
    });
  });
  function edit(prop: Property, anchor: HTMLElement) {
    editing = { prop, anchor };
    if (hasOptions(kindOf(prop.value))) void learn();
  }
  const cell = $derived.by(() => {
    if (!editing) return null;
    const { def, cell } = asCell(editing.prop, knownAs(editing.prop.name)?.options ?? null);
    return { def, ...asRow(page, def, cell) };
  });
  function keeper(p: Property) {
    const kind = kindOf(p.value);
    return {
      set: async (value: Value | null) => {
        // Drusite's own to fill in; and the options go with the ones chosen.
        if (!isAutomatic(kind)) await set(p.name, ownValue(kind, value, knownAs(p.name)?.options));
      },
      setOptions: async (next: SelectOption[]) => {
        const offered = new Set((knownAs(p.name)?.options ?? []).map((o) => o.id));
        const now = await saveOptions(ensure ? await ensure() : page.id, p.name, next, offered);
        await learn();
        return now;
      },
    };
  }

  /** Whether a value opens on a click: to be changed, or (one Drusite fills in) to be read. */
  const opens = (p: Property) => p.value.type !== "checkbox" && (isAutomatic(kindOf(p.value)) ? !!ownText(p.value) : !readOnly);
  /** People on a page: the first few and "+N", as on a row's page. */
  const PEOPLE_SHOWN = 3;
  /** The things it holds, each as a cell of its own, where there can be any number of them. */
  function parts(p: Property): { def: PropertyDef; cells: Cell[] } | null {
    if (p.value.type !== "typed") return null;
    const v = p.value.value.value;
    if (v?.type !== "multiSelect" && v?.type !== "files") return null;
    const { def, cell } = asCell(p);
    return { def, cells: v.value.map((x) => ({ ...cell, value: { type: v.type, value: [x] } as Value })) };
  }

  // ---- People's names ----
  /** The workspace's people, for people by their names as members (as in a database). */
  let directory = $state.raw<Directory | null>(null);
  const named = $derived(listed.some((p) => ["people", "createdBy", "editedBy"].includes(kindOf(p.value).type)));
  $effect(() => {
    if (!named || !page.id) return;
    const id = page.id;
    untrack(() => {
      directory = knownPeople(id);
      void whoCanOpen(client, id).then(
        (d) => (directory = d),
        () => {},
      );
    });
  });
  const who = (p: Person): Person => {
    if (p.agent) return p;
    const c = directory?.people.find((x) => samePerson(x.person.id, p.id) || (!!p.email && samePerson(x.person.id, p.email)));
    return c?.person.name ? { ...p, name: c.person.name } : p;
  };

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
  <dl class="properties" bind:this={list}>
    {#if journal}
      <div class="property journal-mood">
        <dt><Icon name="smile" size={15} /><span class="property-name">{t("Mood")}</span></dt>
        <dd>{@render mood()}</dd>
      </div>
    {/if}
    {#each listed as p (p.name)}
      {@const text = ownText(p.value)}
      {@const shown = asCell(p)}
      {@const many = parts(p)}
      <div class="property" class:editing={editing?.prop.name === p.name}>
        <dt>
          <button class="property-label" disabled={readOnly} title={readOnly ? undefined : t("Edit property")} aria-expanded={form?.was?.name === p.name} onclick={(e) => openForm(e.currentTarget, p)}
            ><Icon name={kindIcon(kindOf(p.value))} size={15} /><span class="property-name">{p.name}</span></button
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
            <!-- A link in it opens; the rest of it is a button, as a row's value is. -->
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <div
              class="property-value cell-btn"
              class:chips-value={many || shown.def.kind.type === "select" || shown.def.kind.type === "status"}
              data-prop={p.name}
              data-no-hint
              role={opens(p) ? "button" : undefined}
              tabindex={opens(p) ? 0 : undefined}
              aria-label={opens(p) ? t("{name}: {value}", { name: p.name, value: text || t("Empty") }) : undefined}
              onclick={(e) => opens(p) && edit(p, e.currentTarget)}
              onkeydown={(e) => {
                if ((e.key !== "Enter" && e.key !== " ") || e.target !== e.currentTarget || !opens(p)) return;
                e.preventDefault();
                edit(p, e.currentTarget);
              }}
            >
              {#if !text}<span class="prop-empty">{t("Empty")}</span>
              {:else if p.value.type !== "typed"}<span class="property-text">{text}</span>
              {:else if many}
                <!-- "+N" is the value's own click: its editor lists them all. -->
                <FitRow items={many.cells} key={(c) => c.text + JSON.stringify(c.value)} label={p.name} phoneLines={2} onmore={() => {}}>
                  {#snippet item(c: Cell)}<CellValue prop={many.def} cell={c} onweb={(href) => void openWebLink(client, href).catch(onerror)} />{/snippet}
                </FitRow>
              {:else}
                <CellValue prop={shown.def} cell={shown.cell} {who} wrap max={PEOPLE_SHOWN} onweb={(href) => void openWebLink(client, href).catch(onerror)} />
              {/if}
            </div>
            <CellActions
              prop={shown.def}
              cell={shown.cell}
              onedit={readOnly
                ? undefined
                : (from) => {
                    const at = from.closest(".property")?.querySelector<HTMLElement>(".property-value");
                    if (at) edit(p, at);
                  }}
            />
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
    <Popover anchor={form.from} label={form.was ? t("Edit property") : t("New property")} onclose={() => (form = null)} width={type === "status" ? 360 : 320}>
      <form class="prop-form" aria-label={form.was ? t("Edit property") : t("Add a property")} onsubmit={submit}>
        <div class="prop-form-body">
          <PropertyHead bind:name types={pageKindList()} {type} icon={typeOf.icon} typeLabel={typeOf.label} ontype={setType} />
          {#if taken}<p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Another property has this name.")}</p>{/if}
          {#if likely.length}
            <!-- The same property as other pages', rather than a second one much like it. -->
            <div class="prop-section">
              <div class="prop-section-label">{t("On other pages")}</div>
              {#each likely.slice(0, SUGGESTED) as k (k.name)}
                <button type="button" class="menu-item prop-likely" onclick={() => suggest(k)}><Icon name={kindIcon(k.kind)} /><span>{k.name}</span></button>
              {/each}
              {#if likely.length > SUGGESTED}<p class="prop-form-note">{t("{n} more: type part of a name to find them.", { n: likely.length - SUGGESTED })}</p>{/if}
            </div>
          {/if}
          {#if retyped && !typedHere && form.was && ownText(form.was.value) && !isAutomatic(kindOf(form.was.value))}
            <p class="prop-form-note prop-form-aside">{t("What it holds now goes when this is saved.")}</p>
          {/if}
          {#if hasOptions(kind)}
            {#if !ready}<p class="prop-form-note prop-form-aside">{t("Loading…")}</p>
            {:else if editOptions}
              <OptionsEdit bind:options bind:problem={optionsWrong} status={type === "status"} note={(knownAs(name)?.pages ?? 0) > (form.was ? 1 : 0) ? t("Every page with “{name}” has these options.", { name: name.trim() }) : null} />
            {:else}
              <div class="prop-section">
                <div class="prop-section-label">{t("Options")}</div>
                <FitRow class="prop-options" items={options} key={(o) => o.id} label={t("Options")} lines={2} onmore={() => (editOptions = true)}>
                  {#snippet item(o: SelectOption)}<span class="chip tag-{o.color}" class:status-chip={type === "status"}>{#if type === "status"}<span class="status-dot"></span>{/if}{o.name}</span>{/snippet}
                </FitRow>
                <button type="button" class="menu-item prop-add-row" onclick={() => (editOptions = true)}><Icon name="pencil" />{t("Edit options")}</button>
              </div>
            {/if}
          {:else if isAutomatic(kind)}
            <p class="prop-form-note prop-form-aside">{t("Drusite fills this in.")}</p>
          {:else if typedHere}
            <div class="prop-section">
              <div class="prop-section-label">{t("Value")}</div>
              {#if type === "checkbox"}
                <label class="prop-check">
                  <input class="checkbox" type="checkbox" aria-label={t("Property value")} checked={raw === "true"} onchange={(e) => (raw = e.currentTarget.checked ? "true" : "false")} />
                  {t("Checked")}
                </label>
              {:else}
                <!-- Not `bind:value`: on a number field that gives a number, where `parse` reads text. -->
                <input
                  class="input"
                  type={type === "date" ? "date" : type === "number" ? "number" : "text"}
                  step={type === "number" ? "any" : undefined}
                  inputmode={type === "url" ? "url" : type === "email" ? "email" : type === "phone" ? "tel" : undefined}
                  autocapitalize={type === "url" || type === "email" ? "off" : undefined}
                  placeholder={type === "number" ? "0" : type === "url" ? "https://" : type === "email" ? t("name@example.com") : t("Empty")}
                  aria-label={t("Property value")}
                  aria-invalid={invalid ? true : undefined}
                  value={raw}
                  oninput={(e) => ((raw = e.currentTarget.value), (invalid = null))}
                />
                {#if invalid}<p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{invalid}</p>{/if}
              {/if}
            </div>
          {/if}
        </div>
        <div class="form-actions prop-form-foot">
          <button class="btn ghost small" type="button" onclick={() => (form = null)}>{t("Cancel")}</button>
          <button class="btn primary small" type="submit" disabled={blocked}>{form.was ? t("Save") : t("Add")}</button>
        </div>
      </form>
    </Popover>
  {/if}
{/if}

{#if editing && cell}
  {#key editing}
    <CellEditor {client} schema={cell.schema} prop={cell.def} row={cell.row} anchor={editing.anchor} own={keeper(editing.prop)} onclose={() => (editing = null)} {onerror} />
  {/key}
{/if}
