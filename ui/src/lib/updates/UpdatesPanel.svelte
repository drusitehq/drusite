<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Updates & analytics, beside the page: what changed (this page's from its history, all
     pages' from the server), and how often it's viewed, by whom, and who made and edited it. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { AccountStatus, HistoryVersion, PageId, PageInfo, VersionView } from "../../core/types";
  import { authorLine, versionTime } from "../history/words";
  import { locale, plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import ViewsChart from "./ViewsChart.svelte";

  let {
    client,
    page,
    title,
    pages,
    account,
    workspace,
    onopen,
    onhistory,
    onclose,
  }: {
    client: CoreClient;
    page: PageId;
    title: string;
    pages: PageInfo[];
    account: AccountStatus;
    workspace: string;
    onopen: (id: PageId) => void;
    onhistory: (page: PageId) => void;
    onclose: () => void;
  } = $props();

  interface Who {
    name: string;
    email: string | null;
    at: number;
    you: boolean;
    agent: string | null;
  }
  interface Analytics {
    enabled: boolean;
    days: { day: string; members: number; public: number }[];
    total: number;
    publicTotal: number;
    viewers: Who[] | null;
    createdBy: Who | null;
    editedBy: Who[];
    showViews: boolean;
    onlyYou: boolean;
  }
  interface Update {
    page: string;
    who: Who;
    kind: string;
  }

  const TAB_KEY = "drusite.updatesTab";
  let tab = $state<"updates" | "analytics">(localStorage.getItem(TAB_KEY) === "analytics" ? "analytics" : "updates");
  let scope = $state<"page" | "all">("page");
  let versions = $state<HistoryVersion[]>([]);
  let excerpts = $state<Record<string, VersionView>>({});
  let feed = $state<Update[] | null>(null);
  let range = $state("28");
  let analytics = $state<Analytics | null>(null);
  let problem = $state<string | null>(null);

  const signedIn = $derived(account.phase !== "signedOut" && !!account.server);
  const offline = $derived(account.phase === "offline");
  const words = (e: unknown) => (reportError(e));
  const titleOf = (id: string) => pages.find((p) => p.id === id)?.title || t("Untitled");

  function setTab(to: "updates" | "analytics") {
    tab = to;
    localStorage.setItem(TAB_KEY, to);
  }

  async function loadPage() {
    try {
      versions = (await client.pageHistory(page, 600)).versions.slice(0, 30);
      // Each version's changes against the one before, for the excerpt.
      for (let i = 0; i < versions.length; i++) {
        const v = versions[i]!;
        const before = versions[i + 1]?.id ?? null;
        if (excerpts[v.id] || v.kind.type === "earlier") continue;
        client.pageVersion(page, v.id, before).then(
          (view) => (excerpts = { ...excerpts, [v.id]: view }),
          () => {},
        );
      }
    } catch (e) {
      problem = words(e);
    }
  }

  async function loadFeed() {
    feed = null;
    if (!signedIn) return;
    try {
      feed = await client.api<Update[]>("GET", "ws/updates");
    } catch (e) {
      problem = words(e);
    }
  }

  async function loadAnalytics() {
    analytics = null;
    if (!signedIn) return;
    try {
      analytics = await client.api<Analytics>("GET", `ws/pages/${page}/analytics?days=${range}`);
      problem = null;
    } catch (e) {
      problem = words(e);
    }
  }

  async function setShow(v: string) {
    try {
      await client.api("PUT", "ws/view-history", { show: v === "allow" });
      await loadAnalytics();
    } catch (e) {
      problem = words(e);
    }
  }

  function ago(ms: number): string {
    const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
    if (s < 60) return t("just now");
    if (s < 3600) return plural(Math.round(s / 60), "{n} minute ago", "{n} minutes ago");
    if (s < 86400) return plural(Math.round(s / 3600), "{n} hour ago", "{n} hours ago");
    return plural(Math.round(s / 86400), "{n} day ago", "{n} days ago");
  }

  /** A translated sentence cut at its `{placeholders}`: each piece's text, and the placeholder's name. */
  function pieces(text: string, values: Record<string, string>): { text: string; name: string | null }[] {
    return text
      .split(/(\{\w+\})/)
      .filter(Boolean)
      .map((piece) => {
        const name = /^\{(\w+)\}$/.exec(piece)?.[1];
        return name && name in values ? { text: values[name]!, name } : { text: piece, name: null };
      });
  }

  /** "You created “Plans”": who did what to the page, as one sentence. */
  function updateLine(v: HistoryVersion): string {
    switch (v.kind.type) {
      case "created":
        return t("{who} created {page}");
      case "restore":
        return t("{who} restored a version of {page}");
      case "import":
        return t("{who} imported {page}");
      default:
        return t("{who} edited {page}");
    }
  }

  /** What a version did, in a few words, and its first changes. */
  function changed(v: VersionView): { text: string; op: string }[] {
    const out: { text: string; op: string }[] = [];
    for (const b of v.blocks) {
      if (b.status === "same") continue;
      const ins = b.spans.filter((s) => s.op === "ins").map((s) => s.text).join("");
      const del = b.spans.filter((s) => s.op === "del").map((s) => s.text).join("");
      if (ins) out.push({ text: ins, op: "ins" });
      else if (del) out.push({ text: del, op: "del" });
      else if (b.status === "moved") out.push({ text: t("Moved a block"), op: "note" });
      else out.push({ text: t("Changed a block"), op: "note" });
    }
    return out;
  }

  $effect(() => {
    void page;
    excerpts = {};
    void loadPage();
  });

  $effect(() => {
    if (tab === "analytics") void loadAnalytics();
    else if (scope === "all") void loadFeed();
  });

  onMount(() => {
    const stop = client.subscribe((event) => {
      if (event.type === "pageChanged" && event.page === page) void loadPage();
    });
    return stop;
  });
</script>

<section class="updates" aria-label={t("Updates and analytics")}>
  <header class="updates-head">
    <div class="updates-tabs" role="tablist" aria-label={t("Updates and analytics")}>
      <button role="tab" class="share-tab" aria-selected={tab === "updates"} onclick={() => setTab("updates")}>{t("Updates")}</button>
      <button role="tab" class="share-tab" aria-selected={tab === "analytics"} onclick={() => setTab("analytics")}>{t("Analytics")}</button>
    </div>
    <button class="icon-btn" aria-label={t("Close")} onclick={onclose}><Icon name="x" size={18} /></button>
  </header>

  {#if problem}<p class="share-problem" role="status"><Icon name="info" size={14} />{problem}</p>{/if}

  {#if tab === "updates"}
    <div class="updates-scope">
      <Select
        value={scope}
        options={[
          { value: "page", label: t("This page") },
          { value: "all", label: t("All pages") },
        ]}
        onchange={(v) => (scope = v as "page" | "all")}
        label={t("Which updates")}
      />
    </div>
    {#if scope === "page"}
      {#if versions.length <= 1 && versions[0]?.kind.type !== "earlier"}
        <p class="updates-empty">{t("No updates yet.")}</p>
      {/if}
      <ul class="updates-list">
        {#each versions as v (v.id)}
          {@const view = excerpts[v.id]}
          <li class="update">
            <span class="member-avatar" aria-hidden="true">{(v.author?.name[0] ?? "·").toUpperCase()}</span>
            <div class="update-main">
              <div class="update-line">
                {#each pieces(updateLine(v), { who: v.author?.you ? t("You") : (v.author?.name ?? t("Someone")), page: title || t("Untitled") }) as p, i (i)}{#if p.name}<strong>{p.text}</strong>{:else}{p.text}{/if}{/each}
              </div>
              <div class="update-meta">{v.kind.type === "earlier" ? t("Before history was recorded") : versionTime(v.at)} · {authorLine(v)}</div>
              {#if view && view.changes > 0}
                {@const bits = changed(view)}
                <div class="update-excerpt">
                  {#if view.oldTitle !== null}<p><span class="muted">{t("Renamed from")}</span> {view.oldTitle || t("Untitled")}</p>{/if}
                  {#each bits.slice(0, 3) as b, i (i)}
                    <p>{#if b.op === "ins"}<ins>{b.text}</ins>{:else if b.op === "del"}<del>{b.text}</del>{:else}<span class="muted">{b.text}</span>{/if}</p>
                  {/each}
                  {#each view.fields.slice(0, 2) as f (f.name)}
                    <p><span class="muted">{f.name}:</span> {f.old ?? t("Empty")} → {f.new ?? t("Empty")}</p>
                  {/each}
                </div>
                {#if bits.length > 3}
                  <button class="btn ghost small" onclick={() => onhistory(page)}>{plural(bits.length - 3, "View {n} more", "View {n} more")}</button>
                {/if}
              {/if}
            </div>
            <button class="icon-btn" aria-label={t("Open in version history")} title={t("Version history")} onclick={() => onhistory(page)}>
              <Icon name="file-clock" size={16} />
            </button>
          </li>
        {/each}
      </ul>
    {:else if !signedIn || offline}
      <p class="updates-empty">
        {t("Updates for all pages come from your server.")}
        {signedIn ? t("You're offline.") : t("Sign in to a Drusite server to see them.")}
      </p>
    {:else if feed === null}
      <p class="updates-empty">{t("Loading…")}</p>
    {:else if feed.length === 0}
      <p class="updates-empty">{t("No updates yet.")}</p>
    {:else}
      <ul class="updates-list">
        {#each feed as u, i (i)}
          <li class="update">
            <span class="member-avatar" aria-hidden="true">{(u.who.name[0] ?? "·").toUpperCase()}</span>
            <div class="update-main">
              <div class="update-line">
                {#each pieces(t("{who} edited {page}"), { who: u.who.agent ? t("{agent} for {who}", { agent: u.who.agent, who: u.who.name }) : u.who.you ? t("You") : u.who.name, page: titleOf(u.page) }) as p, i (i)}{#if p.name === "who"}<strong
                      >{p.text}</strong
                    >{:else if p.name === "page"}<button class="link-button" onclick={() => onopen(u.page as PageId)}>{p.text}</button
                    >{:else}{p.text}{/if}{/each}
              </div>
              <div class="update-meta">{ago(u.who.at)}</div>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {:else if !signedIn}
    <div class="empty settings-empty">
      <Icon name="chart-column" size={28} />
      <span>{t("Analytics need your server: views are counted there. Updates for this page still work.")}</span>
    </div>
  {:else if !analytics}
    {#if !problem}<p class="updates-empty">{t("Loading…")}</p>{/if}
  {:else if !analytics.enabled}
    <p class="updates-empty">{t("Your server doesn't count views.")}</p>
  {:else}
    <div class="analytics-section">
      <div class="analytics-head">
        <h3 class="set-title">
          {t("Views")}
          <span class="muted">{t("({total} total)", { total: (analytics.total + analytics.publicTotal).toLocaleString(locale()) })}</span>
        </h3>
        <Select
          value={range}
          options={[
            { value: "7", label: t("Last 7 days") },
            { value: "28", label: t("Last 28 days") },
            { value: "90", label: t("Last 90 days") },
            { value: "365", label: t("Last 12 months") },
          ]}
          onchange={(v) => ((range = v), void loadAnalytics())}
          label={t("Range")}
        />
      </div>
      {#if analytics.total + analytics.publicTotal === 0}
        <p class="updates-empty">
          {range === "365"
            ? t("No views in the last 12 months.")
            : plural(Number(range), "No views in the last {n} day.", "No views in the last {n} days.")}
        </p>
      {:else}
        <ViewsChart days={analytics.days} range={Number(range)} />
      {/if}
      {#if analytics.onlyYou}
        <p class="share-note">{t("Only you can see this page, so these are your own views.")}</p>
      {/if}
    </div>

    {#if analytics.viewers !== null && !analytics.onlyYou}
      <div class="analytics-section">
        <h3 class="set-title">{t("Viewers")}</h3>
        <div class="set-row">
          <div class="set-row-text">
            <span class="set-label">{t("Show your view history")}</span>
            <span class="set-desc">{t("People who can edit {workspace} see when you last viewed a page.", { workspace })}</span>
          </div>
          <Select
            value={analytics.showViews ? "allow" : "deny"}
            options={[
              { value: "allow", label: t("Allow") },
              { value: "deny", label: t("Don't allow") },
            ]}
            onchange={setShow}
            label={t("Show your view history")}
          />
        </div>
        {#each analytics.viewers as v (v.email)}
          <div class="who-row"><span class="member-avatar" aria-hidden="true">{v.name[0]?.toUpperCase()}</span><span class="who-name">{v.you ? t("{name} (you)", { name: v.name }) : v.name}</span><span class="muted">{ago(v.at)}</span></div>
        {/each}
      </div>
    {/if}

    <div class="analytics-section">
      <h3 class="set-title">{t("Editors")}</h3>
      {#if analytics.createdBy}
        <p class="who-label">{t("Created by")}</p>
        <div class="who-row"><span class="member-avatar" aria-hidden="true">{analytics.createdBy.name[0]?.toUpperCase()}</span><span class="who-name">{analytics.createdBy.you ? t("You") : analytics.createdBy.name}</span><span class="muted">{ago(analytics.createdBy.at)}</span></div>
      {/if}
      {#if analytics.editedBy.length > 0}
        <p class="who-label">{t("Recently edited by")}</p>
        {#each analytics.editedBy as e, i (i)}
          <div class="who-row"><span class="member-avatar" aria-hidden="true">{e.name[0]?.toUpperCase()}</span><span class="who-name">{e.agent ? t("{agent} for {who}", { agent: e.agent, who: e.name }) : e.you ? t("You") : e.name}</span><span class="muted">{ago(e.at)}</span></div>
        {/each}
      {/if}
    </div>
  {/if}
</section>
