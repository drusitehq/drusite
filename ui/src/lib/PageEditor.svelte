<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount, type Snippet } from "svelte";
  import { TextSelection } from "prosemirror-state";

  import { CoreError, type CoreClient } from "../core/client";
  import type { BlockId, JournalDraft, PageId, PageInfo, PageView } from "../core/types";
  import { findBlock } from "../editor/tree";
  import Properties from "./Properties.svelte";
  import PageTags from "./tags/PageTags.svelte";
  import { focusEnd } from "../editor/commands";
  import { type Editor, createEditor } from "../editor/editor";
  import PhoneToolbar from "./PhoneToolbar.svelte";
  import Database from "./database/Database.svelte";
  import RowProperties from "./database/RowProperties.svelte";
  import Outline from "./Outline.svelte";
  import Backlinks from "./page/Backlinks.svelte";
  import SameDay from "./page/SameDay.svelte";
  import Clashes from "./clash/Clashes.svelte";
  import PageDescription from "./page/PageDescription.svelte";
  import { autosize, oneLine } from "./ui/autosize";
  import PageHeader from "./page/PageHeader.svelte";
  import { t } from "./i18n/i18n";

  let {
    client,
    page,
    title,
    info,
    pages,
    reveal = null,
    day = null,
    oncreated,
    onentry,
    onselect,
    onopentag,
    onopened,
    onerror,
    ondelete,
  }: {
    client: CoreClient;
    page: PageId;
    title: string;
    /** The page's entry in the page list: its kind and properties. */
    info: PageInfo | null;
    pages: PageInfo[];
    /** A block to scroll to and put the cursor in (from a search hit). */
    reveal?: { block: BlockId; seq: number } | null;
    /**
     * A journal day with no entry yet, shown ready to write (`page` is ignored). Nothing is
     * stored until the first change (typing, the title, the mood or a property), which makes
     * the entry from the template and carries on in it; `oncreated` hears of it.
     */
    day?: { date: string; draft: JournalDraft } | null;
    oncreated?: (page: PageInfo) => void;
    /** The day got its entry from another device, before anything was written here. */
    onentry?: (page: PageInfo) => void;
    onselect: (id: PageId) => void;
    /** Opens the pages that have a tag. */
    onopentag: (tag: string) => void;
    onopened: () => void;
    onerror: (e: unknown) => void;
    /** Moves a page (a database's row) to the trash, with the app's Undo. */
    ondelete?: (pages: PageId | PageId[]) => void | Promise<void>;
  } = $props();

  // This editor's page, fixed when it's made. The `page` prop is live: once the app switches to
  // another page, it already names that one while this editor is still saving and closing.
  // svelte-ignore state_referenced_locally
  const unsaved = day;
  /** None until a day's first change makes its entry. */
  // svelte-ignore state_referenced_locally
  let id = $state<PageId | null>(unsaved ? null : page);
  // svelte-ignore state_referenced_locally
  const existing = page;

  /** The page's ID, making the day's entry first if there isn't one yet. */
  function ensure(): Promise<PageId> {
    if (id) return Promise.resolve(id);
    if (editor) return editor.sync.ready() as Promise<PageId>;
    return materialize().then((v) => v.id);
  }

  /** Makes the day's entry and opens it (closed with the editor); once, whoever asks first. */
  let made: Promise<PageView> | null = null;
  function materialize(): Promise<PageView> {
    made ??= (async () => {
      const { page: entry } = await client.openJournalDay(unsaved!.date);
      const view = await client.openPage(entry.id);
      id = entry.id;
      oncreated?.(entry);
      return view;
    })();
    made.catch(() => (made = null));
    return made;
  }

  $effect(() => {
    if (!unsaved || id !== null || made) return;
    const there = pages.find(
      (p) => p.kind === "journal" && !p.template && p.properties.some((x) => x.name === "Date" && x.value.type === "date" && x.value.value === unsaved.date),
    );
    if (there) onentry?.(there);
  });

  let mount = $state<HTMLDivElement>(null!);
  let editor: Editor | null = null;
  // The phone toolbar shows while the editor has the focus, on touch screens only.
  const touch = window.matchMedia?.("(pointer: coarse)").matches ?? false;
  let editorView = $state<Editor["view"] | null>(null);
  let editorOpen = $state<Editor | null>(null);
  let focused = $state(false);
  /** The page's document hasn't come from the server yet. */
  let arriving = $state(false);
  let draft = $state("");
  let renaming: ReturnType<typeof setTimeout> | undefined;

  /** The title field has the focus: what's typed there is the title, whatever comes back. */
  let typing = $state(false);

  // Follow renames from elsewhere, but not into the field while it's being typed in: a save of
  // an earlier draft can come back after a later one went out (typing pauses between words), and
  // would cut off what was typed since. After the field loses the focus, the last save's own
  // title comes back last.
  $effect(() => {
    if (renaming === undefined && !typing) draft = title;
  });

  function rename() {
    if (/[\r\n]/.test(draft)) draft = oneLine(draft);
    clearTimeout(renaming);
    renaming = setTimeout(async () => {
      renaming = undefined;
      try {
        await client.renamePage(await ensure(), draft);
      } catch (e) {
        onerror(e);
      }
    }, 300);
  }

  function titleKey(e: KeyboardEvent) {
    if (e.key !== "Enter" && e.key !== "ArrowDown") return;
    // A title that wraps: ArrowDown moves down its lines first, and leaves it from the end.
    if (e.key === "ArrowDown" && titleInput.selectionEnd !== titleInput.value.length) return;
    e.preventDefault();
    if (!editor) return;
    const { view } = editor;
    view.dispatch(view.state.tr.setSelection(TextSelection.atStart(view.state.doc)));
    view.focus();
  }

  let titleInput: HTMLTextAreaElement;

  /** `at` is in a dialog or a menu over this page, rather than one this page is shown in. */
  function coveredBy(at: Element | null): boolean {
    const over = at?.closest('[role="dialog"], [role="menu"]');
    return !!over && !over.contains(titleInput);
  }

  /** Add description was chosen: its field shows under the title, empty, until it loses the focus. */
  let describing = $state(false);

  /** Enter in the description goes on to the page's text, as Enter in the title does. */
  function toBody() {
    if (!editor) return;
    const { view } = editor;
    view.dispatch(view.state.tr.setSelection(TextSelection.atStart(view.state.doc)));
    view.focus();
  }

  /** Puts the cursor at the start of `block` and scrolls it into view. */
  function showBlock(block: BlockId): boolean {
    if (!editor) return false;
    const { view } = editor;
    const at = findBlock(view.state.doc, block) ?? -1;
    if (at < 0) return false;
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, at + 1)).scrollIntoView());
    view.focus();
    view.nodeDOM(at)?.parentElement?.querySelector(`[data-block-id="${block}"]`)?.classList.add("revealed");
    return true;
  }

  let revealed = 0;
  $effect(() => {
    if (!reveal || reveal.seq === revealed || !editorView) return;
    revealed = reveal.seq;
    // A link to a block that's gone opens its page all the same, and says so.
    if (!showBlock(reveal.block)) window.dispatchEvent(new CustomEvent("drusite:notice", { detail: t("This block no longer exists, so the page opened at its top.") }));
  });

  /**
   * Arrow Up on the first line of the page goes to the title, unless the editor used it already
   * (the slash menu moving its highlight up).
   */
  function bodyKey(e: KeyboardEvent) {
    if (e.defaultPrevented || e.key !== "ArrowUp" || e.shiftKey || e.altKey || e.metaKey || e.ctrlKey || !editor) return;
    const { view } = editor;
    const { head, empty } = view.state.selection;
    if (!empty || view.state.doc.resolve(head).index(0) !== 0 || !view.endOfTextblock("up")) return;
    e.preventDefault();
    titleInput.focus();
    titleInput.setSelectionRange(titleInput.value.length, titleInput.value.length);
  }

  /** A click in the space below the last block continues the page there. */
  function tailDown(e: MouseEvent) {
    if (!editor || e.button !== 0) return;
    e.preventDefault();
    const { view } = editor;
    focusEnd(view.state, view.dispatch);
    view.focus();
  }

  // A database's page shows its views, not a document (as a full-page database in Notion).
  // svelte-ignore state_referenced_locally
  const isDatabase = info?.kind === "database";
  /** Locked (⋯ → Lock page): the page reads as it is, and nothing on it changes. */
  const locked = $derived(!!info?.locked);
  // The editor reads `locked` as it changes; this has it look again.
  $effect(() => {
    void locked;
    editorView?.setProps({});
  });
  // A day not written in yet is a row too when its entry will be one: the journal is a database,
  // or there's no journal yet (the first entry makes one). Its columns show once it's made.
  /** A journal entry: a template in the journal's database isn't one. */
  const entry = $derived(info?.kind === "journal" && !info.template);
  const isRow = $derived(
    id === null
      ? !info?.parent || pages.find((p) => p.id === info?.parent)?.kind === "database"
      : !!info?.parent && pages.find((p) => p.id === info?.parent)?.kind === "database",
  );

  onMount(() => {
    if (isDatabase) {
      onopened();
      return;
    }
    let closed = false;
    if (unsaved) {
      // Shown from the draft: the editor makes the entry on the first change.
      editor = createEditor(mount, client, { id: "" as PageId, title: unsaved.draft.title, blocks: unsaved.draft.blocks, shapes: [] }, onerror, onselect, materialize, () => locked);
      editorView = editor.view;
      editorOpen = editor;
      if (!touch) editor.view.focus();
      onopened();
    }
    const stop = client.subscribe((event) => {
      if (!editor) return;
      if (event.type === "pageReloaded" && event.view.id === id) void editor.sync.reload(event.view);
      if (event.type === "pageChanged" && event.page === id) void editor.sync.reload();
    });
    if (!unsaved) (async () => {
      // A page another device just made can be in the page list before its own document
      // arrives; wait for it rather than fail.
      const deadline = Date.now() + 60_000;
      for (;;) {
        try {
          const view = await client.openPage(existing);
          if (closed) {
            await client.closePage(existing).catch(() => {});
            return;
          }
          arriving = false;
          editor = createEditor(mount, client, view, onerror, onselect, undefined, () => locked);
          editorView = editor.view;
          editorOpen = editor;
          // A new page starts in its title. Otherwise the cursor goes to the text, except on a
          // touch screen: there that would open the keyboard over a page just opened to read
          // (Notion's phone apps open a page without one).
          if (coveredBy(document.activeElement)) {
            // Opened over the page while it loaded (Search, a menu): what's typed goes there.
          } else if (view.title === "") titleInput.focus();
          else if (!touch) editor.view.focus();
          onopened();
          return;
        } catch (e) {
          if (closed) return;
          if (!(e instanceof CoreError && e.code === "unknownPage") || Date.now() > deadline) {
            arriving = false;
            onerror(e);
            return;
          }
          arriving = true;
          await new Promise((r) => setTimeout(r, 500));
        }
      }
    })();
    return () => {
      closed = true;
      stop();
      const e = editor;
      editor = null;
      editorView = null;
      editorOpen = null;
      void (async () => {
        if (renaming !== undefined) {
          clearTimeout(renaming);
          await ensure()
            .then((page) => client.renamePage(page, draft))
            .catch((err) => {
              if (!(err instanceof CoreError && err.code === "unknownPage")) onerror(err);
            });
        }
        if (!e) return;
        await e.close();
        // A day left without a change: nothing was made, so nothing to close.
        if (unsaved && made === null) return;
        if (made) await made.catch(() => {});
        if (id === null) return;
        // Gone already (deleted, or given up for the account's notes) is fine.
        await client.closePage(id).catch((err) => {
          if (!(err instanceof CoreError && err.code === "unknownPage")) onerror(err);
        });
      })();
    };
  });
</script>

<article class="page" class:journal-page={entry} class:database-page={isDatabase} class:has-cover={!!info?.cover} class:locked>
  <PageHeader {client} {info} {describing} readOnly={locked} ondescribe={() => (describing = true)} {ensure} {onerror} />
  <textarea
    bind:this={titleInput}
    use:autosize={draft}
    class="page-title"
    rows="1"
    placeholder={t("Untitled")}
    aria-label={t("Page title")}
    readonly={locked || entry}
    title={entry ? t("A journal entry is named after its day") : undefined}
    bind:value={draft}
    oninput={rename}
    onkeydown={titleKey}
    onfocus={() => (typing = true)}
    onblur={() => (typing = false)}
  ></textarea>
  {#if info && (info.description || describing)}
    <PageDescription {client} {info} readOnly={locked} focus={describing} ondone={() => (describing = false)} onenter={toBody} {ensure} {onerror} />
  {/if}
  {#if entry && id !== null}
    <SameDay {client} page={info!} {pages} readOnly={locked} {onselect} {onerror} {ondelete} />
  {/if}
  {#if id !== null && !isDatabase}
    <Clashes {client} page={id} readOnly={locked} {onerror} />
  {/if}
  {#if id !== null}
    <Backlinks {client} page={id} {pages} {onselect} />
  {/if}
  {#snippet tags(more?: Snippet)}
    <PageTags {client} page={info!} {pages} {ensure} {onopentag} {onerror} readOnly={locked}>{@render more?.()}</PageTags>
  {/snippet}
  {#if isRow}
    {@render tags()}
    {#if entry}
      <!-- A journal entry in the journal's database: its date and mood, then the other columns. -->
      <Properties {client} page={info!} {onerror} {ensure} headOnly readOnly={locked} />
    {/if}
    {#if id !== null}
      <!-- A template in the journal's database is no entry: all its columns, as any row's. -->
      <RowProperties {client} page={id} {pages} onopen={onselect} {onerror} hide={entry ? ["date", "mood"] : []} readOnly={locked} />
    {/if}
  {:else if info && !isDatabase}
    <Properties {client} page={info} {onerror} {ensure} readOnly={locked} lead={tags} />
  {/if}
  {#if isDatabase}
    {#if info}{@render tags()}{/if}
    <Database {client} database={existing} {pages} onopen={onselect} {onerror} {ondelete} />
  {/if}
  {#if arriving}
    <p class="page-arriving">{t("This page is still on its way from the server…")}</p>
  {/if}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    hidden={isDatabase}
    class="page-body"
    bind:this={mount}
    onkeydown={bodyKey}
    onfocusin={() => (focused = true)}
    onfocusout={() => (focused = false)}
  ></div>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="page-tail" onmousedown={tailDown}></div>
</article>
{#if editorOpen && !isDatabase}
  <Outline editor={editorOpen} body={mount} />
{/if}
{#if touch && focused && editorView}
  <PhoneToolbar view={editorView} />
{/if}
