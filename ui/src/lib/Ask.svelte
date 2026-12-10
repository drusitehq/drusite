<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Ask your notes. Answers are written on the server from the asker's pages and stream in; each
  citation opens its block. Conversations are kept in the account, so every device has them.

  Where it sits is the host's (App.svelte): opened from a page, it's a panel beside that page and
  asks about it; opened from the sidebar, it floats over the page, and can fill it for long chats.
  On phones it fills the screen either way.
-->
<script lang="ts" module>
  /** Beside the page it was opened from, over the page, or filling it. */
  export type AskMode = "side" | "overlay" | "full";
</script>

<script lang="ts">
  import { onMount, tick } from "svelte";

  import type { CoreClient } from "../core/client";
  import { reportError } from "../core/errors";
  import { dayAt, formatDate, formatTime } from "../core/time";
  import type { AskSource, AskStatus, BlockId, ConversationSummary, PageId, Settings } from "../core/types";
  import { today } from "../journal/dates";
  import { plural, t } from "./i18n/i18n";
  import { blocks, citedIn, type Inline } from "./ask/render";
  import Icon from "./ui/Icon.svelte";
  import Menu from "./ui/Menu.svelte";
  import ModelMenu from "./ai/ModelMenu.svelte";
  import { type Catalog, defaultRef, findModel, forUse, loadCatalog, unavailable as whyUnusable } from "./ai/catalog";

  let {
    client,
    settings,
    signedIn,
    mode,
    page = null,
    pageTitle = "",
    onmode,
    onclose,
    oncite,
    onsettings,
  }: {
    client: CoreClient;
    settings: Settings;
    /** Changes when the account does, so the status is asked again. */
    signedIn: string;
    /** Beside the page, over it, or filling it. */
    mode: AskMode;
    /** The page it was opened from: questions keep to it (and the pages inside) unless the person says otherwise. */
    page?: PageId | null;
    pageTitle?: string;
    onmode: (mode: AskMode) => void;
    onclose: () => void;
    oncite: (page: PageId, block: BlockId | null) => void;
    onsettings: (section: "account" | "journal" | "ai") => void;
  } = $props();

  /** A message as the panel shows it; an answer may still be streaming. */
  type Shown = {
    key: string;
    role: "user" | "assistant";
    text: string;
    /** Every source the answer could cite, by number. */
    sources: AskSource[];
    error: string | null;
    streaming: boolean;
    /** The model that wrote an answer, by name. */
    model: string | null;
    /** Said before an answer: the model asked for couldn't, and which one did. */
    notice: string | null;
  };

  let status = $state<AskStatus | null>(null);
  /** Every model this person can use, grouped by provider. */
  let catalog = $state<Catalog | null>(null);
  /** The model this chat answers with, as `place:provider/model`; the default when null. */
  let chosen = $state<string | null>(null);
  /** What the chat's model was called, for when it's gone. */
  let chosenName = $state<string | null>(null);
  const chatGroups = $derived(catalog ? forUse(catalog.groups, "chat") : []);
  const defaultChat = $derived(catalog ? defaultRef(catalog, "chat") : (status?.modelRef ?? null));
  const answering = $derived(chosen && findModel(chatGroups, chosen) ? chosen : defaultChat);
  const chosenProblem = $derived(catalog && chosen ? whyUnusable(catalog, chosen) : null);

  async function refreshCatalog() {
    catalog = await loadCatalog(client);
  }
  let view = $state<"chat" | "history">("chat");
  let list = $state<ConversationSummary[]>([]);
  let conversation = $state<string | null>(null);
  let title = $state("");
  let messages = $state<Shown[]>([]);
  let question = $state("");
  let request = $state<string | null>(null);
  /** Before the first words of an answer. */
  let phase = $state<"searching" | "writing" | null>(null);
  let problem = $state<string | null>(null);
  let renaming = $state<string | null>(null);
  let renameText = $state("");
  let confirming = $state<string | null>(null);
  let rowMenu = $state<{ anchor: HTMLElement; id: string } | null>(null);
  let scroller = $state<HTMLElement | null>(null);
  /**
   * The on-screen keyboard's height, where it covers the window rather than shrinking it (iOS,
   * Android 15 and later): the full-screen panel ends above it, so the question box stays in view
   * and the page underneath isn't scrolled to reach it.
   */
  let keyboard = $state(0);
  let input = $state<HTMLTextAreaElement | null>(null);

  /** Whether questions keep to `page`; asked again for each page it's opened beside. */
  let scoped = $state(true);
  $effect(() => {
    void page;
    scoped = true;
  });
  /** The page questions keep to, where the server can do that. */
  const scope = $derived(status?.pageScope && page && scoped ? page : null);

  let seq = 0;
  const newRequest = () => `ask-${Date.now().toString(36)}-${(seq += 1)}`;

  async function refreshStatus() {
    try {
      status = await client.askStatus();
    } catch (e) {
      status = {
        signedIn: false,
        available: false,
        message: reportError(e),
        reason: "unreachable",
        model: null,
        modelRef: null,
        semantic: false,
        embeddingModel: null,
        indexing: 0,
        pageScope: false,
      };
    }
  }

  async function refreshList() {
    if (!status?.available) return;
    try {
      list = await client.conversations();
    } catch (e) {
      problem = reportError(e);
    }
  }

  $effect(() => {
    void signedIn;
    void refreshStatus().then(refreshList);
    void refreshCatalog();
  });

  onMount(() => {
    const stop = client.subscribe((event) => {
      if (event.type === "aiChanged") void refreshCatalog();
      if (event.type !== "ask" || event.request !== request) return;
      const u = event.update;
      const last = messages[messages.length - 1];
      if (u.type === "started") {
        conversation = u.conversation;
        title = u.title;
        phase = "searching";
        if (u.model) chosen = u.model;
        if (last?.streaming) last.model = u.modelName;
      } else if (u.type === "notice") {
        if (last?.streaming) last.notice = u.text;
      } else if (u.type === "sources") {
        if (last?.streaming) last.sources = u.sources;
        phase = "writing";
      } else if (u.type === "text") {
        if (last?.streaming) last.text += u.text;
        phase = null;
        void follow();
      } else if (u.type === "done" || u.type === "failed") {
        if (last?.streaming) {
          last.streaming = false;
          if (u.type === "failed") last.error = u.message;
          else if (u.model) last.model = u.model;
        }
        request = null;
        phase = null;
        void refreshList();
      }
    });
    const focus = () => {
      void refreshStatus().then(refreshList);
      void refreshCatalog();
    };
    window.addEventListener("focus", focus);
    const vv = window.visualViewport;
    const measure = () => {
      if (!vv) return;
      keyboard = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
      // The browser may have scrolled the layout to show the focused box; the panel is fixed,
      // so put it back.
      if (keyboard > 0 && window.matchMedia("(max-width: 700px)").matches) window.scrollTo(0, 0);
    };
    vv?.addEventListener("resize", measure);
    vv?.addEventListener("scroll", measure);
    void tick().then(() => input?.focus());
    return () => {
      stop();
      window.removeEventListener("focus", focus);
      vv?.removeEventListener("resize", measure);
      vv?.removeEventListener("scroll", measure);
      if (request) void client.cancelAsk(request);
    };
  });

  /** Keeps the newest words in view, unless the person scrolled up to read. */
  async function follow(force = false) {
    const el = scroller;
    if (!el) return;
    const near = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
    await tick();
    if (force || near) el.scrollTop = el.scrollHeight;
  }

  async function send() {
    const q = question.trim();
    if (!q || request || unavailable) return;
    question = "";
    problem = null;
    const id = newRequest();
    messages.push({ key: `${id}-q`, role: "user", text: q, sources: [], error: null, streaming: false, model: null, notice: null });
    messages.push({ key: `${id}-a`, role: "assistant", text: "", sources: [], error: null, streaming: true, model: null, notice: null });
    request = id;
    phase = "searching";
    void follow(true);
    try {
      // A chat's own model, or the one picked; null lets the server use the chat's or the default.
      await client.ask(id, conversation, q, today(), scope, chosen ?? answering ?? null);
    } catch (e) {
      const last = messages[messages.length - 1];
      if (last) {
        last.streaming = false;
        last.error = reportError(e);
      }
      request = null;
      phase = null;
    }
  }

  async function stop() {
    if (!request) return;
    const r = request;
    request = null;
    phase = null;
    const last = messages[messages.length - 1];
    if (last?.streaming) last.streaming = false;
    await client.cancelAsk(r);
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send();
    }
  }

  function newChat() {
    if (request) void stop();
    conversation = null;
    title = "";
    messages = [];
    chosen = null;
    chosenName = null;
    view = "chat";
    problem = null;
    void tick().then(() => input?.focus());
  }

  async function open(id: string) {
    if (request) void stop();
    try {
      const c = await client.conversation(id);
      conversation = c.id;
      title = c.title;
      chosen = c.model;
      chosenName = c.messages.findLast((m) => m.modelRef === c.model)?.model ?? null;
      messages = c.messages.map((m) => ({
        key: m.id,
        role: m.role,
        text: m.text,
        sources: m.sources,
        error: m.error,
        streaming: false,
        model: m.model,
        notice: null,
      }));
      view = "chat";
      problem = null;
      void follow(true);
    } catch (e) {
      problem = reportError(e);
    }
  }

  async function showHistory() {
    view = view === "history" ? "chat" : "history";
    if (view === "history") await refreshList();
  }

  async function rename(id: string) {
    const t = renameText.trim();
    renaming = null;
    if (!t) return;
    try {
      await client.renameConversation(id, t);
      if (conversation === id) title = t;
      await refreshList();
    } catch (e) {
      problem = reportError(e);
    }
  }

  async function remove(id: string) {
    confirming = null;
    try {
      await client.deleteConversation(id);
      if (conversation === id) newChat();
      view = "history";
      await refreshList();
    } catch (e) {
      problem = reportError(e);
    }
  }

  function startRename(id: string, current: string) {
    renaming = id;
    renameText = current;
    void tick().then(() => document.getElementById(`rename-${id}`)?.focus());
  }

  function when(ms: number): string {
    const now = Date.now();
    if (dayAt(ms) === dayAt(now)) return formatTime(ms, { hour: "numeric", minute: "2-digit" });
    const days = Math.round((now - ms) / 86_400_000);
    if (days < 7) return formatDate(ms, { weekday: "short" });
    return formatDate(ms, { month: "short", day: "numeric" });
  }

  function source(m: Shown, n: number): AskSource | undefined {
    return m.sources.find((s) => s.n === n);
  }

  function cited(m: Shown): AskSource[] {
    const known = new Set(m.sources.map((s) => s.n));
    return citedIn(m.text, known)
      .map((n) => source(m, n))
      .filter((s): s is AskSource => !!s);
  }

  function cite(s: AskSource | undefined) {
    if (!s || s.missing) return;
    oncite(s.page, s.block);
  }

  function rowItems(id: string) {
    const current = list.find((c) => c.id === id)?.title ?? "";
    return [
      { label: t("Rename"), icon: "square-pen" as const, run: () => startRename(id, current) },
      { label: t("Delete"), icon: "trash-2" as const, danger: true, run: () => (confirming = id) },
    ];
  }

  /** Whether nothing can answer: the server says so, and this device has no model either. */
  const unavailable = $derived(
    status !== null && !status.available && !(status.reason === "no_chat_model" && chatGroups.some((g) => g.place === "device")),
  );

  async function makeDefault(ref: string) {
    try {
      await client.setAiChoice("chat", ref);
      await refreshCatalog();
    } catch (e) {
      problem = reportError(e);
    }
  }
</script>

{#snippet line(m: Shown, parts: Inline[])}
  {#each parts as p, i (i)}
    {#if p.kind === "cite"}
      {@const s = source(m, p.n)}
      {#if s}
        <button
          class="ask-cite"
          class:missing={s.missing}
          title={s.missing ? t("That page is gone") : s.title || t("Untitled")}
          aria-label={t("Source {n}: {title}", { n: p.n, title: s.title || t("Untitled") })}
          disabled={s.missing}
          onclick={() => cite(s)}>{p.n}</button
        >
      {/if}
    {:else if p.kind === "code"}
      <code>{p.text}</code>
    {:else if p.bold}
      <strong>{p.text}</strong>
    {:else if p.italic}
      <em>{p.text}</em>
    {:else}
      {p.text}
    {/if}
  {/each}
{/snippet}

<section class="ask ask-{mode}" aria-label={t("Ask your notes")} style:--ask-keyboard="{keyboard}px">
  <header class="ask-head">
    <span class="ask-title">
      {#if view === "history"}{t("Chats")}{:else}{title || t("Ask your notes")}{/if}
    </span>
    <button class="icon-btn" aria-label={t("Chats")} title={t("Chats")} aria-pressed={view === "history"} onclick={showHistory}>
      <Icon name="history" />
    </button>
    <button class="icon-btn" aria-label={t("New chat")} title={t("New chat")} onclick={newChat}>
      <Icon name="square-pen" />
    </button>
    {#if mode === "overlay"}
      <button class="icon-btn ask-expand" aria-label={t("Expand to full page")} title={t("Expand to full page")} onclick={() => onmode("full")}>
        <Icon name="maximize-2" />
      </button>
    {:else if mode === "full"}
      <button class="icon-btn ask-expand" aria-label={t("Shrink to a panel")} title={t("Shrink to a panel")} onclick={() => onmode("overlay")}>
        <Icon name="minimize-2" />
      </button>
    {/if}
    <button class="icon-btn" aria-label={t("Close Ask")} title={t("Close (Esc)")} onclick={onclose}>
      <Icon name="x" />
    </button>
  </header>

  {#if view === "history"}
    <div class="ask-scroll">
      {#if list.length === 0}
        <div class="empty">
          <Icon name="history" size={28} />
          <p>{t("No chats yet.")}</p>
        </div>
      {:else}
        <ul class="ask-list" aria-label={t("Chats")}>
          {#each list as c (c.id)}
            <li class="ask-list-row" class:current={c.id === conversation}>
              {#if renaming === c.id}
                <input
                  id="rename-{c.id}"
                  class="input ask-rename"
                  aria-label={t("Chat name")}
                  maxlength="120"
                  bind:value={renameText}
                  onkeydown={(e) => {
                    if (e.key === "Enter") void rename(c.id);
                    else if (e.key === "Escape") {
                      e.stopPropagation();
                      renaming = null;
                    }
                  }}
                  onblur={() => void rename(c.id)}
                />
              {:else if confirming === c.id}
                <span class="ask-confirm">{t("Delete “{title}”?", { title: c.title })}</span>
                <button class="btn small danger solid" onclick={() => remove(c.id)}>{t("Delete")}</button>
                <button class="btn small ghost" onclick={() => (confirming = null)}>{t("Cancel")}</button>
              {:else}
                <button class="ask-list-open" onclick={() => open(c.id)}>
                  <Icon name="message-square-text" />
                  <span class="ask-list-title">{c.title || t("Untitled chat")}</span>
                  <span class="ask-list-when">{when(c.updatedAt)}</span>
                </button>
                <button
                  class="icon-btn ask-list-more"
                  aria-label={t("Chat options")}
                  aria-haspopup="menu"
                  onclick={(e) => (rowMenu = { anchor: e.currentTarget, id: c.id })}
                >
                  <Icon name="ellipsis" size={14} />
                </button>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {:else}
    <div class="ask-scroll" bind:this={scroller}>
      {#if unavailable}
        <div class="ask-empty">
          <Icon name="sparkles" size={28} />
          <p class="ask-empty-title">{status?.reason === "no_chat_model" ? t("No AI models yet") : t("Ask your notes isn't available")}</p>
          <p class="ask-empty-text">{status?.message}</p>
          {#if status?.reason === "not_signed_in"}
            <button class="btn primary" onclick={() => onsettings("account")}>{t("Sign in to sync")}</button>
          {:else if status?.reason === "no_chat_model"}
            <button class="btn primary" onclick={() => onsettings("ai")}>{t("Add a provider")}</button>
          {/if}
        </div>
      {:else if messages.length === 0}
        <div class="ask-empty">
          <Icon name="sparkles" size={28} />
          <p class="ask-empty-title">{t("Ask a question about your notes")}</p>
          <p class="ask-empty-text">
            {#if scope}{t("Answers come from this page and the pages inside it.")}{:else}{t("Answers come from your pages.")}{/if}
          </p>
          <p class="ask-empty-text">
            {#if settings.askJournal}{t("Journal entries are included.")}{:else}{t("Journal entries are left out.")}{/if}
            <button class="link-btn" onclick={() => onsettings("journal")}>{t("Change")}</button>
          </p>
          {#if status && !status.semantic}
            <p class="ask-empty-note">{t("This server searches words only, not meaning.")}</p>
          {/if}
          {#if status && status.indexing > 0}
            <p class="ask-empty-note">{plural(status.indexing, "Still indexing {n} page.", "Still indexing {n} pages.")}</p>
          {/if}
        </div>
      {:else}
        <ol class="ask-messages">
          {#each messages as m (m.key)}
            <li class="ask-msg {m.role}">
              {#if m.role === "user"}
                <p class="ask-question">{m.text}</p>
              {:else}
                {#if m.notice}
                  <p class="ask-notice" role="status"><Icon name="info" size={14} />{m.notice}</p>
                {/if}
                {#if m.streaming && m.text === ""}
                  <p class="ask-phase" role="status">
                    <Icon name="loader-circle" size={14} />
                    {phase === "writing" ? t("Writing…") : t("Searching your notes…")}
                  </p>
                {/if}
                <div class="ask-answer" aria-live={m.streaming ? "polite" : "off"}>
                  {#each blocks(m.text) as b, i (i)}
                    {#if b.kind === "p"}
                      <p>{@render line(m, b.inlines)}</p>
                    {:else if b.kind === "h"}
                      <p class="ask-h">{@render line(m, b.inlines)}</p>
                    {:else if b.kind === "ul"}
                      <ul>{#each b.items as item, j (j)}<li>{@render line(m, item)}</li>{/each}</ul>
                    {:else}
                      <ol start={b.start}>{#each b.items as item, j (j)}<li>{@render line(m, item)}</li>{/each}</ol>
                    {/if}
                  {/each}
                </div>
                {#if m.error}
                  <p class="ask-error" role="alert"><Icon name="circle-alert" size={14} />{m.error}</p>
                {/if}
                {#if !m.streaming && m.model}
                  <p class="ask-answer-model">{m.model}</p>
                {/if}
                {#if !m.streaming && cited(m).length > 0}
                  <div class="ask-sources" aria-label={t("Sources")}>
                    {#each cited(m) as s (s.n)}
                      <button class="ask-source" disabled={s.missing} onclick={() => cite(s)}>
                        <span class="ask-source-n">{s.n}</span>
                        <Icon name="file-text" size={14} />
                        <span class="ask-source-title">{s.missing ? t("Page gone") : s.title || t("Untitled")}</span>
                      </button>
                    {/each}
                  </div>
                {/if}
              {/if}
            </li>
          {/each}
        </ol>
      {/if}
      {#if problem}
        <p class="ask-error" role="alert"><Icon name="circle-alert" size={14} />{problem}</p>
      {/if}
    </div>

    <form
      class="ask-compose"
      onsubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <textarea
        bind:this={input}
        bind:value={question}
        class="ask-input"
        rows="1"
        maxlength="4000"
        placeholder={messages.length ? t("Ask a follow-up…") : scope ? t("Ask about this page…") : t("Ask anything about your notes…")}
        aria-label={t("Question")}
        disabled={unavailable}
        onkeydown={key}
      ></textarea>
      <div class="ask-compose-bar">
        {#if status?.pageScope && page}
          {#if scoped}
            <span class="ask-scope" title={t("Answers come from this page and the pages inside it")}>
              <Icon name="file-text" size={14} />
              <span class="ask-scope-title">{pageTitle || t("Untitled")}</span>
              <button type="button" class="ask-scope-clear" aria-label={t("Ask all your notes")} title={t("Ask all your notes")} onclick={() => (scoped = false)}>
                <Icon name="x" size={12} />
              </button>
            </span>
          {:else}
            <button type="button" class="ask-scope-add" onclick={() => (scoped = true)}>
              <Icon name="file-text" size={14} />{t("Ask this page")}
            </button>
          {/if}
        {/if}
        <span class="ask-compose-gap"></span>
        {#if !unavailable && (chatGroups.length > 0 || status?.model)}
          <ModelMenu
            groups={chatGroups}
            value={chosenProblem ? chosen : answering}
            valueName={chosenName ?? status?.model ?? null}
            defaultRef={defaultChat}
            note={chosenProblem}
            label={t("Model")}
            onpick={(ref) => {
              chosen = ref;
              chosenName = null;
            }}
            onmakedefault={makeDefault}
            onmanage={() => onsettings("ai")}
          />
        {/if}
        {#if request}
          <button type="button" class="icon-btn ask-send" aria-label={t("Stop")} title={t("Stop")} onclick={stop}>
            <Icon name="square" />
          </button>
        {:else}
          <button type="submit" class="icon-btn ask-send" aria-label={t("Ask")} title={t("Ask (Enter)")} disabled={!question.trim() || unavailable}>
            <Icon name="arrow-up" />
          </button>
        {/if}
      </div>
    </form>
  {/if}
</section>

{#if rowMenu}
  <Menu anchor={rowMenu.anchor} label={t("Chat options")} onclose={() => (rowMenu = null)} items={rowItems(rowMenu.id)} />
{/if}
