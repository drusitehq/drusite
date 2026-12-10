<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- The outline as a list, from the page menu: on phones and in windows with no room for the strip. -->
<script lang="ts">
  import Icon from "./ui/Icon.svelte";
  import Modal from "./ui/Modal.svelte";
  import { isTucked } from "../editor/outline";
  import { outline } from "./outline-state.svelte";
  import { t } from "./i18n/i18n";

  let { onclose }: { onclose: () => void } = $props();

  const NAMES = { summary: t("Summary"), notes: t("Notes"), transcript: t("Transcript") } as const;
</script>

<Modal title={t("Outline")} size="sm" {onclose}>
  <nav class="outline-sheet" aria-label={t("Outline")}>
    {#each outline.items as item, i (item.id)}
      {#if item.section && (i === 0 || outline.items[i - 1]?.section !== item.section)}
        <div class="outline-section">{NAMES[item.section as keyof typeof NAMES]}</div>
      {/if}
      <a
        href="#{item.id}"
        class="outline-row level-{item.level}"
        class:current={item.id === outline.current}
        class:tucked={isTucked(item)}
        aria-current={item.id === outline.current ? "location" : undefined}
        onclick={(e) => {
          e.preventDefault();
          const jump = outline.jump;
          onclose();
          // After the sheet is gone, so the page can scroll.
          requestAnimationFrame(() => jump?.(item));
        }}
      >
        {#if item.folds.length > 0}<Icon name="chevron-right" size={12} />{/if}<span>{item.text}</span>
      </a>
    {/each}
  </nav>
</Modal>
