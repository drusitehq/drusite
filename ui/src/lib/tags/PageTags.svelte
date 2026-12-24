<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A page's tags under its title: a chip each, which opens the pages that have it, as many as fit on
  one line (two on a phone), then "+N", which lists them all, and "Tag", which opens the list to pick
  from or make one in. Its last child is whatever else goes in the row (the page's "Property").
  DESIGN.md §7.3.
-->
<script lang="ts">
  import { onMount, type Snippet } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId, PageInfo, Tag } from "../../core/types";
  import { t } from "../i18n/i18n";
  import FitRow from "../ui/FitRow.svelte";
  import Icon from "../ui/Icon.svelte";
  // With the page, not when it opens: what's typed right after "Tag" is pressed goes in its field.
  import TagPicker from "./TagPicker.svelte";

  let {
    client,
    page,
    pages,
    ensure,
    onopentag,
    onerror,
    readOnly = false,
    picker = false,
    children,
  }: {
    client: CoreClient;
    page: PageInfo;
    pages: PageInfo[];
    /** The page's ID, making it first: a journal day not written in yet has none. */
    ensure?: () => Promise<PageId>;
    onopentag: (tag: string) => void;
    onerror: (e: unknown) => void;
    /** A locked page, or one this person can't edit: its tags show, and nothing changes them. */
    readOnly?: boolean;
    /** Opens with the list to pick from (Add tag, on a canvas). */
    picker?: boolean;
    children?: Snippet;
  } = $props();

  let picking = $state<HTMLElement | null>(null);
  let listing = $state<HTMLElement | null>(null);
  let addButton = $state<HTMLElement | null>(null);
  onMount(() => {
    if (picker) picking = addButton;
  });

  async function set(tag: string, on: boolean) {
    try {
      await client.setPageTag(ensure ? await ensure() : page.id, tag, on);
    } catch (e) {
      onerror(e);
    }
  }
</script>

{#snippet chip(tag: Tag)}
  <span class="chip tag-{tag.color} option-picked page-tag">
    <button class="chip-name" title={t("Pages tagged “{tag}”", { tag: tag.name })} onclick={() => onopentag(tag.name)}>{tag.name}</button>
    {#if !readOnly}
      <button class="chip-x" aria-label={t("Remove {name}", { name: tag.name })} onclick={() => set(tag.name, false)}><Icon name="x" size={12} /></button>
    {/if}
  </span>
{/snippet}
{#snippet after()}
  {#if !readOnly}
    <button bind:this={addButton} class="property-add" aria-label={t("Add tag")} aria-expanded={picking !== null} onclick={(e) => (picking = picking ? null : e.currentTarget)}
      ><Icon name="plus" size={15} />{t("Tag")}</button
    >
  {/if}
  {@render children?.()}
{/snippet}

{#if page.tags.length > 0}
  <FitRow
    class="page-meta"
    items={page.tags}
    key={(x) => x.name}
    label={t("Tags")}
    item={chip}
    phoneLines={2}
    open={listing !== null}
    onmore={(a) => (listing = listing ? null : a)}
    tail={after}
  />
{:else if !readOnly}
  <div class="page-meta">{@render after()}</div>
{/if}
{#if picking}
  <TagPicker anchor={picking} chosen={page.tags} {pages} onset={set} onclose={() => (picking = null)} />
{/if}
{#if listing}
  {#await import("./TagList.svelte") then { default: TagList }}
    <TagList
      anchor={listing}
      label={t("Tags")}
      tags={page.tags}
      onpick={(tag) => ((listing = null), onopentag(tag))}
      onremove={readOnly ? undefined : (tag) => set(tag, false)}
      onclose={() => (listing = null)}
    />
  {/await}
{/if}
