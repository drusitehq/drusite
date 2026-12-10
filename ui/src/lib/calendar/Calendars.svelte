<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Calendars: connecting Google, Outlook and Microsoft 365, a Nextcloud, any other CalDAV
  server, or a calendar's address; then each connection as a card, with its calendars to show or
  hide. Connections belong to the account, on the server, so every device sees the same.
-->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onDestroy, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { openWebLink } from "../../editor/links";
  import Icon from "../ui/Icon.svelte";
  import Switch from "../ui/Switch.svelte";
  import { type CalAccount, type CalOverview, feed } from "./feed.svelte";
  import { t } from "../i18n/i18n";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  let overview = $state<CalOverview | null>(null);
  let unsupported = $state(false);
  let form = $state<null | "nextcloud" | "caldav" | "feed">(null);
  let url = $state("");
  let username = $state("");
  let password = $state("");
  let feedName = $state("");
  let busy = $state(false);
  let problem = $state<string | null>(null);
  /** A sign-in going on in the browser: what it's for, and what to say. */
  let waiting = $state<{ what: string; link: string } | null>(null);
  let stop = false;

  const KIND: Record<CalAccount["kind"], { label: string; icon: "calendar" | "globe" | "cloud" }> = {
    google: { label: "Google", icon: "calendar" },
    microsoft: { label: "Microsoft", icon: "calendar" },
    caldav: { label: "CalDAV", icon: "cloud" },
    ics: { label: t("Address"), icon: "globe" },
  };

  async function load() {
    try {
      overview = await client.api<CalOverview>("GET", "api/v1/calendars");
    } catch (e) {
      if (typeof e === "object" && e && "code" in e && (e.code === "notFound" || e.code === "unsupported")) unsupported = true;
      else onerror(e);
    }
  }

  onMount(load);
  onDestroy(() => (stop = true));

  function changed() {
    void feed.refresh(true);
  }

  function said(e: unknown): string {
    return reportError(e);
  }

  function open(kind: typeof form) {
    form = kind;
    problem = null;
    url = "";
    username = "";
    password = "";
    feedName = "";
  }

  /** Waits for a sign-in in the browser: a new connection shows up, or it's given up on. */
  async function untilConnected(before: number, poll?: () => Promise<boolean>) {
    const deadline = Date.now() + 15 * 60_000;
    while (!stop && waiting && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 2500));
      if (!waiting) return;
      try {
        if (poll && !(await poll())) continue;
        await load();
        if ((overview?.accounts.length ?? 0) > before) {
          waiting = null;
          changed();
          return;
        }
      } catch (e) {
        waiting = null;
        problem = said(e);
        return;
      }
    }
    waiting = null;
  }

  async function oauth(provider: "google" | "microsoft") {
    problem = null;
    try {
      const before = overview?.accounts.length ?? 0;
      const { url: link } = await client.api<{ url: string }>("POST", `api/v1/calendars/oauth/${provider}`);
      waiting = { what: provider === "google" ? "Google" : "Microsoft", link };
      await openWebLink(client, link);
      void untilConnected(before);
    } catch (e) {
      problem = said(e);
    }
  }

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    problem = null;
    try {
      if (form === "caldav") {
        await client.api("POST", "api/v1/calendars/caldav", { url, username, password });
      } else if (form === "feed") {
        await client.api("POST", "api/v1/calendars/feed", { url, name: feedName || null });
      } else if (form === "nextcloud") {
        const before = overview?.accounts.length ?? 0;
        const { flow, login } = await client.api<{ flow: string; login: string }>("POST", "api/v1/calendars/nextcloud", { url });
        waiting = { what: "Nextcloud", link: login };
        form = null;
        await openWebLink(client, login);
        void untilConnected(before, async () => (await client.api<{ done: boolean }>("POST", `api/v1/calendars/nextcloud/${flow}`)).done);
        return;
      }
      form = null;
      await load();
      changed();
    } catch (err) {
      problem = said(err);
    } finally {
      busy = false;
    }
  }

  async function show(id: string, shown: boolean) {
    try {
      await client.api("PATCH", `api/v1/calendars/shown/${id}`, { shown });
      await load();
      changed();
    } catch (e) {
      onerror(e);
    }
  }

  async function refresh(a: CalAccount) {
    try {
      await client.api("POST", `api/v1/calendars/accounts/${a.id}/refresh`);
      await load();
      changed();
    } catch (e) {
      problem = said(e);
    }
  }

  async function disconnect(a: CalAccount) {
    try {
      await client.api("DELETE", `api/v1/calendars/accounts/${a.id}`);
      await load();
      changed();
    } catch (e) {
      onerror(e);
    }
  }
</script>

{#if unsupported}
  <div class="set-group">
    <p class="set-desc">{t("Your server doesn't connect calendars yet; it needs Drusite 1.3 or newer.")}</p>
  </div>
{:else if overview && !overview.enabled}
  <div class="set-group">
    <p class="set-desc">{t("Your server's admin has turned calendars off.")}</p>
  </div>
{:else if overview}
  <div class="set-group" role="group" aria-label={t("Connect a calendar")}>
    <h3 class="set-title">{t("Connect a calendar")}</h3>
    <p class="set-desc">
      {t(
        "Your upcoming events show in the sidebar, and each opens meeting notes of its own. Calendars are read, never changed. Your server fetches events when a device asks and keeps none of them; what it signs in with is kept encrypted in your account.",
      )}
    </p>
    <div class="conn-buttons">
      <button class="btn" disabled={!overview.google} onclick={() => oauth("google")}><Icon name="calendar" size={15} />Google Calendar</button>
      <button class="btn" disabled={!overview.microsoft} onclick={() => oauth("microsoft")}><Icon name="calendar" size={15} />{t("Outlook and Microsoft 365")}</button>
      <button class="btn" onclick={() => open("nextcloud")}><Icon name="cloud" size={15} />Nextcloud</button>
      <button class="btn" onclick={() => open("caldav")}><Icon name="cloud" size={15} />{t("Other CalDAV")}</button>
      <button class="btn" onclick={() => open("feed")}><Icon name="link" size={15} />{t("By address")}</button>
    </div>
    {#if !overview.google || !overview.microsoft}
      <p class="set-desc conn-note">
        {#if !overview.google && !overview.microsoft}{t(
            "Google and Microsoft calendars need your server's admin to register an app first. Until then, Google's and Outlook's secret iCal addresses work with By address.",
          )}{:else if !overview.google}{t(
            "Google Calendar needs your server's admin to register an app first. Until then, Google's and Outlook's secret iCal addresses work with By address.",
          )}{:else}{t(
            "Microsoft calendars need your server's admin to register an app first. Until then, Google's and Outlook's secret iCal addresses work with By address.",
          )}{/if}
      </p>
    {/if}

    {#if waiting}
      <div class="form-card conn-waiting" role="status">
        <Icon name="loader-circle" size={16} class="spin" />
        <span>{t("Sign in to {service} in your browser. This updates once you have.", { service: waiting.what })}</span>
        <button class="btn small ghost" onclick={() => void openWebLink(client, waiting!.link)}>{t("Open again")}</button>
        <button class="btn small ghost" onclick={() => (waiting = null)}>{t("Cancel")}</button>
      </div>
    {/if}

    {#if form}
      <form class="form-card conn-form" onsubmit={submit} aria-label={form === "feed" ? t("Subscribe to a calendar") : form === "nextcloud" ? t("Connect Nextcloud") : t("Connect a CalDAV account")}>
        {#if form === "nextcloud"}
          <div class="field">
            <label for="cal-url">{t("Your Nextcloud's address")}</label>
            <input id="cal-url" class="input" bind:value={url} inputmode="url" autocapitalize="off" placeholder="https://cloud.example.com" required />
            <small class="hint">{t("You'll sign in there, and Nextcloud gives Drusite a password of its own, which you can revoke in Nextcloud's settings.")}</small>
          </div>
        {:else if form === "caldav"}
          <div class="field">
            <label for="cal-url">{t("Server address")}</label>
            <input id="cal-url" class="input" bind:value={url} inputmode="url" autocapitalize="off" placeholder="https://caldav.example.com" required />
          </div>
          <div class="field">
            <label for="cal-user">{t("User name")}</label>
            <input id="cal-user" class="input" bind:value={username} autocapitalize="off" autocomplete="username" required />
          </div>
          <div class="field">
            <label for="cal-pass">{t("Password")}</label>
            <input id="cal-pass" class="input" type="password" bind:value={password} autocomplete="current-password" required />
            <small class="hint">{t("An app password where the service has them (iCloud, Fastmail, Nextcloud).")}</small>
          </div>
        {:else}
          <div class="field">
            <label for="cal-url">{t("Calendar address")}</label>
            <input id="cal-url" class="input" bind:value={url} inputmode="url" autocapitalize="off" placeholder={t("webcal://… or https://….ics")} required />
          </div>
          <div class="field">
            <label for="conn-calendar-name">{t("Name (optional)")}</label>
            <input id="conn-calendar-name" class="input" bind:value={feedName} maxlength="80" />
          </div>
        {/if}
        {#if problem}<p class="picker-problem" role="alert">{problem}</p>{/if}
        <div class="button-row form-actions">
          <button type="button" class="btn ghost" onclick={() => (form = null)}>{t("Cancel")}</button>
          <button class="btn primary" disabled={busy}>
            {#if busy}<Icon name="loader-circle" size={14} class="spin" />{/if}{form === "feed" ? t("Subscribe") : form === "nextcloud" ? t("Sign in") : t("Connect")}
          </button>
        </div>
      </form>
    {:else if problem}
      <p class="picker-problem" role="alert">{problem}</p>
    {/if}
  </div>

  {#if overview.accounts.length}
    <div class="set-group" role="group" aria-label={t("Connected calendars")}>
      <h3 class="set-title">{t("Connected")}</h3>
      <ul class="ai-cards" aria-label={t("Calendar connections")}>
        {#each overview.accounts as a (a.id)}
          <li class="ai-card conn-card" data-testid="calendar-account">
            <div class="ai-card-top">
              <Icon name={KIND[a.kind].icon} size={16} class="ai-card-icon" />
              <span class="ai-card-name">{a.name}</span>
              <span class="badge ai-card-badge">{KIND[a.kind].label}</span>
            </div>
            {#if a.url}<p class="ai-card-meta">{a.url}</p>{/if}
            {#if a.problem}<p class="ai-card-meta conn-problem"><Icon name="circle-alert" size={13} />{a.problem}</p>{/if}
            <ul class="conn-calendars" aria-label={t("Calendars of {name}", { name: a.name })}>
              {#each a.calendars as c (c.id)}
                <li class="conn-calendar">
                  <span class="upcoming-dot" style:--cal={c.color ?? "var(--accent)"} aria-hidden="true"></span>
                  <label class="conn-calendar-name" for="cal-{c.id}">{c.name}</label>
                  <Switch id="cal-{c.id}" checked={c.shown} onchange={(on) => show(c.id, on)} />
                </li>
              {/each}
            </ul>
            <div class="ai-card-actions">
              {#if a.kind !== "ics"}
                <button class="btn small ghost" onclick={() => refresh(a)}><Icon name="refresh-cw" size={14} />{t("Look for new calendars")}</button>
              {/if}
              <button class="btn small ghost danger" onclick={() => disconnect(a)}>{t("Disconnect")}</button>
            </div>
          </li>
        {/each}
      </ul>
    </div>
  {/if}
{/if}
