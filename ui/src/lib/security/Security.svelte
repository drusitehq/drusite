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
  import type { AccountStatus } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import * as flow from "./flow";
  import ApprovalRequests from "./ApprovalRequests.svelte";
  import RecoveryWords from "./RecoveryWords.svelte";
  import { requests } from "./requests.svelte";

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

  // Approved (here, or while elsewhere in the app): show the keys.
  $effect(() => {
    if (requests.outcome?.kind === "approved") {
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
      if (w && !(await flow.isWord(client, w))) return `"${w}" isn't a recovery key word.`;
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
    return new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  }

  /** With the time too: sign-ins of one device are often minutes apart. */
  function at(iso: string): string {
    return new Date(iso).toLocaleString(undefined, {
      day: "numeric",
      month: "short",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  }

  const how: Record<flow.KeyDevice["how"], string> = {
    setup: "set up encryption",
    approval: "approved from another device",
    recovery: "opened with the recovery key",
    rotation: "kept when keys were replaced",
  };
</script>

{#if !signedIn}
  <div class="set-group">
    <p class="set-desc">
      End-to-end encryption needs a Drusite server: sign in under Account &amp; sync first. Workspaces you make
      encrypted can then be read only by your devices and the people you share them with.
    </p>
  </div>
{:else if standing === null}
  <div class="set-group">
    <p class="hint">{problem ?? "Checking your keys…"}</p>
    {#if problem}<button class="btn" onclick={() => act(refresh)}>Try again</button>{/if}
  </div>
{:else if words}
  <div class="set-group">
    <RecoveryWords {words} server={account.server} email={account.email} ondone={wordsDone} />
  </div>
{:else}
  {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}

  {#if phase === "notSetUp"}
    <div class="set-group">
      <h3 class="set-title">End-to-end encryption</h3>
      <p class="set-desc">
        Encrypted workspaces can be read only by your devices and the people you share them with. Your server stores
        them, but can't read them. Setting up makes your keys, and a recovery key for if every device is lost.
      </p>
      <button class="btn primary" disabled={busy} onclick={setUp}><Icon name="lock" size={15} />Set up encryption</button>
    </div>
  {:else if phase === "needsDevice" || phase === "waiting" || phase === "removed" || phase === "mismatch"}
    <div class="set-group" data-testid="open-keys">
      <h3 class="set-title">Open your encrypted workspaces</h3>
      {#if phase === "removed"}
        <p class="set-desc">This device was removed from your keys on another device. Open them again to go on.</p>
      {:else if phase === "mismatch"}
        <p class="set-desc">
          Your keys were replaced on another device in a way this device can't check. Start again to open them with
          another device or your recovery key.
        </p>
        <button class="btn" disabled={busy} onclick={startAgain}>Start again</button>
      {:else}
        <p class="set-desc">This device signed in, but doesn't have your keys yet.</p>
      {/if}
      {#if phase !== "mismatch"}
        {#if opening === "ask"}
          <div class="form-card" data-testid="asking">
            {#if requests.myCode}
              <p class="set-label">Check the code</p>
              <p class="set-desc">
                {requests.mine?.approverName || "Your other device"} shows a code. Approve there only if it's this one:
              </p>
              <p class="approval-code" aria-label="Code">{requests.myCode.slice(0, 3)} {requests.myCode.slice(3)}</p>
            {:else}
              <p class="set-label">Waiting for another device</p>
              <p class="set-desc">
                Open Drusite on a device that already has your keys: it lists this request until it's approved or
                rejected{requests.mine ? `, or until ${new Date(requests.mine.expiresAt).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}` : ""}.
                You can leave this screen; Drusite keeps waiting.
              </p>
            {/if}
            {#if requests.note}<p class="hint">{requests.note}</p>{/if}
            <div class="button-row form-actions"><button class="btn ghost" onclick={cancelAsk}>Cancel</button></div>
          </div>
        {:else if opening === "words"}
          <form class="form-card" onsubmit={recover}>
            <div class="field">
              <label for="recovery-input">Your recovery key</label>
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
              <button type="button" class="btn ghost" onclick={() => (opening = null)}>Cancel</button>
              <button type="submit" class="btn primary" disabled={busy || !!wordProblem || typed.trim().split(/\s+/).length !== 24}>Open</button>
            </div>
          </form>
        {:else if opening === "over"}
          <div class="form-card" data-testid="start-over">
            <p class="set-label">Start over with new keys?</p>
            <p class="set-desc">
              Only if you've lost every device that had your keys and your recovery key. Your private pages, and encrypted
              workspaces only you were in, can't be opened again. In shared ones, the other members see that your safety code
              changed, and give you access again once they accept it. You get a new recovery key.
            </p>
            <div class="button-row form-actions">
              <button class="btn ghost" onclick={() => (opening = null)}>Cancel</button>
              <button class="btn danger solid" disabled={busy} onclick={startOver}>Start over</button>
            </div>
          </div>
        {:else}
          <div class="button-row">
            <button class="btn primary" disabled={busy} onclick={ask}>Approve from another device</button>
            <button class="btn" disabled={busy} onclick={() => (opening = "words")}>Use your recovery key</button>
          </div>
          <button class="btn ghost small" disabled={busy} onclick={() => (opening = "over")}>Lost every device and your recovery key?</button>
        {/if}
      {/if}
    </div>
  {:else if phase === "ready" && keys}
    <div class="set-group">
      <h3 class="set-title">Recovery key</h3>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">Made {when(keys.recoveryMadeAt)}</span>
          <span class="set-desc">
            {checked ? "Opens your encrypted workspaces if every device is lost." : "Recovery key not checked. Make a new one if you didn't save it."}
          </span>
        </div>
        <button class="btn" disabled={busy} onclick={() => (replacing = true)}>Make a new recovery key</button>
      </div>
      {#if replacing}
        <div class="form-card">
          <p class="set-desc">The old recovery key stops working. Save the new one when it's shown.</p>
          <div class="button-row form-actions">
            <button class="btn ghost" onclick={() => (replacing = false)}>Cancel</button>
            <button class="btn primary" onclick={newRecoveryKey}>Make a new one</button>
          </div>
        </div>
      {/if}
    </div>

    <ApprovalRequests />

    <div class="set-group">
      <h3 class="set-title">Devices with your keys</h3>
      <ul class="list" aria-label="Devices with your keys">
        {#each keys.devices as d (d.device)}
          <li class="list-row">
            <Icon name="key-round" class="list-row-icon" />
            <div class="list-row-text">
              <span>{d.name || "A device"}{d.thisDevice ? " (this device)" : ""}</span>
              <small>{isEarlier.has(d.device) ? "An earlier sign-in. " : ""}Since {at(d.createdAt)}, {how[d.how]}</small>
              {#if earlier.get(d.device)?.length}
                {@const old = earlier.get(d.device) ?? []}
                <small data-testid="earlier-sign-ins">
                  {old.length === 1 ? "An earlier sign-in" : `${old.length} earlier sign-ins`} of this device still
                  {old.length === 1 ? "holds" : "hold"} your keys.
                  <button class="btn small danger" disabled={busy} onclick={() => (removing = old)}>
                    Remove {old.length === 1 ? "it" : "them"}
                  </button>
                </small>
              {/if}
            </div>
            {#if !d.thisDevice}
              <button class="btn small danger" disabled={busy} onclick={() => (removing = [d])}>Remove</button>
            {/if}
          </li>
        {/each}
      </ul>
      {#if removing && removing.length}
        <div class="form-card" data-testid="remove-device">
          {#if removing.length === 1}
            <p class="set-desc">
              {removing[0]!.name || "This device"} (since {at(removing[0]!.createdAt)}) is signed out, and your keys are
              replaced so it can't read anything written from now on. What it already has stays on it.
            </p>
          {:else}
            <p class="set-desc">
              These {removing.length} sign-ins of {removing[0]!.name || "this device"} are signed out, and your keys are
              replaced once, so none of them can read anything written from now on. What they already have stays on them.
            </p>
          {/if}
          {#if removing.some((d) => !isEarlier.has(d.device) && earlier.get(d.device)?.length)}
            <p class="set-desc">It has earlier sign-ins too: remove them at the same time, so your keys are replaced once.</p>
          {/if}
          <div class="button-row form-actions">
            <button class="btn ghost" onclick={() => (removing = null)}>Cancel</button>
            {#if removing.length === 1 && earlier.get(removing[0]!.device)?.length}
              <button
                class="btn danger"
                onclick={() => removing && remove([...removing, ...(earlier.get(removing[0]!.device) ?? [])])}
                >Remove all {1 + (earlier.get(removing[0]!.device)?.length ?? 0)}</button
              >
            {/if}
            <button class="btn danger" onclick={() => removing && remove(removing)}>Remove</button>
          </div>
        </div>
      {/if}
    </div>

    {#if standing.safetyCode}
      <div class="set-group">
        <h3 class="set-title">Your safety code</h3>
        <p class="set-desc">
          Someone you share with can compare this with what their device shows for you, to know it's really you.
        </p>
        <p class="safety-code" aria-label="Safety code">{standing.safetyCode}</p>
      </div>
    {/if}
  {/if}
{/if}
