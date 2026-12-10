<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The pages that link to this one, under its title, as Notion's backlinks: "2 backlinks", which
  opens the list. A page counts when its text links to this one, mentions it (`@`), or shows it
  as a block (Link to page); a subpage's place in its parent doesn't count. Nothing shows when
  there are none.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { Backlink, PageId, PageInfo } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import PageIcon from "./PageIcon.svelte";

  let {
    client,
    page,
    pages,
    onselect,
  }: {
    client: CoreClient;
    page: PageId;
    /** The page list: links are asked for again when it changes, and name their pages. */
    pages: PageInfo[];
    onselect: (id: PageId) => void;
  } = $props();

  let links = $state<Backlink[]>([]);
  let open = $state(false);

  // Asked for a moment after the page opens (and after the workspace changes), never in the way
  // of opening it: the first time, the core reads every page to find them.
  $effect(() => {
    void pages;
    const id = page;
    let gone = false;
    const t = setTimeout(() => {
      client.backlinks(id).then(
        (l) => !gone && (links = l),
        () => {},
      );
    }, 400);
    return () => {
      gone = true;
      clearTimeout(t);
    };
  });

  const byId = $derived(new Map(pages.map((p) => [p.id, p])));
  const shown = $derived(links.filter((l) => byId.has(l.page)));
</script>

{#if shown.length > 0}
  <div class="backlinks">
    <button class="backlinks-toggle" aria-expanded={open} onclick={() => (open = !open)}>
      <Icon name="link" size={14} />{plural(shown.length, "{n} backlink", "{n} backlinks")}
    </button>
    {#if open}
      <ul class="backlinks-list" aria-label={t("Pages that link here")}>
        {#each shown as l (l.page)}
          {@const p = byId.get(l.page)!}
          <li>
            <button class="backlink" onclick={() => onselect(l.page)}>
              <PageIcon icon={p.icon} kind={p.kind} size={16} />
              <span class="backlink-title">{p.title || t("Untitled")}</span>
              {#if l.text}<span class="backlink-text">{l.text}</span>{/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}
