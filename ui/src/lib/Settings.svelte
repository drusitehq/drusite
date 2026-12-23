<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings: a modal with its sections down the left, as Notion's. On phones it fills the screen:
  a list of sections first, each opening as its own page with a back button.
-->
<script lang="ts" module>
  import type { IconName } from "./icons/icons";
  import { language, locale, plural, t } from "./i18n/i18n";

  export type Section =
    | "account"
    | "security"
    | "appearance"
    | "region"
    | "notifications"
    | "workspace"
    | "members"
    | "icons"
    | "journal"
    | "editor"
    | "markdown"
    | "import"
    | "ai"
    | "agents"
    | "calendars"
    | "groups"
    | "about";
  /** Where Settings opens: a section, or "home" (the first section on desktops, the list on phones). */
  export type Opening = Section | "home";

  const SECTIONS: { id: Section; label: string; icon: IconName; group: string; desc: string }[] = [
    { id: "account", get label() { return t("Account & sync"); }, icon: "user-round", get group() { return t("Account"); }, get desc() { return t("The server this device syncs your notes with."); } },
    {
      id: "security",
      get label() { return t("Security"); },
      icon: "lock",
      get group() { return t("Account"); },
      get desc() { return t("End-to-end encryption: your keys, your recovery key, and the devices that hold them."); },
    },
    {
      id: "notifications",
      get label() { return t("Notifications"); },
      icon: "bell",
      get group() { return t("Account"); },
      get desc() { return t("Meeting reminders, requests from new devices, and running in the background, on this device."); },
    },
    { id: "appearance", get label() { return t("Appearance"); }, icon: "palette", get group() { return t("Account"); }, get desc() { return t("How Drusite looks: the theme on this device, and your fonts on every device."); } },
    {
      id: "region",
      get label() { return t("Language & region"); },
      icon: "languages",
      get group() { return t("Account"); },
      get desc() { return t("The language Drusite speaks on this device, and the time zone it tells time in."); },
    },
    { id: "workspace", get label() { return t("General"); }, icon: "building-2", get group() { return t("Workspace"); }, get desc() { return t("This workspace's name, and the workspaces on this device."); } },
    { id: "members", get label() { return t("Members"); }, icon: "users", get group() { return t("Workspace"); }, get desc() { return t("Who's in this workspace, and inviting people."); } },
    { id: "icons", get label() { return t("Icons"); }, icon: "smile", get group() { return t("Workspace"); }, get desc() { return t("Icons saved for every page and callout in this workspace."); } },
    {
      id: "journal",
      get label() { return t("Journal"); },
      icon: "book-open",
      get group() { return t("Notes"); },
      get desc() { return t("Where entries go and what they start from. These sync, so every device you sign in on has them."); },
    },
    { id: "editor", get label() { return t("Editor"); }, icon: "square-pen", get group() { return t("Notes"); }, get desc() { return t("How typing in a page behaves on this device."); } },
    { id: "markdown", get label() { return t("Markdown folder"); }, icon: "folder-sync", get group() { return t("Notes"); }, get desc() { return t("Your pages as Markdown files on this computer."); } },
    { id: "import", get label() { return t("Import"); }, icon: "folder-input", get group() { return t("Notes"); }, get desc() { return t("Bring in notes from Notion, or a folder of Markdown notes."); } },
    { id: "ai", get label() { return t("AI"); }, icon: "sparkles", get group() { return t("Connections"); }, get desc() { return t("Models that answer questions about your notes."); } },
    { id: "agents", get label() { return t("Agents"); }, icon: "bot", get group() { return t("Connections"); }, get desc() { return t("Agents that work with your notes over MCP."); } },
    { id: "calendars", get label() { return t("Calendars"); }, icon: "calendar", get group() { return t("Connections"); }, get desc() { return t("Your upcoming events, and meeting notes from them."); } },
    {
      id: "groups",
      get label() { return t("Groups"); },
      icon: "key-round",
      get group() { return t("Server"); },
      get desc() { return t("Groups at the sign-in provider: who may add them to workspaces, and each account's groups."); },
    },
    { id: "about", get label() { return t("About"); }, icon: "info", group: "Drusite", get desc() { return t("This app's version, your server's, and updates."); } },
  ];
</script>

<script lang="ts">
  import { onMount } from "svelte";

  import { type CoreClient, CoreError } from "../core/client";
  import { setThemeChoice, themeChoice, type ThemeChoice } from "../core/theme";
  import { chosenZone, deviceZone, setTimeZone, timeZone, zoneName, zoneOptions } from "../core/time";
  import { LANGUAGES, chosenLanguage, setLanguage, systemLanguage } from "./i18n/i18n";
  import type { AccountStatus, BridgeRound, BridgeStatus, PageId, PageInfo, Setting, Settings, WorkspaceInfo } from "../core/types";
  import General from "./workspaces/General.svelte";
  import Members from "./workspaces/Members.svelte";
  import { WEEKDAYS } from "../journal/dates";
  import Account from "./Account.svelte";
  import Agents from "./Agents.svelte";
  import Ai from "./Ai.svelte";
  import { openLayer } from "./back";
  import NotionImport from "./NotionImport.svelte";
  import Icon from "./ui/Icon.svelte";
  import Modal from "./ui/Modal.svelte";
  import Select from "./ui/Select.svelte";
  import Switch from "./ui/Switch.svelte";
  import { outline, setOutlineEnabled } from "./outline-state.svelte";
  import { autoPairOn, setAutoPair } from "../editor/pairs";

  let {
    client,
    settings,
    pages,
    account,
    workspaces = [],
    section,
    onsection,
    onclose,
    onerror,
    onopen,
  }: {
    client: CoreClient;
    settings: Settings;
    pages: PageInfo[];
    account: AccountStatus;
    workspaces?: WorkspaceInfo[];
    section: Opening;
    onsection: (s: Opening) => void;
    onclose: () => void;
    onerror: (e: unknown) => void;
    /** Opens a page (the one an import made). */
    onopen: (id: PageId) => void;
  } = $props();

  const server = $derived(account.phase === "signedOut" ? null : account.server);
  /** What journal entries can go under: a page, or a database (a new journal is one). */
  const candidates = $derived(pages.filter((p) => p.kind === "page" || p.kind === "database"));
  const pageOptions = (empty: string) => [
    { value: "", label: empty },
    ...candidates.map((p) => ({ value: p.id as string, label: p.title || t("Untitled") })),
  ];

  /**
   * What new journal entries can start from: an empty page, or a page marked as a template (⋯ →
   * Use as template), named with the pages it's inside ("Templates / Daily"), so two "Daily" pages
   * can be told apart. The core accepts only templates too.
   */
  const templates = $derived.by(() => {
    const byId = new Map(pages.map((p) => [p.id, p]));
    const path = (p: PageInfo) => {
      const names = [p.title || t("Untitled")];
      for (let at = p.parent ? byId.get(p.parent) : undefined, n = 0; at && n < 20; at = at.parent ? byId.get(at.parent) : undefined, n++)
        names.unshift(at.title || t("Untitled"));
      return names.join(" / ");
    };
    return pages
      .filter((p) => p.template)
      .map((p) => ({ value: p.id as string, label: path(p) }))
      .sort((a, b) => a.label.localeCompare(b.label));
  });
  const templateOptions = $derived([{ value: "", label: t("Empty page") }, ...templates]);

  // The Markdown folder and import: desktops only, and only on this device.
  let bridge = $state<BridgeStatus | null>(null);
  let busy = $state(false);
  onMount(() => {
    const stop = client.subscribe((event) => {
      if (event.type === "bridgeChanged") bridge = event.status;
    });
    client.bridgeStatus().then((s) => (bridge = s), onerror);
    return stop;
  });

  // The server's admins see its groups (DRU-13): asked when Settings opens, and again when the
  // account it's signed in as changes (signing in from Settings, say), not on every sync status.
  let admin = $state(false);
  const signedInAs = $derived(account.phase === "signedOut" || !account.server || !account.email ? null : `${account.server}\n${account.email}`);
  $effect(() => {
    if (signedInAs === null) {
      admin = false;
      return;
    }
    let current = true;
    client.api<{ admin: boolean }>("GET", "api/v1/admin").then(
      (a) => current && (admin = a.admin),
      () => current && (admin = false),
    );
    return () => (current = false);
  });
  // Importing from Notion works everywhere; the Markdown folder only where there's a bridge.
  const shown = $derived(SECTIONS.filter((s) => (s.id !== "markdown" || bridge !== null) && (s.id !== "groups" || admin)));
  // On phones a section is a screen of its own: Back goes to the list.
  $effect(() => {
    if (section !== "home" && (window.matchMedia?.("(max-width: 700px)").matches ?? false))
      return openLayer(() => onsection("home"));
  });

  /** The section on screen. On phones "home" is the list; on desktops, the first section. */
  const current = $derived<Section>(section === "home" ? "account" : section);
  const info = $derived(SECTIONS.find((s) => s.id === current)!);
  const groups = $derived([...new Set(shown.map((s) => s.group))]);

  async function set(setting: Setting) {
    try {
      await client.setSetting(setting);
    } catch (e) {
      onerror(e);
    }
  }

  const page = (v: string): PageId | null => (v === "" ? null : (v as PageId));

  /** A weekday's name in the app's language: 0 is Sunday. */
  const weekday = (i: number) => new Date(2024, 0, 7 + i).toLocaleDateString(locale(), { weekday: "long" });

  /** A translated sentence cut at its `{placeholders}`, each filled in from `code` and shown as code. */
  function withCode(text: string, code: Record<string, string>): { text: string; code: boolean }[] {
    return text
      .split(/(\{\w+\})/)
      .filter(Boolean)
      .map((piece) => {
        const name = /^\{(\w+)\}$/.exec(piece)?.[1];
        return name && name in code ? { text: code[name]!, code: true } : { text: piece, code: false };
      });
  }

  let theme = $state<ThemeChoice>(themeChoice());
  let autoPair = $state(autoPairOn());
  function pickAutoPair(on: boolean) {
    autoPair = on;
    setAutoPair(on);
  }
  function pickTheme(t: ThemeChoice) {
    theme = t;
    setThemeChoice(t);
  }

  // Language & region: the language (i18n/i18n), each in its own name with English's beside it,
  // and "Use system setting" first; choosing one asks first, since it starts the app again, and in
  // words the person may not read.
  const SYSTEM = "system";
  const languages = [
    {
      value: SYSTEM,
      label: t("Use system setting ({language})", { language: LANGUAGES.find((l) => l.code === systemLanguage())?.native ?? "English" }),
    },
    // "தமிழ் (Tamil)", "简体中文 (Chinese, Simplified)".
    ...LANGUAGES.map((l) => ({ value: l.code, label: l.code === "en" ? l.native : `${l.native} (${l.name.replace(/ \((.+)\)$/, ", $1")})` })),
  ];
  /** The language waiting to be confirmed (`SYSTEM`: the system's), or `null`. */
  let switching = $state<string | null>(null);
  const switchingTo = $derived(LANGUAGES.find((l) => l.code === (switching === SYSTEM ? systemLanguage() : switching)));
  function pickLanguage(code: string) {
    if (code === (chosenLanguage() ?? SYSTEM)) return;
    // Following the system's language when that's the one the app is in changes nothing on screen.
    if (code === SYSTEM && systemLanguage() === language()) return setLanguage(null);
    switching = code;
  }

  // Language & region: the time zone (core/time). Every zone, worked out only on its screen.
  const zoneAuto = $derived(chosenZone() === null);
  const zones = $derived(current === "region" ? zoneOptions([deviceZone(), chosenZone()]) : []);
  /** Off pins the zone in use now, so nothing moves until another is picked. */
  function pickZoneAuto(on: boolean) {
    setTimeZone(on ? null : zoneName(deviceZone()));
  }

  /** A folder that holds another workspace's pages: used here only once the person says so. */
  let othersFolder = $state<{ folder: string; message: string } | null>(null);

  async function setFolder(folder: string | null, force = false) {
    busy = true;
    othersFolder = null;
    try {
      bridge = await client.setBridgeFolder(folder, force);
    } catch (e) {
      if (folder && e instanceof CoreError && e.code === "otherWorkspace") othersFolder = { folder, message: e.message };
      else onerror(e);
    } finally {
      busy = false;
    }
  }

  /** The system's folder picker; a failure to open it is shown, not swallowed. */
  async function pick(title: string): Promise<string | null> {
    try {
      return await client.pickFolder(title);
    } catch (e) {
      onerror(e);
      return null;
    }
  }

  async function chooseFolder() {
    const folder = await pick(t("Choose the folder for your pages"));
    if (folder) await setFolder(folder);
  }

  let imported = $state<string | null>(null);
  async function importNotes() {
    const folder = await pick(t("Choose a folder of notes to import"));
    if (!folder) return;
    busy = true;
    imported = t("Importing…");
    try {
      const r = await client.importFolder(folder);
      const n = r.unresolved.length;
      const missing = n === 0 ? "" : ` ${plural(n, "{n} link or embed pointed at nothing.", "{n} links or embeds pointed at nothing.")}`;
      const done = t("Imported {pages} and {files}.", {
        pages: plural(r.pages, "{n} page", "{n} pages"),
        files: plural(r.attachments, "{n} file", "{n} files"),
      });
      imported = `${done}${missing}`;
      if (r.page) onopen(r.page);
    } catch (e) {
      imported = null;
      onerror(e);
    } finally {
      busy = false;
    }
  }

  function summary(r: BridgeRound): string {
    if (r.error) return r.error;
    const parts: string[] = [];
    if (r.merged) parts.push(plural(r.merged, "{n} edited file read", "{n} edited files read"));
    if (r.created) parts.push(plural(r.created, "{n} new page", "{n} new pages"));
    if (r.trashed) parts.push(plural(r.trashed, "{n} moved to the trash", "{n} moved to the trash"));
    if (r.written) parts.push(plural(r.written, "{n} file written", "{n} files written"));
    if (r.problems.length)
      parts.push(plural(r.problems.length, "{n} couldn't be read: {problems}", "{n} couldn't be read: {problems}", { problems: r.problems.join("; ") }));
    return parts.length ? t("Last change: {changes}.", { changes: parts.join(", ") }) : t("Up to date.");
  }
</script>

<Modal label={t("Settings")} size="lg" phone="full" head={false} {onclose} class="settings {section === 'home' ? 'at-home' : 'in-section'}">
  <nav class="settings-nav" aria-label={t("Settings sections")}>
    <div class="settings-nav-head">
      <h2 class="settings-nav-title">{t("Settings")}</h2>
      <button class="icon-btn settings-close-phone" aria-label={t("Close")} onclick={onclose}><Icon name="x" size={20} /></button>
    </div>
    {#each groups as group (group)}
      <div class="settings-nav-group">
        <span class="settings-nav-label">{group}</span>
        {#each shown.filter((s) => s.group === group) as s (s.id)}
          <button
            class="settings-nav-row"
            class:current={s.id === current}
            aria-current={s.id === current ? "page" : undefined}
            onclick={() => onsection(s.id)}
          >
            <Icon name={s.icon} />
            <span class="nav-label">{s.label}</span>
            <Icon name="chevron-right" size={16} class="settings-nav-chevron" />
          </button>
        {/each}
      </div>
    {/each}
  </nav>

  <section class="settings-page" aria-labelledby="settings-section-title">
    <header class="settings-page-head">
      <button class="icon-btn settings-back" aria-label={t("All settings")} onclick={() => onsection("home")}>
        <Icon name="chevron-left" size={22} />
      </button>
      <h2 id="settings-section-title" class="settings-page-title">{info.label}</h2>
      <button class="icon-btn modal-close" aria-label={t("Close")} onclick={onclose}><Icon name="x" size={18} /></button>
    </header>
    <div class="settings-page-body">
      <p class="settings-page-desc">{info.desc}</p>

      {#if current === "account"}
        <Account {client} status={account} />
      {:else if current === "security"}
        {#await import("./security/Security.svelte") then { default: Security }}
          <Security {client} {account} />
        {/await}
      {:else if current === "appearance"}
        <div class="set-group">
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="theme">{t("Theme")}</label>
              <span class="set-desc">{t("Light, dark, or whatever this device is set to.")}</span>
            </div>
            <Select
              id="theme"
              value={theme}
              options={[
                { value: "system", label: t("Use system setting") },
                { value: "light", label: t("Light") },
                { value: "dark", label: t("Dark") },
              ]}
              onchange={pickTheme}
            />
          </div>
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="show-outline">{t("Show page outline")}</label>
              <span class="set-desc">{t("A strip of dashes beside pages with three or more headings, to jump between them.")}</span>
            </div>
            <Switch id="show-outline" checked={outline.enabled} onchange={setOutlineEnabled} />
          </div>
        </div>
        {#await import("./Fonts.svelte") then { default: Fonts }}<Fonts {client} {account} {onerror} />{/await}
      {:else if current === "region"}
        <!-- Groups, one per subject: Language, then Time zone. -->
        <div class="set-group" role="group" aria-labelledby="region-language">
          <h3 class="set-title" id="region-language">{t("Language")}</h3>
          <div class="set-row zone-row">
            <div class="set-row-text">
              <!-- In English too, so someone in a language they can't read can find the way back. -->
              <label class="set-label" for="language">{t("Language")}{#if language() !== "en"}&nbsp;<span lang="en">(Language)</span>{/if}</label>
              <span class="set-desc">{t("What Drusite's menus, buttons and messages are in, on this device. Changing it opens Drusite again.")}</span>
            </div>
            <Select id="language" value={chosenLanguage() ?? SYSTEM} options={languages} search={t("Search languages")} onchange={pickLanguage} />
          </div>
        </div>
        <div class="set-group" role="group" aria-labelledby="region-zone">
          <h3 class="set-title" id="region-zone">{t("Time zone")}</h3>
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="zone-auto">{t("Set time zone automatically")}</label>
              <span class="set-desc">{t("Uses this device's time zone, and follows it when you travel.")}</span>
            </div>
            <Switch id="zone-auto" checked={zoneAuto} onchange={pickZoneAuto} />
          </div>
          <div class="set-row zone-row">
            <div class="set-row-text">
              <label class="set-label" for="zone">{t("Time zone")}</label>
              <span class="set-desc">
                {zoneAuto ? t("The one this device is set to.") : t("Times show in this zone, wherever this device is.")}
              </span>
            </div>
            <Select
              id="zone"
              value={zoneName(timeZone())}
              options={zones}
              search={t("Search time zones")}
              disabled={zoneAuto}
              onchange={(z) => setTimeZone(z)}
            />
          </div>
        </div>
      {:else if current === "editor"}
        <div class="set-group">
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="auto-pair">{t("Auto-close brackets and quotes")}</label>
              <span class="set-desc">
                {#each withCode(t("Typing {paren}, {bracket} or {quote} adds its closing partner, and typing the closer steps over it. Markdown like {italic} formats when you type its closing star, either way."), { paren: "(", bracket: "[", quote: '"', italic: "*italic*" }) as piece, i (i)}{#if piece.code}<code>{piece.text}</code>{:else}{piece.text}{/if}{/each}
              </span>
            </div>
            <Switch id="auto-pair" checked={autoPair} onchange={pickAutoPair} />
          </div>
        </div>
      {:else if current === "journal"}
        <div class="set-group">
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="journal-parent">{t("Journal entries go under")}</label>
              <span class="set-desc">{t("The database (or page) that holds an entry per day.")}</span>
            </div>
            <Select
              id="journal-parent"
              value={settings.journalParent ?? ""}
              options={pageOptions(t("A “Journal” database, made when needed"))}
              onchange={(v) => set({ type: "journalParent", value: page(v) })}
            />
          </div>
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="journal-template">{t("New entries start from")}</label>
              <span class="set-desc">
                {#each withCode(t("A copy of a template, with its {date}, {title} and {weekday} filled in."), { date: "{{date}}", title: "{{title}}", weekday: "{{weekday}}" }) as piece, i (i)}{#if piece.code}<code>{piece.text}</code>{:else}{piece.text}{/if}{/each}
                {#if templates.length === 0}
                  <span class="set-hint">{t("To make one, open a page or a database's row and choose ⋯ → Use as template.")}</span>
                {/if}
              </span>
            </div>
            <Select
              id="journal-template"
              value={settings.journalTemplate ?? ""}
              options={templateOptions}
              onchange={(v) => set({ type: "journalTemplate", value: page(v) })}
            />
          </div>
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="ask-journal">{t("Ask your notes reads the journal")}</label>
              <span class="set-desc">
                {t("Lets answers use journal entries. For everyone in this workspace.")}
              </span>
            </div>
            <Switch id="ask-journal" checked={settings.askJournal} onchange={(on) => set({ type: "askJournal", value: on })} />
          </div>
          <div class="set-row">
            <div class="set-row-text">
              <label class="set-label" for="week-start">{t("Weeks start on")}</label>
              <span class="set-desc">{t("For the journal's calendar.")}</span>
            </div>
            <Select
              id="week-start"
              value={settings.weekStart}
              options={WEEKDAYS.map((_, i) => ({ value: i, label: weekday(i) }))}
              onchange={(v) => set({ type: "weekStart", value: v })}
            />
          </div>
        </div>
      {:else if current === "markdown" && bridge}
        <div class="set-group">
          <p class="set-desc">
            {t("Every page as a Markdown file in a folder on this computer, kept in step both ways: edit the files in any editor, or let an agent work on them, and the changes come back. Deleting a file moves its page to the trash. The files are plain text, outside Drusite's encryption, and only on this computer.")}
          </p>
          <div class="set-row">
            <div class="set-row-text">
              <span class="set-label">{t("Folder")}</span>
              {#if bridge.folder}
                <code class="set-path">{bridge.folder}</code>
              {:else}
                <span class="set-desc">{t("Off")}</span>
              {/if}
            </div>
            <div class="button-row">
              {#if bridge.folder}
                <button class="btn" disabled={busy} onclick={chooseFolder}>{t("Change folder…")}</button>
                <button class="btn" disabled={busy} onclick={() => setFolder(null)}>{t("Turn off")}</button>
              {:else}
                <button class="btn primary" disabled={busy} onclick={chooseFolder}>{t("Choose a folder…")}</button>
              {/if}
            </div>
          </div>
          {#if othersFolder}
            {@const other = othersFolder}
            <div class="set-row" role="alert">
              <div class="set-row-text">
                <code class="set-path">{other.folder}</code>
                <span class="form-error">{other.message}</span>
              </div>
              <div class="button-row">
                <button class="btn" disabled={busy} onclick={() => (othersFolder = null)}>{t("Cancel")}</button>
                <button class="btn danger" disabled={busy} onclick={() => setFolder(other.folder, true)}>{t("Use it anyway")}</button>
              </div>
            </div>
          {/if}
          {#if bridge.folder && bridge.last}
            <p class="hint" class:field-error={!!bridge.last.error}>{summary(bridge.last)}</p>
          {/if}
        </div>
      {:else if current === "import"}
        <NotionImport {client} {onerror} onopen={(id) => (onclose(), onopen(id))} />
        {#if bridge}
        <div class="set-group">
          <h3 class="set-title">{t("Markdown")}</h3>
          <p class="set-desc">
            {t("Copies a folder of Markdown notes, such as an Obsidian vault, into new pages: folders become pages, wikilinks become links, embedded files become attachments, and daily notes become journal entries. The folder isn't changed.")}
          </p>
          <div class="set-row">
            <div class="set-row-text">
              <span class="set-label">{t("Import a folder")}</span>
              {#if imported}<span class="set-desc" role="status">{imported}</span>{/if}
            </div>
            <button class="btn" disabled={busy} onclick={importNotes}>
              <Icon name="folder-input" size={15} />{t("Import a folder…")}
            </button>
          </div>
        </div>
        {/if}
      {:else if current === "workspace"}
        <General {client} {account} {workspaces} {onerror} />
        {#if account.phase !== "signedOut"}
          {#await import("./security/Conversion.svelte") then { default: Conversion }}<Conversion {client} {onerror} />{/await}
        {/if}
      {:else if current === "members"}
        <Members {client} {account} name={workspaces.find((w) => w.current)?.name ?? t("this workspace")} />
      {:else if current === "groups"}
        {#await import("./workspaces/ServerGroups.svelte") then { default: ServerGroups }}<ServerGroups {client} />{/await}
      {:else if current === "icons"}
        {#await import("./workspaces/Icons.svelte") then { default: Icons }}<Icons {client} {onerror} />{/await}
      {:else if current === "ai"}
        {#await import("./security/ServerAi.svelte") then { default: ServerAi }}<ServerAi {client} {onerror} />{/await}
        <Ai {client} {onerror} />
      {:else if current === "agents"}
        <Agents {client} {server} {onerror} />
      {:else if current === "notifications"}
        {#await import("./notify/NotifySettings.svelte") then { default: NotifySettings }}<NotifySettings {client} {onerror} />{/await}
      {:else if current === "calendars"}
        {#if server}
          {#await import("./calendar/Calendars.svelte") then { default: Calendars }}<Calendars {client} {onerror} />{/await}
        {:else}
          <div class="set-group"><p class="set-desc">{t("Sign in to a Drusite server (Account & sync) to connect your calendars.")}</p></div>
        {/if}
      {:else if current === "about"}
        {#await import("./About.svelte") then { default: About }}<About {client} {account} />{/await}
      {/if}
    </div>
  </section>
</Modal>

{#if switching !== null && switchingTo}
  <Modal title={t("Switch to {language}?", { language: switchingTo.native })} size="sm" onclose={() => (switching = null)}>
    <div class="modal-body">
      <p class="set-desc">{t("Drusite opens again in {language}, on this device. You can change it back here, in Settings → Language & region.", { language: switchingTo.native })}</p>
    </div>
    <div class="modal-foot">
      <button class="btn ghost" data-autofocus onclick={() => (switching = null)}>{t("Cancel")}</button>
      <button class="btn primary" onclick={() => setLanguage(switching === SYSTEM ? null : switching)}>{t("Switch language")}</button>
    </div>
  </Modal>
{/if}
