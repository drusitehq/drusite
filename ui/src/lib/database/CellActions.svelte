<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  What a cell offers while the pointer is on it, at its right edge, as Notion's do: Copy, for a
  value that's text (a number, a link, an address), and Edit, for a link, an email or a phone
  number, whose own click opens it rather than editing it. (On a touch screen there's no pointer
  to bring these up: there a tap on the link opens the cell's editor, see CellValue.)
-->
<script lang="ts">
  import { tick } from "svelte";

  import type { Cell, PropertyDef } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import { showHint, tip } from "../ui/hint";

  let {
    prop,
    cell,
    onedit,
  }: {
    prop: PropertyDef;
    cell: Cell | undefined;
    /** Edits the cell (the button is where it was asked from); given for a link, whose click
     *  opens it. */
    onedit?: (from: HTMLElement) => void;
  } = $props();

  /** What Copy copies: the value as it's typed, or the text the cell shows. */
  const copyable = $derived.by(() => {
    const v = cell?.value;
    if (v && (v.type === "url" || v.type === "email" || v.type === "phone" || v.type === "text")) return v.value;
    if (v?.type === "number") return String(v.value);
    if (cell?.error) return "";
    const k = prop.kind.type;
    const plain = k === "number" || k === "formula" || k === "rollup" || k === "uniqueId" || k === "createdTime" || k === "editedTime" || k === "date";
    return plain ? (cell?.text ?? "") : "";
  });
  /** A value whose click opens it (a web address, an email, a phone number) rather than editing it. */
  const link = $derived(!!cell?.value && (cell.value.type === "url" || cell.value.type === "email" || cell.value.type === "phone"));
  let copied = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function copy(e: MouseEvent) {
    e.stopPropagation();
    const button = e.currentTarget as HTMLElement;
    try {
      await navigator.clipboard.writeText(copyable);
      copied = true;
      // Its hint says so at once, as Notion's does.
      await tick();
      showHint(button);
      clearTimeout(timer);
      timer = setTimeout(() => (copied = false), 1500);
    } catch {
      // The clipboard refused (no permission): nothing to show but the value itself.
    }
  }
</script>

{#if copyable || (link && onedit)}
  <span class="cell-actions">
    {#if link && onedit}
      <button
        class="icon-btn cell-action"
        aria-label={t("Edit {name}", { name: prop.name })}
        use:tip={t("Edit")}
        onclick={(e) => {
          e.stopPropagation();
          onedit(e.currentTarget as HTMLElement);
        }}><Icon name="pencil" size={14} /></button
      >
    {/if}
    {#if copyable}
      <button class="icon-btn cell-action" aria-label={copied ? t("Copied") : t("Copy {name}", { name: prop.name })} use:tip={copied ? t("Copied") : t("Copy to clipboard")} onclick={copy}
        ><Icon name={copied ? "check" : "copy"} size={14} /></button
      >
    {/if}
  </span>
{/if}
