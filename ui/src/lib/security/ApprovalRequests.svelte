<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Security → Requests: every device asking for your keys, kept until it's approved,
  rejected, cancelled or runs out (requests.svelte.ts). Review opens the dialog on it.
-->
<script lang="ts">
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import { ago, clock, deviceLabel, requests } from "./requests.svelte";

  let now = $state(Date.now());
  $effect(() => {
    requests.look();
    const t = setInterval(() => (now = Date.now()), 15_000);
    return () => clearInterval(t);
  });
</script>

<div class="set-group" id="approval-requests" data-testid="approval-requests">
  <h3 class="set-title">{t("Devices asking for your keys")}</h3>
  {#if requests.waiting.length}
    <ul class="list" aria-label={t("Devices asking for your keys")}>
      {#each requests.waiting as r (r.id)}
        <li class="list-row">
          <Icon name="key-round" class="list-row-icon" />
          <div class="list-row-text">
            <span>{deviceLabel(r)}</span>
            <small>
              {t("Asked {ago}, until {time}.", { ago: ago(r.createdAt, now), time: clock(r.expiresAt) })}
              {#if requests.checkingHere(r) || (r.state !== "waiting" && r.approver === requests.me)}{t("Being checked on this device.")}
              {:else if r.state !== "waiting"}{t("Being checked on {device}.", { device: r.approverName || t("another device") })}
              {/if}
            </small>
          </div>
          <div class="list-row-actions">
            <button class="btn small" disabled={requests.busy} onclick={() => void requests.reject(r.id, false)}>{t("Reject")}</button>
            <button class="btn small primary" onclick={() => (r.state === "waiting" ? void requests.review(r.id) : (requests.shown = r.id))}>
              {t("Review")}
            </button>
          </div>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="set-desc">{t("No device is asking for your keys. When one does, it shows here and in the sidebar until it's approved or rejected.")}</p>
  {/if}
</div>
