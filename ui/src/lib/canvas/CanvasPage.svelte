<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A canvas as a page: its title over the board, which fills the rest of the page area. -->
<script lang="ts">
  import { onMount } from "svelte";

  import { CoreError, type CoreClient } from "../../core/client";
  import type { BlockId, PageId, PageInfo, ShapeId } from "../../core/types";
  import { t } from "../i18n/i18n";
  import PageDescription from "../page/PageDescription.svelte";
  import { autosize, oneLine } from "../ui/autosize";
  import PageHeader from "../page/PageHeader.svelte";
  import PageTags from "../tags/PageTags.svelte";
  import Board from "./Board.svelte";
  import { CanvasDoc } from "./doc.svelte";

  let {
    client,
    page,
    title,
    pages,
    readOnly = false,
    reveal = null,
    onselect,
    onopentag,
    onopened,
    onerror,
  }: {
    client: CoreClient;
    page: PageId;
    title: string;
    pages: PageInfo[];
    readOnly?: boolean;
    /** A block to show (from a search hit): the shape whose text it is. */
    reveal?: { block: BlockId; seq: number } | null;
    onselect: (id: PageId) => void;
    /** Opens the pages that have a tag. */
    onopentag: (tag: string) => void;
    onopened: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  const id = page;
  // svelte-ignore state_referenced_locally
  const doc = new CanvasDoc(client, id, onerror);
  let ready = $state(false);
  let arriving = $state(false);
  let focusShape = $state<ShapeId | null>(null);
  let draft = $state("");
  let typing = $state(false);
  let renaming: ReturnType<typeof setTimeout> | undefined;
  /** Add tag was chosen: the tags' row shows, without any yet. */
  let tagging = $state(false);
  /** Add description was chosen: its field shows under the title until it loses the focus. */
  let describing = $state(false);
  const info = $derived(pages.find((p) => p.id === id) ?? null);

  $effect(() => {
    if (renaming === undefined && !typing) draft = title;
  });

  function rename() {
    if (/[\r\n]/.test(draft)) draft = oneLine(draft);
    clearTimeout(renaming);
    renaming = setTimeout(async () => {
      renaming = undefined;
      try {
        await client.renamePage(id, draft);
      } catch (e) {
        onerror(e);
      }
    }, 300);
  }

  onMount(() => {
    let closed = false;
    (async () => {
      const deadline = Date.now() + 60_000;
      for (;;) {
        try {
          const view = await doc.open();
          if (closed) {
            await doc.close();
            return;
          }
          if (reveal) {
            const b = view.blocks.find((x) => x.id === reveal!.block);
            if (b?.kind.type === "canvasText") focusShape = b.kind.shape;
          }
          arriving = false;
          ready = true;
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
      void (async () => {
        if (renaming !== undefined) {
          clearTimeout(renaming);
          await client.renamePage(id, draft).catch(() => {});
        }
        await doc.close();
      })();
    };
  });
</script>

<article class="page canvas-page" class:has-cover={!!info?.cover}>
  <PageHeader {client} {info} {readOnly} {describing} ondescribe={() => (describing = true)} ontag={info && !info.tags.length && !tagging ? () => (tagging = true) : undefined} {onerror} />
  <textarea
    use:autosize={draft}
    class="page-title canvas-title"
    rows="1"
    placeholder={t("Untitled")}
    aria-label={t("Canvas title")}
    bind:value={draft}
    oninput={rename}
    readonly={readOnly}
    onfocus={() => (typing = true)}
    onblur={() => (typing = false)}
    onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), (e.currentTarget as HTMLTextAreaElement).blur())}
  ></textarea>
  {#if info && (info.description || describing)}
    <PageDescription {client} {info} {readOnly} focus={describing} ondone={() => (describing = false)} {onerror} />
  {/if}
  {#if info && (info.tags.length > 0 || tagging)}
    <PageTags {client} page={info} {pages} {onopentag} {readOnly} picker={tagging} {onerror} />
  {/if}
  {#if arriving}
    <p class="page-arriving">{t("This canvas is still on its way from the server…")}</p>
  {/if}
  <div class="canvas-area">
    {#if ready}
      <Board {client} {doc} canvas={id} title={draft} {pages} {readOnly} {focusShape} onopenpage={onselect} {onerror} />
    {/if}
  </div>
</article>
