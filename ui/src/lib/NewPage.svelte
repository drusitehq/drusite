<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  New page: a name, what it is (page, database, task board, canvas) and where it goes, then
  Create. Every + that makes a page opens it, so nothing is made by a stray click (DESIGN.md §7.18).
-->
<script lang="ts">
  import type { PageId, PageInfo } from "../core/types";
  import type { IconName } from "./icons/icons";
  import Icon from "./ui/Icon.svelte";
  import Modal from "./ui/Modal.svelte";
  import Select from "./ui/Select.svelte";
  import { t } from "./i18n/i18n";
  import type { NewKind } from "./home/home";

  let {
    pages,
    parent = null,
    kind = "page",
    journalParent = null,
    oncreate,
    onclose,
  }: {
    pages: PageInfo[];
    /** Where it goes to start with; `null` for the top level. */
    parent?: PageId | null;
    kind?: NewKind;
    journalParent?: PageId | null;
    /** Makes it and opens it; resolves once it's open. */
    oncreate: (kind: NewKind, parent: PageId | null, title: string) => Promise<void>;
    onclose: () => void;
  } = $props();

  const KINDS: { kind: NewKind; icon: IconName; label: () => string; about: () => string }[] = [
    { kind: "page", icon: "file-text", label: () => t("Page"), about: () => t("Write anything: text, lists, to-dos, tables and pictures.") },
    { kind: "database", icon: "table-properties", label: () => t("Database"), about: () => t("Rows with properties, seen as a table, board, calendar, list or gallery.") },
    { kind: "tasks", icon: "square-kanban", label: () => t("Task board"), about: () => t("A database of tasks on a board, by their status.") },
    { kind: "canvas", icon: "presentation", label: () => t("Canvas"), about: () => t("A whiteboard for shapes, sticky notes and arrows.") },
  ];

  // svelte-ignore state_referenced_locally
  let chosen = $state<NewKind>(kind);
  // svelte-ignore state_referenced_locally
  let where = $state<PageId | "">(parent ?? "");
  let name = $state("");
  let busy = $state(false);
  // On a touch screen the name isn't focused until it's tapped: the keyboard would cover the sheet.
  const touch = window.matchMedia?.("(pointer: coarse)").matches ?? false;
  /** What opened it, which the focus goes back to as it closes. */
  const before = document.activeElement as HTMLElement | null;

  const byId = $derived(new Map(pages.map((p) => [p.id, p])));
  /** A page in a database is its row, so only a name is asked for. */
  const inDatabase = $derived(!!where && byId.get(where)?.kind === "database");
  const TOP = "";
  // The top level, where it was opened from, and any page that isn't a database's row or the journal's.
  const places = $derived([
    { value: TOP, label: t("Top level"), icon: "layout-grid" as IconName },
    ...pages
      .filter((p) => p.id === parent || (p.kind === "page" && p.id !== journalParent && !(p.parent && byId.get(p.parent)?.kind === "database")))
      .map((p) => ({
        value: p.id,
        label: p.title || t("Untitled"),
        icon: (p.kind === "database" ? "table-properties" : p.kind === "canvas" ? "presentation" : "file-text") as IconName,
        hint: p.parent ? byId.get(p.parent)?.title || t("Untitled") : undefined,
      })),
  ]);

  async function create(e: SubmitEvent) {
    e.preventDefault();
    if (busy) return;
    busy = true;
    // Closed first: the dialog gives the focus back as it goes, and the new page takes it after.
    // A page that takes none (a database, a canvas) leaves it with the +, which is done with.
    const opener = before;
    onclose();
    await oncreate(inDatabase ? "page" : chosen, where || null, name.trim());
    if (opener && document.activeElement === opener) opener.blur();
  }

  /** Arrow keys move the choice, as in a native group of radio buttons. */
  function kindKey(e: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const at = KINDS.findIndex((k) => k.kind === chosen);
    chosen = KINDS[(at + step + KINDS.length) % KINDS.length]!.kind;
    (e.currentTarget as HTMLElement).querySelector<HTMLElement>(`[data-kind="${chosen}"]`)?.focus();
  }
</script>

<Modal title={t("New page")} size="md" {onclose} class="create-dialog">
  <form class="create-form" onsubmit={create}>
    <div class="modal-body">
      <label class="field">
        <span class="field-label">{t("Name")}</span>
        <input class="input create-name" bind:value={name} maxlength="200" placeholder={t("Untitled")} data-autofocus={touch ? undefined : true} />
      </label>
      {#if !inDatabase}
        <div class="field">
          <span class="field-label" id="create-kind-label">{t("Type")}</span>
          <!-- svelte-ignore a11y_interactive_supports_focus -->
          <div class="create-kinds" role="radiogroup" aria-labelledby="create-kind-label" onkeydown={kindKey}>
            {#each KINDS as k (k.kind)}
              <button
                type="button"
                class="create-kind"
                role="radio"
                aria-checked={chosen === k.kind}
                tabindex={chosen === k.kind ? 0 : -1}
                data-kind={k.kind}
                onclick={() => (chosen = k.kind)}><Icon name={k.icon} size={20} /><span>{k.label()}</span></button
              >
            {/each}
          </div>
          <p class="field-hint create-about">{KINDS.find((k) => k.kind === chosen)?.about()}</p>
        </div>
      {/if}
      <div class="field create-where">
        <span class="field-label" id="create-where-label">{t("Where")}</span>
        <Select value={where} options={places} onchange={(v) => (where = v)} boxed search={t("Search pages")} label={t("Where")} />
      </div>
    </div>
    <div class="modal-foot">
      <button type="button" class="btn ghost" onclick={onclose}>{t("Cancel")}</button>
      <button type="submit" class="btn primary" disabled={busy}>{t("Create")}</button>
    </div>
  </form>
</Modal>
