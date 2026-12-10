<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → About: this app's version and the server's, and Check for updates. Desktops
  install an update and restart; Android gets the new APK; iOS and iPadOS update from the App
  Store or TestFlight, so it only says so; the web app updates with its server, so it only says
  which version it is.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import { reportError } from "../core/errors";
  import type { AccountStatus, UpdateCheck } from "../core/types";
  import { APP_VERSION } from "../version";
  import Icon from "./ui/Icon.svelte";
  import Switch from "./ui/Switch.svelte";
  import { locale, t } from "./i18n/i18n";
  import { found, isIos, isWeb, openRelease, prefs, serverStanding } from "./updates-check";

  let { client, account }: { client: CoreClient; account: AccountStatus } = $props();

  const REPO_URL = "https://github.com/drusitehq/drusite";
  const mac = /Macintosh|Mac OS X/.test(navigator.userAgent) && navigator.maxTouchPoints <= 1;

  let checking = $state(false);
  // What the automatic check found, shown at once (Install, or Download) without asking again.
  let check = $state<UpdateCheck | null>(found());
  let problem = $state<string | null>(null);
  let installing = $state(false);
  let progress = $state<{ downloaded: number; total: number | null } | null>(null);
  let auto = $state(prefs.auto);
  let pre = $state(prefs.prereleases);
  let online = $state(navigator.onLine);
  let updated = $state(false);

  const platform = $derived.by(() => {
    const ua = navigator.userAgent;
    if (/Android/.test(ua)) return "Android";
    if (/iPhone|iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) return "iOS";
    if (/Windows/.test(ua)) return "Windows";
    if (/Macintosh/.test(ua)) return "macOS";
    if (/Linux/.test(ua)) return "Linux";
    return "";
  });
  const server = $derived(account.phase === "signedOut" ? null : account.server);
  const standing = $derived(serverStanding(account.serverVersion));
  const notes = $derived.by(() => {
    const lines = (check?.update?.notes ?? "").split("\n");
    return { head: lines.slice(0, 12).join("\n").trim(), more: lines.length > 12 };
  });
  const percent = $derived(progress?.total ? Math.round((progress.downloaded / progress.total) * 100) : null);

  async function run() {
    if (!online) {
      problem = t("You're offline. Check again once you're connected.");
      return;
    }
    checking = true;
    problem = null;
    try {
      check = await client.checkForUpdates(pre);
    } catch (e) {
      check = null;
      problem = reportError(e);
    } finally {
      checking = false;
    }
  }

  async function install() {
    if (!check?.update) return;
    installing = true;
    problem = null;
    progress = { downloaded: 0, total: null };
    try {
      await client.installUpdate(check.update.version, pre);
    } catch (e) {
      problem = reportError(e);
      installing = false;
      progress = null;
    }
  }

  function setAuto(on: boolean) {
    auto = on;
    prefs.auto = on;
  }

  function setPre(on: boolean) {
    pre = on;
    prefs.prereleases = on;
    check = null;
  }

  function size(bytes: number): string {
    const one = { minimumFractionDigits: 1, maximumFractionDigits: 1 };
    return bytes > 1_000_000 ? `${(bytes / 1_000_000).toLocaleString(locale(), one)} MB` : `${Math.round(bytes / 1000).toLocaleString(locale())} KB`;
  }

  onMount(() => {
    const stop = client.subscribe((e) => {
      if (e.type === "updateProgress") progress = { downloaded: e.downloaded, total: e.total };
    });
    const on = () => (online = navigator.onLine);
    window.addEventListener("online", on);
    window.addEventListener("offline", on);
    // An "Updated to …" line after the restart an update made.
    const was = localStorage.getItem("drusite.updates.installing");
    if (was && was === APP_VERSION) {
      localStorage.removeItem("drusite.updates.installing");
      updated = true;
    }
    return () => {
      stop();
      window.removeEventListener("online", on);
      window.removeEventListener("offline", on);
    };
  });

  $effect(() => {
    if (installing && check?.update) localStorage.setItem("drusite.updates.installing", check.update.version);
  });
</script>

<div class="set-group">
  <div class="set-row">
    <div class="set-row-text">
      <span class="set-label">Drusite {APP_VERSION}</span>
      <span class="set-desc">
        {#if updated}
          {t("Updated to {version}.", { version: APP_VERSION })}
        {:else if isWeb}
          {t("The web app, served by your server. It updates when your server does.")}
        {:else if isIos}
          {t("Updates come from the App Store, or TestFlight for test builds.")}
        {:else}
          {pre ? t("Pre-releases") : t("Stable")}{platform ? ` · ${platform}` : ""}
        {/if}
      </span>
    </div>
  </div>
  <div class="set-row">
    <div class="set-row-text">
      <span class="set-label">{t("Server")}</span>
      <span class="set-desc">
        {#if !server}
          {t("Not signed in to a server.")}
        {:else if !account.serverVersion}
          {server}
        {:else}
          {server} · Drusite {account.serverVersion}
        {/if}
      </span>
      {#if server && account.serverVersion}
        <span class="set-desc about-standing standing-{standing}" role="status">
          {#if standing === "same"}
            {t("Up to date with your server.")}
          {:else if standing === "older"}
            {t("Your server runs {version}, older than this app. Some features need its admin to update it.", { version: account.serverVersion })}
          {:else if standing === "newer"}
            {t("Your server runs {version}. Update this app to get everything it offers.", { version: account.serverVersion })}
          {/if}
        </span>
      {/if}
    </div>
  </div>
</div>

{#if !isWeb && !isIos}
  <div class="set-group">
    <h3 class="set-title">{t("Updates")}</h3>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">{t("Check for updates")}</span>
        <span class="set-desc">
          {#if checking}
            {t("Checking GitHub…")}
          {:else if problem}
            <span class="about-problem">{problem}</span>
          {:else if check && !check.update}
            {t("Drusite {version} is the latest version.", { version: check.current })}
          {:else if check?.update}
            {t("Drusite {version} is available.", { version: check.update.version })}
          {:else}
            {t("Asks GitHub whether a newer Drusite is out.")}
          {/if}
        </span>
      </div>
      <button class="btn" disabled={checking || installing} onclick={run}>
        {#if checking}<Icon name="loader-circle" class="spin" />{:else}<Icon name="refresh-cw" />{/if}{t("Check for updates")}
      </button>
    </div>

    {#if check?.update}
      {@const u = check.update}
      <div class="about-update">
        {#if notes.head}
          <pre class="about-notes">{notes.head}</pre>
        {/if}
        <div class="about-actions">
          {#if check.install === "inApp"}
            <button class="btn primary" disabled={installing} onclick={install}>
              {#if installing}
                <Icon name="loader-circle" class="spin" />{percent === null ? t("Downloading…") : t("Downloading… {percent}%", { percent })}
              {:else}
                <Icon name="download" />{t("Install and restart")}
              {/if}
            </button>
          {:else if check.install === "download"}
            {#if check.download}
              <button class="btn primary" onclick={() => openRelease(client, check!.download!.url)}>
                <Icon name="download" />{t("Download {size}", { size: size(check.download.size) })}
              </button>
            {/if}
          {/if}
          <button class="btn" onclick={() => openRelease(client, u.url)}><Icon name="external-link" />{notes.more || !notes.head ? t("Full release notes") : t("Release page")}</button>
        </div>
        {#if check.install === "download" && platform === "Android"}
          <p class="set-desc">{t("Using Obtainium? It updates Drusite for you.")}</p>
        {:else if check.install === "download" && platform === "Linux"}
          <p class="set-desc">{t("Install it with your package manager. (The AppImage updates itself.)")}</p>
        {:else if check.install === "download"}
          <p class="set-desc">{t("This copy of Drusite can't update itself. Install the download over it.")}</p>
        {/if}
        {#if check.install === "inApp" && mac}
          <p class="set-desc">{t("If this build isn't signed with an Apple Developer ID, macOS may ask again for Keychain and microphone access after updating.")}</p>
        {/if}
      </div>
    {/if}

    <div class="set-row">
      <div class="set-row-text">
        <label class="set-label" for="updates-auto">{t("Check automatically")}</label>
        <span class="set-desc">{t("When it starts and every few hours, Drusite asks GitHub whether there's a newer version. Nothing about you or your notes is sent.")}</span>
      </div>
      <Switch id="updates-auto" checked={auto} onchange={setAuto} />
    </div>
    <div class="set-row">
      <div class="set-row-text">
        <label class="set-label" for="updates-pre">{t("Get pre-releases")}</label>
        <span class="set-desc">{t("Alphas, betas and release candidates as well as stable releases. Nothing ever goes back to an older version.")}</span>
      </div>
      <Switch id="updates-pre" checked={pre} onchange={setPre} />
    </div>
  </div>
{/if}

<div class="set-group">
  <div class="about-links">
    <button class="btn ghost small" onclick={() => openRelease(client, `${REPO_URL}/releases`)}><Icon name="external-link" />{t("Release notes")}</button>
    <button class="btn ghost small" onclick={() => openRelease(client, `${REPO_URL}/`)}><Icon name="code" />{t("Source code")}</button>
    <span class="set-desc">AGPL-3.0-or-later</span>
  </div>
</div>
