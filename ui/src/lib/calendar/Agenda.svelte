<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Upcoming events, all of them: the next two weeks of the connected calendars, by day. An event
  opens its meeting notes (made the first time); a video call has its Join link beside it.
-->
<script lang="ts">
  import { openWebLink } from "../../editor/links";
  import type { CoreClient } from "../../core/client";
  import Icon from "../ui/Icon.svelte";
  import { dayAt, daysBetween } from "../../core/time";
  import { dateOf } from "../../journal/dates";
  import { type CalEvent, feed, over, startDate, time } from "./feed.svelte";
  import { locale, plural, t } from "../i18n/i18n";

  let {
    client,
    onopen,
    onsettings,
  }: {
    client: CoreClient;
    onopen: (e: CalEvent) => void;
    onsettings: () => void;
  } = $props();

  const now = new Date();
  // By the day each starts on, in the app's time zone.
  const days = $derived.by(() => {
    const out: { day: string; events: CalEvent[] }[] = [];
    for (const e of feed.events) {
      const d = startDate(e);
      const at = out.find((x) => x.day === d);
      if (at) at.events.push(e);
      else out.push({ day: d, events: [e] });
    }
    return out;
  });

  function dayName(day: string): string {
    const n = daysBetween(dayAt(now), day);
    const date = dateOf(day).toLocaleDateString(locale(), { weekday: "long", month: "long", day: "numeric" });
    return n <= 0 ? t("Today · {date}", { date }) : n === 1 ? t("Tomorrow · {date}", { date }) : date;
  }

  function people(e: CalEvent): string {
    const names = e.attendees.map((a) => a.name || a.email || "").filter(Boolean);
    if (names.length === 0) return "";
    if (names.length <= 2) return names.join(", ");
    return plural(names.length - 2, "{names} and {n} more", "{names} and {n} more", { names: names.slice(0, 2).join(", ") });
  }
</script>

<article class="page agenda-screen">
  <div class="agenda-head">
    <h1 class="page-title agenda-title">{t("Upcoming events")}</h1>
    <div class="agenda-actions">
      <button class="icon-btn" aria-label={t("Refresh")} title={t("Refresh")} disabled={feed.loading} onclick={() => void feed.refresh(true)}>
        <Icon name="refresh-cw" size={16} class={feed.loading ? "spin" : ""} />
      </button>
      <button class="btn small" onclick={onsettings}><Icon name="settings" size={14} />{t("Calendars")}</button>
    </div>
  </div>
  {#each feed.problems as p (p.account)}
    <p class="agenda-problem" role="status">
      <Icon name="circle-alert" size={15} /><span><strong>{p.name}</strong>: {p.message}</span>
      {#if p.reconnect}<button class="link-btn" onclick={onsettings}>{t("Connect again")}</button>{/if}
    </p>
  {/each}
  {#if feed.connected === false}
    <div class="empty agenda-empty">
      <Icon name="calendar" size={28} />
      <span>{t("No calendars connected")}</span>
      <button class="btn primary" onclick={onsettings}>{t("Connect a calendar")}</button>
    </div>
  {:else if days.length === 0 && !feed.loading}
    <div class="empty agenda-empty">
      <Icon name="calendar" size={28} />
      <span>{t("Nothing in the next two weeks.")}</span>
    </div>
  {/if}
  {#each days as d (d.day)}
    <section class="agenda-day" aria-label={dayName(d.day)}>
      <h2 class="agenda-day-name">{dayName(d.day)}</h2>
      <ul class="agenda-list">
        {#each d.events as e (e.id)}
          <li class="agenda-event" class:past={over(e, now)}>
            <button class="agenda-open" onclick={() => onopen(e)}>
              <span class="agenda-time">{e.allDay ? t("All day") : time(e.start)}</span>
              <span class="upcoming-dot" style:--cal={e.color ?? "var(--accent)"} aria-hidden="true"></span>
              <span class="agenda-text">
                <span class="agenda-name">{e.title}</span>
                <small>
                  {e.calendarName}{#if !e.allDay}{" · "}{time(e.start)} → {time(e.end)}{/if}{#if people(e)}{" · "}{people(e)}{/if}
                </small>
              </span>
            </button>
            {#if e.meetingUrl}
              <button class="btn small agenda-join" onclick={() => void openWebLink(client, e.meetingUrl!)}>
                <Icon name="external-link" size={14} />{t("Join")}
              </button>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/each}
</article>
