<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  "A new device wants your keys" (docs/phase11.md §3.3): on every device that holds the keys,
  while it's online. It takes up the request, waits for the new device to show its code, and
  approves only when the person says the codes match. Looks every 15 seconds, and every 2 while a
  request is open.
-->
<script lang="ts">
  import { onDestroy, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import Modal from "../ui/Modal.svelte";
  import * as flow from "./flow";

  let { client, online }: { client: CoreClient; online: boolean } = $props();

  let request = $state<flow.Approval | null>(null);
  let code = $state<string | null>(null);
  let busy = $state(false);
  let problem = $state<string | null>(null);
  /** Requests this device turned down or finished, so they aren't shown again. */
  const done = new Set<string>();
  const stop = new AbortController();

  async function look() {
    const local = await flow.localStatus(client).catch(() => null);
    if (local?.status.state !== "ready") return;
    const list = await flow.waitingRequests(client).catch(() => []);
    const next = list.find((r) => !done.has(r.id));
    if (!next) return;
    request = next.state === "waiting" ? await flow.answer(client, next) : next;
  }

  async function loop() {
    while (!stop.signal.aborted) {
      if (online) {
        try {
          if (request) {
            const now = await flow.approval(client, request.id);
            request = now;
            if (now.state === "revealed" && code === null) code = await flow.approverCode(client, now);
            if (now.state === "approved" || now.state === "denied") close(now.id);
          } else {
            await look();
          }
        } catch {
          // Gone (expired, taken by another device): start looking again.
          if (request) close(request.id);
        }
      }
      await flow.pause(request ? 2000 : 15000, stop.signal);
    }
  }

  function close(id: string) {
    done.add(id);
    request = null;
    code = null;
    problem = null;
  }

  function approve() {
    const r = request;
    if (!r) return;
    busy = true;
    void flow
      .approve(client, r)
      .then(() => close(r.id))
      .catch((e) => (problem = e instanceof Error ? e.message : String(e)))
      .finally(() => (busy = false));
  }

  function deny(signOut: boolean) {
    const r = request;
    if (!r) return;
    close(r.id);
    void flow.deny(client, r, signOut).catch(() => {});
  }

  onMount(() => void loop());
  onDestroy(() => stop.abort());
</script>

{#if request}
  <Modal title={request.agent ? "An agent device wants keys" : "A new device wants your keys"} size="sm" onclose={() => deny(false)}>
    <div class="modal-body approval" data-testid="approval">
      {#if request.agent}
        <p class="set-desc">
          <strong>{request.agent.name}</strong>, the agent device you added, asks for the keys of {request.agent.workspaces.length === 1
            ? "the workspace"
            : `${request.agent.workspaces.length} workspaces`} you gave it{request.agent.private ? ", with your private pages" : ""}. It never gets
          your other keys.
        </p>
      {:else}
        <p class="set-desc">
          <strong>{request.deviceName || "A device"}</strong> signed in to your account and asks for the keys to your encrypted
          workspaces.
        </p>
      {/if}
      {#if code}
        <p class="set-desc">Approve only if it shows this code:</p>
        <p class="approval-code" aria-label="Code">{code.slice(0, 3)} {code.slice(3)}</p>
      {:else}
        <p class="hint">Waiting for it to show its code…</p>
      {/if}
      {#if problem}<p class="field-error">{problem}</p>{/if}
      <div class="button-row form-actions">
        <button class="btn danger ghost" onclick={() => deny(true)}>Deny and sign it out</button>
        <button class="btn ghost" onclick={() => deny(false)}>Deny</button>
        <button class="btn primary" disabled={!code || busy} onclick={approve}>The codes match: approve</button>
      </div>
    </div>
  </Modal>
{/if}
