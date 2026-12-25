<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  All the tags of a row that has room for a few ("+N"): a field to find one among them, and the list,
  which scrolls. Picking one closes it; its ×, where there is one, takes it off and the list stays.
-->
<script lang="ts">
  import type { Tag } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import { findTags } from "./tags";

  let {
    anchor,
    label,
    tags,
    onpick,
    onremove,
    onclose,
  }: {
    anchor: HTMLElement;
    label: string;
    /** With how many pages have each, if that's to be shown. */
    tags: (Tag & { count?: number })[];
    onpick: (tag: string) => void;
    onremove?: (tag: string) => void;
    onclose: () => void;
  } = $props();

  let query = $state("");
  let lit = $state(-1);
  const uid = $props.id();

  const listed = $derived(findTags(tags.map((x) => ({ ...x, count: x.count ?? 0 })), query));
  const counted = $derived(tags.some((x) => x.count !== undefined));
  $effect(() => {
    lit = query.trim() && listed.length ? 0 : -1;
  });

  function key(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!listed.length) return;
      lit = e.key === "ArrowDown" ? (lit + 1) % listed.length : lit <= 0 ? listed.length - 1 : lit - 1;
      document.getElementById(`${uid}-${lit}`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && !e.isComposing && listed[lit]) {
      e.preventDefault();
      onpick(listed[lit]!.name);
    }
  }
</script>

<Popover {anchor} {label} {onclose}>
  <div class="option-head">
    <input
      data-autofocus
      class="option-search"
      placeholder={t("Find a tag")}
      aria-label={t("Find a tag")}
      aria-controls="{uid}-list"
      bind:value={query}
      onkeydown={key}
      autocomplete="off"
      autocorrect="off"
      autocapitalize="off"
      spellcheck="false"
    />
  </div>
  <ul class="option-list tag-list" id="{uid}-list" aria-label={label}>
    {#each listed as tag, i (tag.name)}
      <li class="option-row" class:lit={lit === i} id="{uid}-{i}" onpointermove={() => (lit = i)}>
        <button class="option-main" onclick={() => onpick(tag.name)}>
          <span class="chip tag-{tag.color}">{tag.name}</span>
          {#if counted}<span class="tag-count">{tag.count}</span>{/if}
        </button>
        {#if onremove}
          <button class="icon-btn" aria-label={t("Remove {name}", { name: tag.name })} title={t("Remove")} onclick={() => onremove(tag.name)}><Icon name="x" size={14} /></button>
        {/if}
      </li>
    {:else}
      <li class="option-none">{t("No tag matches.")}</li>
    {/each}
  </ul>
</Popover>
