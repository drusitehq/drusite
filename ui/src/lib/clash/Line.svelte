<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A line of a page as it reads, with what the other version doesn't have marked. -->
<script lang="ts">
  import type { BlockKind, DiffSpan } from "../../core/types";
  import { t } from "../i18n/i18n";

  let { kind, spans }: { kind: BlockKind; spans: DiffSpan[] } = $props();

  const empty = $derived(spans.every((s) => s.text.trim() === ""));
</script>

<div class="clash-line kind-{kind.type}" class:todo-done={kind.type === "todo" && kind.checked}>
  {#if kind.type === "todo"}<input type="checkbox" class="checkbox" checked={kind.checked} disabled />{/if}
  {#if kind.type === "divider"}
    <hr />
  {:else}
    <span class="clash-text" class:clash-empty={empty}
      >{#if empty}{t("Empty")}{:else}{#each spans as s, i (i)}{#if s.op === "ins"}<mark>{s.text}</mark>{:else}{s.text}{/if}{/each}{/if}</span
    >
  {/if}
</div>
