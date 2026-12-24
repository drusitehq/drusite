<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  What a page shows above its title, as Notion does: its cover (a banner across the page area,
  which can be moved to show another part of a picture), its icon, and, on hover (always, on a
  touch screen), Add icon, Add cover and Add description for what it doesn't have yet.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { PageCover, PageIcon, PageId, PageInfo } from "../../core/types";
  import { attachmentUrl } from "../../editor/attachments";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import { GRADIENTS, gradientCss } from "./covers";
  import PageIconView from "./PageIcon.svelte";

  let {
    client,
    info,
    readOnly = false,
    describing = false,
    ondescribe,
    ontag,
    ensure,
    onerror,
  }: {
    client: CoreClient;
    info: PageInfo | null;
    readOnly?: boolean;
    /** The description is being written (so Add description isn't offered). */
    describing?: boolean;
    /** Add description was chosen: show the field under the title. */
    ondescribe?: () => void;
    /** Add tag was chosen, on a canvas: any other page has it under its title. */
    ontag?: () => void;
    /** The page's ID, making it first if it isn't stored yet (a journal day not written in). */
    ensure?: () => Promise<PageId>;
    onerror: (e: unknown) => void;
  } = $props();

  const pageId = async (i: PageInfo) => (ensure ? await ensure() : i.id);

  let iconPicker = $state<HTMLElement | null>(null);
  let coverPicker = $state<HTMLElement | null>(null);

  // What was just chosen shows at once, before the page list comes back with it.
  let icon = $state<PageIcon | null>(null);
  let cover = $state<PageCover | null>(null);
  $effect(() => {
    icon = info?.icon ?? null;
  });
  $effect(() => {
    if (!moving) cover = info?.cover ?? null;
  });

  async function setIcon(next: PageIcon | null) {
    if (!info) return;
    iconPicker = null;
    icon = next;
    try {
      await client.setPageIcon(await pageId(info), next);
    } catch (e) {
      icon = info.icon;
      onerror(e);
    }
  }

  async function setCover(next: PageCover | null) {
    if (!info) return;
    coverPicker = null;
    cover = next;
    try {
      await client.setPageCover(await pageId(info), next);
    } catch (e) {
      cover = info.cover;
      onerror(e);
    }
  }

  // The pickers and the emoji are loaded the first time they're wanted, not with every page.
  async function addIcon() {
    const { EMOJI } = await import("./emoji");
    const friendly = EMOJI.filter((g) => ["Smileys", "Nature", "Food", "Places", "Activities", "Objects"].includes(g.name)).flatMap((g) => g.emoji);
    void setIcon({ type: "emoji", emoji: friendly[Math.floor(Math.random() * friendly.length)]![0] });
  }

  function addCover() {
    const g = GRADIENTS[Math.floor(Math.random() * GRADIENTS.length)]!;
    void setCover({ image: { type: "gradient", name: g.name }, position: 50 });
  }

  // ---- The cover's picture, and moving it ----

  let coverUrl = $state<string | null>(null);
  $effect(() => {
    coverUrl = null;
    const image = cover?.image;
    if (image?.type !== "image") return;
    let gone = false;
    attachmentUrl(image.file.blob, image.file.mime).then(
      (u) => !gone && (coverUrl = u),
      () => {},
    );
    return () => (gone = true);
  });

  /** Moving the picture: where it was, to put it back on Cancel. */
  let moving = $state<{ from: number } | null>(null);
  let banner = $state<HTMLElement>(null!);
  let img = $state<HTMLImageElement | null>(null);
  let drag: { y: number; position: number; overflow: number } | null = null;

  function startMoving() {
    if (cover) moving = { from: cover.position };
  }

  function down(e: PointerEvent) {
    if (!moving || !cover || !img || e.button !== 0) return;
    e.preventDefault();
    const shown = banner.clientWidth * (img.naturalHeight / Math.max(1, img.naturalWidth));
    drag = { y: e.clientY, position: cover.position, overflow: Math.max(1, shown - banner.clientHeight) };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (!drag || !cover) return;
    const position = Math.round(Math.min(100, Math.max(0, drag.position - ((e.clientY - drag.y) / drag.overflow) * 100)));
    cover = { ...cover, position };
  }

  function up() {
    drag = null;
  }

  /** While moving: arrow keys move it, Enter keeps it, Escape puts it back. */
  function nudge(e: KeyboardEvent) {
    if (!moving || !cover) return;
    if (e.key === "Enter") {
      e.preventDefault();
      void saveMove();
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      cancelMove();
      return;
    }
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    const step = e.key === "ArrowUp" ? 5 : -5;
    cover = { ...cover, position: Math.min(100, Math.max(0, cover.position + step)) };
  }

  async function saveMove() {
    const c = cover;
    moving = null;
    if (c) await setCover(c);
  }

  function cancelMove() {
    if (moving && cover) cover = { ...cover, position: moving.from };
    moving = null;
  }

  const offers = $derived(!readOnly && info !== null && (!icon || !cover || (!info.description && !describing)));
</script>

<svelte:window onkeydown={nudge} />

{#if cover}
  <div
    class="page-cover"
    class:moving
    bind:this={banner}
    style:background={cover.image.type === "gradient" ? gradientCss(cover.image.name) : null}
    data-testid="page-cover"
  >
    {#if cover.image.type === "image" && coverUrl}
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <img
        bind:this={img}
        class="page-cover-image"
        src={coverUrl}
        alt=""
        draggable="false"
        style:object-position="50% {cover.position}%"
        onpointerdown={down}
        onpointermove={move}
        onpointerup={up}
        onpointercancel={up}
      />
    {/if}
    {#if moving}
      <span class="page-cover-hint" role="status">{t("Drag the picture, or use the arrow keys, to move it")}</span>
    {/if}
    {#if !readOnly}
      <div class="page-cover-actions" class:shown={moving}>
        {#if moving}
          <button class="btn small" onclick={saveMove}>{t("Save position")}</button>
          <button class="btn small" onclick={cancelMove}>{t("Cancel")}</button>
        {:else}
          <button class="btn small" aria-haspopup="dialog" onclick={(e) => (coverPicker = coverPicker ? null : e.currentTarget)}>{t("Change cover")}</button>
          {#if cover.image.type === "image"}<button class="btn small" onclick={startMoving}>{t("Reposition")}</button>{/if}
        {/if}
      </div>
    {/if}
  </div>
{/if}

<div class="page-head" class:has-cover={!!cover} class:has-icon={!!icon}>
  {#if icon}
    <button
      class="page-head-icon"
      aria-label={t("Change icon")}
      aria-haspopup="dialog"
      disabled={readOnly}
      onclick={(e) => (iconPicker = iconPicker ? null : e.currentTarget)}
    >
      <PageIconView {icon} size={icon.type === "emoji" ? 62 : 78} />
    </button>
  {/if}
  {#if offers}
    <div class="page-head-actions">
      {#if !icon}
        <button class="btn small ghost" onclick={addIcon}><Icon name="smile" size={15} />{t("Add icon")}</button>
      {/if}
      {#if !cover}
        <button class="btn small ghost" onclick={addCover}><Icon name="image" size={15} />{t("Add cover")}</button>
      {/if}
      {#if info && !info.description && !describing}
        <button class="btn small ghost" onclick={() => ondescribe?.()}><Icon name="text" size={15} />{t("Add description")}</button>
      {/if}
      {#if ontag}
        <button class="btn small ghost" onclick={ontag}><Icon name="tag" size={15} />{t("Add tag")}</button>
      {/if}
    </div>
  {/if}
</div>

{#if iconPicker}
  {#await import("./IconPicker.svelte") then { default: IconPicker }}
    <IconPicker {client} anchor={iconPicker} {icon} onpick={setIcon} onclose={() => (iconPicker = null)} {onerror} />
  {/await}
{/if}
{#if coverPicker}
  {#await import("./CoverPicker.svelte") then { default: CoverPicker }}
    <CoverPicker {client} anchor={coverPicker} {cover} onpick={setCover} onclose={() => (coverPicker = null)} {onerror} />
  {/await}
{/if}
