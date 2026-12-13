<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Home: a greeting, the pages edited and opened lately, ways to start something, what's next in
  the calendars, and the workspace's pages. Customize hides sections or moves them, on this device
  (DESIGN.md §7.17).
-->
<script lang="ts">
  import { onMount, untrack } from "svelte";

  import { onPageEdited } from "../../core/client";
  import type { PageId, PageInfo } from "../../core/types";
  import { formatDate, wallClock } from "../../core/time";
  import { attachmentUrl } from "../../editor/attachments";
  import type { IconName } from "../icons/icons";
  import { type CalEvent, feed, over, when } from "../calendar/feed.svelte";
  import { gradientCss } from "../page/covers";
  import PageIcon from "../page/PageIcon.svelte";
  import Icon from "../ui/Icon.svelte";
  import { plural, t } from "../i18n/i18n";
  import { ago, layout, partOfDay, recent, recentlyEdited, saveLayout, visitedAt, type Layout, type NewKind, type SectionId } from "./home";

  let {
    pages,
    workspace,
    journalParent = null,
    mayEdit = true,
    onselect,
    onnew,
    ontoday,
    onmeeting,
    onevent,
    onagenda,
    onopened,
  }: {
    pages: PageInfo[];
    /** The workspace's name, under the greeting. */
    workspace: string;
    journalParent?: PageId | null;
    /** Viewers get no ways to make pages. */
    mayEdit?: boolean;
    onselect: (id: PageId) => void;
    onnew: (kind: NewKind) => void;
    ontoday: () => void;
    onmeeting: () => void;
    onevent: (e: CalEvent) => void;
    onagenda: () => void;
    /** It's on screen (the app's first screen is ready). */
    onopened?: () => void;
  } = $props();

  onMount(() => onopened?.());

  let now = $state(new Date());
  $effect(() => {
    const timer = setInterval(() => (now = new Date()), 60_000);
    return () => clearInterval(timer);
  });
  const greeting = $derived(
    { morning: t("Good morning"), afternoon: t("Good afternoon"), evening: t("Good evening") }[partOfDay(wallClock(now).hour)],
  );
  const date = $derived(formatDate(now, { weekday: "long", day: "numeric", month: "long" }));

  const byId = $derived(new Map(pages.map((p) => [p.id, p])));
  const visited = recent();
  const openedAt = visitedAt();
  /** Pages opened lately: a row of chips, each saying when. */
  const recents = $derived(
    visited
      .map((id) => byId.get(id))
      .filter((p): p is PageInfo => !!p)
      .slice(0, 12),
  );
  let edits = $state(recentlyEdited());
  // A page's last change is saved as it's left for Home: shown as it lands, not on the next visit.
  onMount(() => onPageEdited(() => queueMicrotask(() => (edits = recentlyEdited()))));
  /** Pages edited lately (on this device): the large cards. */
  const editedPages = $derived(
    edits
      .map((e) => ({ page: byId.get(e.id), at: e.at }))
      .filter((e): e is { page: PageInfo; at: number } => !!e.page)
      .slice(0, 8),
  );
  const tops = $derived(pages.filter((p) => p.parent === null));
  /** Pages as the sidebar counts them: a database's rows (and the journal's entries) are its own. */
  const counted = $derived(pages.filter((p) => !(p.parent && byId.get(p.parent)?.kind === "database")).length);
  const next = $derived(feed.events.filter((e) => !over(e, now)).slice(0, 4));

  // Uploaded covers, read once each.
  let covers = $state<Record<string, string>>({});
  $effect(() => {
    for (const { page: p } of editedPages) {
      const image = p.cover?.image;
      if (image?.type !== "image" || untrack(() => covers[image.file.blob])) continue;
      attachmentUrl(image.file.blob, image.file.mime).then(
        (u) => (covers[image.file.blob] = u),
        () => {},
      );
    }
  });

  function kindName(p: PageInfo): string {
    if (p.id === journalParent) return t("Journal");
    if (p.kind === "database") return t("Database");
    if (p.kind === "canvas") return t("Canvas");
    if (p.kind === "journal") return t("Journal entry");
    return t("Page");
  }

  /** Where a card's page is: in its parent, or its kind at the top level. */
  function placeOf(p: PageInfo): string {
    const parent = p.parent ? byId.get(p.parent) : undefined;
    return parent ? t("In {page}", { page: parent.title || t("Untitled") }) : kindName(p);
  }

  const CREATE: { kind: NewKind | "today" | "meeting"; icon: IconName; label: () => string; about: () => string }[] = [
    { kind: "page", icon: "file-text", label: () => t("Page"), about: () => t("A blank page to write in") },
    { kind: "database", icon: "table-properties", label: () => t("Database"), about: () => t("Rows with properties") },
    { kind: "tasks", icon: "square-kanban", label: () => t("Task board"), about: () => t("Tasks by their status") },
    { kind: "canvas", icon: "presentation", label: () => t("Canvas"), about: () => t("A whiteboard to sketch on") },
    { kind: "today", icon: "calendar-days", label: () => t("Today's entry"), about: () => t("Write in your journal") },
    { kind: "meeting", icon: "mic", label: () => t("Meeting"), about: () => t("Record and summarize it") },
  ];

  function start(kind: (typeof CREATE)[number]["kind"]) {
    if (kind === "today") ontoday();
    else if (kind === "meeting") onmeeting();
    else onnew(kind);
  }

  const SECTION: Record<SectionId, { icon: IconName; title: () => string }> = {
    edited: { icon: "clock", title: () => t("Recently edited") },
    viewed: { icon: "eye", title: () => t("Recently viewed") },
    create: { icon: "plus", title: () => t("Start something") },
    upcoming: { icon: "calendar-days", title: () => t("Upcoming events") },
    pages: { icon: "layout-grid", title: () => t("In this workspace") },
  };

  let order = $state<Layout>(layout());
  let customizing = $state(false);
  /** What shows: hidden sections only while customizing, and the calendar's only once one is connected. */
  const sections = $derived(
    order.order.filter(
      (s) => (customizing || !order.hidden.includes(s)) && (s !== "create" || mayEdit) && (s !== "upcoming" || feed.connected || customizing),
    ),
  );

  function change(l: Layout) {
    order = l;
    saveLayout(l);
  }

  function move(s: SectionId, by: -1 | 1) {
    const list = [...order.order];
    const at = list.indexOf(s);
    // Past the neighbour on screen, so a section that isn't shown doesn't take a step.
    const shownAt = sections.indexOf(s);
    const target = sections[shownAt + by];
    if (!target) return;
    list.splice(at, 1);
    list.splice(list.indexOf(target) + (by > 0 ? 1 : 0), 0, s);
    change({ ...order, order: list });
  }

  function toggle(s: SectionId) {
    change({ ...order, hidden: order.hidden.includes(s) ? order.hidden.filter((h) => h !== s) : [...order.hidden, s] });
  }

  function reset() {
    saveLayout(null);
    order = layout();
  }
</script>

<div class="home" class:customizing data-testid="home">
  {#if customizing}
    <div class="home-customize-bar" role="region" aria-label={t("Customize Home")}>
      <div class="home-customize-text">
        <strong>{t("Customize Home")}</strong>
        <span>{t("Hide sections or change their order. Saved on this device.")}</span>
      </div>
      <button class="btn ghost small" onclick={reset}>{t("Reset")}</button>
      <button class="btn primary small" onclick={() => (customizing = false)}><Icon name="check" size={14} />{t("Done")}</button>
    </div>
  {/if}

  <header class="home-head">
    <div class="home-greeting">
      <p class="home-date">{date}</p>
      <h1 class="home-title">{greeting}</h1>
      <p class="home-sub">{workspace} · {plural(counted, "{n} page", "{n} pages")}</p>
    </div>
    {#if !customizing}
      <button class="btn ghost small home-customize" onclick={() => (customizing = true)}><Icon name="sliders-horizontal" size={14} />{t("Customize")}</button>
    {/if}
  </header>

  {#each sections as s, i (s)}
    {@const hidden = order.hidden.includes(s)}
    <section class="home-section home-section-{s}" class:hidden aria-labelledby="home-{s}-title">
      <div class="home-section-head">
        <Icon name={SECTION[s].icon} size={16} />
        <h2 class="home-section-title" id="home-{s}-title">{SECTION[s].title()}</h2>
        {#if customizing}
          {#if hidden}<span class="badge">{t("Hidden")}</span>{/if}
          <span class="home-section-tools">
            <button class="icon-btn" aria-label={t("Move up")} title={t("Move up")} disabled={i === 0} onclick={() => move(s, -1)}><Icon name="arrow-up" size={16} /></button>
            <button class="icon-btn" aria-label={t("Move down")} title={t("Move down")} disabled={i === sections.length - 1} onclick={() => move(s, 1)}
              ><Icon name="arrow-down" size={16} /></button
            >
            <button class="icon-btn" aria-label={hidden ? t("Show") : t("Hide")} title={hidden ? t("Show") : t("Hide")} aria-pressed={hidden} onclick={() => toggle(s)}
              ><Icon name={hidden ? "eye" : "eye-off"} size={16} /></button
            >
          </span>
        {:else if s === "upcoming"}
          <!-- By its heading, so it reads as this section's, not as one more row's time. -->
          <button class="home-section-link" onclick={onagenda}>{t("View all")}<Icon name="chevron-right" size={14} /></button>
        {/if}
      </div>

      {#if !hidden}
        {#if s === "edited"}
          {#if editedPages.length}
            <ul class="home-cards" aria-label={t("Recently edited")}>
              {#each editedPages as { page: p, at } (p.id)}
                {@const image = p.cover?.image}
                <li>
                  <button class="home-card" onclick={() => onselect(p.id)}>
                    <span
                      class="home-card-cover"
                      class:has-cover={!!image}
                      style:background={image?.type === "gradient" ? gradientCss(image.name) : null}
                      aria-hidden="true"
                    >
                      {#if image?.type === "image" && covers[image.file.blob]}<img src={covers[image.file.blob]} alt="" draggable="false" />{/if}
                    </span>
                    <span class="home-card-icon"><PageIcon icon={p.icon} kind={p.id === journalParent ? "journal" : p.kind} size={22} /></span>
                    <span class="home-card-title">{p.title || t("Untitled")}</span>
                    <span class="home-card-meta">{t("Edited {time}", { time: ago(at, now.getTime()) })} · {placeOf(p)}</span>
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="home-none">{t("Pages you edit on this device will show here.")}</p>
          {/if}
        {:else if s === "viewed"}
          {#if recents.length}
            <ul class="home-chips" aria-label={t("Recently viewed")}>
              {#each recents as p (p.id)}
                <li>
                  <button class="home-chip" onclick={() => onselect(p.id)}>
                    <PageIcon icon={p.icon} kind={p.id === journalParent ? "journal" : p.kind} size={16} />
                    <span class="home-chip-title">{p.title || t("Untitled")}</span>
                    {#if openedAt[p.id]}<span class="home-chip-meta">{ago(openedAt[p.id]!, now.getTime())}</span>{/if}
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="home-none">{t("Pages you open will show here.")}</p>
          {/if}
        {:else if s === "create"}
          <div class="home-create">
            {#each CREATE as c (c.kind)}
              <button class="home-tile" onclick={() => start(c.kind)}>
                <span class="home-tile-icon"><Icon name={c.icon} size={18} /></span>
                <span class="home-tile-text">
                  <span class="home-tile-label">{c.label()}</span>
                  <span class="home-tile-about">{c.about()}</span>
                </span>
              </button>
            {/each}
          </div>
        {:else if s === "upcoming"}
          {#if feed.connected && next.length}
            <ul class="home-list">
              {#each next as e (e.id)}
                <li>
                  <button class="home-row" onclick={() => onevent(e)}>
                    <span class="home-event-dot" style:--cal={e.color ?? "var(--accent)"} aria-hidden="true"></span>
                    <span class="home-row-title">{e.title}</span>
                    <span class="home-row-meta">{when(e, now)}</span>
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="home-none">{feed.connected ? t("Nothing in the next two weeks.") : t("Connect a calendar in Settings to see your events here.")}</p>
          {/if}
        {:else if s === "pages"}
          {#if tops.length}
            <ul class="home-list">
              {#each tops as p (p.id)}
                <li>
                  <button class="home-row" onclick={() => onselect(p.id)}>
                    <span class="home-row-icon"><PageIcon icon={p.icon} kind={p.id === journalParent ? "journal" : p.kind} size={18} /></span>
                    <span class="home-row-title">{p.title || t("Untitled")}</span>
                    {#if p.section !== "workspace"}<Icon name="lock" size={14} class="home-row-lock" />{/if}
                    <span class="home-row-meta">{kindName(p)}</span>
                    <Icon name="arrow-up-right" size={14} class="home-row-go" />
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="home-none">{t("No pages yet")}</p>
          {/if}
        {/if}
      {/if}
    </section>
  {/each}
</div>
