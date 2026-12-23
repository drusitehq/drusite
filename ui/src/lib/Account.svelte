<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings → Account & sync: signing in to a server, and what this device syncs with. -->
<script lang="ts">
  import { reportError } from "../core/errors";
  import type { CoreClient } from "../core/client";
  import type { AccountStatus, SyncPhase } from "../core/types";
  import Icon from "./ui/Icon.svelte";

  let { client, status }: { client: CoreClient; status: AccountStatus } = $props();

  const LAST_SERVER = "drusite.lastServer";

  let server = $state(localStorage.getItem(LAST_SERVER) ?? "");
  let busy = $state(false);
  let problem = $state<string | null>(null);
  /** Signing out was refused, because this browser's copy of some notes may be the only one. */
  let refused = $state(false);

  async function act(f: () => Promise<void>) {
    busy = true;
    problem = null;
    try {
      await f();
    } catch (e) {
      problem = reportError(e);
    } finally {
      busy = false;
    }
  }

  function signIn(e: SubmitEvent) {
    e.preventDefault();
    const typed = server.trim();
    if (typed === "") return;
    localStorage.setItem(LAST_SERVER, typed);
    void act(() => client.signIn(typed));
  }

  async function signOut(force: boolean) {
    await act(() => client.signOut(force));
    refused = client.web && problem !== null;
  }

  // The refusal is over once the session ended by itself (a lost server, say), or the server is
  // back and what waited goes up.
  let refusedIn: SyncPhase | null = null;
  $effect(() => {
    const phase = status.phase;
    if (!refused) refusedIn = null;
    else if (phase === "signedOut" || (phase === "online" && refusedIn !== null && refusedIn !== "online")) {
      refused = false;
      problem = null;
    } else refusedIn ??= phase;
  });

  const message = $derived(problem ?? status.message);
</script>

<div class="set-group">
  {#if status.phase === "signedOut"}
    <div class="account-card">
      <span class="account-avatar"><Icon name="cloud-off" size={20} /></span>
      <div class="account-card-text">
        <strong>{t("Not syncing")}</strong>
        <span class="hint">{client.web ? t("Your notes are in this browser only.") : t("Your notes are on this device only.")}</span>
      </div>
    </div>
    {#if client.web}
      <!-- The browser version: the server is the one this page came from. -->
      <p class="set-desc">{t("Sign in to keep your notes in sync with your other devices.")}</p>
      <button class="btn primary" disabled={busy} onclick={() => act(() => client.signIn(location.origin))}>{t("Sign in")}</button>
    {:else}
    <p class="set-desc">
      {t("Sign in to a Drusite server to keep your notes in sync between your devices. Signing in opens the server's sign-in page in your browser.")}
    </p>
    <form class="field" onsubmit={signIn}>
      <label for="server">{t("Server address")}</label>
      <div class="field-inline">
        <input
          id="server"
          class="input"
          type="text"
          inputmode="url"
          autocapitalize="off"
          autocomplete="url"
          spellcheck="false"
          placeholder="notes.example.com"
          bind:value={server}
          disabled={busy}
        />
        <button class="btn primary" type="submit" disabled={busy || server.trim() === ""}>
          {busy ? t("Opening…") : t("Sign in")}
        </button>
      </div>
    </form>
    {/if}
  {:else if status.phase === "signingIn"}
    {@const [before, after] = t("Finish signing in to {server} in the browser, then come back here.").split("{server}")}
    <div class="account-card">
      <span class="account-avatar"><Icon name="loader-circle" size={20} class="spin" /></span>
      <div class="account-card-text">
        <strong>{t("Signing in…")}</strong>
        <span class="hint">{before}<strong>{status.server}</strong>{after}</span>
      </div>
    </div>
    <button class="btn" disabled={busy} onclick={() => act(() => client.cancelSignIn())}>{t("Cancel")}</button>
  {:else}
    <div class="account-card">
      <span class="account-avatar filled">{(status.email ?? status.server ?? "?").slice(0, 1).toUpperCase()}</span>
      <div class="account-card-text">
        <strong>{status.email ?? t("Signed in")}</strong>
        <span class="hint">{status.server}</span>
      </div>
    </div>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">{t("Server")}</span>
      </div>
      <span class="set-value">{status.server}</span>
    </div>
    {#if status.email}
      <div class="set-row">
        <div class="set-row-text"><span class="set-label">{t("Account")}</span></div>
        <span class="set-value">{status.email}</span>
      </div>
    {/if}
    <div class="set-row">
      <div class="set-row-text"><span class="set-label">{t("Status")}</span></div>
      <span class="set-value"><span class="dot sync-dot {status.phase}"></span> {status.phase === "online" && status.message ? t("Not syncing") : phaseLabel(status.phase)}</span>
    </div>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">{t("Sign out")}</span>
        <span class="set-desc">
          {client.web
            ? t("Signing out removes your notes from this browser. What has synced stays on the server.")
            : t("Signing out keeps your notes on this device.")}
        </span>
      </div>
      <button class={["btn", "danger", refused && "solid"]} disabled={busy} onclick={() => signOut(refused)}>
        <Icon name="log-out" size={15} />{refused ? t("Sign out anyway") : t("Sign out")}
      </button>
    </div>
    {#if status.email}
      {#await import("./security/DeleteAccount.svelte") then { default: DeleteAccount }}
        <DeleteAccount {client} email={status.email} />
      {/await}
    {/if}
  {/if}

  {#if message}
    <p class="field-error" role="status">{message}</p>
  {/if}
</div>

<script lang="ts" module>
  import { t } from "./i18n/i18n";

  export function phaseLabel(phase: SyncPhase): string {
    switch (phase) {
      case "signedOut":
        return t("Not syncing");
      case "signingIn":
        return t("Signing in…");
      case "connecting":
        return t("Connecting…");
      case "online":
        return t("Synced");
      case "offline":
        return t("Offline; changes wait on this device");
      case "failed":
        return t("Not syncing");
    }
  }
</script>
