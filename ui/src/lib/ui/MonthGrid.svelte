<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A month to pick a day from, as Notion's: its name, Today (back to this month), previous and
  next, then its weeks (from the day Settings starts a week on), with the days of the months either side that fill them.
  The day chosen is filled with the accent; with an end, both ends are and the days between are
  tinted. Arrow keys move by a day or a week, Page Up and Down by a month. A date property's
  editor and a date filter's value both use it.
-->
<script lang="ts">
  import { tick } from "svelte";

  import { locale, t } from "../i18n/i18n";
  import { addMonths } from "../database/dates";
  import { weekStart } from "../week.svelte";
  import { todayIso } from "../database/util";
  import Icon from "./Icon.svelte";

  let {
    month = $bindable(),
    start,
    end = "",
    onpick,
  }: {
    /** The month shown (`YYYY-MM`). */
    month: string;
    /** The day chosen (`YYYY-MM-DD`), or "" for none. */
    start: string;
    /** The last day of a range, or "" for a single day. */
    end?: string;
    onpick: (day: string) => void;
  } = $props();

  const today = todayIso();
  let grid = $state<HTMLElement | null>(null);
  const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  /** The month's weeks, from the day Settings starts a week on, with the days of the months
   *  either side that fill its first and last. */
  const weeks = $derived.by(() => {
    const [y = 1970, m = 1] = month.split("-").map(Number);
    const lead = (new Date(y, m - 1, 1).getDay() - weekStart() + 7) % 7;
    const out: string[][] = [];
    for (let w = 0; w < 6; w++) {
      const week = Array.from({ length: 7 }, (_, d) => iso(new Date(y, m - 1, 1 - lead + w * 7 + d)));
      if (w > 0 && !week.some((d) => d.startsWith(month))) break;
      out.push(week);
    }
    return out;
  });
  const monthName = $derived(new Date(`${month}-01T00:00`).toLocaleDateString(locale(), { month: "long", year: "numeric" }));
  /** The week's days, as the language writes them (31 December 2023 was a Sunday). */
  const weekdays = $derived(Array.from({ length: 7 }, (_, i) => new Date(2023, 11, 31 + weekStart() + i).toLocaleDateString(locale(), { weekday: "narrow" })));
  const dayLabel = (day: string) => new Date(`${day}T00:00`).toLocaleDateString(locale(), { dateStyle: "full" });
  const between = (day: string) => !!start && !!end && day > start && day < end;
  /** The one day Tab reaches: the chosen one when it shows, or today, or the month's first. */
  const tabDay = $derived.by(() => {
    const days = weeks.flat();
    if (start && days.includes(start) && start.startsWith(month)) return start;
    if (today.startsWith(month)) return today;
    return `${month}-01`;
  });

  const shift = (day: string, by: number) => {
    const d = new Date(`${day}T00:00`);
    d.setDate(d.getDate() + by);
    return iso(d);
  };

  async function key(e: KeyboardEvent, day: string) {
    const by = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 }[e.key];
    let to: string;
    if (by) to = shift(day, by);
    else if (e.key === "Home" || e.key === "End") {
      // The week's first day, and its last.
      const week = weeks.find((w) => w.includes(day));
      to = (e.key === "Home" ? week?.[0] : week?.[6]) ?? day;
    } else if (e.key === "PageUp" || e.key === "PageDown") {
      const next = addMonths(day.slice(0, 7), e.key === "PageUp" ? -1 : 1);
      const last = new Date(Number(next.slice(0, 4)), Number(next.slice(5)), 0).getDate();
      to = `${next}-${String(Math.min(Number(day.slice(8)), last)).padStart(2, "0")}`;
    } else return;
    e.preventDefault();
    if (!to.startsWith(month)) month = to.slice(0, 7);
    await tick();
    grid?.querySelector<HTMLElement>(`[data-day="${to}"]`)?.focus();
  }
</script>

<div class="date-cal">
  <div class="date-cal-head">
    <span class="date-cal-month" aria-live="polite">{monthName}</span>
    <button type="button" class="btn small ghost" onclick={() => (month = today.slice(0, 7))}>{t("Today")}</button>
    <button type="button" class="icon-btn" aria-label={t("Previous month")} onclick={() => (month = addMonths(month, -1))}><Icon name="chevron-left" size={16} /></button>
    <button type="button" class="icon-btn" aria-label={t("Next month")} onclick={() => (month = addMonths(month, 1))}><Icon name="chevron-right" size={16} /></button>
  </div>
  <div class="date-cal-grid" role="grid" aria-label={monthName} bind:this={grid}>
    <div class="date-cal-row" role="row">
      {#each weekdays as d, i (i)}<span class="date-cal-weekday" role="columnheader">{d}</span>{/each}
    </div>
    {#each weeks as week (week[0])}
      <div class="date-cal-row" role="row">
        {#each week as day (day)}
          {@const first = day === start}
          {@const last = !!end && day === end}
          <button
            type="button"
            class="date-cal-day"
            class:other={!day.startsWith(month)}
            class:today={day === today}
            class:picked={first || last}
            class:between={between(day)}
            class:range-start={first && !!end && end > start}
            class:range-end={last && end > start}
            role="gridcell"
            data-day={day}
            tabindex={day === tabDay ? 0 : -1}
            aria-label={dayLabel(day)}
            aria-selected={first || last}
            aria-current={day === today ? "date" : undefined}
            onclick={() => onpick(day)}
            onkeydown={(e) => key(e, day)}><span class="date-cal-num">{Number(day.slice(8))}</span></button
          >
        {/each}
      </div>
    {/each}
  </div>
</div>
