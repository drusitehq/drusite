<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  On the device asking for the keys: that it's waiting, the code to compare once another device
  answers, and how it ended. Wherever the app is, not only in Settings → Security.
-->
<script lang="ts">
  import Icon from "../ui/Icon.svelte";
  import { requests } from "./requests.svelte";

  let { onsecurity }: { onsecurity: () => void } = $props();

  const words: Record<string, (name: string) => string> = {
    approved: (n) => `Approved${n ? ` on ${n}` : ""}. This device has your keys now.`,
    rejected: (n) => `Rejected${n ? ` on ${n}` : ""}. Ask again if that was a mistake.`,
    mismatch: () => "The codes didn't match, so the request ended. Ask again.",
    expired: () => "Your request ran out before another device approved it. Ask again.",
  };
</script>

{#if requests.asking}
  <div class="asking-bar" role="status" data-testid="asking-bar">
    <Icon name="key-round" size={15} />
    <span class="asking-text" data-testid="asking-text">
      {#if requests.myCode}
        Compare this code on your other device: <strong class="asking-code">{requests.myCode.slice(0, 3)} {requests.myCode.slice(3)}</strong>
      {:else}
        Waiting for another device to approve this one. Open Drusite on a device that has your keys.
      {/if}
      {#if requests.note}<small>{requests.note}</small>{/if}
    </span>
    <span class="asking-actions">
      <button class="toast-action" onclick={onsecurity}>Details</button>
      <button class="toast-action" onclick={() => requests.cancel()}>Cancel</button>
    </span>
  </div>
{:else if requests.outcome && requests.outcome.kind !== "cancelled" && !requests.done}
  <!-- (One message at a time, in the same place: what this device just did comes first.) -->
  <div class="toast asking-toast" role="status" data-testid="asking-outcome">
    <Icon name={requests.outcome.kind === "approved" ? "circle-check" : "circle-alert"} />
    <span class="toast-text wrap">{words[requests.outcome.kind]?.(requests.outcome.name ?? "")}</span>
    {#if requests.outcome.kind !== "approved"}
      <button class="toast-action" onclick={() => ((requests.outcome = null), void requests.ask())}>Ask again</button>
    {/if}
    <button class="toast-action" aria-label="Close" onclick={() => (requests.outcome = null)}><Icon name="x" size={14} /></button>
  </div>
{/if}
{#if requests.done}
  <div class="toast asking-toast" role="status">
    <Icon name={requests.done.how === "approved" ? "circle-check" : "circle-x"} />
    <span class="toast-text wrap">{requests.done.how === "approved" ? "Approved" : "Rejected"} {requests.done.name}</span>
  </div>
{/if}
