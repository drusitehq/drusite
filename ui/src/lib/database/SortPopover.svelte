<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A view's sorts, as Notion's: each a property and a direction, the first deciding and the next
  breaking its ties, moved up and down to say which comes first; then "Add a sort" (a property
  not sorted by yet) and "Delete sort". Every change is saved as it's made.
-->
<script lang="ts">
  import type { PropertyDef, ViewSort } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import PickList from "../ui/PickList.svelte";
  import Popover from "../ui/Popover.svelte";
  import Select from "../ui/Select.svelte";
  import { kindIcon } from "./util";

  let {
    sorts,
    properties,
    anchor,
    align = "start",
    onchange,
    onclose,
  }: {
    sorts: ViewSort[];
    properties: PropertyDef[];
    anchor: HTMLElement;
    align?: "start" | "end";
    onchange: (sorts: ViewSort[]) => void;
    onclose: () => void;
  } = $props();

  let adding = $state<HTMLElement | null>(null);
  const unused = $derived(properties.filter((p) => !sorts.some((s) => s.property === p.id)));
  /** A sort's property can become any not sorted by already, or stay what it is. */
  const choices = (own: string) =>
    properties.filter((p) => p.id === own || !sorts.some((s) => s.property === p.id)).map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) }));

  const set = (i: number, change: Partial<ViewSort>) => onchange(sorts.map((s, j) => (j === i ? { ...s, ...change } : s)));
  function move(i: number, by: number) {
    const j = i + by;
    if (j < 0 || j >= sorts.length) return;
    const list = [...sorts];
    [list[i], list[j]] = [list[j]!, list[i]!];
    onchange(list);
  }
  const name = (id: string) => properties.find((p) => p.id === id)?.name ?? "";
</script>

<Popover {anchor} label={t("Sort")} {onclose} width={sorts.length > 1 ? 440 : 380} {align} heading>
  <div class="rules">
    {#each sorts as s, i (s.property)}
      <div class="sort-row" class:ordered={sorts.length > 1} role="group" aria-label={t("Sort by {name}", { name: name(s.property) })}>
        {#if sorts.length > 1}
          <div class="sort-move">
            <button class="icon-btn" aria-label={t("Move {name} up", { name: name(s.property) })} disabled={i === 0} onclick={() => move(i, -1)}><Icon name="arrow-up" size={14} /></button>
            <button class="icon-btn" aria-label={t("Move {name} down", { name: name(s.property) })} disabled={i === sorts.length - 1} onclick={() => move(i, 1)}><Icon name="arrow-down" size={14} /></button>
          </div>
        {/if}
        <Select framed label={t("Sort by")} placeholder={t("A deleted property")} value={s.property} options={choices(s.property)} onchange={(property) => set(i, { property })} />
        <Select
          framed
          label={t("Direction")}
          value={s.descending ? "desc" : "asc"}
          options={[
            { value: "asc", label: t("Ascending"), icon: "arrow-up" },
            { value: "desc", label: t("Descending"), icon: "arrow-down" },
          ]}
          onchange={(d) => set(i, { descending: d === "desc" })}
        />
        <button class="icon-btn rule-remove" aria-label={t("Remove sort")} onclick={() => onchange(sorts.filter((_, j) => j !== i))}><Icon name="x" size={14} /></button>
      </div>
    {:else}
      <p class="rules-empty">{t("No sorts yet. Rows are in the order you put them in.")}</p>
    {/each}
  </div>
  <div class="rules-foot">
    {#if unused.length}
      <button class="menu-item prop-add-row" aria-haspopup="dialog" aria-expanded={!!adding} data-autofocus={sorts.length === 0 ? true : undefined} onclick={(e) => (adding = e.currentTarget)}>
        <Icon name="plus" size={14} /><span class="menu-item-label">{t("Add a sort")}</span>
      </button>
    {/if}
    {#if sorts.length}
      <button class="menu-item prop-add-row" onclick={() => (onchange([]), onclose())}><Icon name="trash-2" size={14} /><span class="menu-item-label">{t("Delete sort")}</span></button>
    {/if}
  </div>
</Popover>

{#if adding}
  <PickList
    anchor={adding}
    label={t("Sort by")}
    searchLabel={t("Sort by")}
    groups={[{ options: unused.map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) })) }]}
    value=""
    onpick={(id) => onchange([...sorts, { property: id, descending: false }])}
    onclose={() => (adding = null)}
  />
{/if}
