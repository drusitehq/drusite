<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A database: its views as tabs, and the open view laid out as a table, board, calendar, list or
  gallery. Full-page under its page's title, or inline in another page (`inline`). Everything
  here goes through the core: a view is asked for again whenever the workspace changes, here or
  on another device.
-->
<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { SvelteSet } from "svelte/reactivity";

  import type { CoreClient } from "../../core/client";
  import type { DateValue, Filter, Layout, PageId, PageInfo, Person, PropertyDef, RowGroup, RowView, Value, View, ViewAdjust, ViewResult, ViewSort } from "../../core/types";
  import { locale, plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Menu from "../ui/Menu.svelte";
  import BlockMenu from "../page/BlockMenu.svelte";
  import type { BlockMenuItem } from "../page/block-menu";
  import IconPicker from "../page/IconPicker.svelte";
  import MoveRecord from "./MoveRecord.svelte";
  import PickList from "../ui/PickList.svelte";
  import PageIcon from "../page/PageIcon.svelte";
  import { gradientCss } from "../page/covers";
  import { attachmentUrl } from "../../editor/attachments";
  import { openWebLink } from "../../editor/links";
  import CellActions from "./CellActions.svelte";
  import CellEditor from "./CellEditor.svelte";
  import CellValue from "./CellValue.svelte";
  import { cardTime, showDate } from "./dates";
  import { type Drop, draggable, holdSelection } from "./drag";
  import { type Computed, type FilterContext, type FilterPerson, type Rule, complete, filterKind, filterOf, newRule, ruleSummary, rulesOf, valuesFor } from "./filters";
  import { type Directory, known, samePerson, whoCanOpen } from "./people";
  import PropertyForm from "./PropertyForm.svelte";
  import { LAYOUTS, cellOf, editable, hasValue, kindIcon, shortId, todayIso } from "./util";
  import { weekStart } from "../week.svelte";
  import { holdKeyboard } from "../ui/keyboard";
  import { openLayer } from "../back";

  /** The Filter, Sort and View settings popovers: their own chunk, loaded the first time one opens. */
  let toolsLoading: Promise<typeof import("./view-tools")> | null = null;
  const viewTools = () => (toolsLoading ??= import("./view-tools"));

  /** A layout's name, as it's shown (util's LAYOUTS keeps the English). */
  const LAYOUT_NAMES: Record<Layout, string> = {
    table: t("Table"),
    board: t("Board"),
    calendar: t("Calendar"),
    list: t("List"),
    gallery: t("Gallery"),
  };
  /** The week's days, short, as the language writes them, from the day the settings start a
   *  week on (31 December 2023 was a Sunday). */
  const weekdays = $derived(Array.from({ length: 7 }, (_, i) => new Date(2023, 11, 31 + weekStart() + i).toLocaleDateString(locale(), { weekday: "short" })));

  /** On a touch screen, as in Notion's phone apps, a row's title opens it: there's no hover to
   *  show an Open button, and a title is renamed on its page. */
  const touch = window.matchMedia?.("(hover: none)").matches ?? false;

  let {
    client,
    database,
    view: initialView = null,
    pages,
    inline = false,
    onopen,
    onerror,
    onview,
    ondelete,
  }: {
    client: CoreClient;
    database: PageId;
    /** The view to show first; the first view when none. */
    view?: string | null;
    pages: PageInfo[];
    inline?: boolean;
    onopen: (page: PageId) => void;
    onerror: (e: unknown) => void;
    /** The view shown changed (an inline block keeps it). */
    onview?: (view: string) => void;
    /** Moves a row to the trash, as the app does (with its Undo); without one, the core is asked. */
    /** Moves rows to the trash: one, or several picked together (one Undo brings them all back). */
    ondelete?: (pages: PageId | PageId[]) => void | Promise<void>;
  } = $props();

  // svelte-ignore state_referenced_locally
  let viewId = $state<string | null>(initialView ?? localStorage.getItem(`drusite.view.${database}`));
  let result = $state<ViewResult | null>(null);
  let loading = true;
  let again = false;

  async function load() {
    if (loading && result) {
      again = true;
      return;
    }
    loading = true;
    try {
      const asked = viewId;
      const adjusted = adjust;
      const got = await client.queryView(database, asked, adjusted && ($state.snapshot(adjusted) as ViewAdjust));
      // Another view (or a locked one's filter) was picked while this one loaded: that one is
      // shown, not this.
      if (viewId !== asked || adjust !== adjusted) {
        again = true;
        return;
      }
      // A change to the view still on its way to the core: it shows as it was made, not as
      // the core had it a moment before.
      result = unsaved && unsaved.id === got.view.id ? withView(got, unsaved) : got;
      if (viewId !== result.view.id) viewId = result.view.id;
    } catch (e) {
      // A view deleted elsewhere: fall back to the first.
      if (viewId) {
        viewId = null;
        adjust = null;
        loading = false;
        return load();
      }
      onerror(e);
    } finally {
      loading = false;
      if (again) {
        again = false;
        void load();
      }
    }
  }

  // ---- Changing the view ----
  /** The view as it was last changed here, until the core has it. */
  let unsaved: View | null = null;
  let saves = 0;
  let saving: Promise<unknown> = Promise.resolve();
  const withView = (r: ViewResult, v: View): ViewResult => ({ ...r, view: v, schema: { ...r.schema, views: r.schema.views.map((x) => (x.id === v.id ? v : x)) } });

  /**
   * Changes the open view: what its controls show changes at once, the core is told (one change
   * after another, so two made quickly land in order), and its rows are asked for again.
   */
  function patchView(change: Partial<View>): Promise<unknown> {
    if (!result) return Promise.resolve();
    const base = unsaved?.id === result.view.id ? unsaved : ($state.snapshot(result.view) as View);
    const next: View = { ...base, ...change };
    unsaved = next;
    saves += 1;
    result = withView(result, next);
    saving = saving
      .then(() => client.putView(database, next))
      .catch(onerror)
      .then(() => {
        saves -= 1;
        if (saves === 0) unsaved = null;
        return load();
      });
    return saving;
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  onMount(() => {
    void load();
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

  function showView(id: string) {
    viewId = id;
    adjust = null;
    localStorage.setItem(`drusite.view.${database}`, id);
    onview?.(id);
    void load();
  }

  const schema = $derived(result?.schema ?? null);
  const view = $derived(result?.view ?? null);
  const shown = $derived.by((): PropertyDef[] => {
    if (!schema || !view) return [];
    const list = view.properties.map((vp) => schema.properties.find((p) => p.id === vp.id)).filter((p): p is PropertyDef => !!p);
    return list.length ? list : schema.properties.filter((p) => p.id === "title");
  });
  const extra = $derived(shown.filter((p) => p.id !== "title"));
  /** The toolbar's search: rows whose title has it, as Notion's search in a database. */
  let searching = $state(false);
  let search = $state("");
  let searchField = $state<HTMLInputElement | null>(null);
  /** Opens the search field with the cursor in it (WebKit ignores `autofocus` in a page's text). */
  async function startSearch() {
    searching = true;
    await tick();
    searchField?.focus();
  }
  /** A row is found by its title, or by anything the view shows of it (a status, a person). */
  const found = (r: RowView) => {
    const q = search.trim().toLowerCase();
    return q === "" || r.title.toLowerCase().includes(q) || extra.some((p) => (cellOf(r, p.id)?.text ?? "").toLowerCase().includes(q));
  };
  const groups = $derived(
    (result?.groups ?? [])
      .filter((g) => !g.hidden)
      .map((g) => (search.trim() ? { ...g, rows: g.rows.filter(found) } : g))
      // A search leaves out the groups it emptied (a board keeps its columns).
      .filter((g) => !search.trim() || g.rows.length > 0 || view?.layout === "board"),
  );
  /** The groups the view hides, and how many rows are in them. */
  const hiddenGroups = $derived((result?.groups ?? []).filter((g) => g.hidden));
  const hiddenRows = $derived(new Set(hiddenGroups.flatMap((g) => g.rows.map((r) => r.id))).size);
  const grouped = $derived(!!view && (view.layout === "board" || !!view.group));
  const allRows = $derived.by(() => {
    const seen = new Set<PageId>();
    const out: RowView[] = [];
    for (const g of result?.groups ?? []) for (const r of g.rows) if (!seen.has(r.id) && found(r)) (seen.add(r.id), out.push(r));
    return out;
  });
  // Who a people property offers comes from the server: asked once a people property (or Created
  // by, Last edited by) shows, so the first popover opens on the list, and the people in cells
  // show by their names as members.
  // svelte-ignore state_referenced_locally
  let directory = $state<Directory | null>(known(database));
  let asked = false;
  $effect(() => {
    if (asked || !schema?.properties.some((p) => p.kind.type === "people" || p.kind.type === "createdBy" || p.kind.type === "editedBy")) return;
    asked = true;
    void whoCanOpen(client, database).then(
      (d) => (directory = d),
      () => {},
    );
  });
  /** A person in a cell by their name as a member of the workspace; kept as it is when they
   *  aren't one (someone from an import), and an agent as itself. */
  const who = (p: Person): Person => {
    if (p.agent) return p;
    const c = directory?.people.find((x) => samePerson(x.person.id, p.id) || (!!p.email && samePerson(x.person.id, p.email)));
    return c?.person.name ? { ...p, name: c.person.name } : p;
  };
  const databases = $derived(pages.filter((p) => p.kind === "database"));
  /**
   * Locked (⋯ → Lock database), here or wherever it's shown inline: as in Notion, its properties
   * and views stay as they are, while rows still come and change (each row has its own lock).
   */
  const locked = $derived(!!pages.find((p) => p.id === database)?.locked);
  /** A locked database's filter and sorts as changed on this screen: shown in place of the
   *  view's own and never saved, gone with Reset, another view, or the database unlocked. */
  let adjust = $state<ViewAdjust | null>(null);
  $effect(() => {
    if (!locked && adjust) untrack(resetAdjust);
  });
  function resetAdjust() {
    adjust = null;
    void load();
  }
  const byPage = $derived(new Map(pages.map((p) => [p.id, p])));
  /** A row's page entry: its icon and cover. */
  const pageOf = (id: PageId) => byPage.get(id);

  // ---- Editing ----
  /** The cell being edited; `also`, the other rows picked, which get what it's set to. */
  let editing = $state<{ row: RowView; prop: PropertyDef; anchor: HTMLElement; also?: PageId[]; before?: [PageId, Value | null][] } | null>(null);
  let propForm = $state<{ prop: PropertyDef | null; anchor: HTMLElement; column?: boolean } | null>(null);
  let settings = $state<{ anchor: HTMLElement; section: "root" | "layout" | "properties" | "group" } | null>(null);
  /** The filter's popover: the whole list, or one rule under its pill (`only`). */
  let filtering = $state<{ anchor: HTMLElement; only: number | null } | null>(null);
  let sorting = $state<HTMLElement | null>(null);
  /** The list of properties a new filter rule, or a first sort, is picked from. */
  let picking = $state<{ anchor: HTMLElement; what: "filter" | "sort" } | null>(null);
  let filterButton = $state<HTMLButtonElement | null>(null);
  let sortButton = $state<HTMLButtonElement | null>(null);
  let settingsButton = $state<HTMLButtonElement | null>(null);
  let rulesBar = $state<HTMLElement | null>(null);

  function editCell(row: RowView, prop: PropertyDef, anchor: HTMLElement) {
    if (prop.kind.type === "checkbox") return;
    // A journal entry is named after its day: its title opens it rather than editing.
    if (prop.id === "title" && pageOf(row.id)?.day) return onopen(row.id);
    // A worked-out value (a formula, a rollup, an ID, when it was made) opens to be read in full.
    if (!editable(prop) && !cellOf(row, prop.id)?.error && !cellOf(row, prop.id)?.text) return;
    // A cell partly scrolled out of the table comes into it first, as in Notion, so its editor
    // opens over it rather than at the table's edge.
    const cell = anchor.closest("td") ?? anchor;
    cell.scrollIntoView({ block: "nearest", inline: "nearest" });
    editing = { row, prop, anchor };
  }
  /** Whether a cell opens on a click: to be edited, or (a worked-out value) to be read in full. */
  const opens = (p: PropertyDef, c: ReturnType<typeof cellOf>) => p.kind.type !== "checkbox" && (editable(p) || !!c?.text || !!c?.error);
  /** Opens a link from a cell where the person reads it: the system's browser or mail app. */
  const openLink = (href: string) => void openWebLink(client, href).catch(onerror);

  // ---- Columns: widths and wrapping ----
  /** A column's width before it's resized, as Notion's: the title's wider. */
  const defaultWidth = (p: PropertyDef) => (p.id === "title" ? 280 : 200);
  /** The column being resized, at the width it's being dragged to (saved when it's let go). */
  let sizing = $state<{ id: string; width: number } | null>(null);
  const widthOf = (p: PropertyDef) => (sizing?.id === p.id ? sizing.width : (view?.properties.find((x) => x.id === p.id)?.width ?? defaultWidth(p)));
  /** The table's width: its columns', and the last one's room for Add a property. */
  /** Whether a column wraps its long cells: its own choice, or the view's. */
  const wrapOf = (p: PropertyDef) => view?.properties.find((x) => x.id === p.id)?.wrap ?? view?.wrap ?? false;
  const MIN_COLUMN = 80;
  const MAX_COLUMN = 1200;
  const clampWidth = (w: number) => Math.round(Math.max(MIN_COLUMN, Math.min(MAX_COLUMN, w)));

  /** Saves a change to one column of the view (its width, its wrapping). */
  async function putColumn(id: string, change: { width?: number; wrap?: boolean | null }) {
    if (!view) return;
    const properties = ($state.snapshot(view) as View).properties;
    const at = properties.findIndex((x) => x.id === id);
    if (at < 0) properties.push({ id, width: null, ...change });
    else properties[at] = { ...properties[at]!, ...change };
    await patchView({ properties });
  }

  /** Dragging a column's right edge resizes it, as in Notion; it's saved when let go. */
  function startResize(e: PointerEvent, p: PropertyDef) {
    if (locked || e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    const x0 = e.clientX;
    const w0 = widthOf(p);
    sizing = { id: p.id, width: w0 };
    const move = (ev: PointerEvent) => (sizing = { id: p.id, width: clampWidth(w0 + ev.clientX - x0) });
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      const width = sizing?.width ?? w0;
      if (width === w0) return void (sizing = null);
      void putColumn(p.id, { width }).finally(() => (sizing = null));
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  }
  /** The keyboard's way: Left and Right narrow and widen the column a step at a time. */
  function resizeKey(e: KeyboardEvent, p: PropertyDef) {
    if (locked || (e.key !== "ArrowLeft" && e.key !== "ArrowRight")) return;
    e.preventDefault();
    const step = e.shiftKey ? 50 : 10;
    const width = clampWidth(widthOf(p) + (e.key === "ArrowRight" ? step : -step));
    sizing = { id: p.id, width };
    void putColumn(p.id, { width }).finally(() => (sizing = null));
  }

  async function setCell(row: PageId, prop: string, value: Value | null) {
    try {
      await client.setCell(row, prop, value);
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  async function newRow(group: RowGroup | null = null, values: { property: string; value: Value }[] = [], open = true) {
    if (!schema) return;
    const vals = [...values];
    const by = view?.group?.property ?? (view?.layout === "board" ? boardProp?.id : undefined);
    if (group?.value && by) vals.push({ property: by, value: group.value });
    // A row made in a filtered view gets what the filter asks for, where that's one value, so
    // it doesn't vanish from the view the moment it's made.
    for (const v of valuesFor(view?.filter ?? null, ctx, todayIso())) if (!vals.some((x) => x.property === v.property)) vals.push(v);
    try {
      const page = await client.createRow(database, "", vals);
      await load();
      if (open) onopen(page.id);
    } catch (e) {
      onerror(e);
    }
  }

  async function addView(layout: View["layout"]) {
    if (!schema) return;
    const label = LAYOUT_NAMES[layout];
    const v: View = {
      id: shortId(),
      name: label,
      layout,
      position: Math.max(0, ...schema.views.map((x) => x.position)) + 1,
      filter: null,
      sorts: [],
      group: null,
      properties: (view?.properties ?? [{ id: "title", width: null }]).map((p) => ({ ...p })),
      dateProperty: schema.properties.find((p) => p.kind.type === "date")?.id ?? null,
      cover: { type: "none" },
      wrap: false,
    };
    try {
      await client.putView(database, v);
      showView(v.id);
    } catch (e) {
      onerror(e);
    }
  }
  let addingView = $state<HTMLElement | null>(null);

  // ---- A row's menu ----
  /** The row whose menu is open, and what it opened from (its handle, or the row right-clicked). */
  let rowMenu = $state<{ row: RowView; anchor: HTMLElement } | null>(null);
  /** Rows keep the order they're put in unless the view sorts them. */
  const ordered = $derived(!view?.sorts.length);

  async function duplicateRow(id: PageId) {
    try {
      await client.duplicateRow(id);
      await load();
    } catch (e) {
      onerror(e);
    }
  }
  async function deleteRow(id: PageId) {
    try {
      if (ondelete) await ondelete(id);
      else await client.deletePage(id);
      await load();
    } catch (e) {
      onerror(e);
    }
  }
  /** A row's menu, as Notion's: what's done to the row as a page, and its properties to edit. */
  const rowActions = (row: RowView, anchor: HTMLElement): BlockMenuItem[] => [
    { label: t("Open"), icon: "arrow-up-right", run: () => onopen(row.id) },
    { label: t("Edit icon"), icon: "smile-plus", disabled: locked, run: () => (iconFor = { row, anchor }) },
    {
      label: t("Edit property"),
      icon: "list",
      disabled: locked,
      items: (schema?.properties ?? [])
        .filter((p) => editable(p) && p.kind.type !== "checkbox")
        .map((p) => ({ label: p.name || t("Untitled"), icon: kindIcon(p.kind), run: () => void tick().then(() => editCell(row, p, anchor)) })),
    },
    { label: t("Copy link"), icon: "link-2", group: true, run: () => void copyRowLink(row.id) },
    // A journal has one entry a day: there's no copy of one.
    ...(pageOf(row.id)?.day ? [] : [{ label: t("Duplicate"), icon: "copy" as const, hint: undefined, run: () => void duplicateRow(row.id) }]),
    { label: t("Move…"), icon: "move-vertical", keywords: "order up down top end position", disabled: locked || !ordered, run: () => (moving = [row]) },
    // Rows are picked to be done to together; on a phone this shows their checkboxes.
    ...(picksRows ? [{ label: t("Select"), icon: "circle-check" as const, keywords: "pick several many bulk", run: () => pick(row.id) }] : []),
    { label: t("Delete"), icon: "trash-2", danger: true, group: true, disabled: locked, run: () => void deleteRow(row.id) },
  ];
  /** The row whose icon is being chosen, by what opened its menu. */
  let iconFor = $state<{ row: RowView; anchor: HTMLElement } | null>(null);
  /** The rows being moved with Move record: one, or the rows picked. */
  let moving = $state<RowView[] | null>(null);
  async function copyRowLink(id: PageId) {
    try {
      await navigator.clipboard.writeText(`drusite:page/${id}`);
      window.dispatchEvent(new CustomEvent("drusite:notice", { detail: t("Link copied") }));
    } catch (e) {
      onerror(e);
    }
  }
  /** The rows the view shows, in order, each once (a row with two tags is in two groups). */
  const viewRows = $derived.by(() => {
    const seen = new Set<string>();
    return (result?.groups ?? []).flatMap((g) => g.rows).filter((r) => !seen.has(r.id) && (seen.add(r.id), true));
  });
  /** Puts rows (in the view's order) together just before another the view shows, or after the
   *  last it shows. A row is put at an index among the others, so they go one at a time, each
   *  after the one it's to follow. */
  async function moveRecords(ids: PageId[], before: string | null) {
    try {
      let order = [...(pages.find((p) => p.id === database)?.children ?? [])];
      const rest = order.filter((r) => !ids.includes(r));
      const last = viewRows.filter((r) => !ids.includes(r.id)).at(-1);
      const index = before ? rest.indexOf(before as PageId) : last ? rest.indexOf(last.id) + 1 : rest.length;
      if (index >= 0) {
        const after = [...rest.slice(0, index), ...ids, ...rest.slice(index)];
        for (const id of ids) {
          const prev = after[after.indexOf(id) - 1];
          order = order.filter((r) => r !== id);
          const at = prev ? order.indexOf(prev) + 1 : 0;
          await client.movePage(id, database, at);
          order.splice(at, 0, id);
        }
      }
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  // ---- Rows picked with their checkboxes, and what's done to them together ----
  /** A table's rows ticked in the margin beside them, done to together (Notion's). */
  const ticked = new SvelteSet<PageId>();
  /** A phone's table shows its checkboxes once Select is chosen from a row's menu. */
  let selecting = $state(false);
  const gutter = $derived(!touch || selecting);
  /** The margin column a row's handle and checkbox are in (styles/database-views.css's --pick-col);
   *  a touch screen's has no handle. */
  const PICK_COL = touch ? 36 : 48;
  const tableWidth = $derived(shown.reduce((sum, p) => sum + widthOf(p), 0) + 40 + (gutter ? PICK_COL : 0));
  /** The row last ticked, for a shift-click to tick every row from it. */
  let lastPicked: PageId | null = null;
  const pickedRows = $derived(viewRows.filter((r) => ticked.has(r.id)));
  const allPicked = $derived(viewRows.length > 0 && viewRows.every((r) => ticked.has(r.id)));
  let pickActions = $state<HTMLElement | null>(null);
  // A row the view no longer shows (filtered out, deleted, another view open) isn't picked.
  $effect(() => {
    const shown = new Set(viewRows.map((r) => r.id));
    untrack(() => {
      for (const id of [...ticked]) if (!shown.has(id)) ticked.delete(id);
      if (!ticked.size) selecting = false;
    });
  });
  // Another view open: none picked. (Its ID, not the view, which is new each time it loads.)
  $effect(() => {
    void viewId;
    untrack(clearPicked);
  });
  function clearPicked() {
    ticked.clear();
    lastPicked = null;
    pickFrom = null;
    undoSet = null;
    selecting = false;
    pickActions = null;
  }
  function pick(id: PageId) {
    ticked.add(id);
    lastPicked = id;
    if (touch) selecting = true;
  }
  /** Ticks a row or unticks it; with shift, ticks every row from the last one ticked. */
  function togglePicked(id: PageId, range = false) {
    const ids = viewRows.map((r) => r.id);
    const from = range && lastPicked ? ids.indexOf(lastPicked) : -1;
    const to = ids.indexOf(id);
    if (from >= 0 && to >= 0) for (const r of ids.slice(Math.min(from, to), Math.max(from, to) + 1)) ticked.add(r);
    else if (ticked.has(id)) ticked.delete(id);
    else ticked.add(id);
    lastPicked = id;
    pickFrom = null;
    if (!ticked.size) selecting = false;
  }
  /** Rows are picked in every layout but a calendar's, whose cards are a row's days. */
  const picksRows = $derived(!!view && view.layout !== "calendar");
  /** A card's or a list row's click: opens it, or ticks it with Shift (from the last ticked), ⌘
   *  or Ctrl held, or while a phone is picking rows. */
  function openOrPick(e: MouseEvent, r: RowView) {
    if (!selecting && !e.metaKey && !e.ctrlKey && !e.shiftKey) return onopen(r.id);
    e.preventDefault();
    togglePicked(r.id, e.shiftKey && !selecting);
  }
  function pickAll() {
    if (allPicked) clearPicked();
    else for (const r of viewRows) ticked.add(r.id);
  }
  /** A property set on the rows picked: what each had before, for the bar's Undo. Database
   *  values have no undo of their own (⌘Z is the page's text's), so a change to many has this. */
  let undoSet = $state<{ prop: string; before: [PageId, Value | null][] } | null>(null);
  const valuesOf = (prop: string, rows: RowView[]): [PageId, Value | null][] => rows.map((r) => [r.id, cellOf(r, prop)?.value ?? null]);
  async function setPicked(prop: string, value: Value | null) {
    const before = valuesOf(prop, pickedRows);
    try {
      for (const r of pickedRows) await client.setCell(r.id, prop, value);
      undoSet = { prop, before };
      await load();
    } catch (e) {
      onerror(e);
    }
  }
  async function undoPicked() {
    const undo = undoSet;
    undoSet = null;
    if (!undo) return;
    try {
      for (const [id, value] of undo.before) await client.setCell(id, undo.prop, value);
      await load();
    } catch (e) {
      onerror(e);
    }
  }
  async function duplicatePicked() {
    const ids = pickedRows.map((r) => r.id);
    clearPicked();
    try {
      for (const id of ids) await client.duplicateRow(id);
      await load();
    } catch (e) {
      onerror(e);
    }
  }
  async function deletePicked() {
    const ids = pickedRows.map((r) => r.id);
    clearPicked();
    try {
      if (ondelete) await ondelete(ids);
      else for (const id of ids) await client.deletePage(id);
      await load();
    } catch (e) {
      onerror(e);
    }
  }
  /** What's done to the rows picked: a property set on all of them, and the row menu's own. */
  const pickedActions = (anchor: HTMLElement): BlockMenuItem[] => [
    {
      label: t("Edit property"),
      icon: "list",
      disabled: locked,
      items: (schema?.properties ?? [])
        .filter((p) => editable(p) && p.id !== "title")
        .map((p) =>
          p.kind.type === "checkbox"
            ? {
                // A checkbox is ticked on them all, or, where it already is on all, cleared.
                label: p.name || t("Untitled"),
                icon: kindIcon(p.kind),
                run: () => {
                  const all = pickedRows.every((r) => cellOf(r, p.id)?.value?.type === "checkbox" && cellOf(r, p.id)?.value?.value === true);
                  void setPicked(p.id, { type: "checkbox", value: !all });
                },
              }
            : {
                label: p.name || t("Untitled"),
                icon: kindIcon(p.kind),
                run: () =>
                  void tick().then(() => {
                    const [first, ...rest] = pickedRows;
                    if (first) editing = { row: first, prop: p, anchor, also: rest.map((r) => r.id), before: valuesOf(p.id, pickedRows) };
                  }),
              },
        ),
    },
    // A journal has one entry a day: there's no copy of one.
    { label: t("Duplicate"), icon: "copy", group: true, disabled: pickedRows.some((r) => pageOf(r.id)?.day), run: () => void duplicatePicked() },
    { label: t("Move…"), icon: "move-vertical", keywords: "order up down top end position", disabled: locked || !ordered, run: () => (moving = pickedRows) },
    { label: t("Delete"), icon: "trash-2", danger: true, group: true, disabled: locked, run: () => void deletePicked() },
  ];
  /** Where a Shift selection by the keyboard started: the rows from it to the last are ticked. */
  let pickFrom: PageId | null = null;
  /** The keys rows are picked with once one is (Notion's): Escape lets them go, ↑ and ↓ move to
   *  the row before or after, with Shift ticking the rows on the way, ⌘A (Ctrl+A) ticks them
   *  all, and Delete sends them to the trash. */
  function pickKey(e: KeyboardEvent) {
    if (!ticked.size || !picksRows || rowMenu || editing || moving || pickActions || settings || propForm) return;
    if ((e.target as HTMLElement | null)?.closest?.("input:not(.row-check), textarea, [contenteditable='true'], select")) return;
    const ids = viewRows.map((r) => r.id);
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === "Escape") {
      clearPicked();
    } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !mod && !e.altKey) {
      const at = lastPicked ? ids.indexOf(lastPicked) : -1;
      const next = ids[Math.max(0, Math.min(ids.length - 1, at + (e.key === "ArrowDown" ? 1 : -1)))];
      if (!next) return;
      e.preventDefault();
      if (e.shiftKey) {
        pickFrom ??= lastPicked ?? next;
        const i = ids.indexOf(pickFrom);
        const j = ids.indexOf(next);
        ticked.clear();
        for (const id of ids.slice(Math.min(i, j), Math.max(i, j) + 1)) ticked.add(id);
      } else {
        pickFrom = null;
        ticked.clear();
        ticked.add(next);
      }
      lastPicked = next;
      document.querySelector(`.database [data-row="${CSS.escape(next)}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
    } else if (e.key.toLowerCase() === "a" && mod && !e.shiftKey) {
      e.preventDefault();
      for (const id of ids) ticked.add(id);
    } else if ((e.key === "Delete" || e.key === "Backspace") && !mod && !locked) {
      e.preventDefault();
      void deletePicked();
    }
  }

  // Android's Back lets picked rows go, as it closes a menu.
  let unlayer: (() => void) | null = null;
  $effect(() => {
    const on = ticked.size > 0;
    untrack(() => {
      if (on && !unlayer) {
        unlayer = openLayer(() => {
          unlayer = null;
          clearPicked();
        });
      } else if (!on && unlayer) {
        const off = unlayer;
        unlayer = null;
        off();
      }
    });
  });
  $effect(() => () => unlayer?.());

  // ---- A box drawn over cards and rows ticks them (Notion's), from the view's empty space ----
  let band = $state<{ x: number; y: number; w: number; h: number } | null>(null);
  function bandDown(e: PointerEvent) {
    if (e.pointerType !== "mouse" || e.button !== 0 || !picksRows || touch) return;
    const target = e.target as HTMLElement;
    // Only from between them: a card, a row, a control or a field is clicked as itself.
    if (target.closest("[data-row], button, a, input, textarea, select, [role='button'], .db-bar, .db-rules, thead, .popover")) return;
    if (!target.closest(".board, .gallery, .db-list, .table-scroll")) return;
    const start = { x: e.clientX, y: e.clientY };
    const keep = e.shiftKey || e.metaKey || e.ctrlKey ? new Set(ticked) : new Set<PageId>();
    let drawing = false;
    // A box, not a text selection across the column heads and counts it passes over.
    holdSelection(true);
    const move = (m: PointerEvent) => {
      const w = m.clientX - start.x;
      const h = m.clientY - start.y;
      if (!drawing && Math.abs(w) + Math.abs(h) < 6) return;
      drawing = true;
      m.preventDefault();
      const box = { x: Math.min(start.x, m.clientX), y: Math.min(start.y, m.clientY), w: Math.abs(w), h: Math.abs(h) };
      band = box;
      const hit = new Set(keep);
      for (const el of document.querySelectorAll<HTMLElement>(".database [data-row]")) {
        if (!section?.contains(el)) continue;
        const r = el.getBoundingClientRect();
        if (r.right > box.x && r.left < box.x + box.w && r.bottom > box.y && r.top < box.y + box.h) hit.add(el.dataset.row as PageId);
      }
      ticked.clear();
      for (const id of hit) ticked.add(id);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      holdSelection(false);
      band = null;
      if (drawing) {
        // The click that ends the box isn't a click on what's under it.
        const swallow = (ev: Event) => (ev.stopPropagation(), ev.preventDefault());
        window.addEventListener("click", swallow, { capture: true, once: true });
        setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }
  let section = $state<HTMLElement | null>(null);
  /** A press and hold on a touch screen's table row opens its menu, as a right-click does: iOS
   *  sends no contextmenu for one. A finger that moves (a scroll) first lets it be. */
  function holdForMenu(node: HTMLElement, row: RowView) {
    let timer = 0;
    let at = { x: 0, y: 0 };
    let held = false;
    const cancel = () => clearTimeout(timer);
    const down = (e: PointerEvent) => {
      if (e.pointerType !== "touch" || selecting) return;
      at = { x: e.clientX, y: e.clientY };
      held = false;
      timer = window.setTimeout(() => {
        held = true;
        rowMenu = { row, anchor: node };
      }, 500);
    };
    const move = (e: PointerEvent) => {
      if (Math.hypot(e.clientX - at.x, e.clientY - at.y) > 8) cancel();
    };
    // The tap the hold ends in doesn't open the row too.
    const click = (e: MouseEvent) => {
      if (!held) return;
      held = false;
      e.preventDefault();
      e.stopPropagation();
    };
    node.addEventListener("pointerdown", down);
    node.addEventListener("pointermove", move);
    node.addEventListener("pointerup", cancel);
    node.addEventListener("pointercancel", cancel);
    node.addEventListener("click", click, true);
    return {
      update(next: RowView) {
        row = next;
      },
      destroy() {
        cancel();
        node.removeEventListener("pointerdown", down);
        node.removeEventListener("pointermove", move);
        node.removeEventListener("pointerup", cancel);
        node.removeEventListener("pointercancel", cancel);
        node.removeEventListener("click", click, true);
      },
    };
  }
  /** A right-click (or a press and hold) on a row or a card opens its menu. */
  function contextMenu(e: MouseEvent, row: RowView) {
    if ((e.target as HTMLElement).closest("input, textarea, a")) return;
    e.preventDefault();
    rowMenu = { row, anchor: e.currentTarget as HTMLElement };
  }

  let tabsEl = $state<HTMLElement | null>(null);
  /** The open view's tab back in sight, where the tabs scroll sideways (a phone's). */
  function showOpenTab() {
    tabsEl?.querySelector<HTMLElement>('.db-tab[aria-selected="true"]')?.scrollIntoView({ inline: "nearest", block: "nearest" });
  }

  /** Left and Right move between the views' tabs, Home and End to the first and last, as a
   *  tab list's keys do; the tab moved to is shown. */
  function tabKey(e: KeyboardEvent) {
    const tabs = [...(e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[role="tab"]')];
    const at = tabs.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    const to = e.key === "ArrowRight" ? (at + 1) % tabs.length : e.key === "ArrowLeft" ? (at - 1 + tabs.length) % tabs.length : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -1;
    if (to < 0 || to === at) return;
    e.preventDefault();
    const id = schema?.views[to]?.id;
    if (id) showView(id);
    tabs[to]!.focus();
  }

  /** Moves the open view a place left or right among the tabs. */
  let moves: Promise<void> = Promise.resolve();
  /** Moves the open view a place left or right. Moves pressed quickly run one after another,
   *  each reading the views as the one before left them, so two never share a place. */
  function moveView(by: number) {
    moves = moves.then(async () => {
      try {
        await saving;
        await load();
        if (!schema || !view) return;
        const at = schema.views.findIndex((v) => v.id === view.id);
        const other = schema.views[at + by];
        if (at < 0 || !other) return;
        // The two trade places.
        await client.putView(database, { ...($state.snapshot(other) as View), position: view.position });
        await patchView({ position: other.position });
      } catch (e) {
        onerror(e);
      }
    });
  }

  /** A copy of the open view, after it: its layout, filter, sorts and all, named "… copy". */
  async function duplicateView() {
    if (!schema || !view) return;
    const copy: View = { ...($state.snapshot(view) as View), id: shortId(), name: t("{name} copy", { name: view.name }), position: Math.max(0, ...schema.views.map((x) => x.position)) + 1 };
    settings = null;
    try {
      await saving;
      await client.putView(database, copy);
      showView(copy.id);
    } catch (e) {
      onerror(e);
    }
  }

  async function deleteView() {
    if (!schema || !view || schema.views.length <= 1) return;
    const id = view.id;
    const next = schema.views.find((v) => v.id !== id)!;
    settings = null;
    try {
      await saving;
      await client.deleteView(database, id);
      showView(next.id);
    } catch (e) {
      onerror(e);
    }
  }

  // ---- Board ----
  const boardProp = $derived.by(() => {
    if (!schema || !view) return undefined;
    const id = view.group?.property;
    return id
      ? schema.properties.find((p) => p.id === id)
      : (schema.properties.find((p) => p.kind.type === "status") ?? schema.properties.find((p) => p.kind.type === "select"));
  });

  /** The property the view's rows are grouped by: its own choice, or a board's. None for a
   *  table, list or gallery that isn't grouped. */
  const groupProp = $derived(view?.group || view?.layout === "board" ? boardProp : undefined);

  // ---- Folding groups ----
  /** The groups folded away (synced with the view, as hidden groups are). */
  const collapsedKeys = $derived(view?.group?.collapsed ?? []);
  const folded = (g: RowGroup) => grouped && collapsedKeys.includes(g.key);
  /** A group's name, as its head says it. */
  const groupName = (g: RowGroup) => (g.key === "" ? (groupProp ? t("No {name}", { name: groupProp.name }) : t("No value")) : g.key === "true" && groupProp?.kind.type === "checkbox" ? t("Checked") : g.key === "false" && groupProp?.kind.type === "checkbox" ? t("Unchecked") : g.label);
  /** Folds a group away, or opens it again: the view's own grouping, or the one a board has
   *  without one, made its own. */
  function toggleFold(g: RowGroup) {
    const by = view?.group ?? (groupProp ? { property: groupProp.id, hidden: [], hideEmpty: false, dateUnit: null } : null);
    if (!by) return;
    const now = by.collapsed ?? [];
    void patchView({ group: { ...by, collapsed: now.includes(g.key) ? now.filter((k) => k !== g.key) : [...now, g.key] } });
  }

  /** A card dropped on a group (a board's column): give it that group's value, and put it in place. */
  async function dropCard(id: string, drop: Drop) {
    if (!result) return;
    const boardProp = groupProp;
    const row = allRows.find((r) => r.id === id);
    const to = result.groups.find((g) => g.key === drop.target);
    if (!row || !to) return;
    // The group the card was taken from: a row with several tags (or people) is in several.
    const from = result.groups.find((g) => g.key === drop.source) ?? result.groups.find((g) => g.rows.some((r) => r.id === id));
    try {
      if (boardProp && from?.key !== to.key) {
        // A group that can't say what its rows have (a formula's, a date's on an older core)
        // takes no drops: the card stays where it was rather than losing its value.
        if (!to.value && to.key !== "") return;
        if (!editable(boardProp)) return;
        let value = to.value;
        // A value that lists several (tags, people, linked pages): the one it was under is
        // swapped for the one it's dropped on, and the others stay.
        const cur = cellOf(row, boardProp.id)?.value;
        if (cur?.type === "multiSelect") {
          const kept = cur.value.filter((x) => x !== from?.key);
          const next = [...new Set([...kept, ...(to.value?.type === "multiSelect" ? to.value.value : [])])];
          value = next.length ? { type: "multiSelect", value: next } : null;
        } else if (cur?.type === "people") {
          const kept = cur.value.filter((x) => x.id !== from?.key);
          const add = to.value?.type === "people" ? to.value.value.filter((x) => !kept.some((k) => samePerson(k.id, x.id))) : [];
          value = kept.length + add.length ? { type: "people", value: [...kept, ...add] } : null;
        } else if (cur?.type === "relation") {
          const kept = cur.value.filter((x) => x !== from?.key);
          const next = [...new Set([...kept, ...(to.value?.type === "relation" ? to.value.value : [])])];
          value = next.length ? { type: "relation", value: next } : null;
        } else if (cur?.type === "date" && to.value?.type === "date") {
          // Another day, week, month or year: the date moves there, keeping its time and length.
          value = { type: "date", value: movedTo(cur.value, to.value.value.start.slice(0, 10)) };
        }
        await client.setCell(row.id, boardProp.id, value);
      }
      // Its place among the database's rows: just before the card it was dropped on.
      if (!view?.sorts.length) {
        const order = pages.find((p) => p.id === database)?.children ?? [];
        const rest = order.filter((r) => r !== id);
        const index = drop.before ? rest.indexOf(drop.before as PageId) : (() => {
          const last = to.rows.filter((r) => r.id !== id).at(-1);
          return last ? rest.indexOf(last.id) + 1 : rest.length;
        })();
        if (index >= 0) await client.movePage(id as PageId, database, index);
      }
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  // ---- Calendar ----
  let month = $state(todayIso().slice(0, 7));
  const dateProp = $derived(schema?.properties.find((p) => p.id === view?.dateProperty) ?? schema?.properties.find((p) => p.kind.type === "date"));
  const weeks = $derived.by(() => {
    const [y, m] = month.split("-").map(Number) as [number, number];
    const first = new Date(y, m - 1, 1);
    const startDay = (first.getDay() - weekStart() + 7) % 7;
    const start = new Date(y, m - 1, 1 - startDay);
    const out: string[][] = [];
    for (let w = 0; w < 6; w++) {
      const week: string[] = [];
      for (let d = 0; d < 7; d++) {
        const day = new Date(start.getFullYear(), start.getMonth(), start.getDate() + w * 7 + d);
        week.push(`${day.getFullYear()}-${String(day.getMonth() + 1).padStart(2, "0")}-${String(day.getDate()).padStart(2, "0")}`);
      }
      if (w < 4 || week.some((d) => d.startsWith(month))) out.push(week);
    }
    return out;
  });
  function dateOf(row: RowView): DateValue | null {
    if (!dateProp) return null;
    const c = cellOf(row, dateProp.id);
    return c?.value?.type === "date" ? c.value.value : c?.computed?.type === "date" ? c.computed.value : null;
  }
  function dayOf(row: RowView): { start: string; end: string } | null {
    const v = dateOf(row);
    if (!v) return null;
    return { start: v.start.slice(0, 10), end: (v.end ?? v.start).slice(0, 10) };
  }
  function shiftMonth(by: number) {
    const [y, mm] = month.split("-").map(Number) as [number, number];
    const d = new Date(y, mm - 1 + by, 1);
    month = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}`;
  }
  /** `day` moved by `by` days. */
  const addDays = (day: string, by: number) => new Date(Date.parse(day) + by * 86_400_000).toISOString().slice(0, 10);
  const daysBetween = (a: string, b: string) => Math.round((Date.parse(b.slice(0, 10)) - Date.parse(a.slice(0, 10))) / 86_400_000);
  /** A date moved so it starts on `day`, keeping its time and the length of a range. */
  function movedTo(old: DateValue, day: string): DateValue {
    const by = daysBetween(old.start, day);
    const shifted = (s: string) => addDays(s.slice(0, 10), by) + s.slice(10);
    return { start: shifted(old.start), end: old.end ? shifted(old.end) : null };
  }
  /** A row on a week of the calendar: from `col` (0 to 6) across `span` days, in `lane`. */
  interface Segment {
    row: RowView;
    value: DateValue;
    col: number;
    span: number;
    lane: number;
    /** Whether the row starts, and ends, within the week: a bar that doesn't is cut square there. */
    starts: boolean;
    ends: boolean;
  }
  /** How many lanes of rows a week shows before "N more". */
  const WEEK_LANES = 3;
  /** The weeks (by their first day) showing all of their rows. */
  let expanded = $state<string[]>([]);
  /** Each week's rows as bars: a row over several days is one bar across them, not a card a
   *  day. Earlier and longer rows take the upper lanes, so a range isn't broken by a single day. */
  const weekSegments = $derived.by(() => {
    const out = new Map<string, { segments: Segment[]; lanes: number; more: number[] }>();
    const dated = allRows.flatMap((row) => {
      const d = dayOf(row);
      const value = dateOf(row);
      return d && value ? [{ row, value, start: d.start, end: d.end < d.start ? d.start : d.end }] : [];
    });
    for (const week of weeks) {
      const first = week[0]!;
      const last = week[6]!;
      const here = dated.filter((x) => x.start <= last && x.end >= first).sort((a, b) => (a.start < b.start ? -1 : a.start > b.start ? 1 : a.end > b.end ? -1 : a.end < b.end ? 1 : 0));
      const taken: boolean[][] = [];
      const segments: Segment[] = [];
      for (const x of here) {
        const col = x.start < first ? 0 : week.indexOf(x.start);
        const until = x.end > last ? 6 : week.indexOf(x.end);
        let lane = 0;
        while (taken[lane]?.slice(col, until + 1).some(Boolean)) lane += 1;
        taken[lane] ??= Array.from({ length: 7 }, () => false);
        for (let c = col; c <= until; c++) taken[lane]![c] = true;
        segments.push({ row: x.row, value: x.value, col, span: until - col + 1, lane, starts: x.start >= first, ends: x.end <= last });
      }
      const more = week.map((_, c) => segments.filter((seg) => seg.lane >= WEEK_LANES && seg.col <= c && c < seg.col + seg.span).length);
      out.set(first, { segments, lanes: taken.length, more });
    }
    return out;
  });
  /** Whether the calendar's dates can be set here: a date property's can, a created time's can't. */
  const calendarEditable = $derived(dateProp?.kind.type === "date");
  /** The day of the card a drag began on: a range has a card on each of its days. */
  let grabbedDay: string | null = null;
  async function dropOnDay(id: string, drop: Drop) {
    if (!dateProp || !calendarEditable) return;
    const row = allRows.find((r) => r.id === id);
    const c = row ? cellOf(row, dateProp.id) : undefined;
    const old = c?.value?.type === "date" ? c.value.value : null;
    const day = drop.target;
    // A range grabbed by its third day and dropped a day later moves a day, not three: the
    // day under the pointer stays under it.
    const from = grabbedDay ?? old?.start.slice(0, 10) ?? day;
    grabbedDay = null;
    const value: DateValue = old ? movedTo(old, addDays(old.start.slice(0, 10), daysBetween(from, day))) : { start: day, end: null };
    if (old && value.start === old.start) return;
    await setCell(id as PageId, dateProp.id, { type: "date", value });
  }
  /** The files property a gallery's cards take their cover from, when the view names one. */
  const coverProp = $derived(view?.cover.type === "property" ? schema?.properties.find((p) => p.id === (view.cover as { property: string }).property && p.kind.type === "files") : undefined);
  const IMAGE = /\.(png|jpe?g|gif|webp|avif|svg|bmp|heic|heif)$/i;
  /** Pictures a browser shows from a link: not HEIC, which only a stored file can be shown as
   *  (turned into JPEG, editor/attachments.ts). */
  const LINKED_IMAGE = /\.(png|jpe?g|gif|webp|avif|svg|bmp)$/i;
  /** The first picture in a row's cover property: a stored one, or a link to one. */
  function coverFile(r: RowView): { blob: string; mime: string } | { url: string } | null {
    const v = coverProp && cellOf(r, coverProp.id)?.value;
    if (v?.type !== "files") return null;
    const f = v.value.find((x) => (x.blob ? IMAGE.test(x.name) : !!x.url && (LINKED_IMAGE.test(x.name) || LINKED_IMAGE.test(x.url.split("?")[0]!))));
    if (!f) return null;
    if (f.blob) {
      const ext = IMAGE.exec(f.name)?.[1]?.toLowerCase() ?? "png";
      return { blob: f.blob, mime: `image/${ext === "jpg" ? "jpeg" : ext === "svg" ? "svg+xml" : ext}` };
    }
    return f.url ? { url: f.url } : null;
  }
  /** Whether any card of a gallery has a cover: with none, the cards are their text alone
   *  rather than each under an empty strip. */
  const anyCover = $derived(!view?.hideCover && (coverProp ? allRows.some((r) => !!coverFile(r)) : allRows.some((r) => !!pageOf(r.id)?.cover)));
  const monthName = $derived(new Date(`${month}-01T00:00`).toLocaleDateString(locale(), { month: "long", year: "numeric" }));
  const today = $derived(todayIso());

  // ---- Filter and sorts ----
  /** What a worked-out property gives, from the first row that has a value: a formula that
   *  gives a number is filtered as one. */
  function computedKind(p: PropertyDef): Computed | undefined {
    for (const g of result?.groups ?? [])
      for (const r of g.rows) {
        const c = cellOf(r, p.id)?.computed;
        if (!c || c.type === "empty") continue;
        const kind = c.type === "number" ? "number" : c.type === "date" ? "date" : c.type === "bool" ? "checkbox" : "text";
        seenKinds.set(p.id, kind);
        return kind;
      }
    // A filter that hides every row leaves none to tell by: what it gave last time.
    return seenKinds.get(p.id);
  }
  /** What each worked-out property gave, the last time a row showed it. */
  const seenKinds = new Map<string, Computed>();
  /** Everyone a person rule can name: who can open the database, then anyone else its rows
   *  name (an agent, someone from an import). */
  const filterPeople = $derived.by((): FilterPerson[] => {
    const out: FilterPerson[] = (directory?.people ?? []).map((c) => ({ person: c.person, you: c.you }));
    const add = (p: Person) => {
      if (!out.some((x) => samePerson(x.person.id, p.id) || (!!p.email && samePerson(x.person.id, p.email)))) out.push({ person: who(p), you: false });
    };
    for (const g of result?.groups ?? [])
      for (const r of g.rows)
        for (const c of r.cells) {
          if (c.value?.type === "people") c.value.value.forEach(add);
          if (c.computed?.type === "person") add(c.computed.value);
        }
    return out;
  });
  const ctx = $derived.by((): FilterContext => {
    const properties = schema?.properties ?? [];
    const people = filterPeople;
    return {
      properties,
      people,
      property: (id) => properties.find((p) => p.id === id),
      person: (id) => people.find((c) => samePerson(c.person.id, id))?.person,
      me: () => people.find((c) => c.you)?.person,
      page: (id) => byPage.get(id as PageId)?.title,
      kind: (p) => filterKind(p, p && (p.kind.type === "formula" || p.kind.type === "rollup") ? computedKind(p) : undefined),
      rows: (db) => (byPage.get(db as PageId)?.children ?? []).map((id) => ({ id, title: byPage.get(id)?.title ?? "" })),
    };
  });
  const rules = $derived(rulesOf(view?.filter ?? null));
  const filterCount = $derived(rules.rules.length);
  /** Rules joined by "or", or one that's a group, read as one thing: a single pill, as Notion's. */
  const onePill = $derived(rules.rules.length > 1 && rules.join === "or");
  /** A filter or sorts changed: saved into the view, or on a locked database, shown here only. */
  function changeView(change: Partial<ViewAdjust>) {
    if (!locked) return void patchView(change);
    if (!result) return;
    const v = $state.snapshot(result.view) as View;
    adjust = { filter: v.filter, sorts: v.sorts, ...change };
    result = { ...result, view: { ...v, ...adjust } };
    void load();
  }
  const setFilter = (filter: Filter | null) => changeView({ filter });
  const setSorts = (sorts: ViewSort[]) => changeView({ sorts });

  /** A rule's pill, once it's drawn. */
  const pillOf = (i: number) => rulesBar?.querySelector<HTMLElement>(`[data-rule="${i}"]`) ?? null;

  /** A property picked for a new rule: the rule is added, and opens for its value. */
  async function addRule(id: string) {
    const p = ctx.property(id);
    if (!p || !view) return;
    const list: Rule[] = [...rules.rules, newRule(p, ctx.kind(p))];
    setFilter(filterOf({ join: rules.join, rules: list }));
    await tick();
    const pill = onePill ? null : pillOf(list.length - 1);
    closeAll();
    if (pill) filtering = { anchor: pill, only: list.length - 1 };
    else if (filterButton) filtering = { anchor: filterButton, only: null };
  }

  /** The properties the list offers: any for a filter, those not sorted by yet for a sort. */
  const pickable = $derived((schema?.properties ?? []).filter((p) => picking?.what !== "sort" || !view?.sorts.some((x) => x.property === p.id)));
  /** What the list open now is for: it has closed by the time its pick arrives. */
  let pickingFor: "filter" | "sort" = "filter";
  $effect(() => {
    if (picking) pickingFor = picking.what;
  });
  function picked(id: string) {
    // A text or number rule opens on its field: on a phone, the keyboard comes up with this tap.
    const kind = ctx.kind(ctx.property(id));
    if (pickingFor === "filter" && touch && (kind === "text" || kind === "number")) holdKeyboard();
    if (pickingFor === "filter") void addRule(id);
    else setSorts([...(view?.sorts ?? []), { property: id, descending: false }]);
  }

  /** Whether what `anchor` opens is open: pressing it again closes it, as a menu's button does. */
  const openFrom = (anchor: HTMLElement) => filtering?.anchor === anchor || sorting === anchor || picking?.anchor === anchor || settings?.anchor === anchor;
  function closeAll() {
    filtering = null;
    sorting = null;
    picking = null;
    settings = null;
  }
  /** Opens what a control opens, or closes it if that's what is open. */
  function toggle(anchor: HTMLElement, open: () => void) {
    const was = openFrom(anchor);
    closeAll();
    if (was) return;
    // A pill partly scrolled out of its row comes into it, as what it opens lines up with it.
    if (anchor.closest(".db-rules")) anchor.scrollIntoView({ inline: "nearest", block: "nearest" });
    open();
  }
  /** The filter: its rules, or with none yet, the properties to filter by. */
  function openFilter(anchor: HTMLElement) {
    toggle(anchor, () => {
      if (filterCount === 0) picking = { anchor, what: "filter" };
      else filtering = { anchor, only: null };
    });
  }
  function openSort(anchor: HTMLElement) {
    toggle(anchor, () => {
      if (!view?.sorts.length) picking = { anchor, what: "sort" };
      else sorting = anchor;
    });
  }
  function openSettings(anchor: HTMLElement, section: "root" | "layout" | "properties" | "group" = "root") {
    toggle(anchor, () => (settings = { anchor, section }));
  }
  const sortLabel = $derived.by(() => {
    const sorts = view?.sorts ?? [];
    const first = sorts[0] && ctx.property(sorts[0].property);
    return sorts.length === 1 && first ? first.name : plural(sorts.length, "{n} sort", "{n} sorts");
  });
  /** Whether a filter or a search has left no row to show. */
  const nothing = $derived(!!result && allRows.length === 0 && (result.shown < result.total || search.trim() !== ""));
  /** Whether anything hides rows: the filter, or the search. */
  const narrowed = $derived(!!result && (result.shown < result.total || search.trim() !== ""));
</script>

{#snippet pickBox(r: RowView)}
  <!-- A card's or a list row's checkbox: in its corner, or the margin beside a list row. -->
  <input
    type="checkbox"
    class="checkbox row-check pick-box"
    aria-label={t("Select “{title}”", { title: r.title || t("Untitled") })}
    checked={ticked.has(r.id)}
    onclick={(e) => (e.stopPropagation(), togglePicked(r.id, e.shiftKey), (e.currentTarget.checked = ticked.has(r.id)))}
    onkeydown={(e) => e.key === "Enter" && e.stopPropagation()}
  />
{/snippet}

{#snippet title(row: RowView, icon = true)}
  {#if icon && pageOf(row.id)?.icon}
    <span class="row-named"
      ><PageIcon icon={pageOf(row.id)?.icon} fallback={null} size={16} class="row-icon" /><span class="row-title">{row.title || t("Untitled")}</span
      ></span
    >
  {:else}
    <span class="row-title">{row.title || t("Untitled")}</span>
  {/if}
{/snippet}

{#snippet props(row: RowView, compact: boolean)}
  {#each extra as p (p.id)}
    {@const c = cellOf(row, p.id)}
    {#if c && (c.value?.type === "checkbox" || hasValue(p, c))}
      <!-- Which property a value is: on a hover, and beside a checkbox, which says nothing alone. -->
      <div class="card-prop" class:compact data-type={p.kind.type} title={p.name}>
        <CellValue prop={p} cell={c} {onopen} onweb={openLink} {who} wrap={!compact} max={p.kind.type === "people" ? 2 : Infinity} ontoggle={p.kind.type === "checkbox" ? (v) => setCell(row.id, p.id, { type: "checkbox", value: v }) : undefined} />
        {#if p.kind.type === "checkbox"}<span class="card-prop-name">{p.name}</span>{/if}
      </div>
    {/if}
  {/each}
{/snippet}

<!-- A group's head, the same in every layout: what its rows have, drawn as a cell draws it (a
     status as its pill, a person by their initial, a tag as its chip, anything else in words),
     and how many rows. -->
<!-- Nothing left to show: said, with the way back, rather than empty rows. -->
{#snippet none()}
  <div class="db-none" role="status">
    <p>{search.trim() ? t("No rows match “{query}”.", { query: search.trim() }) : t("No rows match this view's filter.")}</p>
    {#if search.trim()}
      <button class="btn small" onclick={() => ((search = ""), (searching = false))}>{t("Clear search")}</button>
    {:else}
      <button class="btn small" onclick={() => setFilter(null)}>{t("Delete filter")}</button>
    {/if}
  </div>
{/snippet}

{#snippet fold(g: RowGroup)}
  <button
    class="icon-btn group-fold"
    aria-expanded={!folded(g)}
    aria-label={folded(g) ? t("Expand {name}", { name: groupName(g) }) : t("Collapse {name}", { name: groupName(g) })}
    onclick={() => toggleFold(g)}><Icon name={folded(g) ? "chevron-right" : "chevron-down"} size={14} /></button
  >
{/snippet}

{#snippet groupHead(g: RowGroup)}
  {@const by = groupProp}
  {@const type = by?.kind.type}
  {#if g.key === ""}
    <span class="group-name none">{by ? t("No {name}", { name: by.name }) : t("No value")}</span>
  {:else if type === "status"}
    <span class="chip status-chip tag-{g.color}"><span class="status-dot" aria-hidden="true"></span>{g.label}</span>
  {:else if type === "select" || type === "multiSelect"}
    <span class="chip tag-{g.color}">{g.label}</span>
  {:else if g.value?.type === "people" && g.value.value[0]}
    {@const person = who(g.value.value[0])}
    <span class="group-name"><span class="person-avatar" aria-hidden="true">{(person.name || person.email || "?").trim()[0]?.toUpperCase()}</span><span class="group-label">{person.name || person.email}</span></span>
  {:else if type === "checkbox"}
    <span class="group-name">{g.key === "true" ? t("Checked") : t("Unchecked")}</span>
  {:else}
    <span class="group-name" title={g.label}><span class="group-label">{g.label}</span></span>
  {/if}
  <span class="board-count">{g.rows.length}</span>
{/snippet}

<section class="database" class:inline class:picking={ticked.size > 0} bind:this={section} onpointerdown={bandDown} aria-label={schema?.title || t("Database")}>
  {#if inline && schema}
    <button class="db-inline-title" onclick={() => onopen(database)}><Icon name="table-properties" size={16} />{schema.title || t("Untitled")}</button>
  {/if}
  <div class="db-bar">
    <!-- svelte-ignore a11y_interactive_supports_focus -->
    <div class="db-tabs" role="tablist" aria-label={t("Views")} onkeydown={tabKey} bind:this={tabsEl}>
      {#each schema?.views ?? [] as v (v.id)}
        <!-- The open view's tab opens its settings, as in Notion. -->
        <button
          role="tab"
          class="db-tab"
          aria-selected={v.id === view?.id}
          tabindex={v.id === view?.id ? 0 : -1}
          aria-haspopup={v.id === view?.id && !locked ? "dialog" : undefined}
          onclick={(e) => (v.id === view?.id ? !locked && openSettings(e.currentTarget) : showView(v.id))}
        >
          <Icon name={LAYOUTS.find((l) => l.layout === v.layout)?.icon ?? "table"} size={14} /><span class="db-tab-name">{v.name}</span>
        </button>
      {/each}
      {#if !locked}
        <button class="icon-btn db-add-view" aria-label={t("Add a view")} title={t("Add a view")} aria-haspopup="menu" aria-expanded={!!addingView} onclick={(e) => (addingView = addingView ? null : e.currentTarget)}
          ><Icon name="plus" size={14} /></button
        >
      {/if}
    </div>
    <div class="db-tools">
      {#if searching}
        <input
          bind:this={searchField}
          class="db-search"
          type="search"
          placeholder={t("Search…")}
          aria-label={t("Search this database")}
          autocomplete="off"
          autocorrect="off"
          autocapitalize="off"
          spellcheck="false"
          bind:value={search}
          onkeydown={(e) => e.key === "Escape" && ((search = ""), (searching = false))}
          onblur={() => search.trim() === "" && (searching = false)}
        />
      {:else}
        <button class="icon-btn" aria-label={t("Search")} title={t("Search")} onclick={startSearch}><Icon name="search" size={16} /></button>
      {/if}
      <button
        bind:this={filterButton}
        class="icon-btn"
        class:active={filterCount > 0}
        aria-label={t("Filter")}
        aria-haspopup="dialog"
        aria-expanded={(!!filtering && filtering.anchor === filterButton) || (!!picking && picking.anchor === filterButton)}
        title={t("Filter")}
        onclick={(e) => openFilter(e.currentTarget)}><Icon name="list-filter" size={16} /></button
      >
      <button
        bind:this={sortButton}
        class="icon-btn"
        class:active={!!view?.sorts.length}
        aria-label={t("Sort")}
        aria-haspopup="dialog"
        aria-expanded={sorting === sortButton || (!!picking && picking.anchor === sortButton)}
        title={t("Sort")}
        onclick={(e) => openSort(e.currentTarget)}><Icon name="arrow-up-down" size={16} /></button
      >
      <button
        bind:this={settingsButton}
        class="icon-btn"
        aria-label={t("View settings")}
        aria-haspopup="dialog"
        aria-expanded={!!settings && settings.anchor === settingsButton}
        title={locked ? t("The database is locked") : t("View settings")}
        disabled={locked}
        onclick={(e) => openSettings(e.currentTarget)}
        ><Icon name="sliders-horizontal" size={16} /></button
      >
      {#if inline}
        <button class="icon-btn" aria-label={t("Open as full page")} title={t("Open as full page")} onclick={() => onopen(database)}
          ><Icon name="maximize-2" size={16} /></button
        >
      {/if}
      <button class="btn small primary db-new" onclick={() => newRow()}><Icon name="plus" size={14} />{t("New")}</button>
    </div>
  </div>
  {#if view && (filterCount > 0 || view.sorts.length > 0 || adjust)}
    <!-- What narrows and orders the view, said where the rows are: a pill for the sorts and one
         for each rule of the filter, each opening what it says. -->
    <div class="db-rules" role="group" aria-label={t("Filter and sort")} bind:this={rulesBar}>
      {#if view.sorts.length}
        <button class="rule-pill set" aria-haspopup="dialog" aria-expanded={!!sorting && sorting !== sortButton} onclick={(e) => ((anchor) => toggle(anchor, () => (sorting = anchor)))(e.currentTarget)}>
          <Icon name={view.sorts.length === 1 ? (view.sorts[0]!.descending ? "arrow-down" : "arrow-up") : "arrow-up-down"} size={14} /><span class="rule-pill-text">{sortLabel}</span><Icon name="chevron-down" size={12} />
        </button>
      {/if}
      {#if onePill}
        <button class="rule-pill set" aria-haspopup="dialog" aria-expanded={!!filtering && filtering.anchor !== filterButton} onclick={(e) => ((anchor) => toggle(anchor, () => (filtering = { anchor, only: null })))(e.currentTarget)}>
          <Icon name="list-filter" size={14} /><span class="rule-pill-text">{plural(filterCount, "{n} rule", "{n} rules")}</span><Icon name="chevron-down" size={12} />
        </button>
      {:else}
        {#each rules.rules as rule, i (i)}
          {@const p = rule.type === "group" ? undefined : ctx.property(rule.property)}
          {@const says = ruleSummary(rule, ctx)}
          <button
            class="rule-pill"
            class:set={complete(rule)}
            data-rule={i}
            aria-haspopup="dialog"
            aria-expanded={filtering?.only === i}
            onclick={(e) => ((anchor) => toggle(anchor, () => (filtering = rule.type === "group" && filterButton ? { anchor: filterButton, only: null } : { anchor, only: i })))(e.currentTarget)}
          >
            <Icon name={p ? kindIcon(p.kind) : "list-filter"} size={14} /><span class="rule-pill-text">{#if rule.type === "group"}{says}{:else}{p?.name ?? t("A deleted property")}{#if says}: <span class="rule-pill-value">{says}</span>{/if}{/if}</span><Icon name="chevron-down" size={12} />
          </button>
        {/each}
      {/if}
      <button class="rule-add" aria-label={t("Add a filter")} aria-haspopup="dialog" aria-expanded={!!picking && picking.what === "filter" && picking.anchor !== filterButton} onclick={(e) => ((anchor) => toggle(anchor, () => (picking = { anchor, what: "filter" })))(e.currentTarget)}
        ><Icon name="plus" size={14} />{t("Filter")}</button
      >
      {#if adjust}
        <!-- A locked database's filter and sorts aren't saved: said, with the way back, which
             stays in sight at the row's end on a phone as the pills scroll under it. -->
        <span class="rule-temp-group">
          <span class="rule-temp" title={t("The database is locked, so this filter and sort aren't saved.")}><Icon name="lock" size={12} />{t("Only for you")}</span>
          <button class="rule-add" onclick={resetAdjust}>{t("Reset")}</button>
        </span>
      {/if}
    </div>
  {/if}

  {#if !result}
    <p class="db-loading">{t("Loading…")}</p>
  {:else if view?.layout === "board" && !boardProp}
    <!-- A board's columns are a property's values: without one to group by there's no board. -->
    <div class="db-none" role="status">
      <p>{t("A board groups its cards by a property. Add a Status or Select property, or choose what to group by.")}</p>
      {#if !locked}
        <button class="btn small" onclick={(e) => openSettings(e.currentTarget, "group")}>{t("Group by…")}</button>
      {/if}
    </div>
  {:else if view?.layout === "board"}
    <div class="board" role="list" aria-label={t("Board")}>
      {#each groups as g (g.key)}
        <!-- A column folded away is a narrow strip of its name and count, and still takes a card
             dropped on it. -->
        <div class="board-col tint-{g.color}" class:folded={folded(g)} role="listitem" aria-label={groupName(g)} data-drop={g.key}>
          <div class="board-col-head">
            {@render fold(g)}
            {@render groupHead(g)}
            {#if !folded(g)}
              <span class="spacer"></span>
              <button class="icon-btn board-col-add" aria-label={t("New in {name}", { name: groupName(g) })} onclick={() => newRow(g)}><Icon name="plus" size={14} /></button>
            {/if}
          </div>
          {#if !folded(g)}
          {#each g.rows as r (r.id)}
            <div
              class="card"
              class:picked={ticked.has(r.id)}
              data-card={r.id}
              data-row={r.id}
              use:draggable={{ id: r.id, ondrop: dropCard, place: ordered, onhold: (node) => (selecting ? undefined : (rowMenu = { row: r, anchor: node })) }}
              oncontextmenu={(e) => contextMenu(e, r)}
              role="button"
              tabindex="0"
              onclick={(e) => openOrPick(e, r)}
              onkeydown={(e) => e.key === "Enter" && onopen(r.id)}
            >
              {#if gutter}{@render pickBox(r)}{/if}
              {@render title(r)}
              {@render props(r, false)}
            </div>
          {/each}
          <button class="board-new" onclick={() => newRow(g)}><Icon name="plus" size={14} />{t("New")}</button>
          {/if}
        </div>
      {/each}
    </div>
  {:else if view?.layout === "calendar"}
    {#if !dateProp}
      <p class="empty"><Icon name="calendar" size={28} />{t("A calendar needs a date property.")}</p>
    {:else}
      <div class="cal-head">
        <span class="cal-month">{monthName}</span>
        <button class="btn small ghost" onclick={() => (month = todayIso().slice(0, 7))}>{t("Today")}</button>
        <button class="icon-btn" aria-label={t("Previous month")} onclick={() => shiftMonth(-1)}><Icon name="chevron-left" /></button>
        <button class="icon-btn" aria-label={t("Next month")} onclick={() => shiftMonth(1)}><Icon name="chevron-right" /></button>
      </div>
      <!-- A filter or a search that leaves no row says so over the month, where it's seen, rather
           than under a grid of empty days. -->
      {#if nothing}{@render none()}{/if}
      <div class="cal-grid" role="group" aria-label={monthName}>
        <div class="cal-row cal-weekdays" aria-hidden="true">
          {#each weekdays as d (d)}<span>{d}</span>{/each}
        </div>
        {#each weeks as week (week[0])}
          {@const w = weekSegments.get(week[0]!)}
          {@const open = expanded.includes(week[0]!)}
          <!-- A week: its seven days, and over them its rows, each a bar from its first day to
               its last (cut at the week's ends), in as many lanes as they need. -->
          <div class="cal-row cal-week" style:--lanes={open ? Math.max(w?.lanes ?? 0, 1) : Math.min(Math.max(w?.lanes ?? 0, 1), WEEK_LANES)}>
            {#each week as day, c (day)}
              <div class="cal-day" class:other={!day.startsWith(month)} class:today={day === today} data-drop={day} style:grid-column={c + 1}>
                <div class="cal-day-head">
                  <span class="cal-day-num">{Number(day.slice(8))}</span>
                  {#if calendarEditable}
                    <button class="icon-btn cal-add" aria-label={t("New on {day}", { day })} onclick={() => newRow(null, [{ property: dateProp!.id, value: { type: "date", value: { start: day, end: null } } }])}
                      ><Icon name="plus" size={12} /></button
                    >
                  {/if}
                </div>
                {#if !open && w?.more[c]}
                  <!-- A busy week shows its first lanes, and each day how many more it has. -->
                  <button class="cal-more" aria-expanded="false" onclick={() => (expanded = [...expanded, week[0]!])}>{plural(w.more[c]!, "{n} more", "{n} more")}</button>
                {/if}
              </div>
            {/each}
            {#each (w?.segments ?? []).filter((s) => open || s.lane < WEEK_LANES) as s (s.row.id)}
              {@const time = s.starts ? cardTime(s.value, week[s.col]!) : null}
              <div
                class="cal-card"
                class:from-before={!s.starts}
                class:goes-on={!s.ends}
                style:grid-column="{s.col + 1} / span {s.span}"
                style:grid-row={s.lane + 2}
                data-card={s.row.id}
                use:draggable={{ id: s.row.id, ondrop: dropOnDay, disabled: !calendarEditable }}
                onpointerdown={(e) => {
                  // The day under the pointer, of the days the bar covers.
                  const box = e.currentTarget.getBoundingClientRect();
                  const at = Math.min(s.span - 1, Math.max(0, Math.floor((e.clientX - box.left) / (box.width / s.span))));
                  grabbedDay = week[s.col + at] ?? null;
                }}
                role="button"
                tabindex="0"
                aria-label={t("{name}: {value}", { name: s.row.title || t("Untitled"), value: showDate(s.value) })}
                title={showDate(s.value)}
                oncontextmenu={(e) => contextMenu(e, s.row)}
                onclick={() => onopen(s.row.id)}
                onkeydown={(e) => e.key === "Enter" && onopen(s.row.id)}
              >
                <span class="cal-card-title">{s.row.title || t("Untitled")}</span>
                {#if time}<span class="cal-card-time">{time}</span>{/if}
              </div>
            {/each}
            {#if open && (w?.lanes ?? 0) > WEEK_LANES}
              <button class="cal-more cal-fewer" aria-expanded="true" style:grid-row={(w?.lanes ?? 0) + 2} onclick={() => (expanded = expanded.filter((d) => d !== week[0]))}>{t("Show fewer")}</button>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  {:else if view?.layout === "list"}
    {#each groups as g (g.key)}
      {#if grouped}<div class="db-group-head">{@render fold(g)}{@render groupHead(g)}</div>{/if}
      {#if !folded(g)}
      <ul class="db-list">
        {#each g.rows as r (r.id)}
          <li class="db-list-item" class:picked={ticked.has(r.id)} data-row={r.id}>
            {#if gutter}{@render pickBox(r)}{/if}
            <button class="db-list-row" onclick={(e) => openOrPick(e, r)} oncontextmenu={(e) => contextMenu(e, r)} use:holdForMenu={r}>
              <PageIcon icon={pageOf(r.id)?.icon} size={16} />{@render title(r, false)}<span class="db-list-props">{@render props(r, true)}</span>
            </button>
          </li>
        {/each}
      </ul>
      <!-- Under each group when the list is grouped, so a new row lands in the group it was added to. -->
      {#if grouped}<button class="db-new-row" onclick={() => newRow(g)}><Icon name="plus" size={14} />{t("New")}</button>{/if}
      {/if}
    {/each}
    {#if !grouped}<button class="db-new-row" onclick={() => newRow()}><Icon name="plus" size={14} />{t("New")}</button>{/if}
  {:else if view?.layout === "gallery"}
    {#each groups as g (g.key)}
      {#if grouped}<div class="db-group-head">{@render fold(g)}{@render groupHead(g)}</div>{/if}
      {#if !folded(g)}
      <div class="gallery size-{view.cardSize ?? "medium"}" class:plain={!anyCover}>
        {#each g.rows as r (r.id)}
          {@const look = coverProp ? undefined : pageOf(r.id)}
          {@const file = coverFile(r)}
          <div
            class="card gallery-card"
            class:picked={ticked.has(r.id)}
            data-row={r.id}
            role="button"
            tabindex="0"
            onclick={(e) => openOrPick(e, r)}
            onkeydown={(e) => e.key === "Enter" && onopen(r.id)}
            oncontextmenu={(e) => contextMenu(e, r)}
            use:holdForMenu={r}
          >
            {#if gutter}{@render pickBox(r)}{/if}
            <div
              class="gallery-cover"
              class:has-cover={!!look?.cover}
              style:background={look?.cover?.image.type === "gradient" ? gradientCss(look.cover.image.name) : null}
              aria-hidden="true"
            >
              {#if look?.cover?.image.type === "image"}
                {#await attachmentUrl(look.cover.image.file.blob, look.cover.image.file.mime) then url}
                  <img class="gallery-cover-image" src={url} alt="" style:object-position="50% {look.cover.position}%" />
                {/await}
              {/if}
              {#if file && "blob" in file}
                {#await attachmentUrl(file.blob, file.mime) then url}
                  <img class="gallery-cover-image" src={url} alt="" />
                {/await}
              {:else if file}
                <img class="gallery-cover-image" src={file.url} alt="" loading="lazy" referrerpolicy="no-referrer" />
              {/if}
              {#if !look?.cover && !file && !pageOf(r.id)?.icon}<PageIcon icon={null} size={28} />{/if}
            </div>
            <div class="gallery-body">
              {@render title(r)}
              {@render props(r, false)}
            </div>
          </div>
        {/each}
        <button class="gallery-new" onclick={() => newRow(g)}><Icon name="plus" size={16} />{t("New")}</button>
      </div>
      {/if}
    {/each}
  {:else}
    <div class="table-scroll" class:gutter>
      <table class="db-table" class:resizing={!!sizing} class:picking={ticked.size > 0} style:min-width="{tableWidth}px">
        <colgroup>
          {#if gutter}<col class="pick-col" style:width="{PICK_COL}px" />{/if}
          {#each shown as p (p.id)}
            <col style:width="{widthOf(p)}px" />
          {/each}
          <col />
        </colgroup>
        <thead>
          <tr>
            {#if gutter}
              <th class="row-pick">
                <span class="row-pick-tools">
                  <input type="checkbox" class="checkbox row-check" aria-label={t("Select all")} checked={allPicked} indeterminate={ticked.size > 0 && !allPicked} disabled={!viewRows.length} onchange={(e) => (pickAll(), (e.currentTarget.checked = allPicked), (e.currentTarget.indeterminate = ticked.size > 0 && !allPicked))} />
                </span>
              </th>
            {/if}
            {#each shown as p (p.id)}
              <th>
                <button class="th-btn" disabled={locked} onclick={(e) => (propForm = { prop: p, anchor: e.currentTarget, column: true })}
                  ><Icon name={kindIcon(p.kind)} size={14} /><span class="th-name">{p.name}</span>{#if wrapOf(p)}<span class="th-wrap" title={t("Wraps its cells")}><Icon name="wrap-text" size={12} /></span>{/if}</button
                >
                {#if !locked}
                  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
                  <div
                    class="col-resize"
                    class:active={sizing?.id === p.id}
                    role="separator"
                    aria-orientation="vertical"
                    aria-label={t("Resize {name}", { name: p.name })}
                    aria-valuenow={widthOf(p)}
                    aria-valuemin={MIN_COLUMN}
                    aria-valuemax={MAX_COLUMN}
                    tabindex="0"
                    onpointerdown={(e) => startResize(e, p)}
                    onkeydown={(e) => resizeKey(e, p)}
                  ></div>
                {/if}
              </th>
            {/each}
            <th class="th-add">
              {#if !locked}<button class="icon-btn" aria-label={t("Add a property")} onclick={(e) => (propForm = { prop: null, anchor: e.currentTarget })}><Icon name="plus" size={14} /></button>{/if}
            </th>
          </tr>
        </thead>
        {#each groups as g (g.key)}
          <tbody data-drop={g.key}>
            {#if grouped}
              <tr class="group-row">{#if gutter}<td class="row-pick"></td>{/if}<td colspan={shown.length + 1}><div class="db-group-head">{@render fold(g)}{@render groupHead(g)}</div></td></tr>
            {/if}
            {#if !folded(g)}
            {#each g.rows as r (r.id)}
              <tr
                data-card={r.id}
                data-row={r.id}
                class:picked={ticked.has(r.id)}
                oncontextmenu={(e) => contextMenu(e, r)}
                use:holdForMenu={r}
                onclickcapture={selecting
                  ? (e) => {
                      // A phone picking rows: a tap anywhere on a row ticks it, rather than editing it.
                      if ((e.target as HTMLElement).closest(".row-pick")) return;
                      e.preventDefault();
                      e.stopPropagation();
                      togglePicked(r.id);
                    }
                  : undefined}
              >
                {#if gutter}
                  <td class="row-pick">
                    <span class="row-pick-tools">
                      {#if !touch}
                        <!-- The row's handle: a click opens its menu, a drag moves it (where the
                             view keeps the order rows are put in). -->
                        <button
                          class="icon-btn row-handle"
                          aria-label={t("Row actions")}
                          title={ordered ? t("Drag to move, click for actions") : t("Row actions")}
                          aria-haspopup="menu"
                          aria-expanded={rowMenu?.row.id === r.id}
                          use:draggable={{ id: r.id, ondrop: dropCard, disabled: !ordered, source: () => document.querySelector<HTMLElement>(`.db-table tr[data-card="${r.id}"]`), label: r.title || t("Untitled"), place: true }}
                          onclick={(e) => (rowMenu = { row: r, anchor: e.currentTarget })}><Icon name="grip-vertical" size={14} /></button
                        >
                      {/if}
                      <input
                        type="checkbox"
                        class="checkbox row-check"
                        aria-label={t("Select “{title}”", { title: r.title || t("Untitled") })}
                        checked={ticked.has(r.id)}
                        onclick={(e) => (togglePicked(r.id, e.shiftKey), (e.currentTarget.checked = ticked.has(r.id)))}
                      />
                    </span>
                  </td>
                {/if}
                {#each shown as p (p.id)}
                  {@const c = cellOf(r, p.id)}
                  <td class:wrap={wrapOf(p)}>
                    {#if p.id === "title"}
                      <div class="title-cell">
                        <button class="cell-btn" data-no-hint onclick={(e) => (touch ? onopen(r.id) : editCell(r, p, e.currentTarget))}>{@render title(r)}</button>
                        <span class="row-tools">
                          <button class="btn small ghost open-row" onclick={() => onopen(r.id)}><Icon name="arrow-up-right" size={14} />{t("Open")}</button>
                        </span>
                      </div>
                    {:else}
                      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                      <div
                        class="cell-btn"
                        data-no-hint
                        role={opens(p, c) ? "button" : undefined}
                        tabindex={opens(p, c) ? 0 : undefined}
                        aria-label={opens(p, c) ? t("{name}: {value}", { name: p.name, value: c?.text || t("Empty") }) : undefined}
                        onclick={(e) => editCell(r, p, e.currentTarget)}
                        onkeydown={(e) => (e.key === "Enter" || e.key === " ") && e.target === e.currentTarget && (e.preventDefault(), editCell(r, p, e.currentTarget))}
                      >
                        <CellValue
                          prop={p}
                          cell={c}
                          {onopen}
                          onweb={openLink}
                          {who}
                          wrap={wrapOf(p)}
                          max={p.kind.type === "people" && !wrapOf(p) ? 2 : Infinity}
                          ontoggle={p.kind.type === "checkbox" ? (v) => setCell(r.id, p.id, { type: "checkbox", value: v }) : undefined}
                        />
                      </div>
                      {#if !touch}
                        <CellActions
                          prop={p}
                          cell={c}
                          onedit={editable(p)
                            ? (from) => {
                                const at = from.closest("td")?.querySelector<HTMLElement>(".cell-btn");
                                if (at) editCell(r, p, at);
                              }
                            : undefined}
                        />
                      {/if}
                    {/if}
                  </td>
                {/each}
                <td></td>
              </tr>
            {/each}
            <!-- In a table the rows' place says there are none, above its New. -->
            {#if nothing && !grouped}<tr class="none-row">{#if gutter}<td class="row-pick"></td>{/if}<td colspan={shown.length + 1}>{@render none()}</td></tr>{/if}
            <tr class="new-row">
              {#if gutter}<td class="row-pick"></td>{/if}
              <td colspan={shown.length + 1}><button class="db-new-row" onclick={() => newRow(grouped ? g : null)}><span class="db-new-label"><Icon name="plus" size={14} />{t("New")}</span></button></td>
            </tr>
            {/if}
          </tbody>
        {/each}
      </table>
    </div>
  {/if}
  <!-- Under a board's, a list's or a gallery's (empty) groups, and a grouped table's: an ungrouped
       table says it in its rows' place, a calendar over its month. -->
  {#if nothing && (view?.layout === "table" ? grouped : view?.layout !== "calendar")}{@render none()}{/if}
  {#if result && (result.shown < result.total || hiddenRows > 0)}
    <p class="db-foot">
      {#if result.shown < result.total}{plural(result.total, "{shown} of {n} shown", "{shown} of {n} shown", { shown: result.shown.toLocaleString(locale()) })}{/if}
      {#if hiddenRows > 0}
        <!-- Rows in groups the view hides are said, with the way to them. -->
        <button class="link-btn" disabled={locked} onclick={(e) => openSettings(e.currentTarget, "group")}>{plural(hiddenRows, "{n} in hidden groups", "{n} in hidden groups")}</button>
      {/if}
    </p>
  {/if}
</section>

{#if addingView}
  <Menu
    anchor={addingView}
    label={t("New view")}
    items={LAYOUTS.map((l) => ({ label: LAYOUT_NAMES[l.layout], icon: l.icon, run: () => void addView(l.layout) }))}
    onclose={() => ((addingView = null), void tick().then(showOpenTab))}
  />
{/if}
<svelte:window onkeydown={pickKey} />
{#if band}
  <div class="block-select-band" style:left="{band.x}px" style:top="{band.y}px" style:width="{band.w}px" style:height="{band.h}px"></div>
{/if}
{#if ticked.size && picksRows && !editing && !moving}
  <!-- The rows picked: how many, what's done to them, and Done (the blocks' own bar). Out of
       the way while what it opened (a value for them all, Move record) is open over it. -->
  <div class="block-pick-bar" role="toolbar" aria-label={t("Selected rows")}>
    <span class="block-pick-count">{plural(ticked.size, "{n} selected", "{n} selected")}</span>
    {#if undoSet}<button class="btn" onclick={() => void undoPicked()}>{t("Undo")}</button>{/if}
    <button class="btn" aria-haspopup="menu" aria-expanded={!!pickActions} onclick={(e) => (pickActions = e.currentTarget)}>{t("Actions")}</button>
    <button class="btn primary" onclick={clearPicked}>{t("Done")}</button>
  </div>
{/if}
{#if pickActions}
  <BlockMenu anchor={pickActions} title={plural(ticked.size, "{n} selected", "{n} selected")} items={pickedActions(pickActions)} onclose={() => (pickActions = null)} focus={!touch} side="below" label={t("Actions")} />
{/if}
{#if rowMenu}
  <BlockMenu anchor={rowMenu.anchor} title={t("Page")} items={rowActions(rowMenu.row, rowMenu.anchor)} onclose={() => (rowMenu = null)} focus={!touch} side="below" label={t("Row actions")} />
{/if}
{#if iconFor}
  <IconPicker
    {client}
    anchor={iconFor.anchor}
    icon={pageOf(iconFor.row.id)?.icon ?? null}
    label={t("Page icon")}
    removable
    onpick={(icon) => {
      const id = iconFor!.row.id;
      iconFor = null;
      void client.setPageIcon(id, icon).catch(onerror);
    }}
    onclose={() => (iconFor = null)}
    {onerror}
  />
{/if}
{#if moving}
  <MoveRecord
    records={moving.map((r) => ({ id: r.id, title: r.title }))}
    view={view?.name ?? ""}
    rows={viewRows.map((r) => ({ id: r.id, title: r.title }))}
    onmove={(before) => moveRecords(moving!.map((r) => r.id), before)}
    onclose={() => (moving = null)}
  />
{/if}
{#if editing && schema}
  <!-- An editor of its own for each cell: a click on another cell opens that cell's, afresh. -->
  {#key `${editing.row.id}/${editing.prop.id}`}
    <CellEditor
      {client}
      {schema}
      prop={editing.prop}
      row={editing.row}
      anchor={editing.anchor}
      also={editing.also}
      onclose={() => {
        const done = editing;
        editing = null;
        // Set on several rows: the bar offers their values back (unchanged ones put back as they were).
        if (done?.before) undoSet = { prop: done.prop.id, before: done.before };
        void load();
      }}
      {onerror}
      {onopen}
    />
  {/key}
{/if}
{#if propForm && schema}
  <PropertyForm
    {client}
    {schema}
    prop={propForm.prop}
    anchor={propForm.anchor}
    wrap={propForm.column && propForm.prop ? wrapOf(propForm.prop) : undefined}
    onwrap={propForm.column && propForm.prop ? (on) => void putColumn(propForm!.prop!.id, { wrap: on }) : undefined}
    {databases}
    onclose={() => (propForm = null)}
    {onerror}
    onsaved={() => void load()}
  />
{/if}
{#if settings && schema && view}
  {#await viewTools() then { ViewSettings }}
    {#if settings}
  <ViewSettings
    {schema}
    {view}
    groups={result?.groups ?? []}
    groupedBy={groupProp}
    anchor={settings.anchor}
    align={settings.anchor === settingsButton ? "end" : "start"}
    section={settings.section}
    onchange={(change) => void patchView(change)}
    onfilter={() => (closeAll(), filterButton && openFilter(filterButton))}
    onsort={() => (closeAll(), sortButton && openSort(sortButton))}
    onmove={moveView}
    onduplicate={duplicateView}
    ondelete={deleteView}
    onclose={() => (settings = null)}
  />
    {/if}
  {/await}
{/if}
{#if filtering && view}
  {#await viewTools() then { FilterPopover }}
    {#if filtering}
      <FilterPopover filter={view.filter} {ctx} anchor={filtering.anchor} align={filtering.anchor === filterButton ? "end" : "start"} only={filtering.only} onchange={setFilter} onclose={() => (filtering = null)} />
    {/if}
  {/await}
{/if}
{#if sorting && view}
  {#await viewTools() then { SortPopover }}
    {#if sorting}
      <SortPopover sorts={view.sorts} properties={schema?.properties ?? []} anchor={sorting} align={sorting === sortButton ? "end" : "start"} onchange={setSorts} onclose={() => (sorting = null)} />
    {/if}
  {/await}
{/if}
{#if picking && schema && view}
  <PickList
    anchor={picking.anchor}
    label={picking.what === "filter" ? t("Filter by") : t("Sort by")}
    searchLabel={picking.what === "filter" ? t("Filter by") : t("Sort by")}
    groups={[{ options: pickable.map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) })) }]}
    value=""
    onpick={picked}
    onclose={() => (picking = null)}
  />
{/if}
