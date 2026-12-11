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
  import { endsBeforeStart, formOf, moveStart, setWithEnd, setWithTime, valueOf } from "./dates";
  import PeopleList from "./PeopleList.svelte";
  import { t } from "../i18n/i18n";
  import { COLORS, cellOf, editText, parseTyped, shortId } from "./util";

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

  function optionKey(e: KeyboardEvent) {
    if (e.key !== "Enter") return;
    e.preventDefault();
    const first = shown[0];
    if (query.trim() && !exact) void createOption();
    else if (first) void pick(first);
  }

  // ---- Dates ----
  // svelte-ignore state_referenced_locally
  const date: DateValue | null = cell?.value?.type === "date" ? cell.value.value : null;
  let form = $state(formOf(date));
  const backwards = $derived(endsBeforeStart(form));
  const uid = `date-${shortId()}`;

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
  const linked = $derived(cell?.value?.type === "relation" ? cell.value.value : []);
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
  const shownTargets = $derived(targets.filter((target) => (target.title || t("Untitled")).toLowerCase().includes(query.trim().toLowerCase())));
  async function toggleLink(id: PageId) {
    const next = linked.includes(id) ? linked.filter((x) => x !== id) : kind.type === "relation" && kind.single ? [id] : [...linked, id];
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
  cover={typed}
  width={typed ? (kind.type === "number" ? 160 : 260) : kind.type === "relation" ? 320 : kind.type === "people" || (kind.type === "date" && form.withTime) ? 340 : 280}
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
    <input class="input cell-input" placeholder={t("Search for an option…")} bind:value={query} onkeydown={optionKey} autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" />
    <div class="option-list" role="listbox" aria-label={t("Options")} aria-multiselectable={kind.type === "multiSelect"}>
      {#each shown as o (o.id)}
        <button class="option-row" role="option" aria-selected={picked.includes(o.id)} onclick={() => pick(o)}>
          <span class="chip tag-{o.color}">{o.name}</span>
          {#if kind.type === "status" && o.group}<span class="option-group">{o.group === "toDo" ? t("To-do") : o.group === "inProgress" ? t("In progress") : t("Complete")}</span>{/if}
          {#if picked.includes(o.id)}<Icon name="check" size={14} />{/if}
        </button>
      {/each}
      {#if query.trim() && !exact}
        <button class="option-row create" onclick={createOption}>{t("Create")} <span class="chip tag-default">{query.trim()}</span></button>
      {/if}
    </div>
  {:else if kind.type === "date"}
    <div class="date-form">
      <!-- One grid, so the end's date and time line up under the start's. -->
      <div class="date-fields" class:timed={form.withTime}>
        <span class="date-label" aria-hidden="true">{t("Start")}</span>
        <input class="input" type="date" aria-label={t("Start date")} value={form.startDay} oninput={(e) => (form = moveStart(form, { startDay: e.currentTarget.value }))} />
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
    <p class="cell-computed">{cell?.error ?? cell?.text ?? ""}</p>
  {/if}
</Popover>
