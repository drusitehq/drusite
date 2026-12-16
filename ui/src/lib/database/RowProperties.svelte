<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A database row's properties, under its title, as Notion shows them on a row's page. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId, PageInfo, Person, PropertyDef, RowView, Schema } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import { openWebLink } from "../../editor/links";
  import CellActions from "./CellActions.svelte";
  import CellEditor from "./CellEditor.svelte";
  import CellValue from "./CellValue.svelte";
  import PropertyForm from "./PropertyForm.svelte";
  import { type Directory, known, samePerson, whoCanOpen } from "./people";
  import { cellOf, editable, hasValue, kindIcon } from "./util";
  import { t } from "../i18n/i18n";

  let {
    client,
    page,
    pages,
    onopen,
    onerror,
    hide = [],
    readOnly = false,
  }: {
    client: CoreClient;
    page: PageId;
    pages: PageInfo[];
    onopen: (page: PageId) => void;
    onerror: (e: unknown) => void;
    /** Properties shown some other way (a journal entry's date and mood). */
    hide?: string[];
    /** A locked row: its values show (links still open), and nothing changes them. */
    readOnly?: boolean;
  } = $props();
  /** Whether a property's value can be changed here. */
  const changeable = (p: PropertyDef) => !readOnly && editable(p);
  /** Whether a value opens on a click, as the table's cells do: to be edited, or (a worked-out
   *  one: a formula, a rollup, an ID, a time) to be read in full, a formula's error too. */
  const opens = (p: PropertyDef, r: RowView) => p.kind.type !== "checkbox" && (changeable(p) || (!editable(p) && (!!cellOf(r, p.id)?.text || !!cellOf(r, p.id)?.error)));
  /** The row's database is locked: its properties (the columns) stay as they are. */
  const schemaLocked = $derived(readOnly || !!pages.find((p) => p.id === schema?.database)?.locked);

  let schema = $state<Schema | null>(null);
  let row = $state<RowView | null>(null);
  let editing = $state<{ prop: PropertyDef; anchor: HTMLElement } | null>(null);
  let propForm = $state<{ prop: PropertyDef | null; anchor: HTMLElement } | null>(null);

  /** The workspace's people, for people by their names as members (as in the table). */
  let directory = $state<Directory | null>(null);
  const who = (p: Person): Person => {
    if (p.agent) return p;
    const c = directory?.people.find((x) => samePerson(x.person.id, p.id) || (!!p.email && samePerson(x.person.id, p.email)));
    return c?.person.name ? { ...p, name: c.person.name } : p;
  };

  async function load() {
    try {
      const r = await client.rowCells(page);
      schema = r.schema;
      row = r.row;
      if (!directory && r.schema && r.schema.properties.some((p) => p.kind.type === "people" || p.kind.type === "createdBy" || p.kind.type === "editedBy")) {
        const db = r.schema.database;
        directory = known(db);
        void whoCanOpen(client, db).then(
          (d) => (directory = d),
          () => {},
        );
      }
    } catch (e) {
      onerror(e);
    }
  }

  onMount(() => {
    void load();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = client.subscribe((e) => {
      if (e.type === "pagesChanged") {
        clearTimeout(timer);
        timer = setTimeout(load, 60);
      }
    });
    return () => {
      stop();
      clearTimeout(timer);
    };
  });

  const title = $derived(pages.find((x) => x.id === page)?.title ?? "");
  /** A row of the meetings database: its columns have the core's fixed IDs. */
  const meeting = $derived(!!schema?.properties.some((p) => p.id === "attendees") && !!schema?.properties.some((p) => p.id === "status"));
  /** A meeting's event and video call show as what they are, not their addresses. */
  function linkOf(p: PropertyDef): { label: string; icon: "calendar" | "external-link" } | null {
    const v = row && cellOf(row, p.id)?.value;
    if (!v || v.type !== "url" || !meeting) return null;
    let host = "";
    try {
      host = new URL(v.value).host.replace(/^www\./, "");
    } catch {
      return null;
    }
    if (p.id === "event") return { label: title || host, icon: "calendar" };
    if (p.id === "call") return { label: t("Join · {host}", { host }), icon: "external-link" };
    return null;
  }

  /** People on a row's page (a meeting's attendees): the first few and "+N", which opens them all. */
  const PEOPLE_SHOWN = 3;

  const shownProps = $derived(schema?.properties.filter((p) => p.id !== "title" && !hide.includes(p.id)) ?? []);
  const databases = $derived(pages.filter((p) => p.kind === "database"));
</script>

{#if schema && row}
  {@const r = row}
  <div class="props row-props" role="list" aria-label={t("Properties")}>
    {#each shownProps as p (p.id)}
      <div class="prop-row" role="listitem">
        <button class="prop-name" disabled={schemaLocked} onclick={(e) => (propForm = { prop: p, anchor: e.currentTarget })}><Icon name={kindIcon(p.kind)} size={16} /><span>{p.name}</span></button>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          class="prop-value cell-btn"
          data-no-hint
          role={opens(p, r) ? "button" : undefined}
          tabindex={opens(p, r) ? 0 : undefined}
          aria-label={opens(p, r) ? t("{name}: {value}", { name: p.name, value: cellOf(r, p.id)?.error ?? (cellOf(r, p.id)?.text || t("Empty")) }) : undefined}
          onclick={(e) => {
            if (opens(p, r)) editing = { prop: p, anchor: e.currentTarget };
          }}
          onkeydown={(e) => {
            // As a button: Enter or Space, on the value itself (not on a link or a chip in it).
            if ((e.key !== "Enter" && e.key !== " ") || e.target !== e.currentTarget || !opens(p, r)) return;
            e.preventDefault();
            editing = { prop: p, anchor: e.currentTarget };
          }}
        >
          {#if hasValue(p, cellOf(r, p.id)) || p.kind.type === "checkbox"}
            <CellValue
              prop={p}
              cell={cellOf(r, p.id)}
              {onopen}
              {who}
              onweb={(href) => void openWebLink(client, href).catch(onerror)}
              wrap
              max={p.kind.type === "people" ? PEOPLE_SHOWN : Infinity}
              link={linkOf(p)}
              ontoggle={p.kind.type === "checkbox" && !readOnly ? (v) => void client.setCell(r.id, p.id, { type: "checkbox", value: v }).then(load).catch(onerror) : undefined}
            />
          {:else}
            <span class="prop-empty">{t("Empty")}</span>
          {/if}
        </div>
        <CellActions
          prop={p}
          cell={cellOf(r, p.id)}
          onedit={changeable(p)
            ? (from) => {
                const at = from.closest(".prop-row")?.querySelector<HTMLElement>(".prop-value");
                if (at) editing = { prop: p, anchor: at };
              }
            : undefined}
        />
      </div>
    {/each}
    {#if !schemaLocked}
      <button class="prop-add" onclick={(e) => (propForm = { prop: null, anchor: e.currentTarget })}><Icon name="plus" size={16} />{t("Add a property")}</button>
    {/if}
  </div>
{/if}

{#if editing && schema && row}
  <!-- An editor is of the property it was opened on: another property's value clicked while it's
       open (it stays open to say a number isn't one) gets an editor of its own. -->
  {#key editing.prop.id}
    <CellEditor {client} {schema} prop={editing.prop} {row} anchor={editing.anchor} onclose={() => ((editing = null), void load())} {onerror} {onopen} />
  {/key}
{/if}
{#if propForm && schema}
  <PropertyForm {client} {schema} prop={propForm.prop} anchor={propForm.anchor} {databases} onclose={() => (propForm = null)} {onerror} onsaved={() => void load()} />
{/if}
