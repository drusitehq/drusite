<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The options of a select, multi-select or status in its property's form, a database's
  (PropertyForm) and a page's (Properties): each one's colour, name and (a status's) group, and
  their order, dragged by a handle anywhere in the list or moved with its arrow keys. Two of one
  name, or one without, are said under the list, and `problem` tells the form to wait.
-->
<script lang="ts">
  import { tick } from "svelte";

  import type { SelectOption } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import { type Drop, draggable } from "./drag";
  import { COLORS, colorName, shortId } from "./util";

  let {
    options = $bindable(),
    problem = $bindable(false),
    status,
    onedit,
    note = null,
  }: {
    options: SelectOption[];
    /** A name is missing, or there twice. */
    problem?: boolean;
    /** A status's: each is in a group, and one always stays. */
    status: boolean;
    /** Something was changed here. */
    onedit?: () => void;
    /** Said under the list. */
    note?: string | null;
  } = $props();

  const COLOR_OPTIONS = COLORS.map((c) => ({ value: c, label: colorName(c), swatch: `tag-${c}` }));
  const STATUS_GROUPS = [
    { value: "toDo" as const, label: t("To-do") },
    { value: "inProgress" as const, label: t("In progress") },
    { value: "complete" as const, label: t("Complete") },
  ];

  /** Puts an option at place `to` among the others: anywhere, whatever a status's group. */
  function moveOption(id: string, to: number) {
    const o = options.find((x) => x.id === id);
    if (!o) return;
    const rest = options.filter((x) => x.id !== id);
    rest.splice(Math.max(0, Math.min(to, rest.length)), 0, o);
    options = rest;
    onedit?.();
  }

  function dropOption(id: string, drop: Drop) {
    const rest = options.filter((x) => x.id !== id);
    const before = drop.before ? rest.findIndex((x) => x.id === drop.before) : -1;
    moveOption(id, before < 0 ? rest.length : before);
  }

  /** The arrow keys on an option's handle move it a place, and the keyboard stays on it. */
  async function handleKey(e: KeyboardEvent, id: string) {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    const i = options.findIndex((x) => x.id === id);
    moveOption(id, e.key === "ArrowUp" ? i - 1 : i + 1);
    await tick();
    optionList?.querySelector<HTMLElement>(`[data-card="${id}"] .option-handle`)?.focus();
  }

  const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();
  /** What's wrong with an option's name, by its ID: blank, or the same as one before it. */
  const problems = $derived.by(() => {
    const out = new Map<string, "blank" | "same">();
    options.forEach((o, i) => {
      if (!o.name.trim()) out.set(o.id, "blank");
      else if (options.slice(0, i).some((x) => same(x.name, o.name))) out.set(o.id, "same");
    });
    return out;
  });
  $effect(() => {
    problem = problems.size > 0;
  });

  let optionList = $state<HTMLElement | null>(null);
  /** Puts the keyboard in an option's name, all of it selected to be typed over. */
  async function focusOption(i: number) {
    await tick();
    const field = optionList?.querySelectorAll<HTMLInputElement>(".option-edit .input")[i];
    field?.focus();
    field?.select();
  }

  function addOption() {
    // "Option 3", or the next number no option has.
    let n = options.length + 1;
    while (options.some((o) => same(o.name, t("Option {n}", { n })))) n++;
    const o: SelectOption = {
      id: shortId(),
      name: t("Option {n}", { n }),
      color: COLORS[(options.length + 1) % COLORS.length]!,
      group: status ? "toDo" : null,
      // After the last one: a count would repeat a position once one has been removed.
      position: Math.max(-1, ...options.map((x) => x.position)) + 1,
    };
    options = [...options, o];
    onedit?.();
    void focusOption(options.length - 1);
  }

  /** Enter in an option's name goes on to the next one (a new one after the last) rather than
   *  saving the whole form, as a list is typed. */
  function optionKey(e: KeyboardEvent, i: number) {
    if (e.key !== "Enter" || e.isComposing) return;
    e.preventDefault();
    if (i === options.length - 1) addOption();
    else void focusOption(i + 1);
  }
</script>

<div class="prop-section" bind:this={optionList} data-drop="options">
  <div class="prop-section-label">{t("Options")}</div>
  {#each options as o, i (o.id)}
    <div class="option-edit" class:status data-card={o.id}>
      <button
        type="button"
        class="icon-btn option-handle"
        aria-label={t("Move {name}", { name: o.name })}
        title={t("Drag to move")}
        aria-keyshortcuts="ArrowUp ArrowDown"
        use:draggable={{ id: o.id, ondrop: dropOption, source: () => optionList?.querySelector<HTMLElement>(`[data-card="${o.id}"]`) ?? null, label: o.name, place: true, home: true }}
        onkeydown={(e) => handleKey(e, o.id)}><Icon name="grip-vertical" size={14} /></button
      >
      <span class="option-colour">
        <Select label={t("Colour of {name}", { name: o.name })} value={o.color} options={COLOR_OPTIONS} onchange={(c) => (options[i]!.color = c)} />
      </span>
      <input
        class="input"
        aria-label={t("Option name")}
        aria-invalid={problems.has(o.id) ? true : undefined}
        bind:value={options[i]!.name}
        oninput={() => onedit?.()}
        onkeydown={(e) => optionKey(e, i)}
      />
      {#if status}
        <Select boxed label={t("Group of {name}", { name: o.name })} value={o.group ?? "toDo"} options={STATUS_GROUPS} onchange={(g) => (options[i]!.group = g)} />
      {/if}
      <!-- A status always has an option to be: its last one stays. -->
      <button
        type="button"
        class="icon-btn"
        aria-label={t("Remove {name}", { name: o.name })}
        title={t("Remove")}
        disabled={status && options.length === 1}
        onclick={() => {
          options = options.filter((x) => x.id !== o.id);
          onedit?.();
        }}
      >
        <Icon name="x" size={14} />
      </button>
    </div>
  {/each}
  <button type="button" class="menu-item prop-add-row" onclick={addOption}><Icon name="plus" />{t("Add an option")}</button>
  {#if [...problems.values()].includes("blank")}
    <p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Give every option a name.")}</p>
  {:else if problems.size}
    <p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Two options have the same name.")}</p>
  {/if}
  {#if note}<p class="prop-form-note">{note}</p>{/if}
</div>
