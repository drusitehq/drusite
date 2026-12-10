<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import type { PageInfo } from "../core/types";
  import { addDays, dateOf, monthGrid, monthOfYear, today, weekdayName } from "../journal/dates";
  import { MOODS, dateOfEntry, moodOf, type MoodLevel } from "../journal/mood";
  import { locale, plural, t } from "./i18n/i18n";
  import { ICONS } from "./icons/icons";
  import Icon from "./ui/Icon.svelte";
  import Select from "./ui/Select.svelte";

  let {
    pages,
    weekStart,
    onday,
    onselect,
  }: {
    pages: PageInfo[];
    weekStart: number;
    /** Opens a day's entry, making it if there isn't one. */
    onday: (date: string) => void;
    onselect: (page: PageInfo) => void;
  } = $props();

  const now = today();
  let year = $state(dateOf(now).getFullYear());
  let month = $state(dateOf(now).getMonth());
  let range = $state(30);

  /** Each day's entry (the oldest, when two devices made one each). */
  const byDay = $derived.by(() => {
    const map = new Map<string, PageInfo>();
    for (const p of pages) {
      if (p.kind !== "journal" || p.template) continue;
      const d = dateOfEntry(p);
      if (!d) continue;
      const have = map.get(d);
      if (!have || p.id < have.id) map.set(d, p);
    }
    return map;
  });

  const weeks = $derived(monthGrid(year, month, weekStart));
  const heads = $derived(Array.from({ length: 7 }, (_, i) => weekdayName((i + weekStart) % 7, true)));

  /** A day in the calendar, for a screen reader: its date, and whether it has an entry and a mood. */
  function dayLabel(day: string, entry: PageInfo | undefined, mood: MoodLevel | undefined): string {
    const date = dateOf(day).toLocaleDateString(locale(), { dateStyle: "full" });
    if (!entry) return date;
    return mood ? t("{date}, has an entry, {mood}", { date, mood: mood.label }) : t("{date}, has an entry", { date });
  }

  function step(n: number) {
    const d = new Date(year, month + n, 1);
    year = d.getFullYear();
    month = d.getMonth();
  }

  /** Entries on today's month and day in earlier years, newest first. */
  const onThisDay = $derived.by(() => {
    const md = now.slice(5);
    return [...byDay.entries()]
      .filter(([d]) => d.slice(5) === md && d < now)
      .sort(([a], [b]) => (a < b ? 1 : -1))
      .map(([d, p]) => ({ day: d, page: p, years: Number(now.slice(0, 4)) - Number(d.slice(0, 4)) }));
  });

  // Mood over time: one point per day with a mood, over the last `range` days.
  const W = 600;
  const H = 120;
  const points = $derived.by(() => {
    const start = addDays(now, -(range - 1));
    const out: { x: number; y: number; day: string; score: number }[] = [];
    for (const [d, p] of byDay) {
      const mood = moodOf(p);
      if (!mood || d < start || d > now) continue;
      const i = Math.round((dateOf(d).getTime() - dateOf(start).getTime()) / 86_400_000);
      out.push({ x: (i / Math.max(1, range - 1)) * W, y: H - ((mood.score - 1) / 4) * H, day: d, score: mood.score });
    }
    return out.sort((a, b) => a.x - b.x);
  });
  const average = $derived(points.length ? points.reduce((s, p) => s + p.score, 0) / points.length : null);

  /** The average mood as the language writes it, to one decimal place. */
  const averageText = $derived(average?.toLocaleString(locale(), { minimumFractionDigits: 1, maximumFractionDigits: 1 }) ?? "");
</script>

<section class="journal-views" aria-label={t("Journals")}>
  <div class="jv-calendar">
    <div class="jv-head">
      <h3>{monthOfYear(year, month)}</h3>
      <div class="jv-nav">
        <button class="btn small ghost" aria-label={t("Go to this month")} onclick={() => {
          const d = dateOf(now);
          year = d.getFullYear();
          month = d.getMonth();
        }}>{t("Today")}</button>
        <button class="icon-btn" aria-label={t("Previous month")} onclick={() => step(-1)}><Icon name="chevron-left" /></button>
        <button class="icon-btn" aria-label={t("Next month")} onclick={() => step(1)}><Icon name="chevron-right" /></button>
      </div>
    </div>
    <table>
      <thead>
        <tr>{#each heads as h (h)}<th scope="col">{h}</th>{/each}</tr>
      </thead>
      <tbody>
        {#each weeks as week, w (w)}
          <tr>
            {#each week as day, i (i)}
              <td>
                {#if day}
                  {@const entry = byDay.get(day)}
                  {@const mood = entry ? moodOf(entry) : undefined}
                  <button
                    class="jv-day {mood ? `mood-${mood.score}` : ''}"
                    class:has-entry={entry}
                    class:today={day === now}
                    disabled={day > now && !entry}
                    aria-label={dayLabel(day, entry, mood)}
                    onclick={() => onday(day)}
                  >
                    {Number(day.slice(8))}
                  </button>
                {/if}
              </td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>

  <div class="jv-side">
    <div class="jv-head"><h3>{t("On this day")}</h3></div>
    {#if onThisDay.length === 0}
      <p class="hint jv-empty">{t("Nothing from this day in earlier years yet.")}</p>
    {:else}
      <ul class="jv-list">
        {#each onThisDay as e (e.page.id)}
          {@const mood = moodOf(e.page)}
          <li>
            <button onclick={() => onselect(e.page)}>
              <Icon name="calendar-days" />
              <span class="jv-entry">
                <span class="jv-entry-title">{e.page.title || t("Untitled")}</span>
                <span class="jv-ago">{plural(e.years, "{n} year ago", "{n} years ago")}</span>
              </span>
              {#if mood}<span class="jv-entry-mood mood-{mood.score}" role="img" aria-label={mood.label}><Icon name={mood.icon} /></span>{/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>

  <div class="jv-mood">
    <div class="jv-head">
      <h3>{t("Mood over time")}</h3>
      <Select
        label={t("Range")}
        value={range}
        options={[
          { value: 30, label: plural(30, "{n} day", "{n} days") },
          { value: 90, label: plural(90, "{n} day", "{n} days") },
          { value: 365, label: t("A year") },
        ]}
        onchange={(r) => (range = r)}
      />
    </div>
    {#if points.length === 0}
      <p class="hint">{t("Pick a mood on your entries to see it here.")}</p>
    {:else}
      <svg class="jv-chart" viewBox="-30 -8 {W + 38} {H + 16}" role="img" aria-label={plural(range, "Mood over the last day, averaging {average} out of 5", "Mood over the last {n} days, averaging {average} out of 5", { average: averageText })}>
        {#each MOODS as m (m.score)}
          <line class="jv-grid" x1="0" x2={W} y1={H - ((m.score - 1) / 4) * H} y2={H - ((m.score - 1) / 4) * H} />
          <svg
            class="jv-axis mood-{m.score}"
            x="-26"
            y={H - ((m.score - 1) / 4) * H - 8}
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.75"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true">{@html ICONS[m.icon]}</svg
          >
        {/each}
        <polyline class="jv-line" points={points.map((p) => `${p.x},${p.y}`).join(" ")} />
        {#each points as p (p.day)}
          <circle class="jv-dot mood-{p.score}" cx={p.x} cy={p.y} r="4"><title>{p.day}</title></circle>
        {/each}
      </svg>
      <p class="hint">{plural(points.length, "{n} day with a mood · average {average} of 5", "{n} days with a mood · average {average} of 5", { average: averageText })}</p>
    {/if}
  </div>
</section>
