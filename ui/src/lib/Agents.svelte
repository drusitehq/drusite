<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Agents in Settings: connecting one (to the server, or to this computer), the ones connected
     here, and what agents changed, each with an undo. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import { dayAt, daysBetween, formatDate, formatDateTime, formatTime, startOfDay, today } from "../core/time";
  import type { AgentAccess, AgentActivityQuery, AgentCall, AgentCursor, AgentToken, LocalAgents } from "../core/types";
  import { reportError } from "../core/errors";
  import { plural, t } from "./i18n/i18n";
  import TokenReveal from "./TokenReveal.svelte";
  import Icon from "./ui/Icon.svelte";
  import Select from "./ui/Select.svelte";
  import Switch from "./ui/Switch.svelte";

  let {
    client,
    server,
    onerror,
  }: {
    client: CoreClient;
    /** The server this device syncs with, if it's signed in. */
    server: string | null;
    onerror: (e: unknown) => void;
  } = $props();

  let local = $state<LocalAgents | null>(null);
  let tokens = $state<AgentToken[]>([]);
  let busy = $state(false);

  // Only the latest load's answer is shown, so a slow one can't put back an older list.
  let loads = 0;
  async function load(quiet = false) {
    const mine = ++loads;
    try {
      const a = await client.agents();
      if (mine !== loads) return;
      local = a.local;
      tokens = a.tokens;
    } catch (e) {
      // A background refresh that fails (offline, say) keeps what's shown and says nothing.
      if (!quiet) onerror(e);
    }
  }

  // What agents changed (DRU-23): a page at a time, newest first, with a search and filters,
  // which the core and the server apply (a long history isn't all read to show a page).
  const PAGE = 20;
  type When = "any" | "today" | "week" | "month";
  type Status = "any" | "open" | "undone";
  let search = $state("");
  let agent = $state<string | null>(null);
  let when = $state<When>("any");
  let status = $state<Status>("any");
  let calls = $state<AgentCall[]>([]);
  let next = $state<AgentCursor | null>(null);
  let agentNames = $state<string[]>([]);
  let serverProblem = $state<string | null>(null);
  let loaded = $state(false);
  let loading = $state(false);
  /** Where each page shown so far starts: the first page's is null, the one shown is the last. */
  let pages = $state<(AgentCursor | null)[]>([null]);
  const filtered = $derived(!!search.trim() || agent !== null || when !== "any" || status !== "any");

  function activityQuery(after: AgentCursor | null): AgentActivityQuery {
    const days = when === "week" ? 7 : when === "month" ? 30 : 1;
    // "Today" and "Past 7 days" are days in the app's time zone, today's counted in: calendar
    // days back (on dates, where no clock changes), then when that day starts.
    const [y, m, d] = today().split("-").map(Number);
    const first = new Date(Date.UTC(y!, m! - 1, d! - (days - 1))).toISOString().slice(0, 10);
    const since = when === "any" ? null : startOfDay(first);
    return {
      search: search.trim() || null,
      agent,
      since,
      until: null,
      undone: status === "any" ? null : status === "undone",
      after,
      limit: PAGE,
    };
  }

  let activityLoads = 0;
  async function loadActivity(quiet = false) {
    const mine = ++activityLoads;
    loading = true;
    try {
      let r = await client.agentActivity(activityQuery(pages[pages.length - 1] ?? null));
      // In an encrypted workspace the server can't search the summaries: a page it sends may
      // hold no match here yet have more after it. Read on (a few pages) to the next match.
      const agents = r.agents;
      for (let more = 0; more < 10 && r.calls.length === 0 && r.next && mine === activityLoads; more++) {
        r = { ...(await client.agentActivity(activityQuery(r.next))), agents };
      }
      if (mine !== activityLoads) return;
      calls = r.calls;
      next = r.next;
      serverProblem = r.serverProblem;
      // The server names its agents on a first page only: keep every name seen.
      if (r.agents.length) agentNames = [...new Set([...agentNames, ...r.agents])].sort((a, b) => a.localeCompare(b));
      loaded = true;
    } catch (e) {
      if (!quiet) onerror(e);
    } finally {
      if (mine === activityLoads) loading = false;
    }
  }

  /** The filters changed: back to the first page. */
  function refilter() {
    pages = [null];
    void loadActivity();
  }

  let typing: ReturnType<typeof setTimeout> | undefined;
  function searchSoon() {
    clearTimeout(typing);
    typing = setTimeout(refilter, 250);
  }

  function clearFilters() {
    search = "";
    agent = null;
    when = "any";
    status = "any";
    refilter();
  }

  function older() {
    if (!next) return;
    pages = [...pages, next];
    void loadActivity();
  }

  function newer() {
    if (pages.length < 2) return;
    pages = pages.slice(0, -1);
    void loadActivity();
  }

  /** A day's heading: Today, Yesterday, or its date. */
  function dayLabel(day: string): string {
    const ago = daysBetween(day, today());
    if (ago === 0) return t("Today");
    if (ago === 1) return t("Yesterday");
    return formatDate(startOfDay(day), { weekday: "short", month: "short", day: "numeric", year: ago > 300 ? "numeric" : undefined });
  }

  /** The page's calls by the day they were made, in the app's time zone. */
  const days = $derived.by(() => {
    const out: { day: string; calls: AgentCall[] }[] = [];
    for (const call of calls) {
      const day = dayAt(call.at);
      if (out[out.length - 1]?.day !== day) out.push({ day, calls: [] });
      out[out.length - 1]!.calls.push(call);
    }
    return out;
  });

  // What agents do through the server reaches this device only as synced pages, and a change to
  // a page that isn't open raises no event. So the list reloads on the events there are, when
  // the app comes back into view, and every LIVE_MS while it's on screen.
  const LIVE_MS = 15_000;
  onMount(() => {
    let soon: ReturnType<typeof setTimeout> | undefined;
    // Only the first page follows along: a later one stays as it was, so it doesn't shift.
    const refresh = () => {
      void load(true);
      if (pages.length === 1) void loadActivity(true);
    };
    const reloadSoon = () => {
      clearTimeout(soon);
      soon = setTimeout(refresh, 300);
    };
    const stop = client.subscribe((event) => {
      if (event.type === "agentsChanged") {
        void load();
        void loadActivity();
      } else if (
        event.type === "pagesChanged" ||
        event.type === "pageChanged" ||
        event.type === "trashChanged" ||
        event.type === "workspaceChanged"
      )
        reloadSoon();
    });
    const onVisible = () => {
      if (document.visibilityState === "visible") reloadSoon();
    };
    document.addEventListener("visibilitychange", onVisible);
    const live = setInterval(() => {
      if (document.visibilityState === "visible") refresh();
    }, LIVE_MS);
    void load();
    void loadActivity();
    return () => {
      stop();
      clearTimeout(soon);
      clearTimeout(typing);
      clearInterval(live);
      document.removeEventListener("visibilitychange", onVisible);
    };
  });

  const serverMcp = $derived(server ? `${server.replace(/\/+$/, "")}/mcp` : null);

  // Connecting an agent on this computer: the form shows only after "Connect an agent…".
  let adding = $state(false);
  let name = $state("Claude Code");
  let write = $state(false);
  let journal = $state(false);
  let made = $state<{ token: string; url: string; summary: string } | null>(null);
  let copied = $state(false);

  async function setEnabled(enabled: boolean) {
    if (!local) return;
    busy = true;
    try {
      await client.setLocalAgents(enabled, local.port);
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function connect(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    try {
      const access: AgentAccess = { write, journal: write && journal };
      const r = await client.createAgentToken(name, access);
      made = { ...r, summary: [name.trim(), t("This computer"), accessText(access)].join(" · ") };
      adding = false;
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  function startAdding() {
    name = "Claude Code";
    write = false;
    journal = false;
    adding = true;
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
      setTimeout(() => (copied = false), 2000);
    } catch (e) {
      onerror(e);
    }
  }

  async function disconnect(token: AgentToken) {
    try {
      await client.revokeAgentToken(token.id);
    } catch (e) {
      onerror(e);
    }
  }

  /** Why a call wasn't undone, said beside it: a message on the page behind Settings isn't seen. */
  let refused = $state<{ call: string; why: string } | null>(null);

  async function undo(call: AgentCall) {
    refused = null;
    try {
      await client.undoAgentCall(call.id, call.source);
      await loadActivity();
    } catch (e) {
      refused = { call: call.source + call.id, why: reportError(e) };
    }
  }

  function accessText(a: AgentAccess): string {
    if (!a.write) return t("Read only");
    return a.journal ? t("Read and edit (+ journal)") : t("Read and edit");
  }

  function when_(ms: number): string {
    const minutes = Math.round((Date.now() - ms) / 60000);
    if (minutes < 1) return t("just now");
    if (minutes < 60) return plural(minutes, "{n} min ago", "{n} min ago");
    return formatDateTime(ms, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
  }
</script>

<div class="set-group">
  <p class="set-desc">
    {t("Agents that speak MCP can read your notes and, if you allow it, add to and edit them. They never delete anything for good, and journal entries stay read-only to them unless you allow more. Everything they change is listed below, where you can undo it.")}
  </p>
</div>

{#if serverMcp}
  <div class="set-group">
    <h3 class="set-title">{t("Through your server")}</h3>
    <p class="set-desc">
      {t("Your server's MCP address, for an agent on any computer. One that can sign in through a browser (OAuth) needs only this, and asks you what it may do. One that can't uses a token from below.")}
    </p>
    <div class="server-address">
      <code data-testid="server-mcp">{serverMcp}</code>
      <button class="btn small" onclick={() => serverMcp && copy(serverMcp)}>
        <Icon name={copied ? "check" : "copy"} size={14} />{copied ? t("Copied") : t("Copy address")}
      </button>
    </div>
  </div>
  <!-- Loaded with the encryption screens: it makes tokens that carry a workspace's key. -->
  {#await import("./security/AgentTokens.svelte") then { default: AgentTokens }}<AgentTokens {client} {onerror} />{/await}
{/if}

{#if local?.available}
  {@const [before, after] = t("At {address}, while Drusite is open, with a token from here. Agents can also connect through your server.").split("{address}")}
  <div class="set-group">
    <h3 class="set-title">{t("On this computer")}</h3>
    <div class="set-row">
      <div class="set-row-text">
        <label class="set-label" for="agents-local">{t("Let agents on this computer connect")}</label>
        <span class="set-desc">{before}<code>{local.url}</code>{after}</span>
      </div>
      <Switch id="agents-local" checked={local.enabled} disabled={busy} onchange={setEnabled} />
    </div>
    {#if local.problem}<p class="field-error">{local.problem}</p>{/if}
    {#if made}
      <TokenReveal token={made.token} url={made.url} summary={made.summary} onclose={() => (made = null)} />
    {/if}
    {#if tokens.length}
      <ul class="list agent-list" aria-label={t("Agents on this computer")}>
        {#each tokens as token (token.id)}
          <li class="list-row">
            <Icon name="bot" class="list-row-icon" />
            <div class="list-row-text">
              <span>{token.name}</span>
              <small>{accessText(token.access)} · {token.lastUsedAt ? t("last used {when}", { when: when_(token.lastUsedAt) }) : t("not used yet")}</small>
            </div>
            <button class="btn small danger" onclick={() => disconnect(token)}>{t("Disconnect")}</button>
          </li>
        {/each}
      </ul>
    {:else if local.enabled && !adding}
      <p class="hint agent-empty">{t("No agents connected yet.")}</p>
    {/if}
    {#if local.enabled}
      {#if adding}
        <form class="form-card agent-form" onsubmit={connect} aria-label={t("Connect an agent")}>
          <div class="field">
            <label for="agent-name">{t("Name")}</label>
            <!-- svelte-ignore a11y_autofocus -->
            <input id="agent-name" class="input" bind:value={name} maxlength="100" required autofocus />
          </div>
          <div class="choices" role="radiogroup" aria-label={t("What it may do")}>
            <label class="choice"><input type="radio" name="agent-access" checked={!write} onchange={() => (write = false)} /> {t("Read only")}</label>
            <label class="choice"><input type="radio" name="agent-access" checked={write} onchange={() => (write = true)} /> {t("Read, add and edit pages")}</label>
            {#if write}
              <label class="choice choice-nested"><input class="checkbox" type="checkbox" bind:checked={journal} /> {t("Edit journal entries too")}</label>
            {/if}
          </div>
          <div class="button-row form-actions">
            <button class="btn ghost" type="button" onclick={() => (adding = false)}>{t("Cancel")}</button>
            <button class="btn primary" type="submit" disabled={busy || !name.trim()}>{t("Connect")}</button>
          </div>
        </form>
      {:else}
        <button class="btn agent-add" onclick={startAdding}><Icon name="plus" size={15} />{t("Connect an agent…")}</button>
      {/if}
    {/if}
  </div>
{/if}

<div class="set-group">
  <h3 class="set-title">{t("What agents changed")}</h3>
  {#if serverProblem}<p class="hint">{t("The server's list couldn't be read: {problem}", { problem: serverProblem })}</p>{/if}
  {#if filtered || calls.length || pages.length > 1}
    <div class="activity-filters" role="search" aria-label={t("Search what agents changed")}>
      <input
        class="input activity-search"
        type="search"
        placeholder={t("Search what agents changed")}
        aria-label={t("Search what agents changed")}
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        bind:value={search}
        oninput={searchSoon}
        onkeydown={(e) => e.key === "Enter" && (clearTimeout(typing), refilter())}
      />
      <Select
        boxed
        label={t("Agent")}
        value={agent ?? ""}
        options={[{ value: "", label: t("All agents") }, ...agentNames.map((name) => ({ value: name, label: name }))]}
        onchange={(v) => ((agent = v || null), refilter())}
      />
      <Select
        boxed
        label={t("When")}
        value={when}
        options={[
          { value: "any", label: t("Any time") },
          { value: "today", label: t("Today") },
          { value: "week", label: t("Past 7 days") },
          { value: "month", label: t("Past 30 days") },
        ]}
        onchange={(v: When) => ((when = v), refilter())}
      />
      <Select
        boxed
        label={t("Status")}
        value={status}
        options={[
          { value: "any", label: t("Any status") },
          { value: "open", label: t("Can be undone") },
          { value: "undone", label: t("Undone") },
        ]}
        onchange={(v: Status) => ((status = v), refilter())}
      />
    </div>
  {/if}
  {#if calls.length}
    <div class="agent-activity" class:loading role="group" aria-label={t("What agents changed")} aria-busy={loading}>
      {#each days as group (group.day)}
        <h4 class="activity-day">{dayLabel(group.day)}</h4>
        <ul class="list" aria-label={dayLabel(group.day)}>
          {#each group.calls as call (call.source + call.id)}
            <li class="list-row">
              <Icon name="history" class="list-row-icon" />
              <div class="list-row-text">
                <span>{call.summary}</span>
                <small>{call.agent} · {Date.now() - call.at < 3_600_000 ? when_(call.at) : formatTime(call.at, { hour: "numeric", minute: "2-digit" })}{call.source === "server" ? ` · ${t("through the server")}` : ""}</small>
                {#if refused?.call === call.source + call.id}<p class="field-error" role="alert">{refused.why}</p>{/if}
              </div>
              {#if call.undoneAt}
                <span class="badge muted">{t("Undone")}</span>
              {:else}
                <button class="btn small" onclick={() => undo(call)}><Icon name="undo-2" size={14} />{t("Undo")}</button>
              {/if}
            </li>
          {/each}
        </ul>
      {/each}
    </div>
  {:else if loaded && filtered}
    <p class="hint activity-none">{t("No changes match.")} <button class="link-btn" onclick={clearFilters}>{t("Clear filters")}</button></p>
  {:else if loaded}
    <p class="hint">{t("Nothing yet.")}</p>
  {/if}
  <!-- Whenever there are more, even after a page with no match (a search the server couldn't run). -->
  {#if pages.length > 1 || next}
    <nav class="activity-pages" aria-label={t("Pages")}>
      <button class="btn small" disabled={pages.length < 2 || loading} onclick={newer}><Icon name="chevron-left" size={14} />{t("Newer")}</button>
      <span class="activity-page">{t("Page {n}", { n: pages.length.toLocaleString() })}</span>
      <button class="btn small" disabled={!next || loading} onclick={older}>{t("Older")}<Icon name="chevron-right" size={14} /></button>
    </nav>
  {/if}
</div>

<style>
  .server-address {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-2);
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    box-shadow: inset 0 0 0 1px var(--border);
  }

  .server-address code {
    flex: 1;
    min-width: 0;
    padding: var(--space-1) 0;
    background: none;
    color: var(--text);
    font: 12.5px/1.5 var(--font-mono);
    overflow-wrap: anywhere;
    user-select: all;
  }

  .server-address .btn {
    flex: none;
    white-space: nowrap;
  }

  .agent-empty {
    margin-top: var(--space-3);
  }

  .agent-add {
    margin-top: var(--space-3);
  }

  /* The search on a line of its own, the three filters under it in equal columns (on a phone
     too: their words are short). All one height, one frame. */
  .activity-filters {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--space-2);
    margin: var(--space-2) 0 var(--space-1);
  }

  .activity-search {
    grid-column: 1 / -1;
  }

  .activity-day {
    margin: var(--space-4) 0 0;
    padding: 0 var(--space-2);
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }

  .activity-day + .list {
    margin-top: var(--space-1);
  }

  /* A summary wraps rather than lose its page's name off the end (on a phone, most of them). */
  .agent-activity .list-row-text > span {
    white-space: normal;
    overflow-wrap: anywhere;
  }

  /* While the next page or a search loads, the one shown stays, quieter. */
  .agent-activity.loading {
    opacity: 0.6;
    transition: opacity var(--dur) var(--dur);
  }

  .activity-pages {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-top: var(--space-2);
  }

  .activity-page {
    color: var(--text-3);
    font-size: var(--text-sm);
  }

  .activity-none {
    margin-top: var(--space-3);
  }
</style>
