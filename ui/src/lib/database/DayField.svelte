<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The day a date filter compares with, as a field of the rule's row: it says the day ("Today",
  "December 12, 2026"), and opens a list of days counted from today (they move with the
  calendar) over a month to pick a fixed day from. On phones the list is a sheet.
-->
<script lang="ts">
  import { tick } from "svelte";

  import type { RelativeDay } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import MonthGrid from "../ui/MonthGrid.svelte";
  import { dismissable, placeBelow, portal, stayBy, visibleTop, type Place } from "../ui/floating";
  import { type DayValue, RELATIVE_DAYS, dayLabel, relativeLabel, resolveDay } from "./filters";
  import { todayIso } from "./util";

  let {
    value,
    label,
    placeholder = t("Pick a day"),
    rangeStart = null,
    rangeEnd = null,
    compact = false,
    autofocus = false,
    heading,
    onchange,
  }: {
    value: DayValue | null;
    label: string;
    placeholder?: string;
    /** The first day of the range this day ends: the days between show tinted. */
    rangeStart?: DayValue | null;
    /** The last day of the range this day starts: the days between show tinted. */
    rangeEnd?: DayValue | null;
    /** One of two in a row (a range's ends): no icon or chevron, so both days fit. */
    compact?: boolean;
    autofocus?: boolean;
    /** What a phone's sheet is headed (it covers the field): the property, and which end. */
    heading?: string;
    onchange: (value: DayValue) => void;
  } = $props();

  const uid = `day-${Math.random().toString(36).slice(2, 9)}`;
  const phone = window.matchMedia?.("(max-width: 700px)").matches ?? false;
  const today = todayIso();
  let button: HTMLButtonElement;
  let box = $state<HTMLElement | null>(null);
  let open = $state(false);
  let place = $state<Place>({ top: 0, left: 0 });
  let month = $state(today.slice(0, 7));
  /** On a phone, the field's own sheet while it's lifted over the day's sheet. */
  let lifted: HTMLElement | null = null;
  /** A framed field's focus ring, `0 0 0 3px var(--focus)` (controls.css), as Select.svelte's. */
  const RING = 3;
  /** How far a phone's day sheet keeps below its field's focus ring. */
  const CLEAR = 8;

  /** The day it is, whichever way it's said. */
  const day = $derived(value ? resolveDay(value, today) : "");
  const from = $derived(rangeStart ? resolveDay(rangeStart, today) : "");
  const until = $derived(rangeEnd ? resolveDay(rangeEnd, today) : "");
  /** The range the month shows: this day and the other end, in order, whichever end this is. */
  const span = $derived.by(() => {
    const other = from || until;
    if (!day || !other || other === day) return { start: day, end: "" };
    return other < day ? { start: other, end: day } : { start: day, end: other };
  });

  /** By its field, wherever that is now. */
  function position() {
    if (phone || !box) return;
    // As a framed field's list opens (Select.svelte, DESIGN.md §7.11): 4 px under the field's
    // focus ring, and out past the field on each side by as much as the days' words are in
    // from the card's edge past the field's own (4 px), so they start on the field's words.
    const at = button.getBoundingClientRect();
    const pad = (el: Element | null) => (el ? parseFloat(getComputedStyle(el).paddingLeft) || 0 : 0);
    const out = pad(box.querySelector(".day-relative")) + pad(box.querySelector(".day-relative .menu-item")) - pad(button);
    const anchor = new DOMRect(at.left - out, at.top - RING, at.width + 2 * out, at.height + 2 * RING);
    place = placeBelow(anchor, { width: box.offsetWidth, height: box.offsetHeight }, false, { from: button });
  }

  async function show() {
    open = true;
    month = (day || from || today).slice(0, 7);
    await tick();
    if (!box) return;
    if (!phone) position();
    else {
      // The sheet comes up from the bottom: the field it picks for stays in sight above it. Its
      // own sheet scrolls it there when it can; a short sheet pinned to the bottom (a pill's
      // rule card) can't, so it's lifted over the day's sheet, as far as it must and no further
      // than the top of the screen.
      const sheetTop = window.innerHeight - (parseFloat(getComputedStyle(box).bottom) || 0) - box.offsetHeight;
      button.style.scrollMarginBottom = `${window.innerHeight - sheetTop + RING + CLEAR}px`;
      button.scrollIntoView({ block: "nearest" });
      const host = button.closest<HTMLElement>(".popover");
      const short = button.getBoundingClientRect().bottom + RING + CLEAR - sheetTop;
      if (host && short > 0) {
        const lift = Math.min(short, Math.max(0, host.getBoundingClientRect().top - visibleTop()));
        host.style.setProperty("--day-lift", `${lift}px`);
        lifted = host;
      }
    }
    (box.querySelector<HTMLElement>('[aria-checked="true"]') ?? box.querySelector<HTMLElement>(".menu-item"))?.focus({ preventScroll: true });
  }

  /** The field's own sheet back down where it was. */
  function lower() {
    lifted?.style.setProperty("--day-lift", "0px");
    lifted = null;
  }

  function hide(refocus = true) {
    lower();
    open = false;
    if (refocus) button.focus();
  }

  $effect(() => {
    if (!open) return;
    const undo = dismissable(() => [button, box], (how) => hide(how === "escape"));
    const leave = phone ? null : stayBy(button, position, () => hide(false));
    return () => {
      leave?.();
      undo();
    };
  });

  // Gone while open (its rule removed, the view changed): its sheet doesn't stay lifted.
  $effect(() => () => lower());

  /** Tab stays in the card while it's open, as in any dialog: past its last control, its first. */
  function trap(e: KeyboardEvent) {
    if (e.key !== "Tab" || !box) return;
    const stops = [...box.querySelectorAll<HTMLElement>('button:not(:disabled), [tabindex="0"]')].filter((el) => el.offsetParent !== null);
    if (!stops.length) return;
    const first = stops[0]!;
    const last = stops.at(-1)!;
    if (e.shiftKey && (document.activeElement === first || !box.contains(document.activeElement))) (e.preventDefault(), last.focus());
    else if (!e.shiftKey && document.activeElement === last) (e.preventDefault(), first.focus());
  }

  function pick(v: DayValue) {
    hide();
    onchange(v);
  }

  /** Up and Down move through the days counted from today; Tab goes on to the month. */
  function listKey(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = [...(box?.querySelectorAll<HTMLElement>(".day-relative .menu-item") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    e.preventDefault();
    rows[(at + (e.key === "ArrowDown" ? 1 : rows.length - 1)) % rows.length]?.focus();
  }

  const relative = (r: RelativeDay) => value?.type === "relative" && value.value === r;
</script>

<button
  bind:this={button}
  type="button"
  class="select framed day-field"
  class:unset={!value}
  class:compact
  title={value ? dayLabel(value) : undefined}
  aria-haspopup="dialog"
  aria-expanded={open}
  aria-controls={open ? uid : undefined}
  aria-label={label}
  data-autofocus={autofocus ? true : undefined}
  onclick={() => (open ? hide() : show())}
>
  {#if !compact}<Icon name="calendar" size={14} />{/if}
  <span class="select-value">{value ? dayLabel(value) : placeholder}</span>
  {#if !compact}<span class="select-chevron"><Icon name="chevron-down" size={14} /></span>{/if}
</button>

{#if open}
  <div class="portal-home" hidden>
    {#if phone}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div use:portal class="sheet-backdrop pick-backdrop" onclick={() => hide()}></div>
    {/if}
    <div
      use:portal
      bind:this={box}
      id={uid}
      class="popover day-choice"
      onkeydown={trap}
      class:day-sheet={phone}
      role="dialog"
      aria-label={label}
      tabindex="-1"
      style:top={phone ? null : `${place.top}px`}
      style:left={phone ? null : `${place.left}px`}
    >
      <!-- On a phone's sheet, which covers the field: what it picks for. -->
      <div class="day-sheet-head" aria-hidden="true">{heading ?? label}</div>
      <div class="day-relative" role="radiogroup" tabindex="-1" aria-label={t("Relative to today")} onkeydown={listKey}>
        {#each RELATIVE_DAYS as r (r)}
          <button type="button" class="menu-item" role="radio" aria-checked={relative(r)} onclick={() => pick({ type: "relative", value: r })}>
            <span class="menu-item-label">{relativeLabel(r)}</span>
            {#if relative(r)}<span class="menu-item-check"><Icon name="check" size={14} /></span>{/if}
          </button>
        {/each}
      </div>
      <div class="day-exact">
        <MonthGrid bind:month start={span.start} end={span.end} onpick={(d) => pick({ type: "date", value: d })} />
      </div>
      <p class="day-note">{t("A day counted from today moves with the calendar.")}</p>
    </div>
  </div>
{/if}
