<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The sidebar's "Upcoming events": the next few events of the connected calendars, each opening
  its meeting notes, then View all. Shown only once a calendar is connected.
-->
<script lang="ts">
  import Icon from "../ui/Icon.svelte";
  import { type CalEvent, feed, over, when } from "./feed.svelte";
  import { t } from "../i18n/i18n";

  let { onopen, onall, current = false }: { onopen: (e: CalEvent) => void; onall: () => void; current?: boolean } = $props();

  let now = $state(new Date());
  $effect(() => {
    const timer = setInterval(() => (now = new Date()), 60_000);
    return () => clearInterval(timer);
  });
  const next = $derived(feed.events.filter((e) => !over(e, now)).slice(0, 3));
</script>

{#if feed.connected}
  <div class="nav-section"><span class="nav-section-label">{t("Upcoming events")}</span></div>
  <div class="nav-group upcoming">
    <ul class="upcoming-list" aria-label={t("Upcoming events")}>
      {#each next as e (e.id)}
        <li>
          <button class="nav-row upcoming-row" title="{e.title}, {when(e, now)}" onclick={() => onopen(e)}>
            <span class="upcoming-dot" style:--cal={e.color ?? "var(--accent)"} aria-hidden="true"></span>
            <span class="upcoming-text">
              <span class="nav-label upcoming-title">{e.title}</span>
              <span class="upcoming-when">{when(e, now)}</span>
            </span>
          </button>
        </li>
      {:else}
        <li class="upcoming-none">{feed.problems.length ? t("Your calendars couldn't be read.") : t("Nothing in the next two weeks.")}</li>
      {/each}
    </ul>
    <button class="nav-row upcoming-all" class:current aria-current={current ? "page" : undefined} onclick={onall}>
      <Icon name="ellipsis" /><span class="nav-label">{t("View all")}</span>
    </button>
  </div>
{/if}
