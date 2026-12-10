<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A canvas inside a page: a live, read-only preview, with Open and a choice of frame. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId, PageInfo, Shape, ShapeId } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Preview from "./Preview.svelte";

  let {
    client,
    canvas,
    frame,
    height,
    pages,
    onopen,
    onframe,
    onheight,
  }: {
    client: CoreClient;
    canvas: PageId;
    frame: ShapeId | null;
    height: number;
    pages: PageInfo[];
    onopen: (id: PageId) => void;
    onframe: (frame: ShapeId | null) => void;
    onheight: (height: number) => void;
  } = $props();

  let shapes = $state<Shape[]>([]);
  let failed = $state(false);
  let h = $state(0);
  $effect(() => {
    h = height;
  });

  const info = $derived(pages.find((p) => p.id === canvas));
  const frames = $derived(shapes.filter((s) => s.kind === "frame"));

  onMount(() => {
    // svelte-ignore state_referenced_locally
    const id = canvas;
    let open = false;
    let closed = false;
    const byId = new Map<ShapeId, Shape>();
    const stop = client.subscribe((e) => {
      if (e.type === "pageChanged" && e.page === id && (e.patch.shapes.length || e.patch.shapesRemoved.length)) {
        for (const s of e.patch.shapes) byId.set(s.id, s);
        for (const r of e.patch.shapesRemoved) byId.delete(r);
        shapes = [...byId.values()];
      }
      if (e.type === "pageReloaded" && e.view.id === id) {
        byId.clear();
        for (const s of e.view.shapes) byId.set(s.id, s);
        shapes = [...byId.values()];
      }
    });
    client
      .openPage(id)
      .then((view) => {
        open = true;
        if (closed) return void client.closePage(id).catch(() => {});
        for (const s of view.shapes) byId.set(s.id, s);
        shapes = [...byId.values()];
      })
      .catch(() => (failed = true));
    return () => {
      closed = true;
      stop();
      if (open) void client.closePage(id).catch(() => {});
    };
  });

  function resizeStart(e: PointerEvent) {
    e.preventDefault();
    const y0 = e.clientY;
    const h0 = h;
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => (h = Math.min(1200, Math.max(200, Math.round(h0 + ev.clientY - y0))));
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      if (h !== height) onheight(h);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  }
</script>

<div class="block-canvas-inner" style:height="{h}px">
  {#if !info || failed}
    <div class="canvas-no-access"><span><Icon name="lock" size={14} /> {t("You don't have access to this page")}</span></div>
  {:else}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div style:height="100%" onclick={() => onopen(canvas)}>
      <Preview {shapes} {frame} {pages} label={t("Canvas: {title}", { title: info.title || t("Untitled") })} />
    </div>
    <div class="canvas-preview-bar">
      {#if frames.length}
        <select class="select small" aria-label={t("Show")} value={frame ?? ""} onchange={(e) => onframe((e.currentTarget.value || null) as ShapeId | null)}>
          <option value="">{t("Whole canvas")}</option>
          {#each frames as f (f.id)}<option value={f.id}>{f.name || t("Frame")}</option>{/each}
        </select>
      {/if}
      <button type="button" class="btn small" onclick={() => onopen(canvas)}><Icon name="maximize-2" size={14} /> {t("Open")}</button>
    </div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="block-canvas-resize" onpointerdown={resizeStart}></div>
  {/if}
</div>
