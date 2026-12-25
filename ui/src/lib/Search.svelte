<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import type { PageInfo, SearchHit } from "../core/types";
  import { plural, t } from "./i18n/i18n";
  import Icon from "./ui/Icon.svelte";
  import PageIcon from "./page/PageIcon.svelte";
  import Modal from "./ui/Modal.svelte";
  import { allTags, findTags, tagKey, typedTag, type TagCount } from "./tags/tags";

  let {
    client,
    pages = [],
    onopen,
    onclose,
  }: {
    client: CoreClient;
    /** The page list, to show where each hit is. */
    pages?: PageInfo[];
    onopen: (hit: SearchHit) => void;
    onclose: () => void;
  } = $props();

  let input: HTMLInputElement;
  let query = $state("");
  let hits = $state<SearchHit[]>([]);
  let active = $state(0);
  let seq = 0;

  const all = $derived(allTags(pages));
  /** The tags the pages found must have. */
  let tags = $state<string[]>([]);
  const chosen = $derived(all.filter((x) => tags.some((n) => tagKey(n) === tagKey(x.name))));
  /** A tag being typed ("#we"), and the tags it could be, offered in place of results. */
  const typed = $derived(typedTag(query));
  const offered = $derived(typed ? findTags(all, typed.letters).filter((x) => !chosen.includes(x)).slice(0, 8) : []);
  /** The tags most pages have, to start from before anything is typed. */
  const common = $derived([...all].sort((a, b) => b.count - a.count || a.name.localeCompare(b.name)).slice(0, 8));
  const count = $derived(offered.length || hits.length);

  function pickTag(tag: TagCount) {
    tags = [...tags, tag.name];
    if (typed) query = typed.before;
    input.focus();
    void run();
  }

  function dropTag(name: string) {
    tags = tags.filter((n) => tagKey(n) !== tagKey(name));
    input.focus();
    void run();
  }

  onMount(() => input.focus());

  const byId = $derived(new Map(pages.map((p) => [p.id, p])));

  /** "in Parent", or nothing for a top-level page. */
  function where(hit: SearchHit): string {
    const parent = byId.get(hit.page)?.parent;
    const p = parent ? byId.get(parent) : undefined;
    return p ? p.title || t("Untitled") : "";
  }

  async function run() {
    active = 0;
    const mine = ++seq;
    const q = query;
    try {
      const found = q.trim() === "" && tags.length === 0 ? [] : await client.search(q, tags.length ? 50 : 20, $state.snapshot(tags));
      if (mine !== seq) return;
      hits = found;
      active = 0;
    } catch {
      if (mine === seq) hits = [];
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.stopPropagation();
      onclose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      active = Math.min(active + 1, count - 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(active - 1, 0);
    } else if (e.key === "Backspace" && query === "" && tags.length > 0) {
      e.preventDefault();
      return dropTag(tags.at(-1)!);
    } else if ((e.key === "Enter" || e.key === "Tab") && offered[active] && !e.isComposing) {
      e.preventDefault();
      return pickTag(offered[active]!);
    } else if (e.key === "Enter" && hits[active]) {
      e.preventDefault();
      onopen(hits[active]!);
    } else return;
    document.getElementById(`search-hit-${active}`)?.scrollIntoView({ block: "nearest" });
  }
</script>

<Modal label={t("Search")} size="palette" phone="full" {onclose} class="search">
  <div class="search-bar">
    <Icon name="search" size={20} />
    {#each chosen as tag (tag.name)}
      <span class="chip tag-{tag.color} option-picked"
        ><span class="chip-name">{tag.name}</span><button class="chip-x" aria-label={t("Remove {name}", { name: tag.name })} onclick={() => dropTag(tag.name)}
          ><Icon name="x" size={12} /></button
        ></span
      >
    {/each}
    <input
      bind:this={input}
      class="search-input"
      type="search"
      placeholder={t("Search your pages")}
      aria-label={t("Search your pages")}
      aria-controls="search-results"
      aria-activedescendant={count ? `search-hit-${active}` : undefined}
      autocomplete="off"
      autocorrect="off"
      autocapitalize="off"
      spellcheck="false"
      enterkeyhint="go"
      bind:value={query}
      oninput={run}
      onkeydown={key}
    />
    <button class="btn small ghost search-cancel" onclick={onclose}>{t("Cancel")}</button>
  </div>
  {#if offered.length > 0}
    <ul id="search-results" class="search-results" role="listbox" aria-label={t("Tags")}>
      {#each offered as tag, i (tag.name)}
        <li id="search-hit-{i}" role="option" aria-selected={i === active}>
          <button class="search-hit" class:active={i === active} onmouseenter={() => (active = i)} onclick={() => pickTag(tag)}>
            <Icon name="tag" size={18} />
            <span class="chip tag-{tag.color}">{tag.name}</span>
            <span class="search-where">{plural(tag.count, "{n} page", "{n} pages")}</span>
          </button>
        </li>
      {/each}
    </ul>
  {:else if query.trim() !== "" || tags.length > 0}
    <ul id="search-results" class="search-results" role="listbox" aria-label={t("Results")}>
      {#each hits as hit, i (hit.page)}
        {@const place = where(hit)}
        {@const more = (byId.get(hit.page)?.tags ?? []).filter((x) => !tags.some((n) => tagKey(n) === tagKey(x.name)))}
        <li id="search-hit-{i}" role="option" aria-selected={i === active}>
          <button class="search-hit" class:active={i === active} onmouseenter={() => (active = i)} onclick={() => onopen(hit)}>
            <PageIcon icon={byId.get(hit.page)?.icon} kind={byId.get(hit.page)?.kind ?? "page"} size={18} />
            <span class="search-text">
              <span class="search-title">{hit.title || t("Untitled")}{#if place}<span class="search-where">· {place}</span>{/if}</span>
              {#if hit.block}
                <span class="search-snippet">
                  {#each hit.snippet as part, j (j)}{#if part.highlight}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                </span>
              {/if}
            </span>
            {#each more.slice(0, 2) as tag (tag.name)}
              <span class="chip tag-{tag.color} search-tag">{tag.name}</span>
            {/each}
            {#if more.length > 2}<span class="tag-count">+{more.length - 2}</span>{/if}
            {#if i === active}<Icon name="chevron-right" size={14} class="search-enter" />{/if}
          </button>
        </li>
      {:else}
        <li class="search-none empty">
          <Icon name="search" size={28} />
          <span>{query.trim() === "" ? t("No pages match.") : t("Nothing matches “{query}”.", { query: query.trim() })}</span>
        </li>
      {/each}
    </ul>
  {:else}
    <div class="search-idle">
      <p>{t("Search titles and text in every page.")}</p>
      {#if common.length > 0}
        <div class="search-tags" role="group" aria-label={t("Narrow by")}>
          {#each common as tag (tag.name)}
            <button class="chip tag-{tag.color} tag-pill" onclick={() => pickTag(tag)}><span class="chip-name">{tag.name}</span></button>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
  <div class="search-foot" aria-hidden="true">
    <span><kbd>↑</kbd><kbd>↓</kbd> {t("Select")}</span>
    <span><kbd>↵</kbd> {t("Open")}</span>
    <span><kbd>esc</kbd> {t("Close")}</span>
  </div>
</Modal>
