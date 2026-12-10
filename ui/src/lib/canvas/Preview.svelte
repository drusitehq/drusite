<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A canvas drawn read-only and fitted to its box (or one of its frames): a canvas inside a page,
  and a version in history. It never takes the scroll or a drag, so a page with one scrolls past
  it as past an image.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { PageInfo, Shape, ShapeId } from "../../core/types";
  import { type Mark, type Paint, draw, drawTexts, readPaint } from "./draw";
  import { type Camera, byZ, fit } from "./geometry";
  import { boundsOf } from "./shapes";
  import { t } from "../i18n/i18n";

  let {
    shapes,
    frame = null,
    marks,
    pages = [],
    label,
  }: {
    shapes: Shape[];
    frame?: ShapeId | null;
    marks?: ReadonlyMap<ShapeId, Mark>;
    pages?: PageInfo[];
    label: string;
  } = $props();

  let host = $state<HTMLDivElement>(null!);
  let surface = $state<HTMLCanvasElement>(null!);
  let width = $state(0);
  let height = $state(0);
  let dpr = $state(window.devicePixelRatio || 1);
  let paint = $state.raw<Paint | null>(null);
  const images = new Map<string, CanvasImageSource>();

  const all = $derived(new Map(shapes.map((s) => [s.id, s])));
  const ordered = $derived([...shapes].sort(byZ));
  const camera = $derived.by((): Camera => {
    const f = frame ? all.get(frame) : undefined;
    const r = f && f.kind === "frame" ? { x: f.at[0], y: f.at[1], w: f.size[0], h: f.size[1] } : boundsOf(ordered, all);
    return fit(r, width, height, 16, 1);
  });

  $effect(() => {
    void [ordered, camera, width, height, dpr, marks];
    const ctx = surface?.getContext("2d");
    if (!ctx || width === 0) return;
    paint ??= readPaint(host);
    draw(ctx, ordered, all, paint, { camera, dpr, width, height, selected: new Set(), hover: null, images, marks });
    drawTexts(ctx, ordered, all, paint, camera, dpr, (s) => (s.page ? (pages.find((p) => p.id === s.page)?.title ?? t("No access")) || t("Untitled") : null));
  });

  onMount(() => {
    const ro = new ResizeObserver(() => {
      const r = host.getBoundingClientRect();
      width = r.width;
      height = r.height;
      dpr = window.devicePixelRatio || 1;
    });
    ro.observe(host);
    const obs = new MutationObserver(() => (paint = null));
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => {
      ro.disconnect();
      obs.disconnect();
    };
  });
</script>

<div class="canvas-preview" bind:this={host} role="img" aria-label={label}>
  <canvas bind:this={surface} width={Math.round(width * dpr)} height={Math.round(height * dpr)} style:width="{width}px" style:height="{height}px"></canvas>
  {#if shapes.length === 0}
    <div class="canvas-preview-empty">{t("Empty canvas")}</div>
  {/if}
</div>
