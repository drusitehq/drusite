<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Editing one cell, in a popover by the cell: text, numbers and links in a field over the cell, as
  wide as the cell or wider and as tall as what's typed (as Notion's); options picked from a list
  (or made by typing a new name); dates with an optional time and end; people; the rows a relation
  links to; files, uploaded or by link. A worked-out value (a formula, an ID, a time) opens the
  same way, to be read in full.

  One family: a typed value's field as wide as its cell (200 at least), so it covers that cell
  and not its neighbour's; otherwise two widths (280, and 340 for people, pages and a date with
  a time); a head naming the property wherever the cell isn't right under the editor to say it (below the cell, and in a
  phone's sheet); every list a search field over rows a `--row` tall, lit by the arrows or the
  pointer, picked with Enter. What can't be kept (a number that isn't one) is said under the
  field instead of being saved as nothing.
-->
<script lang="ts">
  import { onDestroy, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { Cell, DateValue, PageIcon as RowIcon, PageId, PropertyDef, RowView, Schema, SelectOption, Value } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import MonthGrid from "../ui/MonthGrid.svelte";
  import Popover from "../ui/Popover.svelte";
  import { visibleBottom } from "../ui/floating";
  import Switch from "../ui/Switch.svelte";
  import { attachmentUrl } from "../../editor/attachments";
  import { openWebLink } from "../../editor/links";
  import PageIcon from "../page/PageIcon.svelte";
  import { type Picking, endsBeforeStart, formOf, moveStart, pickDay, setWithEnd, setWithTime, valueOf } from "./dates";
  import PeopleList from "./PeopleList.svelte";
  import { rowsOf } from "./people";
  import { t } from "../i18n/i18n";
  import { COLORS, PHONE, cellOf, editText, isEmail, keyboardReturn, kindIcon, parseTyped, phoneLink, shortId, todayIso, webAddress } from "./util";

  let {
    client,
    schema,
    prop,
    row,
    anchor,
    onclose,
    onerror,
    onopen,
    also = [],
    own,
  }: {
    client: CoreClient;
    /** The database's schema as it is now: an option made while the editor is open is in it. */
    schema: Schema;
    /** The property as it was when the editor opened. */
    prop: PropertyDef;
    row: RowView;
    anchor: HTMLElement;
    onclose: () => void;
    onerror: (e: unknown) => void;
    onopen?: (page: PageId) => void;
    /** Other rows picked with this one: they're set to what this cell is set to. */
    also?: PageId[];
    /**
     * Keeps a page's own property (Properties.svelte), which is no cell: its value (none for an
     * empty one, which stays on the page), and its options, answered with them as they are kept.
     */
    own?: {
      set: (value: Value | null) => Promise<void>;
      setOptions: (options: SelectOption[]) => Promise<SelectOption[]>;
    };
  } = $props();

  // The cell this editor was opened on. A host that keeps one editor and hands it the next cell
  // clicked (rather than making a new one) changes `row` and `prop` under it: what's typed here
  // is still this cell's, so it's written by these, never by the ones handed in since.
  // svelte-ignore state_referenced_locally
  const rowId = row.id;
  // svelte-ignore state_referenced_locally
  const others = [...also];
  // svelte-ignore state_referenced_locally
  const propId = prop.id;
  // svelte-ignore state_referenced_locally
  const cell: Cell | undefined = cellOf(row, prop.id);
  // svelte-ignore state_referenced_locally
  const kind = prop.kind;
  // svelte-ignore state_referenced_locally
  const original = kind.type === "title" ? row.title : editText(cell, kind);
  let text = $state(original);
  let query = $state("");
  let saving = false;
  /** Typed in a field over the cell (Notion's), rather than picked from a list below it. */
  const typed = kind.type === "title" || kind.type === "text" || kind.type === "number" || kind.type === "url" || kind.type === "email" || kind.type === "phone";
  /** Picked from a list of options (Notion's select menu, which opens over the cell). */
  const options = kind.type === "select" || kind.type === "multiSelect" || kind.type === "status";
  /** Worked out (a formula, a rollup, an ID, when and by whom), shown in full to be read. */
  const computed = ["formula", "rollup", "createdTime", "createdBy", "editedTime", "editedBy", "uniqueId"].includes(kind.type);
  /** Several lines: only text keeps a line break (Shift+Enter); the rest are one line, wrapped to show. */
  const lines = kind.type === "title" || kind.type === "text";
  const uid = `cell-${shortId()}`;

  /** A sheet from the bottom of a phone, where the cell isn't in sight to say what's edited. */
  const sheet = PHONE();
  /** A touch screen: a field isn't given the keyboard's focus where the phone's own picker would
   *  open over the editor (a date), and its keypad may lack keys a pointer's keyboard has. */
  const coarse = window.matchMedia?.("(pointer: coarse)").matches ?? false;
  /** Nothing hovers: a link's Edit button never shows, so a tap on the link opens this editor,
   *  which then has the link's Open in it (see CellValue). */
  const touch = window.matchMedia?.("(hover: none)").matches ?? false;
  /** Over the cell, as wide as it: the cell's own column says what's edited. */
  const cover = typed || computed || options;
  /** The property's name at the top, where nothing else says it. People have a head of their own. */
  const titled = kind.type !== "people" && (sheet || !cover);
  /** On a phone's keyboard Enter is the only way to a new line, so there it makes one in a text
   *  cell, and Done saves. */
  const enterBreaks = sheet && coarse && kind.type === "text";
  /** A number over a table's cell, which shows it on the right: typed there too, not jumping left. */
  // svelte-ignore state_referenced_locally
  const endAligned = kind.type === "number" && !!anchor.closest(".db-table");

  // The keyboard goes back to the cell when a key closed the editor.
  // svelte-ignore state_referenced_locally
  const focus = keyboardReturn(anchor);
  onMount(() => focus.watch());
  /** Closed, or taken down (the host opened another in its place). What was still being saved
   *  then has no editor left to close: `onclose` again would close the one opened since. */
  let gone = false;
  onDestroy(() => (gone = true));
  /** Closes it, once, leaving the keyboard's focus where it is. */
  function leave() {
    if (gone) return;
    gone = true;
    onclose();
  }
  function close() {
    if (gone) return;
    leave();
    focus.back();
  }
  // Handed another cell: everything here (the text, how it's read, where it sits) is the first
  // cell's and can't become the other's, so this one closes. A host that keys the editor by its
  // cell never gets here: it takes this one down and opens the next.
  $effect(() => {
    if (row.id !== rowId || prop.id !== propId) leave();
  });

  async function set(value: Value | null) {
    // Kept from before the wait: once taken down, the editor's own are no longer its to read.
    const failed = onerror;
    if (own) return own.set(value);
    try {
      await client.setCell(rowId, propId, value);
      for (const id of others) await client.setCell(id, propId, value);
    } catch (e) {
      failed(e);
    }
  }

  // ---- Typed values ----
  /** Why what's typed can't be kept, said under the field. */
  let invalid = $state<string | null>(null);
  const read = () => (lines ? text : text.replace(/[\r\n]+/g, " ").trim());

  /** The reason was said to someone leaving, and nothing has been pressed since. One tap away is
   *  told twice (a phone's sheet hears the press, then its backdrop the click): the second
   *  telling is the same leaving, not another. */
  let said = false;
  /** What's typed as a value, or why it isn't one. */
  function valueTyped(value: string): ReturnType<typeof parseTyped> {
    if (kind.type === "title") return { value: { type: "text", value } };
    return parseTyped(kind, value);
  }
  const pressed = () => (said = false);
  onMount(() => {
    // On the window, which hears a press before the popover (on the document) does.
    window.addEventListener("pointerdown", pressed, true);
    window.addEventListener("keydown", pressed, true);
    return () => {
      window.removeEventListener("pointerdown", pressed, true);
      window.removeEventListener("keydown", pressed, true);
    };
  });

  /** Saves what's typed (when it changed) and closes: Enter, Escape, Tab, or a click away, as
   *  in Notion, where nothing typed in a cell is lost by leaving it. What can't be read (letters
   *  in a number) isn't saved as an empty cell: the field stays, saying why. Leaving a second
   *  time (another press, not the rest of the same one) gives it up, and the cell keeps what it
   *  had. */
  async function commitText(leaving = false, back = true) {
    if (saving) return;
    const value = read();
    if (value !== original) {
      const typedValue = valueTyped(value);
      if (typedValue.error !== undefined) {
        if (leaving && said) return;
        if (!leaving || invalid === null) {
          invalid = typedValue.error;
          said = leaving;
          return;
        }
      } else {
        saving = true;
        await set(typedValue.value);
      }
    }
    if (back) close();
    else leave();
  }

  function textKey(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.isComposing && (lines ? !e.shiftKey && !enterBreaks : true)) {
      e.preventDefault();
      void commitText();
    } else if (e.key === "Tab") {
      const value = read();
      if (value !== original && valueTyped(value).error !== undefined) {
        e.preventDefault();
        void commitText();
        return;
      }
      // Tab saves and moves on: the focus goes back to the cell first, so the key's own step
      // takes it to the next cell (or the one before, with Shift).
      anchor.focus({ preventScroll: true });
      void commitText(false, false);
    }
  }

  let numberField = $state<HTMLInputElement | null>(null);
  /** A phone's number pad has no minus: the sign is changed with a button beside the field. */
  function flipSign() {
    const s = text.trim();
    text = /^[-−]/.test(s) ? s.slice(1) : `-${s}`;
    invalid = null;
    numberField?.focus({ preventScroll: true });
  }

  /** Where the value kept goes when it's opened: a web address, `mailto:` or `tel:`. */
  const opensTo = $derived.by(() => {
    const v = cell?.value;
    if (v?.type === "url") return webAddress(v.value);
    if (v?.type === "email") return isEmail(v.value) ? `mailto:${v.value.trim()}` : null;
    if (v?.type === "phone") return phoneLink(v.value);
    return null;
  });

  /** Over a table's cell, an editor taller than its row ends on the line under a row below, not
   *  partway down one with that row's text cut through under its edge: how tall `height` (from
   *  the cell's top) is, made that. (Rows can be taller than 34 px, wrapped, so each is measured.) */
  function toRowLine(height: number): number {
    const cell = sheet ? null : anchor.closest("td");
    if (!cell) return height;
    const top = cell.getBoundingClientRect().top;
    for (let r: Element | null = cell.parentElement; r; r = r.nextElementSibling) {
      const reach = Math.round(r.getBoundingClientRect().bottom - top);
      // A pixel's give: one line's 34.3 px is its row's 34.
      if (reach >= height - 1) return reach;
    }
    return height;
  }

  /** Why a value can't be kept, said under the field over a table's cell: the field and it end on
   *  a row's line too, the room shared above and below its words. */
  function onRowLine(node: HTMLElement) {
    const box = node.closest<HTMLElement>(".db-cover");
    if (!box || !anchor.closest("td")) return;
    const fit = () => {
      node.style.paddingBlock = "";
      const reach = node.getBoundingClientRect().bottom - box.getBoundingClientRect().top;
      const extra = toRowLine(reach) - reach;
      if (extra > 0) node.style.paddingBlock = `calc(var(--space-1) + ${extra / 2}px)`;
    };
    fit();
    // Once the popover is where it shows.
    const frame = requestAnimationFrame(fit);
    return { destroy: () => cancelAnimationFrame(frame) };
  }

  /** An option list over a table's cell ends on a row's line, as a field over one does (DESIGN
   *  §7.11): not partway down a row, with a sliver of that row's chip under the card's corner.
   *  The room that takes is left under its last option, and made again whenever the card's
   *  height changes (typing filters the list, a chip chosen wraps the head). Measured from its
   *  layout (its `top` and height), not its box on screen, which is smaller while it scales in.
   *  Not when it doesn't start on its cell's top (moved up to fit the window), nor when the room
   *  would take it past the window's foot: placed again, it would move up, and lose the room. */
  function listOnRowLine(node: HTMLElement) {
    const box = node.closest<HTMLElement>(".db-cover");
    const cell = sheet ? null : anchor.closest("td");
    if (!box || !cell) return;
    const fit = () => {
      node.style.marginBottom = "";
      const top = parseFloat(box.style.top);
      if (!Number.isFinite(top) || Math.abs(top - anchor.getBoundingClientRect().top) > 1) return;
      const bottom = top + box.offsetHeight;
      const reach = bottom - cell.getBoundingClientRect().top;
      const extra = toRowLine(reach) - reach;
      if (extra > 0 && bottom + extra <= visibleBottom() - 8) node.style.marginBottom = `${extra}px`;
    };
    // A frame later each time, once the popover is placed for its new height (and so the room
    // made isn't another resize in the same frame).
    let frame = requestAnimationFrame(fit);
    const resized = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    });
    resized.observe(box);
    return {
      destroy() {
        resized.disconnect();
        cancelAnimationFrame(frame);
      },
    };
  }

  /** A field as tall as its text, up to half the window; past that it scrolls. The caret starts
   *  at the end, where Notion puts it. */
  function grow(node: HTMLTextAreaElement) {
    let gone = false;
    const fit = () => {
      // A frame asked for before the editor closed: the cell it was of may be gone with it.
      if (gone) return;
      node.style.height = "auto";
      const max = Math.max(120, Math.round(window.innerHeight * 0.5));
      // Its text and padding, and its border if it has one: one line is the field's own height.
      const height = node.scrollHeight + node.offsetHeight - node.clientHeight;
      node.style.height = `${Math.min(toRowLine(height), max)}px`;
      node.style.overflowY = height > max ? "auto" : "hidden";
    };
    const end = () => node.setSelectionRange(node.value.length, node.value.length);
    fit();
    end();
    // Once it's where it shows (the popover moves to the page's end, or opens as a sheet).
    const placed = requestAnimationFrame(fit);
    node.addEventListener("input", fit);
    node.addEventListener("focus", end, { once: true });
    // Narrower or wider (the popover placed, the window resized), its lines change: fitted again,
    // a frame later, so its own new height isn't another resize in the same frame.
    let width = node.clientWidth;
    let frame = 0;
    const resized = new ResizeObserver(() => {
      if (node.clientWidth === width && node.clientHeight > 2) return;
      width = node.clientWidth;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    });
    resized.observe(node);
    return {
      destroy() {
        gone = true;
        node.removeEventListener("input", fit);
        resized.disconnect();
        cancelAnimationFrame(placed);
        cancelAnimationFrame(frame);
      },
    };
  }

  // ---- Options ----
  /** The property as the schema has it now. The one the editor opened with is a copy from then:
   *  writing its options back would take away any made since (here, or on another device). */
  const live = $derived(schema.properties.find((p) => p.id === prop.id) ?? prop);
  /** Options made here that the schema handed in hasn't caught up with yet. */
  let made = $state<SelectOption[]>([]);
  const all = $derived([...live.options, ...made.filter((m) => !live.options.some((o) => o.id === m.id))]);
  const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

  const chosen = $derived.by(() => {
    const v = cell?.value;
    if (v?.type === "multiSelect") return v.value;
    if (v?.type === "select" || v?.type === "status") return [v.value];
    return [] as string[];
  });
  let picked = $state<string[]>([]);
  $effect(() => {
    picked = chosen;
  });
  const shown = $derived(all.filter((o) => o.name.toLowerCase().includes(query.trim().toLowerCase())));
  const exact = $derived(all.some((o) => same(o.name, query)));

  function optionValue(ids: string[]): Value | null {
    if (kind.type === "multiSelect") return ids.length ? { type: "multiSelect", value: ids } : null;
    const id = ids[0];
    if (!id) return null;
    return kind.type === "status" ? { type: "status", value: id } : { type: "select", value: id };
  }

  async function pick(o: SelectOption) {
    if (kind.type === "multiSelect") {
      picked = picked.includes(o.id) ? picked.filter((x) => x !== o.id) : [...picked, o.id];
      query = "";
      await set(optionValue(picked));
    } else {
      // A select's chosen option picked again takes it off; a status always has one.
      if (picked[0] !== o.id) await set(optionValue([o.id]));
      else if (kind.type === "select") await set(null);
      close();
    }
  }

  /** The option being made, if one is: the next waits for it rather than being dropped (a
   *  name typed and entered while the one before is still being saved is still made). */
  let making: Promise<void> = Promise.resolve();
  function createOption(): Promise<void> {
    const next = making.then(makeOption);
    making = next.catch(() => {});
    return next;
  }
  async function makeOption() {
    const name = query.trim();
    if (!name) return;
    // A name that's there already is that option, not a second one.
    const there = all.find((o) => same(o.name, name));
    if (there) return pick(there);
    const o: SelectOption = {
      id: shortId(),
      name,
      color: COLORS[(all.length + 1) % COLORS.length]!,
      group: kind.type === "status" ? "toDo" : null,
      position: Math.max(-1, ...all.map((x) => x.position)) + 1,
    };
    try {
      // Every option there is now goes back with the new one: the core drops any left out.
      let kept = o;
      if (own) {
        // It gets its ID when it's kept.
        const now = await own.setOptions($state.snapshot([...all, { ...o, id: "" }]) as SelectOption[]);
        kept = now.find((x) => same(x.name, name)) ?? o;
      } else await client.putProperty(schema.database, $state.snapshot({ ...live, options: [...all, o] }) as PropertyDef);
      made = [...made, kept];
      query = "";
      await pick(kept);
    } catch (e) {
      onerror(e);
    }
  }

  /** Status options under their groups' names, as Notion lists them; others in one list. */
  const GROUPS = [
    { group: "toDo", label: () => t("To-do") },
    { group: "inProgress", label: () => t("In progress") },
    { group: "complete", label: () => t("Complete") },
  ] as const;
  const sections = $derived(
    kind.type === "status"
      ? GROUPS.map((g) => ({ label: g.label(), options: shown.filter((o) => (o.group ?? "toDo") === g.group) })).filter((g) => g.options.length)
      : [{ label: "", options: shown }],
  );
  /** The options in the order they're listed, for the arrow keys. */
  const listed = $derived(sections.flatMap((g) => g.options));
  /** The row the arrow keys (or the pointer) have lit, in an option list or a relation's pages;
   *  typing lights the first match. */
  let lit = $state(-1);
  $effect(() => {
    void query;
    lit = query.trim() ? 0 : -1;
  });
  /** Moves the lit row by the arrow keys, round the `count` rows listed. */
  function move(e: KeyboardEvent, count: number) {
    e.preventDefault();
    if (!count) return;
    lit = e.key === "ArrowDown" ? (lit + 1) % count : lit <= 0 ? count - 1 : lit - 1;
    document.getElementById(`${uid}-o-${lit}`)?.scrollIntoView({ block: "nearest" });
  }

  /** Takes one chosen option off: the × on its chip, or Backspace in an empty search. */
  async function unpick(id: string) {
    picked = picked.filter((x) => x !== id);
    // The search keeps the keyboard: the × that was clicked is gone.
    searchField?.focus({ preventScroll: true });
    await set(optionValue(picked));
  }
  let searchField = $state<HTMLInputElement | null>(null);

  function optionKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") return move(e, listed.length + (query.trim() && !exact ? 1 : 0));
    if (e.key === "Backspace" && !query && picked.length && kind.type !== "status") {
      e.preventDefault();
      void unpick(picked.at(-1)!);
      return;
    }
    if (e.key !== "Enter" || e.isComposing) return;
    e.preventDefault();
    const at = listed[lit];
    if (at) void pick(at);
    else if (query.trim() && !exact) void createOption();
    else if (listed[0]) void pick(listed[0]);
  }

  // ---- Dates ----
  // svelte-ignore state_referenced_locally
  const date: DateValue | null = cell?.value?.type === "date" ? cell.value.value : null;
  let form = $state(formOf(date));
  const backwards = $derived(endsBeforeStart(form));
  const isDay = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s);

  // The calendar under the fields, as Notion's: a month, a click picks a day.
  const today = todayIso();
  // svelte-ignore state_referenced_locally
  let month = $state((form.startDay || today).slice(0, 7));
  /** Which end the calendar's next click sets, with an end date: its field is marked. */
  let picking = $state<Picking>("start");
  function clickDay(day: string) {
    const r = pickDay(form, day, picking);
    form = r.form;
    picking = r.next;
  }
  /** A day typed into a field: the calendar turns to its month, so it's marked there. */
  function typeStart(day: string) {
    form = moveStart(form, { startDay: day });
    if (isDay(day)) month = day.slice(0, 7);
  }
  function typeEnd(day: string) {
    form = { ...form, endDay: day };
    if (!isDay(day)) return;
    month = day.slice(0, 7);
    // Both ends are in: the calendar's next click starts a new range.
    picking = "start";
  }

  async function saveDate() {
    // A range that ends before it starts isn't saved: the cell keeps what it had.
    if (backwards) return;
    const value = valueOf(form);
    if (JSON.stringify(value) === JSON.stringify(date)) return;
    await set(value ? { type: "date", value } : null);
  }

  // ---- People ----
  const current = $derived(cell?.value?.type === "people" ? cell.value.value : []);

  // ---- Relations ----
  /** Every row of the related database; none until they're read. */
  let targets = $state<{ id: PageId; title: string; icon: RowIcon | null }[] | null>(null);
  // What's linked as it changes here (the row it was opened from isn't read again until it closes).
  // svelte-ignore state_referenced_locally
  let linked = $state<PageId[]>(cell?.value?.type === "relation" ? cell.value.value : []);
  /** What was linked when it opened: listed first, and kept in place while it's open. */
  // svelte-ignore state_referenced_locally
  const linkedHere = [...linked];
  onMount(() => {
    if (kind.type !== "relation") return;
    // All of them, not a view's: a view's filter would hide rows from the list, linked ones too.
    void rowsOf(client, kind.database).then(
      (rows) => (targets = rows.map((p) => ({ id: p.id, title: p.title, icon: p.icon }))),
      (e) => {
        targets = [];
        onerror(e);
      },
    );
  });
  const titleOf = (target: { title: string }) => target.title || t("Untitled");
  /** The pages to pick from, those already linked first (as Notion lists them), then the rest. */
  const shownTargets = $derived(
    (targets ?? [])
      .filter((target) => titleOf(target).toLowerCase().includes(query.trim().toLowerCase()))
      .sort((a, b) => Number(linkedHere.includes(b.id)) - Number(linkedHere.includes(a.id))),
  );
  async function toggleLink(id: PageId) {
    const single = kind.type === "relation" && kind.single;
    const next = linked.includes(id) ? linked.filter((x) => x !== id) : single ? [id] : [...linked, id];
    linked = next;
    await set(next.length ? { type: "relation", value: next } : null);
    // One page at most: picked, it's done, as a select is.
    if (single) close();
  }
  let makingRow = false;
  async function newLinkedRow() {
    if (kind.type !== "relation" || !query.trim() || makingRow) return;
    makingRow = true;
    try {
      const page = await client.createRow(kind.database, query.trim());
      query = "";
      targets = [...(targets ?? []), { id: page.id, title: page.title, icon: page.icon }];
      await toggleLink(page.id);
    } catch (e) {
      onerror(e);
    } finally {
      makingRow = false;
    }
  }
  function relationKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") return move(e, shownTargets.length + (query.trim() ? 1 : 0));
    if (e.key !== "Enter" || e.isComposing) return;
    e.preventDefault();
    const at = shownTargets[lit];
    if (at) void toggleLink(at.id);
    else if (query.trim()) void newLinkedRow();
  }

  // ---- Files ----
  let fileUrl = $state("");
  let fileError = $state<string | null>(null);
  // What's in the cell as it changes here (the row it was opened from doesn't change).
  // svelte-ignore state_referenced_locally
  let files = $state(cell?.value?.type === "files" ? cell.value.value : []);
  /** A link's file name: the last part of its path, read as written when its `%` codes aren't any. */
  function nameOf(url: string): string {
    const last = url.split(/[?#]/)[0]!.replace(/\/+$/, "").split("/").pop() || url;
    try {
      return decodeURIComponent(last);
    } catch {
      return last;
    }
  }
  async function addFile() {
    if (!fileUrl.trim()) return;
    // Only an address that opens: anything else would be a file that goes nowhere.
    const url = webAddress(fileUrl);
    if (!url || url.startsWith("mailto:")) {
      fileError = t("Type a web address, like example.com.");
      return;
    }
    fileUrl = "";
    files = [...files, { name: nameOf(url), url, blob: null }];
    await set({ type: "files", value: files });
  }
  let uploading = $state(false);
  let picker = $state<HTMLInputElement | null>(null);
  /** Files picked from the device, stored with the workspace as a page's attachments are. */
  async function upload(list: FileList | null) {
    if (!list?.length) return;
    uploading = true;
    try {
      const added = [];
      for (const file of Array.from(list)) {
        const bytes = new Uint8Array(await file.arrayBuffer());
        let bin = "";
        for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
        const kind = await client.addAttachment(file.name, file.type || "application/octet-stream", btoa(bin));
        if (kind.type === "attachment") added.push({ name: file.name, url: null, blob: kind.blob });
      }
      files = [...files, ...added];
      await set({ type: "files", value: files });
    } catch (e) {
      onerror(e);
    } finally {
      uploading = false;
      if (picker) picker.value = "";
    }
  }
  /** Opens a file: a link in the browser, a stored one in a new tab of its own data. */
  async function openFile(f: { url: string | null; blob: string | null; name: string }, e: MouseEvent) {
    e.preventDefault();
    if (f.url) return void openWebLink(client, f.url).catch(onerror);
    if (!f.blob) return;
    try {
      const url = await attachmentUrl(f.blob, "");
      const a = document.createElement("a");
      a.href = url;
      a.download = f.name;
      a.click();
    } catch (err) {
      onerror(err);
    }
  }
  async function removeFile(i: number) {
    files = files.filter((_, j) => j !== i);
    await set(files.length ? { type: "files", value: files } : null);
  }
</script>

<Popover
  {anchor}
  label={t("Edit {name}", { name: prop.name })}
  onclose={kind.type === "date" ? () => void saveDate().then(close) : typed ? () => void commitText(true) : close}
  {cover}
  width={typed ? 200 : kind.type === "people" || kind.type === "relation" || (kind.type === "date" && form.withTime) ? 340 : 280}
>
  <!-- In a phone's sheet, everything in it is a finger's size, whatever the pointer: `.cell-sheet`
       sets the touch sizes for what's inside, and is no box of its own (`display: contents`). -->
  {#if sheet}<div class="cell-sheet">{@render editor()}</div>{:else}{@render editor()}{/if}
</Popover>

{#snippet editor()}
  {#if titled}
    <div class="editor-head">
      <span class="editor-title"><Icon name={kindIcon(kind)} size={14} /><span>{prop.name}</span></span>
      {#if typed}<button class="btn small primary" onclick={() => void commitText()}>{t("Done")}</button>
        <!-- A sheet's other editors save as they go: Done closes it, as the text sheet's does. (A
             date's has its own, under the form.) -->
      {:else if sheet && kind.type !== "date"}<button class="btn small primary" onclick={close}>{t("Done")}</button>{/if}
    </div>
  {/if}
  {#if typed}
    {#if kind.type !== "number"}
      <textarea
        use:grow
        data-autofocus
        class="input cell-input cell-text-input"
        class:address={kind.type === "url" || kind.type === "email"}
        style:min-height={own && !sheet ? `${anchor.offsetHeight}px` : undefined}
        rows="1"
        aria-label={prop.name}
        aria-invalid={invalid ? true : undefined}
        aria-describedby={invalid ? `${uid}-error` : undefined}
        inputmode={kind.type === "email" ? "email" : kind.type === "url" ? "url" : kind.type === "phone" ? "tel" : undefined}
        enterkeyhint={enterBreaks ? "enter" : "done"}
        autocapitalize={kind.type === "url" || kind.type === "email" ? "off" : undefined}
        autocorrect={kind.type === "url" || kind.type === "email" || kind.type === "phone" ? "off" : undefined}
        spellcheck={kind.type === "url" || kind.type === "email" || kind.type === "phone" ? false : undefined}
        placeholder={kind.type === "url" ? "https://" : kind.type === "email" ? t("name@example.com") : undefined}
        bind:value={text}
        oninput={() => (invalid = null)}
        onkeydown={textKey}
      ></textarea>
    {:else}
      <!-- A length of time is typed in words or with colons ("1 h 05 min", "1:05:00"), so it has
           the whole keyboard; any other number has a phone's number pad, and a button for the
           minus sign the pad lacks. -->
      <div class="cell-number-row">
        <input
          bind:this={numberField}
          data-autofocus
          class="input cell-input cell-number-input"
          class:end={endAligned}
          type="text"
          inputmode={kind.format === "duration" ? undefined : "decimal"}
          enterkeyhint="done"
          autocomplete="off"
          aria-label={prop.name}
          aria-invalid={invalid ? true : undefined}
          aria-describedby={invalid ? `${uid}-error` : undefined}
          bind:value={text}
          oninput={() => (invalid = null)}
          onkeydown={textKey}
        />
        {#if coarse && kind.format !== "duration"}
          <button class="btn small cell-sign" aria-label={t("Change the sign")} onpointerdown={(e) => e.preventDefault()} onclick={flipSign}>+/−</button>
        {/if}
      </div>
    {/if}
    {#if invalid}<p use:onRowLine class="cell-invalid" id="{uid}-error" role="alert"><Icon name="circle-alert" size={14} />{invalid}</p>{/if}
    {#if touch && opensTo}
      <!-- A tap on the link in the cell came here: its Open is here instead. -->
      {@const href = opensTo}
      <div class="cell-extra">
        {#if kind.type === "phone"}
          <a class="option-row" {href} onclick={() => close()}><Icon name="phone" size={14} />{t("Call")}</a>
        {:else}
          <button class="option-row" onclick={() => (void openWebLink(client, href).catch(onerror), close())}
            ><Icon name={kind.type === "email" ? "at-sign" : "external-link"} size={14} />{kind.type === "email" ? t("Write an email") : t("Open link")}</button
          >
        {/if}
      </div>
    {/if}
  {:else if kind.type === "select" || kind.type === "multiSelect" || kind.type === "status"}
    <!-- As Notion's: what's chosen, each with ×, and the search after it; then the options. -->
    <div class="option-head">
      {#each picked as id (id)}
        {@const o = all.find((x) => x.id === id)}
        {#if o}
          <span class="chip tag-{o.color} option-picked" class:status-chip={kind.type === "status"}
            >{#if kind.type === "status"}<span class="status-dot"></span>{/if}<span class="chip-name">{o.name}</span>{#if kind.type !== "status"}<button
                class="chip-x"
                aria-label={t("Remove {name}", { name: o.name })}
                onclick={() => unpick(o.id)}><Icon name="x" size={12} /></button
              >{/if}</span
          >
        {/if}
      {/each}
      <input
        bind:this={searchField}
        data-autofocus
        class="option-search"
        placeholder={t("Search for an option…")}
        aria-label={t("Search for an option…")}
        role="combobox"
        aria-expanded="true"
        aria-controls="{uid}-options"
        aria-activedescendant={lit >= 0 ? `${uid}-o-${lit}` : undefined}
        bind:value={query}
        onkeydown={optionKey}
        autocomplete="off"
        autocorrect="off"
        autocapitalize="off"
        spellcheck="false"
      />
    </div>
    <p class="option-hint">{t("Select an option or create one")}</p>
    <div use:listOnRowLine class="option-list" id="{uid}-options" role="listbox" aria-label={t("Options")} aria-multiselectable={kind.type === "multiSelect"}>
      {#each sections as g (g.label)}
        {#if g.label}<p class="option-section" role="presentation">{g.label}</p>{/if}
        {#each g.options as o (o.id)}
          {@const i = listed.indexOf(o)}
          <button class="option-row" class:lit={lit === i} id="{uid}-o-{i}" role="option" aria-selected={picked.includes(o.id)} tabindex="-1" onclick={() => pick(o)} onpointermove={() => (lit = i)}>
            <span class="chip tag-{o.color}" class:status-chip={kind.type === "status"}>{#if kind.type === "status"}<span class="status-dot"></span>{/if}{o.name}</span>
            {#if picked.includes(o.id)}<span class="option-check"><Icon name="check" size={14} /></span>{/if}
          </button>
        {/each}
      {/each}
      {#if query.trim() && !exact}
        <button
          class="option-row create"
          class:lit={lit === listed.length}
          id="{uid}-o-{listed.length}"
          role="option"
          aria-selected="false"
          tabindex="-1"
          onclick={createOption}
          onpointermove={() => (lit = listed.length)}>{t("Create")} <span class="chip tag-default">{query.trim()}</span></button
        >
      {:else if !listed.length}
        <p class="option-none">{all.length ? t("No option matches.") : t("No options yet. Type a name to make one.")}</p>
      {/if}
    </div>
  {:else if kind.type === "date"}
    <div class="date-form" tabindex="-1" data-autofocus={coarse ? true : undefined}>
      <!-- One grid, so the end's date and time line up under the start's. -->
      <div class="date-fields" class:timed={form.withTime}>
        <span class="date-label" aria-hidden="true">{t("Start")}</span>
        <input
          class="input"
          class:next={form.withEnd && picking === "start"}
          type="date"
          data-autofocus={coarse ? undefined : true}
          aria-label={t("Start date")}
          value={form.startDay}
          oninput={(e) => typeStart(e.currentTarget.value)}
          onfocus={() => (picking = "start")}
        />
        {#if form.withTime}
          <input class="input" type="time" aria-label={t("Start time")} value={form.startTime} oninput={(e) => (form = moveStart(form, { startTime: e.currentTarget.value }))} />
        {/if}
        {#if form.withEnd}
          <span class="date-label" aria-hidden="true">{t("End")}</span>
          <input
            class="input"
            class:next={picking === "end"}
            type="date"
            aria-label={t("End date")}
            min={form.startDay || undefined}
            aria-invalid={backwards}
            value={form.endDay}
            oninput={(e) => typeEnd(e.currentTarget.value)}
            onfocus={() => (picking = "end")}
          />
          {#if form.withTime}
            <input class="input" type="time" aria-label={t("End time")} aria-invalid={backwards} bind:value={form.endTime} />
          {/if}
        {/if}
      </div>
      {#if backwards}<p class="date-error" role="alert"><Icon name="circle-alert" size={14} />{t("The end is before the start.")}</p>{/if}
      <MonthGrid bind:month start={form.startDay} end={form.withEnd ? form.endDay : ""} onpick={clickDay} />
      <div class="date-switches">
        <div class="date-switch">
          <label for="{uid}-end">{t("End date")}</label>
          <Switch
            id="{uid}-end"
            checked={form.withEnd}
            onchange={(on) => {
              form = setWithEnd(form, on);
              picking = "start";
            }}
          />
        </div>
        <div class="date-switch">
          <label for="{uid}-time">{t("Include time")}</label>
          <Switch id="{uid}-time" checked={form.withTime} onchange={(on) => (form = setWithTime(form, on))} />
        </div>
      </div>
      <div class="form-actions">
        <button class="btn small ghost" onclick={() => void set(null).then(close)}>{t("Clear")}</button>
        <button class="btn small primary" disabled={backwards} onclick={() => void saveDate().then(close)}>{t("Done")}</button>
      </div>
    </div>
  {:else if kind.type === "people"}
    <PeopleList {client} database={schema.database} name={prop.name} {current} onset={(list) => void set(list.length ? { type: "people", value: list } : null)} ondone={sheet ? close : undefined} />
  {:else if kind.type === "relation"}
    <input
      class="input cell-input"
      data-autofocus
      placeholder={t("Search for a page…")}
      aria-label={t("Search for a page")}
      role="combobox"
      aria-expanded="true"
      aria-controls="{uid}-pages"
      aria-activedescendant={lit >= 0 ? `${uid}-o-${lit}` : undefined}
      bind:value={query}
      onkeydown={relationKey}
      autocomplete="off"
      autocorrect="off"
      autocapitalize="off"
      spellcheck="false"
    />
    <div class="option-list" id="{uid}-pages" role="listbox" aria-label={t("Pages")} aria-multiselectable={!kind.single}>
      {#each shownTargets as target, i (target.id)}
        <!-- The page is the option; its Open sits beside it, not inside it. -->
        <div class="option-row page-row" class:lit={lit === i} role="none" onpointermove={() => (lit = i)}>
          <button class="option-main" id="{uid}-o-{i}" role="option" aria-selected={linked.includes(target.id)} tabindex="-1" onclick={() => toggleLink(target.id)}>
            <PageIcon icon={target.icon} size={14} /><span>{titleOf(target)}</span>
            {#if linked.includes(target.id)}<span class="option-check"><Icon name="check" size={14} /></span>{/if}
          </button>
          {#if onopen}<button class="icon-btn" tabindex="-1" aria-label={t("Open {title}", { title: titleOf(target) })} onclick={() => (leave(), onopen?.(target.id))}><Icon name="arrow-up-right" size={14} /></button>{/if}
        </div>
      {/each}
      {#if query.trim()}
        <button
          class="option-row create"
          class:lit={lit === shownTargets.length}
          id="{uid}-o-{shownTargets.length}"
          role="option"
          aria-selected="false"
          tabindex="-1"
          onclick={newLinkedRow}
          onpointermove={() => (lit = shownTargets.length)}><Icon name="plus" size={14} /><span>{t("New page “{title}”", { title: query.trim() })}</span></button
        >
      {/if}
    </div>
    {#if targets === null}
      <p class="option-none">{t("Loading…")}</p>
    {:else if !shownTargets.length}
      <p class="option-none">{query.trim() ? t("No page matches “{query}”.", { query: query.trim() }) : t("No pages yet. Type a name to make one.")}</p>
    {/if}
  {:else if kind.type === "files"}
    {#if files.length}
      <ul class="option-list file-list" aria-label={prop.name}>
        {#each files as f, i (i)}
          <li class="option-row file-row">
            <Icon name="paperclip" size={14} /><a class="cell-link" href={f.url ?? "#"} rel="noopener noreferrer" onclick={(e) => openFile(f, e)}>{f.name}</a>
            <button class="icon-btn" aria-label={t("Remove {name}", { name: f.name })} onclick={() => removeFile(i)}><Icon name="x" size={14} /></button>
          </li>
        {/each}
      </ul>
    {/if}
    <input bind:this={picker} type="file" multiple hidden onchange={(e) => void upload(e.currentTarget.files)} />
    <button class="btn file-upload" disabled={uploading} onclick={() => picker?.click()}
      ><Icon name="upload" size={14} />{uploading ? t("Uploading…") : t("Upload a file")}</button
    >
    <!-- The focus starts in the link's field, not on a file's Remove (where a second Enter would
         take a file away) or on Upload, which a pointer would show ringed. -->
    <input
      data-autofocus
      class="input cell-input"
      placeholder={t("Paste a link…")}
      aria-label={t("Paste a link…")}
      aria-invalid={fileError ? true : undefined}
      aria-describedby={fileError ? `${uid}-error` : undefined}
      inputmode="url"
      autocapitalize="off"
      autocorrect="off"
      spellcheck="false"
      bind:value={fileUrl}
      oninput={() => (fileError = null)}
      onkeydown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          void addFile();
        }
      }}
    />
    {#if fileError}<p class="cell-invalid" id="{uid}-error" role="alert"><Icon name="circle-alert" size={14} />{fileError}</p>{/if}
  {:else}
    <!-- Worked out, not typed: all of it, to read (and select or copy). -->
    <p class="cell-computed" class:error={!!cell?.error} tabindex="-1">{cell?.error ?? cell?.text ?? ""}</p>
  {/if}
{/snippet}
