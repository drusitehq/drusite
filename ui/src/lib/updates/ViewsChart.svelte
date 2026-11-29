<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Views per day (per week over a year): bars from one baseline, members' views in the accent,
     the public link's stacked above in the second chart colour with a 2 px gap. Hovering or
     tapping a bar shows its day and counts; a table carries the same numbers for screen
     readers. -->
<script lang="ts">
  let { days, range }: { days: { day: string; members: number; public: number }[]; range: number } = $props();

  interface Bar {
    label: string;
    members: number;
    public: number;
  }

  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  const iso = (d: Date) => d.toISOString().slice(0, 10);
  const short = (d: Date) => `${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]}`;

  /** Every day in the range (weeks over a year), zero where nothing was counted. */
  const bars = $derived.by((): Bar[] => {
    const byDay = new Map(days.map((d) => [d.day, d]));
    const today = new Date();
    const out: Bar[] = [];
    const step = range > 90 ? 7 : 1;
    for (let back = range - 1; back >= 0; back -= step) {
      let members = 0;
      let pub = 0;
      let first: Date | null = null;
      for (let k = 0; k < step && back - k >= 0; k++) {
        const d = new Date(Date.UTC(today.getUTCFullYear(), today.getUTCMonth(), today.getUTCDate() - (back - k)));
        first ??= d;
        const row = byDay.get(iso(d));
        members += row?.members ?? 0;
        pub += row?.public ?? 0;
      }
      out.push({ label: step === 7 ? `Week of ${short(first!)}` : short(first!), members, public: pub });
    }
    return out;
  });

  const W = 360;
  const H = 140;
  const PAD = { top: 8, bottom: 20, left: 24 };
  const max = $derived(Math.max(1, ...bars.map((b) => b.members + b.public)));
  const slot = $derived((W - PAD.left) / bars.length);
  const thick = $derived(Math.min(24, Math.max(2, slot - 2)));
  const y = (v: number) => ((H - PAD.top - PAD.bottom) * v) / max;
  const hasPublic = $derived(bars.some((b) => b.public > 0));

  let hover = $state<number | null>(null);

  /** A bar with a 4 px rounded top and a square foot. */
  function bar(x: number, base: number, h: number): string {
    if (h <= 0) return "";
    const r = Math.min(4, h, thick / 2);
    return `M${x},${base} v${-(h - r)} a${r},${r} 0 0 1 ${r},${-r} h${thick - 2 * r} a${r},${r} 0 0 1 ${r},${r} v${h - r} z`;
  }
</script>

<div class="views-chart">
  {#if hasPublic}
    <div class="chart-legend" aria-hidden="true">
      <span><i class="swatch members"></i>People in the workspace</span>
      <span><i class="swatch public"></i>Public link</span>
    </div>
  {/if}
  <svg viewBox="0 0 {W} {H}" role="img" aria-label="Views per {range > 90 ? 'week' : 'day'}">
    <line class="chart-axis" x1={PAD.left} x2={W} y1={H - PAD.bottom} y2={H - PAD.bottom} />
    <text class="chart-tick" x={PAD.left - 6} y={PAD.top + 4} text-anchor="end">{max}</text>
    <text class="chart-tick" x={PAD.left - 6} y={H - PAD.bottom} text-anchor="end">0</text>
    {#each bars as b, i (i)}
      {@const x = PAD.left + i * slot + (slot - thick) / 2}
      {@const base = H - PAD.bottom}
      {@const hm = y(b.members)}
      {@const hp = y(b.public)}
      {#if b.members > 0}<path class="chart-bar members" d={bar(x, base, hm)} />{/if}
      {#if b.public > 0}<path class="chart-bar public" d={bar(x, base - hm - (b.members > 0 ? 2 : 0), hp)} />{/if}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <rect
        class="chart-hit"
        x={PAD.left + i * slot}
        y={PAD.top}
        width={slot}
        height={H - PAD.top - PAD.bottom}
        onpointerenter={() => (hover = i)}
        onpointerleave={() => (hover = null)}
        onpointerdown={() => (hover = i)}
      />
    {/each}
    <text class="chart-tick" x={PAD.left} y={H - 4}>{bars[0]?.label}</text>
    <text class="chart-tick" x={W} y={H - 4} text-anchor="end">{bars[bars.length - 1]?.label}</text>
  </svg>
  {#if hover !== null && bars[hover]}
    {@const b = bars[hover]!}
    <div class="chart-tip" role="status" style:left="{((PAD.left + hover * slot + slot / 2) / W) * 100}%">
      <strong>{b.label}</strong>
      <span>{b.members} {b.members === 1 ? "view" : "views"}</span>
      {#if b.public > 0}<span>{b.public} through the public link</span>{/if}
    </div>
  {/if}
  <table class="visually-hidden">
    <caption>Views</caption>
    <thead><tr><th>{range > 90 ? "Week" : "Day"}</th><th>People in the workspace</th><th>Public link</th></tr></thead>
    <tbody>
      {#each bars.filter((b) => b.members + b.public > 0) as b (b.label)}
        <tr><td>{b.label}</td><td>{b.members}</td><td>{b.public}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
