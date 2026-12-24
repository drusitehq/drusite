<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The list a page's tags are picked from: a field, and every tag there is, those the page has ticked.
  Typing finds one or makes it; it stays open for the next. The page's own aren't chips in the field,
  as a multi-select's are: there can be any number, and the row it opened from shows them.
-->
<script lang="ts">
  import type { PageInfo, Tag } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import { allTags, cleanTag, findTags, tagKey } from "./tags";

  let {
    anchor,
    chosen,
    pages,
    onset,
    onclose,
  }: {
    anchor: HTMLElement;
    chosen: Tag[];
    pages: PageInfo[];
    onset: (tag: string, on: boolean) => Promise<void>;
    onclose: () => void;
  } = $props();

  let query = $state("");
  let lit = $state(-1);
  let field = $state<HTMLInputElement | null>(null);
  const uid = $props.id();

  const all = $derived(allTags(pages));
  const name = $derived(cleanTag(query));
  const exact = $derived(all.some((x) => tagKey(x.name) === tagKey(query)));
  const making = $derived(name !== "" && !exact);
  const has = (tag: string) => chosen.some((x) => tagKey(x.name) === tagKey(tag));
  /** The page's tags when it opened go last, where they stay: a tag just added is ticked in its place. */
  // svelte-ignore state_referenced_locally
  const had = new Set(chosen.map((x) => tagKey(x.name)));
  const listed = $derived.by(() => {
    const found = findTags(all, query);
    const last = (x: { name: string }) => (query.trim() ? has(x.name) : had.has(tagKey(x.name)));
    return [...found.filter((x) => !last(x)), ...found.filter(last)];
  });
  $effect(() => {
    // The first the page doesn't have: Enter after a few letters never takes one off.
    lit = !query.trim() ? -1 : listed[0] && !has(listed[0].name) ? 0 : making ? listed.length : -1;
  });

  function set(tag: string, on: boolean) {
    query = "";
    field?.focus({ preventScroll: true });
    void onset(tag, on);
  }

  function key(e: KeyboardEvent) {
    const count = listed.length + (making ? 1 : 0);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!count) return;
      lit = e.key === "ArrowDown" ? (lit + 1) % count : lit <= 0 ? count - 1 : lit - 1;
      document.getElementById(`${uid}-${lit}`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      const at = listed[lit];
      if (at) set(at.name, !has(at.name));
      else if (making && lit === listed.length) set(name, true);
    }
  }
</script>

<Popover {anchor} label={t("Tags")} {onclose}>
  <div class="option-head">
    <input
      bind:this={field}
      data-autofocus
      class="option-search"
      placeholder={t("Find or make a tag…")}
      aria-label={t("Find or make a tag…")}
      role="combobox"
      aria-expanded="true"
      aria-controls="{uid}-list"
      aria-activedescendant={lit >= 0 ? `${uid}-${lit}` : undefined}
      bind:value={query}
      onkeydown={key}
      autocomplete="off"
      autocorrect="off"
      autocapitalize="off"
      spellcheck="false"
      enterkeyhint="done"
    />
  </div>
  <div class="option-list" id="{uid}-list" role="listbox" aria-label={t("Tags")} aria-multiselectable="true">
    {#each listed as tag, i (tag.name)}
      <button
        class="option-row"
        class:lit={lit === i}
        id="{uid}-{i}"
        role="option"
        aria-selected={has(tag.name)}
        tabindex="-1"
        onclick={() => set(tag.name, !has(tag.name))}
        onpointermove={() => (lit = i)}
      >
        <span class="chip tag-{tag.color}">{tag.name}</span>
        {#if has(tag.name)}<span class="option-check"><Icon name="check" size={14} /></span>{/if}
      </button>
    {/each}
    {#if making}
      <button
        class="option-row create"
        class:lit={lit === listed.length}
        id="{uid}-{listed.length}"
        role="option"
        aria-selected="false"
        tabindex="-1"
        onclick={() => set(name, true)}
        onpointermove={() => (lit = listed.length)}>{t("Create")} <span class="chip tag-default">{name}</span></button
      >
    {:else if !listed.length}
      <p class="option-none">{t("Type a name to make a new tag.")}</p>
    {/if}
  </div>
</Popover>
