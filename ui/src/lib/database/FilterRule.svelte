<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  One rule of a view's filter: its property, its condition, and the value the condition
  compares with, each a field of the same height and frame. The value's field is the property's
  type's: a choice with its colour for a select, a person for a person, a day for a date (two for
  "is between"), a row for a relation, Checked or Unchecked, or what's typed (applied a moment
  after the typing stops, or on Enter).

  As a row of the filter's list (`lead` is its "Where", "And" or "Or"), or on its own under a
  pill (`card`): the property's name and the condition on one line, the value under them.
-->
<script lang="ts">
  import type { Snippet } from "svelte";

  import type { FilterOp, FilterValue } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import DayField from "./DayField.svelte";
  import { type FilterContext, ME, type Rule, type RuleOp, SPANS, STATUS_GROUPS, newRule, opsFor, ruleOp, spanLabel, statusGroupLabel, takesNoValue, withOp } from "./filters";
  import { kindIcon } from "./util";

  let {
    rule,
    ctx,
    card = false,
    lead,
    onchange,
    onremove,
  }: {
    rule: Rule;
    ctx: FilterContext;
    card?: boolean;
    lead?: Snippet;
    onchange: (rule: Rule) => void;
    onremove: () => void;
  } = $props();

  const prop = $derived(rule.type === "group" ? undefined : ctx.property(rule.property));
  /** How the property is filtered. A formula or rollup is filtered as what it gives; when no row
   *  can say (the filter hides them all), the rule's own value does. */
  const kind = $derived.by(() => {
    const k = ctx.kind(prop);
    if (rule.type !== "condition" || (prop?.kind.type !== "formula" && prop?.kind.type !== "rollup") || k !== "text") return k;
    const v = rule.value?.type;
    return v === "number" ? "number" : v === "date" || v === "relative" ? "date" : v === "checkbox" ? "checkbox" : k;
  });
  const op = $derived(ruleOp(rule));
  const ops = $derived(opsFor(kind));

  const propertyOptions = $derived(ctx.properties.map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) })));

  function setProperty(id: string) {
    const p = ctx.property(id);
    if (p) onchange(newRule(p, ctx.kind(p)));
  }

  const setValue = (value: FilterValue | null) => rule.type === "condition" && onchange({ ...rule, value });

  // ---- What's typed: applied a moment after the typing stops, or on Enter ----
  const typedValue = () => (rule.type === "condition" && rule.value && (rule.value.type === "text" || rule.value.type === "number") ? String(rule.value.value) : "");
  // svelte-ignore state_referenced_locally
  let text = $state(typedValue());
  let timer: ReturnType<typeof setTimeout> | undefined;
  let field = $state<HTMLInputElement | null>(null);
  $effect(() => {
    // Another rule's field took this one's place, or the value changed elsewhere: show it,
    // unless it's being typed in.
    const now = typedValue();
    if (document.activeElement !== field) text = now;
  });
  function commit() {
    clearTimeout(timer);
    waiting = false;
    if (rule.type !== "condition") return;
    // Nothing typed since the value was shown: leaving the field changes nothing.
    if (text === typedValue()) return;
    if (kind === "number") {
      const n = Number(text.trim().replace(",", "."));
      const value: FilterValue | null = text.trim() !== "" && Number.isFinite(n) ? { type: "number", value: n } : null;
      if (JSON.stringify(value) !== JSON.stringify(rule.value)) setValue(value);
    } else if (rule.value?.type !== "text" || rule.value.value !== text) setValue({ type: "text", value: text });
  }
  function typed() {
    clearTimeout(timer);
    waiting = true;
    timer = setTimeout(commit, 250);
  }
  // What was typed when the popover closes on it (a click outside, Escape) still counts.
  let waiting = false;
  $effect(() => () => {
    clearTimeout(timer);
    if (waiting) commit();
  });

  // ---- Choices ----
  const optionChoices = $derived.by(() => {
    if (!prop) return [];
    const list: { value: string; label: string; swatch?: string; icon?: "circle-dot" | "loader-circle" | "circle-check"; group?: string }[] = [];
    if (prop.kind.type === "status") {
      // A status filter can name a whole group, then any one status.
      const used = STATUS_GROUPS.filter((g) => prop.options.some((o) => o.group === g));
      // A group's lead is its kind of progress, so its name starts where the statuses' do.
      const GROUP_ICON = { toDo: "circle-dot", inProgress: "loader-circle", complete: "circle-check" } as const;
      used.forEach((g, i) => list.push({ value: g, label: statusGroupLabel(g), icon: GROUP_ICON[g], group: i === 0 ? t("Groups") : undefined }));
      prop.options.forEach((o, i) => list.push({ value: o.id, label: o.name, swatch: `tag-${o.color}`, group: i === 0 ? t("Statuses") : undefined }));
      return list;
    }
    return prop.options.map((o) => ({ value: o.id, label: o.name, swatch: `tag-${o.color}` }));
  });

  const initial = (name: string) => (name.trim()[0] ?? "?").toUpperCase();
  const idValue = $derived(rule.type === "condition" && rule.value?.type === "id" ? rule.value.value : "");
  const personChoices = $derived.by(() => {
    const people = ctx.people.map((c) => ({
      value: c.person.id,
      label: c.person.name || c.person.email || c.person.id,
      keywords: c.person.email ?? "",
      avatar: initial(c.person.name || c.person.email || c.person.id),
      hint: c.you ? t("(you)") : c.person.agent ? t("Agent") : undefined,
    }));
    // "Me" first: whoever is looking at the view, so "my tasks" is each person's own.
    const list: { value: string; label: string; keywords: string; avatar?: string; icon?: "user"; hint?: string; group?: string }[] = [{ value: ME, label: t("Me"), keywords: "", icon: "user", hint: t("whoever is looking") }, ...people.map((p, i) => (i === 0 ? { ...p, group: t("People") } : p))];
    // Someone the rule names who isn't offered any more (they lost access): still shown.
    if (idValue && !list.some((x) => x.value.toLowerCase() === idValue.toLowerCase())) list.push({ value: idValue, label: idValue, keywords: "", avatar: initial(idValue), hint: undefined });
    return list;
  });
  /** The person chosen, as the list spells their ID (emails differ only in case). */
  const personValue = $derived(personChoices.find((x) => x.value.toLowerCase() === idValue.toLowerCase())?.value ?? "");

  const rowChoices = $derived.by(() => {
    if (prop?.kind.type !== "relation") return [];
    const list = ctx.rows(prop.kind.database).map((r) => ({ value: r.id, label: r.title || t("Untitled"), icon: "file-text" as const }));
    if (idValue && !list.some((x) => x.value === idValue)) list.push({ value: idValue, label: ctx.page(idValue) || t("Untitled"), icon: "file-text" as const });
    return list;
  });
</script>

<!-- A value's picker is named for its property ("Status"): a phone's sheet of its choices is
     headed with that, as a property's editor is. -->
{#snippet value()}
  {#if rule.type === "between"}
    <div class="rule-range">
      <DayField compact autofocus={card} value={rule.from} label={t("From")} heading={t("{name}: {value}", { name: prop?.name ?? "", value: t("From") })} placeholder={t("From")} rangeEnd={rule.to} onchange={(from) => onchange({ ...rule, from })} />
      <span class="rule-range-to" aria-hidden="true">→</span>
      <DayField compact value={rule.to} label={t("To")} heading={t("{name}: {value}", { name: prop?.name ?? "", value: t("To") })} placeholder={t("To")} rangeStart={rule.from} onchange={(to) => onchange({ ...rule, to })} />
    </div>
  {:else if rule.type === "condition" && op === "within"}
    <Select framed autofocus={card} label={t("Span")} value={rule.op} options={SPANS.map((s) => ({ value: s, label: spanLabel(s) }))} onchange={(s: FilterOp) => onchange({ ...rule, op: s, value: null })} />
  {:else if rule.type === "condition" && !takesNoValue(rule.op)}
    {#if kind === "option" || kind === "options"}
      <Select framed autofocus={card} label={prop?.name || t("Option")} placeholder={t("Choose an option")} value={idValue} options={optionChoices} search={optionChoices.length > 8 ? t("Search options…") : undefined} onchange={(id) => setValue({ type: "id", value: id })} />
    {:else if kind === "person" || kind === "people"}
      <Select framed autofocus={card} label={prop?.name || t("Person")} placeholder={t("Choose a person")} value={personValue} options={personChoices} search={personChoices.length > 9 ? t("Search for a person…") : undefined} onchange={(id) => setValue({ type: "id", value: id })} />
    {:else if kind === "relation"}
      <Select framed autofocus={card} label={prop?.name || t("Page")} placeholder={t("Choose a page")} value={idValue} options={rowChoices} search={rowChoices.length > 8 ? t("Search for a page…") : undefined} onchange={(id) => setValue({ type: "id", value: id })} />
    {:else if kind === "checkbox"}
      <Select
        framed
        autofocus={card}
        label={prop?.name || t("Value")}
        value={rule.value?.type === "checkbox" && !rule.value.value ? "no" : "yes"}
        options={[
          { value: "yes", label: t("Checked") },
          { value: "no", label: t("Unchecked") },
        ]}
        onchange={(x) => setValue({ type: "checkbox", value: x === "yes" })}
      />
    {:else if kind === "date"}
      <DayField autofocus={card} value={rule.value?.type === "date" || rule.value?.type === "relative" ? rule.value : null} label={t("Day")} heading={prop?.name} onchange={setValue} />
    {:else}
      <input
        bind:this={field}
        class="input rule-input"
        aria-label={t("Value")}
        placeholder={kind === "number" ? t("A number") : t("Type a value…")}
        inputmode={kind === "number" ? "decimal" : undefined}
        autocomplete="off"
        autocorrect="off"
        autocapitalize="off"
        spellcheck="false"
        data-autofocus={card ? true : undefined}
        bind:value={text}
        oninput={typed}
        onblur={commit}
        onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), commit())}
      />
    {/if}
  {/if}
{/snippet}

{#if rule.type === "group"}
  <div class="rule-row rule-group" role="group" aria-label={t("Advanced filter")}>
    {#if lead}<div class="rule-lead">{@render lead()}</div>{/if}
    <p class="rule-group-note"><Icon name="list-filter" size={14} />{t("A group of conditions, from Notion or an agent. It still applies.")}</p>
    <button class="icon-btn rule-remove" aria-label={t("Remove filter")} onclick={onremove}><Icon name="x" size={14} /></button>
  </div>
{:else if card}
  <div class="rule-card" role="group" aria-label={t("Filter on {name}", { name: prop?.name ?? "" })}>
    <div class="rule-card-head">
      <span class="rule-card-name">{#if prop}<Icon name={kindIcon(prop.kind)} size={14} />{/if}<span>{prop?.name ?? t("A deleted property")}</span></span>
      {#if prop}<Select label={t("Condition")} value={op} options={ops} onchange={(o: RuleOp) => onchange(withOp(rule, o, kind))} />{/if}
      <span class="spacer"></span>
      <button class="icon-btn rule-remove" aria-label={t("Remove filter")} title={t("Remove filter")} onclick={onremove}><Icon name="trash-2" size={14} /></button>
    </div>
    {#if prop}{@render value()}{/if}
  </div>
{:else}
  <div class="rule-row" class:no-value={!prop || (rule.type === "condition" && takesNoValue(rule.op))} role="group" aria-label={t("Filter on {name}", { name: prop?.name ?? "" })}>
    {#if lead}<div class="rule-lead">{@render lead()}</div>{/if}
    <div class="rule-property"><Select framed label={t("Property")} placeholder={t("A deleted property")} value={rule.property} options={propertyOptions} search={propertyOptions.length > 8 ? t("Search properties…") : undefined} onchange={setProperty} /></div>
    {#if prop}
      <div class="rule-op"><Select framed label={t("Condition")} value={op} options={ops} onchange={(o: RuleOp) => onchange(withOp(rule, o, kind))} /></div>
      <div class="rule-value">{@render value()}</div>
    {/if}
    <button class="icon-btn rule-remove" aria-label={t("Remove filter")} onclick={onremove}><Icon name="x" size={14} /></button>
  </div>
{/if}
