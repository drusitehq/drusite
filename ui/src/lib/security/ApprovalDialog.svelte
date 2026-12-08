<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  "A new device wants your keys" (docs/phase11.md §3.3): one request from the list
  (requests.svelte.ts), on any device that holds the keys. Nothing is taken up until the person
  chooses Compare codes; Not now (or closing) puts the popup away and leaves the request in
  Settings → Security for this or any other device. Approve only once the codes match.
-->
<script lang="ts">
  import Icon from "../ui/Icon.svelte";
  import type { IconName } from "../icons/icons";
  import Modal from "../ui/Modal.svelte";
  import { ago, clock, deviceLabel, requests } from "./requests.svelte";
  import { platformName } from "./flow";

  const r = $derived(requests.current);
  const code = $derived(r ? requests.codes[r.id] : undefined);
  let now = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 15_000);
    return () => clearInterval(t);
  });

  function icon(platform: string | undefined): IconName {
    if (platform === "ios" || platform === "android") return "smartphone";
    if (platform === "ipados") return "tablet";
    if (platform === "web") return "globe";
    return "monitor";
  }
</script>

{#if r || requests.restarting}
  <Modal title="A new device wants your keys" size="sm" onclose={() => requests.dismiss()}>
    <div class="modal-body approval" data-testid="approval">
      {#if r}
        <div class="approval-device">
          <span class="approval-device-icon"><Icon name={icon(r.platform)} size={18} /></span>
          <div class="approval-device-text">
            <strong>{r.deviceName || "A device"}</strong>
            <small>
              {platformName(r.platform) ?? "Signed in to your account"} · asked {ago(r.createdAt, now)} · until {clock(r.expiresAt)}
            </small>
          </div>
        </div>
        {#if r.state === "waiting"}
          <p class="set-desc">
            It signed in to your account and asks for the keys to your encrypted workspaces. Approve it only if it's yours and
            you just asked. You'll compare a six-digit code on both devices.
          </p>
        {:else if requests.checkingHere(r)}
          {#if code}
            <p class="set-desc">Approve only if {r.deviceName || "the new device"} shows this code:</p>
            <p class="approval-code" aria-label="Code">{code.slice(0, 3)} {code.slice(3)}</p>
          {:else}
            <p class="hint">Waiting for {r.deviceName || "it"} to show its code…</p>
          {/if}
        {:else}
          <p class="set-desc" data-testid="approval-elsewhere">
            {#if r.approver && r.approver === requests.me}
              This device started checking it before Drusite restarted. Start again to compare a new code.
            {:else}
              Being checked on <strong>{r.approverName || "another device"}</strong>. You can check it here instead, or reject it.
            {/if}
          </p>
        {/if}
        {#if requests.problem}<p class="field-error">{requests.problem}</p>{/if}
        <p class="hint approval-later">
          Not now keeps it in Settings → Security, where any device with your keys can approve or reject it until {clock(
            r.expiresAt,
          )}.
        </p>
        <div class="button-row form-actions approval-actions">
          <button class="btn danger ghost" disabled={requests.busy} onclick={() => void requests.reject(r.id, true)}>Reject and sign it out</button>
          <button class="btn ghost" disabled={requests.busy} onclick={() => void requests.reject(r.id, false)}>Reject</button>
          <button class="btn ghost" onclick={() => requests.dismiss()}>Not now</button>
          {#if r.state === "waiting"}
            <button class="btn primary" disabled={requests.busy} onclick={() => void requests.review(r.id)}>Compare codes</button>
          {:else if requests.checkingHere(r)}
            <button class="btn primary" disabled={!code || requests.busy} onclick={() => void requests.approve(r.id)}>The codes match: approve</button>
          {:else}
            <button class="btn primary" disabled={requests.busy} onclick={() => void requests.checkHere(r.id)}>
              {r.approver && r.approver === requests.me ? "Start again" : "Check it here instead"}
            </button>
          {/if}
        </div>
      {:else}
        <p class="hint">Waiting for the device to ask again, with a new code…</p>
        <div class="button-row form-actions">
          <button class="btn ghost" onclick={() => requests.dismiss()}>Not now</button>
        </div>
      {/if}
    </div>
  </Modal>
{/if}
