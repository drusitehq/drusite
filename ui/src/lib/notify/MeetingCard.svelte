<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A meeting reminder inside the page, as Notion's: the event's title, its time and call, Join and
  transcribe, and a menu with Transcribe only, Join only, Snooze and Dismiss. The browser shows
  it here (lib/notify/shell.ts); the desktop apps show the same in a floating panel of their own
  (ui/panel.html), and phones as the system's notification.
-->
<script lang="ts">
  import type { CalEvent } from "../calendar/feed.svelte";
  import Icon from "../ui/Icon.svelte";
  import Menu from "../ui/Menu.svelte";
  import { span } from "./reminders.svelte";

  let { event, onaction }: { event: CalEvent; onaction: (action: "join-transcribe" | "transcribe" | "join" | "snooze" | "dismiss") => void } =
    $props();

  let more = $state<HTMLElement | null>(null);
  const starts = $derived(new Date(event.start).getTime());
  let now = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 15_000);
    return () => clearInterval(t);
  });
  const soon = $derived(starts - now > 60_000 ? `In ${Math.round((starts - now) / 60_000)} min` : "Now");
</script>

<div class="meeting-card" role="alertdialog" aria-label="Meeting reminder: {event.title}" data-testid="meeting-card">
  <span class="meeting-card-icon"><Icon name="video" size={18} /></span>
  <div class="meeting-card-text">
    <strong class="meeting-card-title">{event.title || "Meeting"}</strong>
    <small><span class="meeting-card-soon">{soon}</span> {span(event)}</small>
  </div>
  <div class="meeting-card-split">
    <button class="btn primary meeting-card-main" onclick={() => onaction(event.meetingUrl ? "join-transcribe" : "transcribe")}>
      {event.meetingUrl ? "Join and transcribe" : "Transcribe"}
    </button>
    <button class="btn primary meeting-card-more" aria-label="More" aria-haspopup="menu" onclick={(e) => (more = more ? null : e.currentTarget)}>
      <Icon name="chevron-down" size={14} />
    </button>
  </div>
  <button class="icon-btn meeting-card-close" aria-label="Dismiss" title="Dismiss" onclick={() => onaction("dismiss")}><Icon name="x" size={14} /></button>
</div>
{#if more}
  <Menu
    anchor={more}
    label="Meeting reminder"
    onclose={() => (more = null)}
    items={[
      ...(event.meetingUrl
        ? [
            { label: "Transcribe only", icon: "mic" as const, run: () => onaction("transcribe") },
            { label: "Join only", icon: "video" as const, run: () => onaction("join") },
          ]
        : []),
      { label: "Snooze 5 minutes", icon: "clock" as const, group: !!event.meetingUrl, run: () => onaction("snooze") },
      { label: "Dismiss", icon: "x" as const, run: () => onaction("dismiss") },
    ]}
  />
{/if}
