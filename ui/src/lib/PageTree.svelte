<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { untrack } from "svelte";
  import { SvelteMap, SvelteSet } from "svelte/reactivity";

  import type { PageId, PageInfo, Section } from "../core/types";
  import type { IconName } from "./icons/icons";
  import Icon from "./ui/Icon.svelte";
  import PageIcon from "./page/PageIcon.svelte";
  import Menu, { type MenuItem } from "./ui/Menu.svelte";
  import { monthOfYear, today } from "../journal/dates";
  import { groupJournal, groupsOf, type JournalGroups } from "../journal/groups";
  import { locale, plural, t } from "./i18n/i18n";

  let {
    pages,
    current,
    unlit = false,
    journalParent = null,
    onselect,
    oncreate,
    oncreatedatabase,
    oncreatetasks,
    oncreatecanvas,
    ondelete,
    onmove,
    onexpand,
    section = null,
    label = t("Pages"),
    newPage = true,
  }: {
    pages: PageInfo[];
    /** Only the top pages of this sidebar section (all of them when `null`). */
    section?: Section | null;
    /** The tree's name, for screen readers. */
    label?: string;
    /** Offer New page at its foot. */
    newPage?: boolean;
    current: PageId | null;
    /** The open page is lit elsewhere in the sidebar (Today), so its row here isn't. */
    unlit?: boolean;
    /** The journal's page, which gets the journal's icon. */
    journalParent?: PageId | null;
    onselect: (id: PageId) => void;
    oncreate: (parent: PageId | null) => void;
    /** Makes an empty top-level database. */
    oncreatedatabase?: () => void;
    /** Makes a top-level task board. */
    oncreatetasks?: () => void;
    oncreatecanvas?: () => void;
    ondelete: (id: PageId) => void;
    onmove: (id: PageId, parent: PageId | null, index: number) => void;
    /** Sets "Expand in sidebar" for a page and everything inside it; none for viewers. */
    onexpand?: (id: PageId, on: boolean) => void;
  } = $props();

  const byId = $derived(new Map(pages.map((p) => [p.id, p])));
  const roots = $derived(pages.filter((p) => p.parent === null && (section === null || p.section === section)).map((p) => p.id));
  // Folded until you unfold a page, so a large workspace shows its top level. What you unfold is
  // remembered across restarts, and the open page's ancestors always unfold.
  const EXPANDED = "drusite.expanded";
  const expanded = new SvelteSet<PageId>(readExpanded());
  function readExpanded(): PageId[] {
    try {
      const ids: unknown = JSON.parse(localStorage.getItem(EXPANDED) ?? "[]");
      return Array.isArray(ids) ? ids.filter((id): id is PageId => typeof id === "string") : [];
    } catch {
      return [];
    }
  }
  /**
   * Whether opening a page inside `id` unfolds its row: its own "Expand in sidebar" choice, else
   * the nearest one above it, else yes (the core's `Workspace::expands`).
   */
  function expands(id: PageId): boolean {
    for (let p = byId.get(id); p; p = p.parent ? byId.get(p.parent) : undefined) if (p.expand !== null) return p.expand;
    return true;
  }
  $effect(() => {
    for (let p = current && byId.get(current)?.parent; p; p = byId.get(p)?.parent) if (expands(p)) expanded.add(p);
  });
  /**
   * The row lit for the open page: its own, or, while a folded page above it hides it (one that
   * doesn't expand in the sidebar), the outermost such page, which is where it is in the tree.
   */
  const lit = $derived.by(() => {
    const above: PageId[] = [];
    for (let p = current && byId.get(current)?.parent; p; p = byId.get(p)?.parent) above.unshift(p);
    return above.find((p) => !expanded.has(p)) ?? current;
  });
  $effect(() => {
    // Forget pages that are gone, once the tree has loaded.
    if (pages.length === 0) return;
    for (const id of expanded) if (!byId.has(id)) expanded.delete(id);
    localStorage.setItem(EXPANDED, JSON.stringify([...expanded]));
  });

  // The journal's entries show by year, then month, from each entry's day (journal/groups.ts).
  // The groups aren't pages: a group is open if you opened it, or, until you fold it, if it's
  // this year or this month. What you open and fold is remembered as pages' folding is.
  const journalGroups: JournalGroups | null = $derived.by(() => {
    const journal = journalParent ? byId.get(journalParent) : undefined;
    return journal ? groupJournal(kids(journal), byId) : null;
  });
  const GROUPS = "drusite.journal-groups";
  const groupOpen = new SvelteMap<string, boolean>(readGroups());
  function readGroups(): [string, boolean][] {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem(GROUPS) ?? "{}");
      if (!saved || typeof saved !== "object" || Array.isArray(saved)) return [];
      return Object.entries(saved).filter((e): e is [string, boolean] => typeof e[1] === "boolean");
    } catch {
      return [];
    }
  }
  const thisMonth = groupsOf(today());
  function isOpen(key: string): boolean {
    return groupOpen.get(key) ?? thisMonth?.includes(key) ?? false;
  }
  function toggleGroup(key: string) {
    groupOpen.set(key, !isOpen(key));
  }
  $effect(() => {
    // The open entry's year and month open, as the open page's ancestors do.
    const page = current ? byId.get(current) : undefined;
    if (!page || page.kind !== "journal" || page.parent !== journalParent || !page.day || !journalParent || !expands(journalParent)) return;
    const keys = groupsOf(page.day);
    untrack(() => {
      for (const key of keys ?? []) if (!isOpen(key)) groupOpen.set(key, true);
    });
  });
  $effect(() => {
    // Kept even while a group has no entries (they may not have arrived yet): it's a line a month.
    localStorage.setItem(GROUPS, JSON.stringify(Object.fromEntries(groupOpen)));
  });

  /** The row whose menu is open, and the button it opened from. */
  let menu = $state<{ id: PageId; anchor: HTMLElement } | null>(null);

  function rowMenu(id: PageId): MenuItem[] {
    return [
      {
        label: t("Add a page inside"),
        icon: "plus",
        run: () => {
          expanded.add(id);
          oncreate(id);
        },
      },
      ...(onexpand && (byId.get(id)?.children.length ?? 0) > 0
        ? [
            {
              label: t("Expand in sidebar"),
              icon: "list-tree",
              checked: expands(id),
              run: () => onexpand(id, !expands(id)),
            } as MenuItem,
          ]
        : []),
      { label: t("Move to Trash"), icon: "trash-2", danger: true, run: () => ondelete(id) },
    ];
  }

  function iconOf(page: PageInfo): IconName {
    if (page.id === journalParent) return "book-open";
    if (page.kind === "journal") return "calendar-days";
    if (page.kind === "database") return "table-properties";
    if (page.kind === "canvas") return "presentation";
    return page.children.length > 0 ? "file-text" : "file";
  }

  /**
   * The subpages the tree shows: a database's rows are in its views, not here (as in Notion),
   * except the journal's, whose entries are listed as they'd be under a page.
   */
  function kids(page: PageInfo): PageId[] {
    return page.kind === "database" && page.id !== journalParent ? [] : page.children;
  }

  let dragging = $state<PageId | null>(null);
  // Where a dragged page would land: before or after a row, inside it, or at the end of the top level.
  type Zone = "before" | "inside" | "after";
  let dropTarget = $state<{ id: PageId; zone: Zone } | "root" | null>(null);

  /** Whether `id` is listed in one of the journal's month groups. */
  function grouped(id: PageId): boolean {
    const page = byId.get(id);
    return !!journalGroups && page?.parent === journalParent && page.kind === "journal" && !!page.day && groupsOf(page.day) !== null;
  }

  /** Whether `id` is `ancestor` or inside it, so dropping `ancestor` there would make a loop. */
  function within(id: PageId | null, ancestor: PageId): boolean {
    for (let p: PageId | null = id; p; p = byId.get(p)?.parent ?? null) if (p === ancestor) return true;
    return false;
  }

  function zoneAt(e: DragEvent, row: HTMLElement): Zone {
    const { top, height } = row.getBoundingClientRect();
    const y = (e.clientY - top) / height;
    return y < 0.25 ? "before" : y > 0.75 ? "after" : "inside";
  }

  /** The parent and index a drop on `target` means, or null when it isn't allowed. */
  function placement(id: PageId, target: { id: PageId; zone: Zone } | "root"): [PageId | null, number] | null {
    const place = where(id, target);
    // An entry's month comes from its day, so it has nowhere else to go in the journal: not to
    // another month, nor into another entry.
    if (place && grouped(id) && journalParent && within(place[0], journalParent)) return null;
    return place;
  }

  function where(id: PageId, target: { id: PageId; zone: Zone } | "root"): [PageId | null, number] | null {
    const siblingsOf = (parent: PageId | null) =>
      (parent === null ? roots : (byId.get(parent)?.children ?? [])).filter((s) => s !== id);
    if (target === "root") return [null, siblingsOf(null).length];
    if (target.zone === "inside") {
      if (within(target.id, id)) return null;
      return [target.id, siblingsOf(target.id).length];
    }
    if (target.id === id) return null;
    // The journal's entries go by their day: there's no before or after one to drop at.
    if (grouped(target.id)) return null;
    const parent = byId.get(target.id)?.parent ?? null;
    if (within(parent, id)) return null;
    const at = siblingsOf(parent).indexOf(target.id);
    return [parent, target.zone === "before" ? at : at + 1];
  }

  function over(e: DragEvent, target: { id: PageId; zone: Zone } | "root") {
    if (!dragging || !placement(dragging, target)) {
      dropTarget = null;
      return;
    }
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
    dropTarget = target;
  }

  function drop(e: DragEvent) {
    e.preventDefault();
    const id = dragging;
    const target = dropTarget;
    dragging = null;
    dropTarget = null;
    const place = id && target && placement(id, target);
    if (!id || !place) return;
    const [parent, index] = place;
    if (parent) expanded.add(parent);
    onmove(id, parent, index);
  }
</script>

{#snippet node(id: PageId, depth: number)}
  {@const page = byId.get(id)}
  {#if page}
    <li>
      <div
        class="tree-row"
        class:current={id === lit && !unlit}
        class:drop={dropTarget !== null && dropTarget !== "root" && dropTarget.id === id && dropTarget.zone === "inside"}
        class:drop-before={dropTarget !== null && dropTarget !== "root" && dropTarget.id === id && dropTarget.zone === "before"}
        class:drop-after={dropTarget !== null && dropTarget !== "root" && dropTarget.id === id && dropTarget.zone === "after"}
        style:--depth={depth}
        draggable="true"
        role="treeitem"
        aria-selected={id === lit && !unlit}
        tabindex="0"
        ondragstart={(e) => {
          dragging = id;
          e.dataTransfer?.setData("text/plain", id);
        }}
        ondragend={() => {
          dragging = null;
          dropTarget = null;
        }}
        ondragover={(e) => over(e, { id, zone: zoneAt(e, e.currentTarget) })}
        ondrop={drop}
        onclick={() => onselect(id)}
        onkeydown={(e) => e.key === "Enter" && onselect(id)}
      >
        <button
          class="tree-caret"
          aria-label={expanded.has(id) ? t("Collapse") : t("Expand")}
          aria-expanded={kids(page).length > 0 ? expanded.has(id) : undefined}
          disabled={kids(page).length === 0}
          onclick={(e) => {
            e.stopPropagation();
            if (expanded.has(id)) expanded.delete(id);
            else expanded.add(id);
          }}
        >
          <PageIcon icon={page.icon} kind={page.kind} fallback={iconOf(page)} class="tree-page-icon" />
          {#if kids(page).length > 0}<Icon name="chevron-right" class="tree-chevron" />{/if}
        </button>
        <span class="tree-title">{page.title || t("Untitled")}</span>
        {#if page.section !== "workspace" && (page.parent === null || byId.get(page.parent)?.section === "workspace")}
          <span class="tree-published" title={page.section === "private" ? t("Only you can see it") : t("Shared with some people")} aria-label={page.section === "private" ? t("Private") : t("Shared with some people")} role="img"><Icon name="lock" size={12} /></span>
        {/if}
        {#if page.published}
          <span class="tree-published" title={t("Published to web")} aria-label={t("Published to web")} role="img"><Icon name="globe" size={12} /></span>
        {/if}
        <button
          class="icon-btn tree-action"
          title={t("Delete, and more")}
          aria-label={t("Page options")}
          aria-haspopup="menu"
          aria-expanded={menu?.id === id}
          onclick={(e) => {
            e.stopPropagation();
            menu = menu?.id === id ? null : { id, anchor: e.currentTarget };
          }}><Icon name="ellipsis" size={14} /></button
        >
        <button
          class="icon-btn tree-action"
          title={t("Add a page inside")}
          aria-label={t("Add a page inside")}
          onclick={(e) => {
            e.stopPropagation();
            expanded.add(id);
            oncreate(id);
          }}><Icon name="plus" size={14} /></button
        >
      </div>
      {#if kids(page).length > 0 && expanded.has(id)}
        <ul role="group">
          {#if id === journalParent && journalGroups}
            {@render journal(journalGroups, depth + 1)}
          {:else}
            {#each kids(page) as child (child)}
              {@render node(child, depth + 1)}
            {/each}
          {/if}
        </ul>
      {/if}
    </li>
  {/if}
{/snippet}

{#snippet group(key: string, label: string, name: string, count: number, depth: number, inside: import("svelte").Snippet)}
  {@const open = isOpen(key)}
  <li>
    <!-- Not a page: nothing to open, drag or drop on, only to fold. -->
    <div
      class="tree-row tree-group"
      style:--depth={depth}
      role="treeitem"
      aria-label={plural(count, "{name}, {n} entry", "{name}, {n} entries", { name })}
      aria-expanded={open}
      aria-selected="false"
      tabindex="0"
      data-group={key}
      ondragover={() => (dropTarget = null)}
      onclick={() => toggleGroup(key)}
      onkeydown={(e) => {
        if (e.key === "Enter" || e.key === " " || (e.key === "ArrowRight" && !open) || (e.key === "ArrowLeft" && open)) {
          e.preventDefault();
          toggleGroup(key);
        }
      }}
    >
      <span class="tree-caret" aria-hidden="true" aria-expanded={open}><Icon name="chevron-right" class="tree-chevron" /></span>
      <span class="tree-title">{label} <span class="tree-count">· {count.toLocaleString(locale())}</span></span>
    </div>
    {#if open}
      <ul role="group">
        {@render inside()}
      </ul>
    {/if}
  </li>
{/snippet}

{#snippet journal(groups: JournalGroups, depth: number)}
  {#each groups.years as year (year.key)}
    {#snippet months()}
      {#each year.months as month (month.key)}
        {#snippet entries()}
          {#each month.entries as entry (entry)}
            {@render node(entry, depth + 2)}
          {/each}
        {/snippet}
        {@render group(month.key, month.label, monthOfYear(year.year, month.month - 1), month.entries.length, depth + 1, entries)}
      {/each}
    {/snippet}
    {@render group(year.key, year.key, year.key, year.count, depth, months)}
  {/each}
  {#each groups.rest as child (child)}
    {@render node(child, depth)}
  {/each}
{/snippet}

<nav class="tree" aria-label={label}>
  <ul role="tree">
    {#each roots as id (id)}
      {@render node(id, 0)}
    {/each}
  </ul>
  {#if newPage}
    <div
      class="tree-root-drop"
      class:drop={dropTarget === "root"}
      role="presentation"
      ondragover={(e) => over(e, "root")}
      ondrop={drop}
    >
      <button class="new-page" onclick={() => oncreate(null)}><Icon name="plus" />{t("New page")}</button>
      {#if oncreatedatabase}<button class="new-page" onclick={() => oncreatedatabase()}><Icon name="table-properties" />{t("New database")}</button>{/if}
      {#if oncreatetasks}<button class="new-page" onclick={() => oncreatetasks()}><Icon name="square-kanban" />{t("New task board")}</button>{/if}
      {#if oncreatecanvas}<button class="new-page" onclick={() => oncreatecanvas()}><Icon name="presentation" />{t("New canvas")}</button>{/if}
    </div>
  {/if}
</nav>

{#if menu}
  <Menu anchor={menu.anchor} label={t("Page options")} onclose={() => (menu = null)} items={rowMenu(menu.id)} />
{/if}
