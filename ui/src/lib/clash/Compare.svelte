<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A day's two entries side by side, line by line, with what only one of them has marked. One of them
  can be kept, or they're brought together: then what both have is there once, and the lines they
  answer differently are asked about.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { ComparedLine, PageId } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Modal from "../ui/Modal.svelte";
  import Line from "./Line.svelte";

  let {
    client,
    left,
    right,
    title,
    onkeep,
    onjoin,
    onclose,
    onerror,
  }: {
    client: CoreClient;
    left: PageId;
    right: PageId;
    /** The day. */
    title: string;
    /** Keeps this one; the other goes to the trash. */
    onkeep: (keep: PageId, drop: PageId) => void;
    onjoin: () => void;
    onclose: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  let rows = $state<ComparedLine[] | null>(null);

  onMount(() => {
    client
      .compareEntries(left, right)
      .then((r) => (rows = r.filter((row) => [row.left, row.right].some((b) => b && (b.kind.type !== "paragraph" || b.spans.some((s) => s.text.trim()))))))
      .catch(onerror);
  });
</script>

<Modal {title} phone="full" class="clash-compare" {onclose}>
  <div class="modal-body">
    <p class="clash-intro">{t("Two entries for this day. What only one of them has is marked.")}</p>
    <div class="compare" role="table" aria-label={t("Two entries for this day. What only one of them has is marked.")}>
      <div class="compare-row compare-head" role="row">
        <div class="compare-cell" role="columnheader">
          <span class="clash-who">{t("This entry")}</span>
          <button class="btn small" onclick={() => onkeep(left, right)}>{t("Keep this")}</button>
        </div>
        <div class="compare-cell" role="columnheader">
          <span class="clash-who">{t("The other entry")}</span>
          <button class="btn small" onclick={() => onkeep(right, left)}>{t("Keep this")}</button>
        </div>
      </div>
      {#each rows ?? [] as row, i (i)}
        {@const same = row.left?.status === "same"}
        <div class="compare-row" class:same role="row">
          {#each [row.left, row.right] as line, side (side)}
            <div class="compare-cell" role="cell">
              {#if line}<Line kind={line.kind} spans={line.spans} />{/if}
            </div>
          {/each}
        </div>
      {/each}
    </div>
  </div>
  <div class="modal-foot">
    <span class="modal-foot-text">{t("Brought together, what both have is there once.")}</span>
    <button class="btn primary" onclick={onjoin}>{t("Bring them together")}</button>
  </div>
</Modal>
