<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Version history: a page's versions on the left, the chosen one on the right with its changes
     highlighted, and Restore. A modal on desktops, full screen on phones. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount, tick } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { HistoryVersion, PageId, VersionView } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Modal from "../ui/Modal.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import VersionPage from "./VersionPage.svelte";
  import { authorLine, versionTime } from "./words";

  let {
    client,
    page,
    title,
    canEdit = true,
    onclose,
    onrestored,
  }: {
    client: CoreClient;
    page: PageId;
    title: string;
    /** Viewers see history? No: the menu item is greyed for them. Kept for a shared page's guests. */
    canEdit?: boolean;
    onclose: () => void;
    /** After a restore: when the version put back was made, and the version to go back to. */
    onrestored: (when: string, undo: string | null) => void;
  } = $props();

  const WINDOW_KEY = "drusite.historyWindow";
  const WINDOWS = [
    { value: "0", label: t("Every change") },
    { value: "60", label: t("1 minute") },
    { value: "600", label: t("10 minutes") },
    { value: "3600", label: t("1 hour") },
    { value: "86400", label: t("1 day") },
  ];

  function storedWindow(): string {
    try {
      const v = localStorage.getItem(WINDOW_KEY);
      return v && WINDOWS.some((w) => w.value === v) ? v : "600";
    } catch {
      return "600";
    }
  }

  let window_ = $state(storedWindow());
  let onlyNamed = $state(false);
  /** Part of the list, newest first, and whether there are earlier ones to ask for. */
  type Part = { versions: HistoryVersion[]; earlier: boolean };
  const NONE: Part = { versions: [], earlier: false };
  let every = $state.raw<Part>(NONE);
  /** The named ones, however old: apart, as the list may not have come to them. */
  let named = $state.raw<Part>(NONE);
  let loading = $state(true);
  let loadingMore = $state(false);
  let problem = $state<string | null>(null);
  let selected = $state<string | null>(null);
  let shown = $state<VersionView | null>(null);
  let compareCurrent = $state(false);
  let confirming = $state(false);
  let restoring = $state(false);
  let naming = $state<string | null>(null);
  let draftName = $state("");
  /** On phones the list comes first; a version opens over it. */
  let phoneShowsVersion = $state(false);

  const versions = $derived(every.versions);
  const part = $derived(onlyNamed ? named : every);
  const listed = $derived(part.versions);
  const chosen = $derived([...versions, ...named.versions].find((v) => v.id === selected) ?? null);
  const current = $derived(versions.find((v) => v.current)?.id ?? null);

  /** What's newest now, and after it what had been listed already. */
  function onto(now: Part, had: Part): Part {
    const last = now.versions.at(-1)?.id;
    const at = now.earlier ? had.versions.findIndex((v) => v.id === last) : -1;
    return at < 0 ? now : { versions: [...now.versions, ...had.versions.slice(at + 1)], earlier: had.earlier };
  }

  let loads = 0;
  async function load(again = false) {
    const ticket = ++loads;
    loading = true;
    problem = null;
    try {
      const window = Number(window_);
      const all = await client.pageHistory(page, window);
      const names = onlyNamed ? await client.pageHistory(page, window, { onlyNamed }) : NONE;
      if (ticket !== loads) return;
      every = again ? onto(all, every) : all;
      named = again ? onto(names, named) : names;
      if (!chosen) selected = versions[0]?.id ?? null;
    } catch (e) {
      if (ticket === loads) problem = reportError(e);
    } finally {
      if (ticket === loads) loading = false;
    }
  }

  let rows = $state<HTMLElement>();

  /** Lists earlier ones too, and focuses the first of them: the button for it may go. */
  async function more() {
    const from = part;
    const before = from.versions.at(-1)?.id;
    if (loadingMore || !from.earlier || !before) return;
    loadingMore = true;
    try {
      const got = await client.pageHistory(page, Number(window_), { before, onlyNamed });
      // The list may be another by now.
      if (part !== from) return;
      const longer = { versions: [...from.versions, ...got.versions], earlier: got.earlier };
      if (onlyNamed) named = longer;
      else every = longer;
      await tick();
      rows?.querySelectorAll<HTMLElement>("[role=option]")[from.versions.length]?.focus();
    } catch (e) {
      problem = reportError(e);
    } finally {
      loadingMore = false;
    }
  }

  // The version shown, compared with the one before it in the list (or with the page now).
  let showing = 0;
  const base = $derived(compareCurrent && current !== selected ? current : null);
  $effect(() => {
    const id = selected;
    const window = compareCurrent ? undefined : Number(window_);
    if (!id) {
      shown = null;
      return;
    }
    const ticket = ++showing;
    void client
      .pageVersion(page, id, base, window)
      .then((v) => {
        if (ticket === showing) shown = v;
      })
      .catch((e: unknown) => {
        if (ticket === showing) problem = reportError(e);
      });
  });

  function pickWindow(v: string) {
    window_ = v;
    try {
      localStorage.setItem(WINDOW_KEY, v);
    } catch {
      // Private browsing: it lasts until the window closes.
    }
    void load();
  }

  function choose(v: HistoryVersion) {
    selected = v.id;
    confirming = false;
    phoneShowsVersion = true;
  }

  async function restore() {
    if (!chosen) return;
    restoring = true;
    try {
      const undo = current;
      await client.restoreVersion(page, chosen.id);
      onrestored(versionTime(chosen.at), undo);
      onclose();
    } catch (e) {
      problem = t("Couldn't restore that version. {reason} Nothing was changed.", { reason: reportError(e) });
    } finally {
      restoring = false;
      confirming = false;
    }
  }

  function startNaming(v: HistoryVersion) {
    naming = v.id;
    draftName = v.named?.name ?? "";
  }

  async function saveName(v: HistoryVersion, name: string | null) {
    naming = null;
    try {
      const given = name?.trim() || null;
      await client.nameVersion(page, v.id, given);
      // Earlier ones aren't asked for again.
      const renamed = (x: HistoryVersion) => (x.id === v.id ? { ...x, named: given ? { name: given, by: "" } : null } : x);
      every = { ...every, versions: every.versions.map(renamed) };
      named = { ...named, versions: named.versions.map(renamed).filter((x) => x.named) };
      await load(true);
    } catch (e) {
      problem = reportError(e);
    }
  }

  function nameKey(e: KeyboardEvent, v: HistoryVersion) {
    if (e.key === "Enter") {
      e.preventDefault();
      void saveName(v, draftName);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      naming = null;
    }
  }

  onMount(() => {
    void load();
    const stop = client.subscribe((event) => {
      if ((event.type === "pageChanged" && event.page === page) || event.type === "pagesChanged") void load(true);
    });
    return stop;
  });

  const restoreBlocked = $derived(
    !canEdit
      ? t("Only people who can edit see version history.")
      : chosen?.current
        ? t("This is how the page is now.")
        : null,
  );
</script>

<Modal label={t("Version history")} size="lg" phone="full" class="history" {onclose}>
  <div class="history-frame" class:phone-version={phoneShowsVersion}>
    <aside class="history-list" aria-label={t("Versions")}>
      <div class="history-list-head">
        <div class="history-heading">
          <span class="history-kicker">{t("Version history")}</span>
          <span class="history-page-title">{title || t("Untitled")}</span>
        </div>
        <button class="icon-btn history-close-phone" aria-label={t("Close")} onclick={onclose}><Icon name="x" size={18} /></button>
      </div>
      <div class="history-controls">
        <label class="history-group">
          <span>{t("Group by")}</span>
          <Select value={window_} options={WINDOWS} onchange={pickWindow} label={t("Group by")} />
        </label>
        <label class="history-named">
          <span>{t("Only named")}</span>
          <Switch checked={onlyNamed} onchange={(on) => {
              onlyNamed = on;
              void load(true);
            }} label={t("Only named versions")} />
        </label>
      </div>
      {#if loading && versions.length === 0}
        <p class="history-empty">{t("Loading…")}</p>
      {:else if versions.length === 0 || (versions.length === 1 && versions[0]?.kind.type !== "earlier" && !onlyNamed)}
        <p class="history-empty">{t("No changes yet. Versions appear here as the page is edited.")}</p>
      {:else if listed.length === 0 && !loading}
        <p class="history-empty">{t("No named versions yet. Hover a version and choose the bookmark to name it.")}</p>
      {/if}
      <div class="history-scroll">
        <ul class="history-rows" role="listbox" aria-label={t("Versions")} aria-busy={loading || loadingMore} bind:this={rows}>
          {#each listed as v, i (v.id)}
            <li
              class="history-row"
              class:selected={v.id === selected}
              role="option"
              aria-selected={v.id === selected}
              aria-posinset={i + 1}
              aria-setsize={part.earlier ? -1 : listed.length}
              tabindex="0"
              onclick={() => choose(v)}
              onkeydown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  choose(v);
                }
              }}
            >
              <div class="history-row-main">
                {#if v.named}<span class="history-row-name">{v.named.name}</span>{/if}
                <span class="history-row-time">
                  {v.kind.type === "earlier" ? t("Earlier changes, before history was recorded") : versionTime(v.at)}
                </span>
                {#if v.current}<span class="history-chip">{t("Current version")}</span>{/if}
                <span class="history-row-who">
                  {#if v.author}<span class="history-avatar" aria-hidden="true">{(v.author.name[0] ?? "?").toUpperCase()}</span>{/if}
                  {authorLine(v)}
                </span>
              </div>
              {#if v.kind.type !== "earlier" && canEdit}
                <button
                  class="icon-btn history-bookmark"
                  class:on={!!v.named}
                  aria-label={v.named ? t("Rename “{name}”", { name: v.named.name }) : t("Name this version")}
                  title={v.named ? t("Rename or unname") : t("Name this version")}
                  onclick={(e) => {
                    e.stopPropagation();
                    startNaming(v);
                  }}
                >
                  <Icon name="bookmark" size={14} />
                </button>
              {/if}
              {#if naming === v.id}
                <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
                <div class="history-name-form" onclick={(e) => e.stopPropagation()}>
                  <!-- svelte-ignore a11y_autofocus -->
                  <input
                    class="input"
                    maxlength="80"
                    placeholder={t("Name this version")}
                    aria-label={t("Version name")}
                    bind:value={draftName}
                    onkeydown={(e) => nameKey(e, v)}
                    autofocus
                  />
                  <button class="btn small primary" onclick={() => saveName(v, draftName)}>{t("Save")}</button>
                  {#if v.named}<button class="btn small ghost" onclick={() => saveName(v, null)}>{t("Unname")}</button>{/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
        {#if part.earlier}
          <button class="btn ghost small history-more" aria-disabled={loadingMore} onclick={more}>{t("Show more")}</button>
        {/if}
      </div>
    </aside>

    <section class="history-version" aria-label={t("Selected version")}>
      <header class="history-version-head">
        <button class="icon-btn history-back" aria-label={t("Back to versions")} onclick={() => (phoneShowsVersion = false)}>
          <Icon name="chevron-left" size={18} />
        </button>
        <div class="history-version-title">
          {#if chosen}
            <span>{chosen.named?.name ?? (chosen.kind.type === "earlier" ? t("Earlier changes") : versionTime(chosen.at))}</span>
            {#if chosen.current}<span class="history-chip">{t("Current version")}</span>{/if}
          {/if}
        </div>
        <label class="history-compare">
          <span>{t("Compare with current")}</span>
          <Switch checked={compareCurrent} onchange={(on) => (compareCurrent = on)} label={t("Compare with current")} />
        </label>
        <button
          class="btn primary small"
          disabled={!!restoreBlocked || restoring || !chosen}
          title={restoreBlocked ?? ""}
          onclick={() => (confirming = true)}
        >
          <Icon name="rotate-ccw" size={14} />{t("Restore this version")}
        </button>
        <button class="icon-btn history-close" aria-label={t("Close")} onclick={onclose}><Icon name="x" size={18} /></button>
      </header>
      {#if problem}
        <p class="history-problem" role="alert"><Icon name="info" size={14} />{problem}</p>
      {/if}
      {#if confirming && chosen}
        <div class="history-confirm" role="alertdialog" aria-label={t("Restore this version?")}>
          <p>
            <strong>{t("Restore the version from {time}?", { time: versionTime(chosen.at) })}</strong>
            {t("The page goes back to how it was then. This is saved as a new change, so the current version stays in history and you can go back to it.")}
          </p>
          <div class="history-confirm-actions">
            <button class="btn ghost small" onclick={() => (confirming = false)}>{t("Cancel")}</button>
            <button class="btn primary small" disabled={restoring} onclick={restore}>{t("Restore")}</button>
          </div>
        </div>
      {/if}
      {#if shown}
        <VersionPage version={shown} />
      {/if}
    </section>
  </div>
</Modal>
