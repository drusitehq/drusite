<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Security (docs/phase11.md §3): setting up end-to-end encryption, opening it on a new
  device (approved from another, or with the recovery key), the recovery key, the devices that hold
  your keys, and your safety code.
-->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onDestroy, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { formatDate, formatDateTime } from "../../core/time";
  import type { AccountStatus } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import * as flow from "./flow";
  import ApprovalRequests from "./ApprovalRequests.svelte";
  import RecoveryWords from "./RecoveryWords.svelte";
  import { clock, requests } from "./requests.svelte";

  let { client, account }: { client: CoreClient; account: AccountStatus } = $props();

  let standing = $state<flow.Standing | null>(null);
  let busy = $state(false);
  let problem = $state<string | null>(null);
  /** Words to show: after setup, or a new recovery key. */
  let words = $state<string | null>(null);
  /** How this device is getting the keys: asking another device, or typing the words. */
  let opening = $state<"ask" | "words" | "over" | null>(null);
  let typed = $state("");
  let removing = $state<flow.KeyDevice[] | null>(null);
  let replacing = $state(false);
  const stop = new AbortController();

  const signedIn = $derived(account.phase !== "signedOut" && !!account.server);
  const phase = $derived(standing?.status.state ?? "unknown");
  const keys = $derived(standing?.keys.keys ?? null);
  const checkedKey = $derived(keys ? `drusite.recoveryChecked.${standing?.keys.user}.${keys.recoveryMadeAt}` : null);
  let checked = $state(false);
  $effect(() => {
    checked = checkedKey ? localStorage.getItem(checkedKey) === "1" : false;
  });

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

  async function refresh() {
    standing = await flow.standing(client);
    // Said once, to whoever asks first: the outcome says why, wherever the app is.
    if (standing.status.state === "unproven") requests.unproven();
  }

  onMount(() => {
    if (signedIn) void act(refresh);
  });
  onDestroy(() => stop.abort());

  function setUp() {
    void act(async () => {
      words = await flow.setUp(client);
      await refresh();
    });
  }

  function startOver() {
    void act(async () => {
      words = await flow.startOver(client);
      opening = null;
      await refresh();
    });
  }

  function wordsDone(ok: boolean) {
    if (ok && checkedKey) localStorage.setItem(checkedKey, "1");
    checked = ok || checked;
    words = null;
  }

  /** Asks another device. The waiting goes on wherever the app is (requests.svelte.ts). */
  function ask() {
    opening = "ask";
    void act(() => requests.ask(client));
  }

  function cancelAsk() {
    opening = null;
    requests.cancel();
  }

  function differs() {
    opening = null;
    void act(async () => {
      await requests.differs();
      await refresh();
    });
  }

  // Approved (here, or while elsewhere in the app): show the keys. Ended another way: how to ask again.
  $effect(() => {
    const how = requests.outcome?.kind;
    if (how === "approved" || how === "unproven") {
      opening = null;
      void act(refresh);
    }
  });
  // A device approved from here: it joins "Devices with your keys".
  $effect(() => {
    if (requests.done?.how === "approved") void act(refresh);
  });
  // Picked up after a restart, while waiting: show the waiting.
  $effect(() => {
    if (requests.asking && opening === null) opening = "ask";
  });

  async function checkWords() {
    for (const w of typed.trim().split(/\s+/)) {
      if (w && !(await flow.isWord(client, w))) return t("\"{word}\" isn't a recovery key word.", { word: w });
    }
    return null;
  }

  let wordProblem = $state<string | null>(null);
  /** The latest check: one that finishes after a newer one started (typing fast) is dropped. */
  let wordCheck = 0;
  $effect(() => {
    const t = typed;
    const mine = ++wordCheck;
    void (async () => {
      const problem = t.trim() ? await checkWords() : null;
      if (mine === wordCheck) wordProblem = problem;
    })();
  });

  function recover(e: SubmitEvent) {
    e.preventDefault();
    void act(async () => {
      await flow.recover(client, typed);
      typed = "";
      opening = null;
      await refresh();
    });
  }

  function startAgain() {
    void act(async () => {
      await flow.forget(client);
      await refresh();
    });
  }

  function newRecoveryKey() {
    replacing = false;
    void act(async () => {
      words = await flow.newRecoveryKey(client);
      await refresh();
    });
  }

  function remove(list: flow.KeyDevice[]) {
    removing = null;
    void act(async () => {
      await flow.removeDevices(
        client,
        list.map((d) => d.device),
      );
      await refresh();
    });
  }

  /** Each device's earlier sign-ins (same name, older), by the device in use. */
  const earlier = $derived(keys ? flow.earlierSignIns(keys.devices) : new Map<string, flow.KeyDevice[]>());
  const isEarlier = $derived(new Set([...earlier.values()].flat().map((d) => d.device)));

  function when(iso: string): string {
    return formatDate(iso, { day: "numeric", month: "short", year: "numeric" });
  }

  /** With the time too: sign-ins of one device are often minutes apart. */
  function at(iso: string): string {
    return formatDateTime(iso, {
      day: "numeric",
      month: "short",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  }

  const since: Record<flow.KeyDevice["how"], (time: string) => string> = {
    setup: (time) => t("Since {time}, set up encryption", { time }),
    approval: (time) => t("Since {time}, approved from another device", { time }),
    recovery: (time) => t("Since {time}, opened with the recovery key", { time }),
    rotation: (time) => t("Since {time}, kept when keys were replaced", { time }),
  };
</script>

{#if !signedIn}
  <div class="set-group">
    <p class="set-desc">
      {t("End-to-end encryption needs a Drusite server: sign in under Account & sync first.")}
      {t("Workspaces you make encrypted can then be read only by your devices and the people you share them with.")}
    </p>
  </div>
{:else if standing === null}
  <div class="set-group">
    <p class="hint">{problem ?? t("Checking your keys…")}</p>
    {#if problem}<button class="btn" onclick={() => act(refresh)}>{t("Try again")}</button>{/if}
  </div>
{:else if words}
  <div class="set-group">
    <RecoveryWords {words} server={account.server} email={account.email} ondone={wordsDone} />
  </div>
{:else}
  {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}

  {#if phase === "notSetUp"}
    <div class="set-group">
      <h3 class="set-title">{t("End-to-end encryption")}</h3>
      <p class="set-desc">
        {t("Encrypted workspaces can be read only by your devices and the people you share them with.")}
        {t("Your server stores them, but can't read them.")}
        {t("Setting up makes your keys, and a recovery key for if every device is lost.")}
      </p>
      <button class="btn primary" disabled={busy} onclick={setUp}><Icon name="lock" size={15} />{t("Set up encryption")}</button>
    </div>
  {:else if phase === "needsDevice" || phase === "unproven" || phase === "waiting" || phase === "removed" || phase === "mismatch"}
    <div class="set-group" data-testid="open-keys">
      <h3 class="set-title">{t("Open your encrypted workspaces")}</h3>
      {#if phase === "removed"}
        <p class="set-desc">{t("This device was removed from your keys on another device. Open them again to go on.")}</p>
      {:else if phase === "mismatch"}
        <p class="set-desc">
          {t("Your keys were replaced on another device in a way this device can't check.")}
          {t("Start again to open them with another device or your recovery key.")}
        </p>
        <button class="btn" disabled={busy} onclick={startAgain}>{t("Start again")}</button>
      {:else}
        <p class="set-desc">{t("This device signed in, but doesn't have your keys yet.")}</p>
      {/if}
      {#if phase !== "mismatch"}
        {#if opening === "ask"}
          <div class="form-card" data-testid="asking">
            {#if requests.myCode}
              <p class="set-label">{t("Check the code")}</p>
              <p class="set-desc">
                {requests.mine?.approverName
                  ? t("{device} shows a code.", { device: requests.mine.approverName })
                  : t("Your other device shows a code.")}
                {t("Approve there only if it's this one:")}
              </p>
              <p class="approval-code" aria-label={t("Code")}>{requests.myCode.slice(0, 3)} {requests.myCode.slice(3)}</p>
              {#if requests.confirmed}
                <p class="set-desc">{t("This device takes your keys once you approve it there.")}</p>
              {:else}
                <p class="set-desc">{t("Say here too whether both show the same code. If they don't, someone may be in between.")}</p>
              {/if}
            {:else}
              <p class="set-label">{t("Waiting for another device")}</p>
              <p class="set-desc">
                {requests.mine
                  ? t("Open Drusite on a device that already has your keys: it lists this request until it's approved or rejected, or until {time}.", {
                      time: clock(requests.mine.expiresAt),
                    })
                  : t("Open Drusite on a device that already has your keys: it lists this request until it's approved or rejected.")}
                {t("You can leave this screen; Drusite keeps waiting.")}
              </p>
            {/if}
            {#if requests.note}<p class="hint">{requests.note}</p>{/if}
            <div class="button-row form-actions">
              {#if requests.myCode && !requests.confirmed}
                <button class="btn" disabled={busy} onclick={differs}>{t("They're different")}</button>
                <button class="btn primary" disabled={busy} onclick={() => act(() => requests.matches())}>{t("The codes match")}</button>
              {:else}
                <button class="btn ghost" onclick={cancelAsk}>{t("Cancel")}</button>
              {/if}
            </div>
          </div>
        {:else if opening === "words"}
          <form class="form-card" onsubmit={recover}>
            <div class="field">
              <label for="recovery-input">{t("Your recovery key")}</label>
              <textarea
                id="recovery-input"
                class="input"
                rows="4"
                autocomplete="off"
                autocapitalize="none"
                spellcheck="false"
                bind:value={typed}
              ></textarea>
              {#if wordProblem}<p class="field-error">{wordProblem}</p>{/if}
            </div>
            <div class="button-row form-actions">
              <button type="button" class="btn ghost" onclick={() => (opening = null)}>{t("Cancel")}</button>
              <button type="submit" class="btn primary" disabled={busy || !!wordProblem || typed.trim().split(/\s+/).length !== 24}>{t("Open")}</button>
            </div>
          </form>
        {:else if opening === "over"}
          <div class="form-card" data-testid="start-over">
            <p class="set-label">{t("Start over with new keys?")}</p>
            <p class="set-desc">
              {t("Only if you've lost every device that had your keys and your recovery key.")}
              {t("Your private pages, and encrypted workspaces only you were in, can't be opened again.")}
              {t("In shared ones, the other members see that your safety code changed, and give you access again once they accept it.")}
              {t("You get a new recovery key.")}
            </p>
            <div class="button-row form-actions">
              <button class="btn ghost" onclick={() => (opening = null)}>{t("Cancel")}</button>
              <button class="btn danger solid" disabled={busy} onclick={startOver}>{t("Start over")}</button>
            </div>
          </div>
        {:else}
          <div class="button-row">
            <button class="btn primary" disabled={busy} onclick={ask}>{t("Approve from another device")}</button>
            <button class="btn" disabled={busy} onclick={() => (opening = "words")}>{t("Use your recovery key")}</button>
          </div>
          <button class="btn ghost small" disabled={busy} onclick={() => (opening = "over")}>{t("Lost every device and your recovery key?")}</button>
        {/if}
      {/if}
    </div>
  {:else if phase === "ready" && keys}
    <div class="set-group">
      <h3 class="set-title">{t("Recovery key")}</h3>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{t("Made {date}", { date: when(keys.recoveryMadeAt) })}</span>
          <span class="set-desc">
            {checked ? t("Opens your encrypted workspaces if every device is lost.") : t("Recovery key not checked. Make a new one if you didn't save it.")}
          </span>
        </div>
        <button class="btn" disabled={busy} onclick={() => (replacing = true)}>{t("Make a new recovery key")}</button>
      </div>
      {#if replacing}
        <div class="form-card">
          <p class="set-desc">{t("The old recovery key stops working. Save the new one when it's shown.")}</p>
          <div class="button-row form-actions">
            <button class="btn ghost" onclick={() => (replacing = false)}>{t("Cancel")}</button>
            <button class="btn primary" onclick={newRecoveryKey}>{t("Make a new one")}</button>
          </div>
        </div>
      {/if}
    </div>

    <ApprovalRequests />

    <div class="set-group">
      <h3 class="set-title">{t("Devices with your keys")}</h3>
      <ul class="list" aria-label={t("Devices with your keys")}>
        {#each keys.devices as d (d.device)}
          <li class="list-row">
            <Icon name="key-round" class="list-row-icon" />
            <div class="list-row-text">
              <span>{d.thisDevice ? t("{device} (this device)", { device: d.name || t("A device") }) : d.name || t("A device")}</span>
              <small>{#if isEarlier.has(d.device)}{t("An earlier sign-in.")} {/if}{since[d.how](at(d.createdAt))}</small>
              {#if earlier.get(d.device)?.length}
                {@const old = earlier.get(d.device) ?? []}
                <small data-testid="earlier-sign-ins">
                  {plural(old.length, "An earlier sign-in of this device still holds your keys.", "{n} earlier sign-ins of this device still hold your keys.")}
                  <button class="btn small danger" disabled={busy} onclick={() => (removing = old)}>
                    {plural(old.length, "Remove it", "Remove them")}
                  </button>
                </small>
              {/if}
            </div>
            {#if !d.thisDevice}
              <button class="btn small danger" disabled={busy} onclick={() => (removing = [d])}>{t("Remove")}</button>
            {/if}
          </li>
        {/each}
      </ul>
      {#if removing && removing.length}
        <div class="form-card" data-testid="remove-device">
          {#if removing.length === 1}
            <p class="set-desc">
              {t("{device} (since {time}) is signed out, and your keys are replaced so it can't read anything written from now on.", {
                device: removing[0]!.name || t("This device"),
                time: at(removing[0]!.createdAt),
              })}
              {t("What it already has stays on it.")}
            </p>
          {:else}
            <p class="set-desc">
              {plural(
                removing.length,
                "This {n} sign-in of {device} is signed out, and your keys are replaced once, so it can't read anything written from now on.",
                "These {n} sign-ins of {device} are signed out, and your keys are replaced once, so none of them can read anything written from now on.",
                { device: removing[0]!.name || t("this device") },
              )}
              {t("What they already have stays on them.")}
            </p>
          {/if}
          {#if removing.some((d) => !isEarlier.has(d.device) && earlier.get(d.device)?.length)}
            <p class="set-desc">{t("It has earlier sign-ins too: remove them at the same time, so your keys are replaced once.")}</p>
          {/if}
          <div class="button-row form-actions">
            <button class="btn ghost" onclick={() => (removing = null)}>{t("Cancel")}</button>
            {#if removing.length === 1 && earlier.get(removing[0]!.device)?.length}
              <button
                class="btn danger"
                onclick={() => removing && remove([...removing, ...(earlier.get(removing[0]!.device) ?? [])])}
                >{plural(1 + (earlier.get(removing[0]!.device)?.length ?? 0), "Remove all {n}", "Remove all {n}")}</button
              >
            {/if}
            <button class="btn danger" onclick={() => removing && remove(removing)}>{t("Remove")}</button>
          </div>
        </div>
      {/if}
    </div>

    {#if standing.safetyCode}
      <div class="set-group">
        <h3 class="set-title">{t("Your safety code")}</h3>
        <p class="set-desc">
          {t("Someone you share with can compare this with what their device shows for you, to know it's really you.")}
        </p>
        <p class="safety-code" aria-label={t("Safety code")}>{standing.safetyCode}</p>
      </div>
    {/if}
  {/if}
{/if}
