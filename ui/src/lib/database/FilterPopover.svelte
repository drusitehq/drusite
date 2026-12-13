<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A view's filter, as Notion's: its rules one under another, the first after "Where" and the
  rest after "And" or "Or" (chosen on the second, the same for all), then "Add a filter", which
  asks for the property first so nothing is filtered before a rule says what by, and "Delete
  filter". Opened from a rule's pill instead (`only`), it's that one rule: its condition and its
  value. Every change is saved as it's made; every device sees it.
-->
<script lang="ts">
  import type { Filter } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import PickList from "../ui/PickList.svelte";
  import Popover from "../ui/Popover.svelte";
  import Select from "../ui/Select.svelte";
  import FilterRule from "./FilterRule.svelte";
  import { type FilterContext, type Rule, filterOf, newRule, rulesOf } from "./filters";
  import { kindIcon } from "./util";

  let {
    filter,
    ctx,
    anchor,
    only = null,
    align = "start",
    onchange,
    onclose,
  }: {
    filter: Filter | null;
    ctx: FilterContext;
    anchor: HTMLElement;
    /** The one rule to show, by its place in the list; the whole list when none. */
    only?: number | null;
    align?: "start" | "end";
    onchange: (filter: Filter | null) => void;
    onclose: () => void;
  } = $props();

  const rules = $derived(rulesOf(filter));
  let adding = $state<HTMLElement | null>(null);

  const save = (list: Rule[], join = rules.join) => onchange(filterOf({ join, rules: list }));
  const set = (i: number, rule: Rule) => save(rules.rules.map((r, j) => (j === i ? rule : r)));
  function remove(i: number) {
    save(rules.rules.filter((_, j) => j !== i));
    if (only !== null) onclose();
  }
  function add(id: string) {
    const p = ctx.property(id);
    if (p) save([...rules.rules, newRule(p, ctx.kind(p))]);
  }

  /** What a rule is about, to know it again where it's moved to: its property, and how many
   *  rules before it are on the same one. */
  const keyOf = (list: Rule[], i: number) => {
    // Its property, whatever its condition: changing "Is" to "Is between" is the same rule.
    const about = (r: Rule) => (r.type === "group" ? "group" : `property:${r.property}`);
    const a = about(list[i]!);
    return `${a}#${list.slice(0, i).filter((r) => about(r) === a).length}`;
  };
  const keys = $derived(rules.rules.map((_, i) => keyOf(rules.rules, i)));

  // The rule a pill opened, known by what it's about rather than its place: a rule removed
  // before it (on another device) moves it up, and the card stays on it.
  // svelte-ignore state_referenced_locally
  const opened = only === null ? null : (rules.rules[only] ? keyOf(rules.rules, only) : null);
  const at = $derived(opened === null ? -1 : keys.indexOf(opened));
  const shown = $derived(at < 0 ? null : rules.rules[at]);
  // The rule is gone (removed on another device): nothing to show.
  $effect(() => {
    if (only !== null && !shown) onclose();
  });
</script>

{#if only !== null}
  {#if shown}
    <Popover {anchor} label={t("Filter")} {onclose} width={shown.type === "group" ? 340 : shown.type === "between" ? 340 : 300} heading>
      <FilterRule rule={shown} {ctx} card onchange={(r) => set(at, r)} onremove={() => remove(at)} />
    </Popover>
  {/if}
{:else}
  <Popover {anchor} label={t("Filter")} {onclose} width={680} {align} heading>
    <div class="rules">
      <!-- Keyed by what each rule is about, so a field being typed in stays with its rule when
           one before it goes. -->
      {#each rules.rules as rule, i (keys[i])}
        <FilterRule {rule} {ctx} onchange={(r) => set(i, r)} onremove={() => remove(i)}>
          {#snippet lead()}
            {#if i === 0}
              <span class="rule-join">{t("Where")}</span>
            {:else if i === 1}
              <Select
                framed
                label={t("How the rules combine")}
                value={rules.join}
                options={[
                  { value: "and", label: t("And") },
                  { value: "or", label: t("Or") },
                ]}
                onchange={(join) => save(rules.rules, join)}
              />
            {:else}
              <span class="rule-join">{rules.join === "and" ? t("And") : t("Or")}</span>
            {/if}
          {/snippet}
        </FilterRule>
      {:else}
        <p class="rules-empty">{t("No filters yet. Add one to show only the rows that match.")}</p>
      {/each}
    </div>
    <div class="rules-foot">
      <button class="menu-item prop-add-row" aria-haspopup="dialog" aria-expanded={!!adding} data-autofocus={rules.rules.length === 0 ? true : undefined} onclick={(e) => (adding = e.currentTarget)}>
        <Icon name="plus" size={14} /><span class="menu-item-label">{t("Add a filter")}</span>
      </button>
      {#if rules.rules.length}
        <button class="menu-item prop-add-row" onclick={() => (onchange(null), onclose())}><Icon name="trash-2" size={14} /><span class="menu-item-label">{t("Delete filter")}</span></button>
      {/if}
    </div>
  </Popover>
{/if}

{#if adding}
  <PickList
    anchor={adding}
    label={t("Filter by")}
    searchLabel={t("Filter by")}
    groups={[{ options: ctx.properties.map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) })) }]}
    value=""
    onpick={add}
    onclose={() => (adding = null)}
  />
{/if}
