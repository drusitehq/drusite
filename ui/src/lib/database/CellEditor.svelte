<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Editing one cell, in a popover by the cell: text, numbers and links in a field over the cell, as
  wide as the cell or wider and as tall as what's typed (as Notion's); options picked from a list
  (or made by typing a new name); dates with an optional time and end; people; the rows a relation
  links to; files, uploaded or by link.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { Cell, DateValue, PageId, PropertyDef, RowView, Schema, SelectOption, Value } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import Switch from "../ui/Switch.svelte";
  import { attachmentUrl } from "../../editor/attachments";
  import { openWebLink } from "../../editor/links";
  import { type Picking, addMonths, endsBeforeStart, formOf, monthWeeks, moveStart, pickDay, setWithEnd, setWithTime, valueOf } from "./dates";
  import PeopleList from "./PeopleList.svelte";
  import { locale, t } from "../i18n/i18n";
  import { COLORS, cellOf, editText, parseTyped, shortId, todayIso } from "./util";

  let {
    client,
    schema,
    prop,
    row,
    anchor,
    onclose,
    onerror,
    onopen,
  }: {
    client: CoreClient;
    schema: Schema;
    prop: PropertyDef;
    row: RowView;
    anchor: HTMLElement;
    onclose: () => void;
    onerror: (e: unknown) => void;
    onopen?: (page: PageId) => void;
  } = $props();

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

  async function set(value: Value | null) {
    try {
      await client.setCell(row.id, prop.id, value);
    } catch (e) {
      onerror(e);
    }
  }

  /** Saves what's typed (when it changed) and closes: Enter, Escape, Tab, or a click away, as
   *  in Notion, where nothing typed in a cell is lost by leaving it. */
  async function commitText() {
    if (saving) return;
    saving = true;
    const value = lines ? text : text.replace(/[\r\n]+/g, " ").trim();
    if (value !== original) {
      if (kind.type === "title") await set({ type: "text", value });
      else await set(parseTyped(kind, value));
    }
    onclose();
  }

  function textKey(e: KeyboardEvent) {
    if (e.key === "Enter" && (!e.shiftKey || !lines)) {
      e.preventDefault();
      void commitText();
    } else if (e.key === "Tab") {
      e.preventDefault();
      void commitText();
    }
  }

  /** A field as tall as its text, up to half the window; past that it scrolls. The caret starts
   *  at the end, where Notion puts it. */
  function grow(node: HTMLTextAreaElement) {
    const fit = () => {
      node.style.height = "auto";
      const max = Math.max(120, Math.round(window.innerHeight * 0.5));
      node.style.height = `${Math.min(node.scrollHeight + 2, max)}px`;
      node.style.overflowY = node.scrollHeight + 2 > max ? "auto" : "hidden";
    };
    const end = () => node.setSelectionRange(node.value.length, node.value.length);
    fit();
    end();
    // Once it's where it shows (the popover moves to the page's end, or opens as a sheet).
    requestAnimationFrame(fit);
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
        node.removeEventListener("input", fit);
        resized.disconnect();
        cancelAnimationFrame(frame);
      },
    };
  }

  // ---- Options ----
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
  const shown = $derived(prop.options.filter((o) => o.name.toLowerCase().includes(query.trim().toLowerCase())));
  const exact = $derived(prop.options.some((o) => o.name.toLowerCase() === query.trim().toLowerCase()));

  function optionValue(ids: string[]): Value | null {
    if (kind.type === "multiSelect") return ids.length ? { type: "multiSelect", value: ids } : null;
    const id = ids[0];
    if (!id) return null;
    return kind.type === "status" ? { type: "status", value: id } : { type: "select", value: id };
  }

  async function pick(o: SelectOption) {
    if (kind.type === "multiSelect") {
      picked = picked.includes(o.id) ? picked.filter((x) => x !== o.id) : [...picked, o.id];
      await set(optionValue(picked));
    } else {
      await set(picked[0] === o.id ? null : optionValue([o.id]));
      onclose();
    }
  }

  async function createOption() {
    const name = query.trim();
    if (!name) return;
    const o: SelectOption = {
      id: shortId(),
      name,
      color: COLORS[(prop.options.length + 1) % COLORS.length]!,
      group: kind.type === "status" ? "toDo" : null,
      position: prop.options.length,
    };
    try {
      await client.putProperty(schema.database, { ...prop, options: [...prop.options, o] });
      query = "";
      await pick(o);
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
  /** The option the arrow keys (or the pointer) have lit; typing lights the first match. */
  let lit = $state(-1);
  $effect(() => {
    void query;
    lit = query.trim() ? 0 : -1;
  });

  /** Takes one chosen option off: the × on its chip, or Backspace in an empty search. */
  async function unpick(id: string) {
    picked = picked.filter((x) => x !== id);
    // The search keeps the keyboard: the × that was clicked is gone.
    searchField?.focus({ preventScroll: true });
    await set(optionValue(picked));
  }
  let searchField = $state<HTMLInputElement | null>(null);

  function optionKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const n = listed.length;
      if (!n) return;
      lit = e.key === "ArrowDown" ? (lit + 1) % n : lit <= 0 ? n - 1 : lit - 1;
      document.getElementById(`${uid}-o-${lit}`)?.scrollIntoView({ block: "nearest" });
      return;
    }
    if (e.key === "Backspace" && !query && picked.length) {
      e.preventDefault();
      void unpick(picked.at(-1)!);
      return;
    }
    if (e.key !== "Enter") return;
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
  const uid = `date-${shortId()}`;

  /** A touch screen: the start field isn't focused when the editor opens, or the phone's own
   *  date wheel would open over the calendar. */
  const coarse = window.matchMedia?.("(pointer: coarse)").matches ?? false;

  // The calendar under the fields, as Notion's: a month, a click picks a day.
  const today = todayIso();
  // svelte-ignore state_referenced_locally
  let month = $state((form.startDay || today).slice(0, 7));
  let picking = $state<Picking>("start");
  const weeks = $derived(monthWeeks(month));
  const monthName = $derived(new Date(`${month}-01T00:00`).toLocaleDateString(locale(), { month: "long", year: "numeric" }));
  /** Monday to Sunday, short, as the language writes them (1 January 2024 was a Monday). */
  const weekdays = Array.from({ length: 7 }, (_, i) => new Date(2024, 0, 1 + i).toLocaleDateString(locale(), { weekday: "narrow" }));
  const dayLabel = (day: string) => new Date(`${day}T00:00`).toLocaleDateString(locale(), { dateStyle: "full" });
  const inRange = (day: string) => form.withEnd && !!form.startDay && !!form.endDay && day > form.startDay && day < form.endDay;
  function clickDay(day: string) {
    const r = pickDay(form, day, picking);
    form = r.form;
    picking = r.next;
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
  let targets = $state<{ id: PageId; title: string }[]>([]);
  // What's linked as it changes here (the row it was opened from isn't read again until it closes).
  // svelte-ignore state_referenced_locally
  let linked = $state<PageId[]>(cell?.value?.type === "relation" ? cell.value.value : []);
  /** What was linked when it opened: listed first, and kept in place while it's open. */
  // svelte-ignore state_referenced_locally
  const linkedHere = [...linked];
  onMount(() => {
    if (kind.type !== "relation") return;
    void client
      .queryView(kind.database, null)
      .then((r) => {
        targets = r.groups.flatMap((g) => g.rows).map((x) => ({ id: x.id, title: x.title }));
        // A row can sit in several groups (multi-select): list it once.
        targets = targets.filter((target, i) => targets.findIndex((x) => x.id === target.id) === i);
      })
      .catch(onerror);
  });
  /** The pages to pick from, those already linked first (as Notion lists them), then the rest. */
  const shownTargets = $derived(
    targets
      .filter((target) => (target.title || t("Untitled")).toLowerCase().includes(query.trim().toLowerCase()))
      .sort((a, b) => Number(linkedHere.includes(b.id)) - Number(linkedHere.includes(a.id))),
  );
  async function toggleLink(id: PageId) {
    const next = linked.includes(id) ? linked.filter((x) => x !== id) : kind.type === "relation" && kind.single ? [id] : [...linked, id];
    linked = next;
    await set(next.length ? { type: "relation", value: next } : null);
  }
  async function newLinkedRow() {
    if (kind.type !== "relation") return;
    try {
      const page = await client.createRow(kind.database, query.trim());
      query = "";
      targets = [...targets, { id: page.id, title: page.title }];
      await toggleLink(page.id);
    } catch (e) {
      onerror(e);
    }
  }

  // ---- Files ----
  let fileUrl = $state("");
  // What's in the cell as it changes here (the row it was opened from doesn't change).
  // svelte-ignore state_referenced_locally
  let files = $state(cell?.value?.type === "files" ? cell.value.value : []);
  async function addFile() {
    const url = fileUrl.trim();
    if (!url) return;
    fileUrl = "";
    const name = decodeURIComponent(url.split(/[?#]/)[0]!.split("/").pop() || url);
    files = [...files, { name, url, blob: null }];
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
  onclose={kind.type === "date" ? () => void saveDate().then(onclose) : typed ? () => void commitText() : onclose}
  cover={typed || computed || options}
  width={typed ? (kind.type === "number" ? 160 : 260) : options ? 300 : kind.type === "relation" ? 320 : kind.type === "people" || (kind.type === "date" && form.withTime) ? 340 : kind.type === "date" ? 300 : 280}
>
  {#if typed && kind.type !== "number"}
    <textarea
      use:grow
      class="input cell-input cell-text-input"
      rows="1"
      aria-label={prop.name}
      inputmode={kind.type === "email" ? "email" : kind.type === "url" ? "url" : kind.type === "phone" ? "tel" : undefined}
      autocapitalize={kind.type === "url" || kind.type === "email" ? "off" : undefined}
      autocorrect={kind.type === "url" || kind.type === "email" || kind.type === "phone" ? "off" : undefined}
      spellcheck={kind.type === "url" || kind.type === "email" || kind.type === "phone" ? false : undefined}
      placeholder={kind.type === "url" ? "https://" : kind.type === "email" ? t("name@example.com") : undefined}
      bind:value={text}
      onkeydown={textKey}
    ></textarea>
  {:else if kind.type === "number"}
    <input class="input cell-input cell-number-input" type="text" inputmode="decimal" aria-label={prop.name} bind:value={text} onkeydown={textKey} />
  {:else if kind.type === "select" || kind.type === "multiSelect" || kind.type === "status"}
    <!-- As Notion's: what's chosen, each with ×, and the search after it; then the options. -->
    <div class="option-head">
      {#each picked as id (id)}
        {@const o = prop.options.find((x) => x.id === id)}
        {#if o}
          <span class="chip tag-{o.color} option-picked" class:status-chip={kind.type === "status"}
            >{#if kind.type === "status"}<span class="status-dot"></span>{/if}<span class="chip-name">{o.name}</span><button
              class="chip-x"
              aria-label={t("Remove {name}", { name: o.name })}
              onclick={() => unpick(o.id)}><Icon name="x" size={12} /></button
            ></span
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
    <div class="option-list" id="{uid}-options" role="listbox" aria-label={t("Options")} aria-multiselectable={kind.type === "multiSelect"}>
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
        <button class="option-row create" onclick={createOption}>{t("Create")} <span class="chip tag-default">{query.trim()}</span></button>
      {/if}
    </div>
  {:else if kind.type === "date"}
    <div class="date-form" tabindex="-1" data-autofocus={coarse ? true : undefined}>
      <!-- One grid, so the end's date and time line up under the start's. -->
      <div class="date-fields" class:timed={form.withTime}>
        <span class="date-label" aria-hidden="true">{t("Start")}</span>
        <input class="input" type="date" data-autofocus={coarse ? undefined : true} aria-label={t("Start date")} value={form.startDay} oninput={(e) => (form = moveStart(form, { startDay: e.currentTarget.value }))} />
        {#if form.withTime}
          <input class="input" type="time" aria-label={t("Start time")} value={form.startTime} oninput={(e) => (form = moveStart(form, { startTime: e.currentTarget.value }))} />
        {/if}
        {#if form.withEnd}
          <span class="date-label" aria-hidden="true">{t("End")}</span>
          <input class="input" type="date" aria-label={t("End date")} min={form.startDay || undefined} aria-invalid={backwards} bind:value={form.endDay} />
          {#if form.withTime}
            <input class="input" type="time" aria-label={t("End time")} aria-invalid={backwards} bind:value={form.endTime} />
          {/if}
        {/if}
      </div>
      {#if backwards}<p class="date-error" role="alert"><Icon name="circle-alert" size={14} />{t("The end is before the start.")}</p>{/if}
      <div class="date-cal">
        <div class="date-cal-head">
          <span class="date-cal-month" aria-live="polite">{monthName}</span>
          <button class="btn small ghost" onclick={() => (month = today.slice(0, 7))}>{t("Today")}</button>
          <button class="icon-btn" aria-label={t("Previous month")} onclick={() => (month = addMonths(month, -1))}><Icon name="chevron-left" size={16} /></button>
          <button class="icon-btn" aria-label={t("Next month")} onclick={() => (month = addMonths(month, 1))}><Icon name="chevron-right" size={16} /></button>
        </div>
        <div class="date-cal-grid" role="grid" aria-label={monthName}>
          <div class="date-cal-row" role="row">
            {#each weekdays as d, i (i)}<span class="date-cal-weekday" role="columnheader">{d}</span>{/each}
          </div>
          {#each weeks as week (week[0])}
            <div class="date-cal-row" role="row">
              {#each week as day (day)}
                {@const start = day === form.startDay}
                {@const end = form.withEnd && day === form.endDay}
                <button
                  class="date-cal-day"
                  class:other={!day.startsWith(month)}
                  class:today={day === today}
                  class:picked={start || end}
                  class:between={inRange(day)}
                  role="gridcell"
                  aria-label={dayLabel(day)}
                  aria-selected={start || end}
                  onclick={() => clickDay(day)}>{Number(day.slice(8))}</button
                >
              {/each}
            </div>
          {/each}
        </div>
      </div>
      <div class="date-switches">
        <div class="date-switch">
          <label for="{uid}-end">{t("End date")}</label>
          <Switch id="{uid}-end" checked={form.withEnd} onchange={(on) => (form = setWithEnd(form, on))} />
        </div>
        <div class="date-switch">
          <label for="{uid}-time">{t("Include time")}</label>
          <Switch id="{uid}-time" checked={form.withTime} onchange={(on) => (form = setWithTime(form, on))} />
        </div>
      </div>
      <div class="form-actions">
        <button class="btn small ghost" onclick={() => void set(null).then(onclose)}>{t("Clear")}</button>
        <button class="btn small primary" disabled={backwards} onclick={() => void saveDate().then(onclose)}>{t("Done")}</button>
      </div>
    </div>
  {:else if kind.type === "people"}
    <PeopleList {client} database={schema.database} name={prop.name} {current} onset={(list) => void set(list.length ? { type: "people", value: list } : null)} />
  {:else if kind.type === "relation"}
    <input class="input cell-input" placeholder={t("Search for a page…")} bind:value={query} autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" />
    <div class="option-list" role="listbox" aria-label={t("Pages")} aria-multiselectable={!kind.single}>
      {#each shownTargets as target (target.id)}
        <div class="option-row" role="option" aria-selected={linked.includes(target.id)}>
          <button class="option-main" onclick={() => toggleLink(target.id)}><Icon name="file-text" size={14} /><span>{target.title || t("Untitled")}</span></button>
          {#if linked.includes(target.id)}<Icon name="check" size={14} />{/if}
          {#if onopen}<button class="icon-btn" aria-label={t("Open {title}", { title: target.title || t("Untitled") })} onclick={() => (onclose(), onopen?.(target.id))}><Icon name="arrow-up-right" size={14} /></button>{/if}
        </div>
      {/each}
      {#if query.trim()}<button class="option-row create" onclick={newLinkedRow}><Icon name="plus" size={14} />{t("New page “{title}”", { title: query.trim() })}</button>{/if}
    </div>
  {:else if kind.type === "files"}
    {#each files as f, i (i)}
      <div class="option-row">
        <Icon name="paperclip" size={14} /><a class="cell-link" href={f.url ?? "#"} rel="noopener noreferrer" onclick={(e) => openFile(f, e)}>{f.name}</a>
        <button class="icon-btn" aria-label={t("Remove {name}", { name: f.name })} onclick={() => removeFile(i)}><Icon name="x" size={14} /></button>
      </div>
    {/each}
    <input bind:this={picker} type="file" multiple hidden onchange={(e) => void upload(e.currentTarget.files)} />
    <button class="btn small file-upload" disabled={uploading} onclick={() => picker?.click()}
      ><Icon name="upload" size={14} />{uploading ? t("Uploading…") : t("Upload a file")}</button
    >
    <input
      class="input cell-input"
      placeholder={t("Paste a link…")}
      bind:value={fileUrl}
      onkeydown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          void addFile();
        }
      }}
    />
  {:else}
    <!-- Worked out, not typed: all of it, to read (and select or copy). -->
    <p class="cell-computed" class:error={!!cell?.error} tabindex="-1">{cell?.error ?? cell?.text ?? ""}</p>
  {/if}
</Popover>
