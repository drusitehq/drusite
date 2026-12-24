<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Tags: the tags most pages have, with how many, and the pages of the ones chosen, narrowed by the
  other tags found on them. With none chosen, every tagged page. There can be hundreds of tags, so
  each row of them takes a few lines and "+N" lists the rest: the pages are never pushed out of
  sight. DESIGN.md §7.20.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId, PageInfo } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import PageIcon from "../page/PageIcon.svelte";
  import FitRow from "../ui/FitRow.svelte";
  import Icon from "../ui/Icon.svelte";
  import TagEdit from "./TagEdit.svelte";
  import TagList from "./TagList.svelte";
  import { allTags, hasTags, newest, tagKey, type TagCount } from "./tags";

  let {
    client,
    pages,
    chosen,
    mayEdit = true,
    onchoose,
    onselect,
    onopened,
    onerror,
  }: {
    client: CoreClient;
    pages: PageInfo[];
    /** The names of the tags whose pages show. */
    chosen: string[];
    /** Viewers can't rename a tag. */
    mayEdit?: boolean;
    onchoose: (tags: string[]) => void;
    onselect: (id: PageId) => void;
    onopened?: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  onMount(() => onopened?.());

  /** How many pages are listed at first, and each time more are asked for. */
  const PAGE = 100;

  /** The row whose "+N" is open, and what it opened from. */
  let listing = $state<{ of: "all" | "open" | "others"; from: HTMLElement } | null>(null);
  let editing = $state<HTMLElement | null>(null);
  let room = $state(PAGE);

  const all = $derived(allTags(pages));
  const byKey = $derived(new Map(all.map((x) => [tagKey(x.name), x])));
  const byId = $derived(new Map(pages.map((p) => [p.id, p])));
  const byUse = (a: TagCount, b: TagCount) => b.count - a.count || a.name.localeCompare(b.name);
  const common = $derived([...all].sort(byUse));
  /** The tags chosen that are still there: one can go while it's open. */
  const open = $derived(chosen.flatMap((name) => byKey.get(tagKey(name)) ?? []));
  const isOpen = (name: string) => open.some((x) => x.name === name);
  const found = $derived(newest(pages.filter((p) => p.tags.length > 0 && hasTags(p, open.map((x) => x.name)))));
  /** Every other tag the pages found have, the most of them first, so any number can be chosen
   *  together: one that all of them have too, though it leaves the list as it is. */
  const others = $derived(
    open.length === 0
      ? []
      : allTags(found)
          .filter((x) => !isOpen(x.name))
          .sort(byUse),
  );
  /** How many of a page's other tags its row names; the rest are counted. */
  const NAMED = 3;

  function choose(tags: string[]) {
    room = PAGE;
    listing = null;
    onchoose(tags);
  }

  const add = (tag: string) => choose([...open.map((x) => x.name), tag]);
  const drop = (tag: string) => choose(open.filter((x) => x.name !== tag).map((x) => x.name));
  const list = (of: "all" | "open" | "others") => (from: HTMLElement) => (listing = listing ? null : { of, from });

  function where(p: PageInfo): string {
    const parent = p.parent ? byId.get(p.parent) : undefined;
    return parent ? parent.title || t("Untitled") : "";
  }
</script>

{#snippet pill(tag: TagCount)}
  <button class="chip tag-{tag.color} tag-pill" aria-pressed={isOpen(tag.name)} onclick={() => choose(isOpen(tag.name) && open.length === 1 ? [] : [tag.name])}
    ><span class="chip-name">{tag.name}</span><span class="tag-count">{tag.count}</span></button
  >
{/snippet}
{#snippet picked(tag: TagCount)}
  <span class="chip tag-{tag.color} option-picked tags-open"
    ><span class="chip-name">{tag.name}</span><button class="chip-x" aria-label={t("Remove {name}", { name: tag.name })} onclick={() => drop(tag.name)}
      ><Icon name="x" size={12} /></button
    ></span
  >
{/snippet}
{#snippet narrower(tag: TagCount)}
  <button class="chip tag-{tag.color} tag-pill" onclick={() => add(tag.name)}
    ><Icon name="plus" size={12} /><span class="chip-name">{tag.name}</span><span class="tag-count">{tag.count}</span></button
  >
{/snippet}
{#snippet total()}
  <span class="tags-total">{plural(found.length, "{n} page", "{n} pages")}</span>
  {#if mayEdit && open.length === 1}
    <button class="icon-btn" aria-label={t("Edit tag")} title={t("Edit tag")} aria-expanded={editing !== null} onclick={(e) => (editing = editing ? null : e.currentTarget)}>
      <Icon name="ellipsis" size={16} />
    </button>
  {/if}
{/snippet}

<article class="tags-screen">
  <h1 class="page-title tags-title">{t("Tags")}</h1>
  {#if all.length === 0}
    <div class="empty">
      <Icon name="tags" size={28} />
      <span>{t("No tags yet. Add one under a page's title.")}</span>
    </div>
  {:else}
    <FitRow class="tags-cloud" items={common} key={(x) => x.name} label={t("All tags")} item={pill} lines={3} open={listing?.of === "all"} onmore={list("all")} />

    {#if open.length === 0}
      <div class="tags-head">
        <h2 class="home-section-title">{t("Every tagged page")}</h2>
        {@render total()}
      </div>
    {:else}
      <FitRow class="tags-head" items={open} key={(x) => x.name} label={t("Tags")} item={picked} lines={2} open={listing?.of === "open"} onmore={list("open")} tail={total} />
    {/if}
    {#if others.length > 0}
      <FitRow
        class="tags-narrow"
        items={others}
        key={(x) => x.name}
        label={t("Narrow by")}
        item={narrower}
        phoneLines={2}
        open={listing?.of === "others"}
        onmore={list("others")}
      >
        {#snippet lead()}<span class="tags-narrow-label" aria-hidden="true">{t("Narrow by")}</span>{/snippet}
      </FitRow>
    {/if}
    <ul class="tags-pages" aria-label={t("Pages")}>
      {#each found.slice(0, room) as p (p.id)}
        {@const more = p.tags.filter((x) => !isOpen(x.name))}
        <li class="tags-row">
          <button class="tags-page" onclick={() => onselect(p.id)}>
            <PageIcon icon={p.icon} kind={p.kind} size={18} />
            <span class="tags-page-title">{p.title || t("Untitled")}</span>
            {#if where(p)}<span class="tags-page-where">{t("In {page}", { page: where(p) })}</span>{/if}
          </button>
          <span class="tags-page-tags">
            {#each more.slice(0, NAMED) as tag (tag.name)}
              <button class="chip tag-{tag.color}" onclick={() => choose([tag.name])}>{tag.name}</button>
            {/each}
            {#if more.length > NAMED}
              <span class="tag-count" title={more.slice(NAMED).map((x) => x.name).join(", ")}>+{more.length - NAMED}</span>
            {/if}
          </span>
        </li>
      {/each}
    </ul>
    {#if found.length > room}
      <button class="btn ghost small" onclick={() => (room += PAGE)}>{t("Show more")}</button>
    {/if}
  {/if}
</article>
{#if editing && open.length === 1}
  <TagEdit {client} anchor={editing} tag={open[0]!} {pages} onrenamed={(name) => choose(name === null ? [] : [name])} onclose={() => (editing = null)} {onerror} />
{/if}
{#if listing}
  {#if listing.of === "all"}
    <TagList anchor={listing.from} label={t("All tags")} tags={common} onpick={(x) => choose([x])} onclose={() => (listing = null)} />
  {:else if listing.of === "others"}
    <TagList anchor={listing.from} label={t("Narrow by")} tags={others} onpick={add} onclose={() => (listing = null)} />
  {:else}
    <TagList anchor={listing.from} label={t("Tags")} tags={open} onpick={(x) => choose([x])} onremove={drop} onclose={() => (listing = null)} />
  {/if}
{/if}
