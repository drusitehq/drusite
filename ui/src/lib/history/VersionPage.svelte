<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A version of a page, read-only, with its changes highlighted, and next and previous change. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { BlockKind, ShapeId, VersionBlock, VersionView } from "../../core/types";
  import { locale, plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import type { Mark } from "../canvas/draw";

  let { version }: { version: VersionView } = $props();

  let body = $state<HTMLElement | null>(null);
  let at = $state(0);

  /** Every highlighted place, in page order. */
  function marks(): HTMLElement[] {
    return [...(body?.querySelectorAll<HTMLElement>("[data-change]") ?? [])];
  }

  const total = $derived(version.changes);
  // A canvas's version: its board, with what changed outlined and what went drawn faintly.
  const isCanvas = $derived(version.shapes.length > 0);
  const shapeMarks = $derived(
    new Map<ShapeId, Mark>(version.shapes.filter((v) => v.status !== "same").map((v) => [v.shape.id, v.status === "added" ? "added" : v.status === "removed" ? "removed" : "changed"])),
  );
  const canvasPreview = $derived(isCanvas ? import("../canvas/Preview.svelte") : null);

  function go(step: number) {
    const all = marks();
    if (all.length === 0) return;
    at = (at + step + all.length) % all.length;
    for (const el of all) el.classList.remove("focused");
    const el = all[at]!;
    el.classList.add("focused");
    el.scrollIntoView({ block: "center", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  }

  $effect(() => {
    void version;
    at = -1;
  });

  onMount(() => {
    const key = (e: KeyboardEvent) => {
      if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
      e.preventDefault();
      go(e.key === "ArrowDown" ? 1 : -1);
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  function kindName(k: BlockKind): string {
    switch (k.type) {
      case "heading":
        return t("a heading {level}", { level: k.level.slice(1) });
      case "bulleted":
        return t("a bulleted item");
      case "numbered":
        return t("a numbered item");
      case "todo":
        return k.checked ? t("a ticked to-do") : t("a to-do");
      case "paragraph":
        return t("a paragraph");
      case "quote":
        return t("a quote");
      case "code":
        return t("a code block");
      case "divider":
        return t("a divider");
      case "callout":
        return t("a callout");
      case "toggle":
        return t("a toggle");
      case "query":
        return t("a query");
      case "database":
        return t("a database");
      case "attachment":
        return t("an attachment");
      case "meetingSection":
        return t("a meeting section");
      case "canvas":
        return t("a canvas");
      default:
        return (k as { type: string }).type;
    }
  }

  function tag(b: VersionBlock): string {
    return b.kind.type === "heading" ? `h${b.kind.level.slice(1)}` : "p";
  }
</script>

<div class="version-page" bind:this={body}>
  <h1 class="version-title">
    {#if version.oldTitle !== null}
      <del data-change>{version.oldTitle || t("Untitled")}</del>
      <ins>{version.title || t("Untitled")}</ins>
    {:else}
      {version.title || t("Untitled")}
    {/if}
  </h1>
  {#if version.fields.length > 0}
    <dl class="version-fields">
      {#each version.fields as f (f.name)}
        <div class="version-field" data-change>
          <dt>{f.name}</dt>
          <dd>
            {#if f.old}<del>{f.old}</del>{/if}
            {#if f.new}<ins>{f.new}</ins>{:else}<span class="version-muted">{t("removed")}</span>{/if}
          </dd>
        </div>
      {/each}
    </dl>
  {/if}
  {#if canvasPreview}
    {#await canvasPreview then { default: Preview }}
      <div class="version-canvas" data-change={shapeMarks.size ? "changed" : undefined}>
        <Preview shapes={version.shapes.map((v) => v.shape)} marks={shapeMarks} label={t("The canvas at this version")} />
      </div>
      {#if shapeMarks.size}
        <p class="version-muted version-canvas-key">
          {t("{added} added · {changed} changed · {removed} removed", {
            added: [...shapeMarks.values()].filter((m) => m === "added").length.toLocaleString(locale()),
            changed: [...shapeMarks.values()].filter((m) => m === "changed").length.toLocaleString(locale()),
            removed: [...shapeMarks.values()].filter((m) => m === "removed").length.toLocaleString(locale()),
          })}
        </p>
      {/if}
    {/await}
  {/if}
  <div class="version-blocks">
    {#each version.blocks as b (b.id + b.status)}
      <div
        class="version-block kind-{b.kind.type} status-{b.status}"
        class:todo-done={b.kind.type === "todo" && b.kind.checked}
        style:--indent={b.indent}
        data-change={b.status === "same" ? undefined : b.status}
        title={b.wasKind ? t("Was {kind}", { kind: kindName(b.wasKind) }) : b.status === "moved" ? t("Moved") : undefined}
      >
        {#if b.kind.type === "todo"}<input type="checkbox" class="checkbox" checked={b.kind.checked} disabled />{/if}
        {#if b.kind.type === "divider"}<hr />{/if}
        <svelte:element this={tag(b)} class="version-text">
          {#each b.spans as s, i (i)}
            {#if s.op === "ins"}<ins>{s.text}</ins>{:else if s.op === "del"}<del>{s.text}</del>{:else}{s.text}{/if}
          {/each}
        </svelte:element>
        {#if b.status === "moved"}<span class="version-note">{t("Moved")}</span>{/if}
      </div>
    {/each}
  </div>
</div>

<div class="version-nav" role="group" aria-label={t("Changes")}>
  {#if total > 0}
    <span class="version-count">{at >= 0
        ? plural(total, "{at} / {n} change", "{at} / {n} changes", { at: (at + 1).toLocaleString(locale()) })
        : plural(total, "{n} change", "{n} changes")}</span>
    <button class="icon-btn" aria-label={t("Previous change")} title={t("Previous change ({keys})", { keys: "⌥↑" })} onclick={() => go(-1)}><Icon name="chevron-up" size={14} /></button>
    <button class="icon-btn" aria-label={t("Next change")} title={t("Next change ({keys})", { keys: "⌥↓" })} onclick={() => go(1)}><Icon name="chevron-down" size={14} /></button>
  {:else}
    <span class="version-count">{t("No changes to the text")}</span>
  {/if}
</div>
