<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Adding or changing a property: its name and type (PropertyHead), then what the type needs, in a
  section of its own (options, their colours and their order, dragged by a handle or moved with
  its arrow keys; a status's kept by group, as a board shows them, a number format, the database a relation points
  at and whether it's two-way, a rollup's relation, property and function, a formula, checked as
  it's typed, an ID's prefix), then Delete property, and Cancel and Save. Nothing changes until
  Save: a column's "Wrap content" waits for it with the rest. What can't be saved (two options of
  one name, a name another property has, a rollup with no relation) is said where it is, and Save
  waits for it to be put right.
-->
<script lang="ts">
  import { onMount, tick } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { FormulaCheck, PageInfo, PropertyDef, Schema, SelectOption } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import { type Drop, draggable } from "./drag";
  import PropertyHead from "./PropertyHead.svelte";
  import { COLORS, kindList, KINDS, NUMBER_FORMATS, type KindName, keyboardReturn, kindIcon, kindLabel, newKind, rollupsFor, shortId, statusDefaults } from "./util";

  let {
    client,
    schema,
    prop = null,
    anchor,
    databases,
    onclose,
    onerror,
    onsaved,
    wrap,
    onwrap,
  }: {
    client: CoreClient;
    schema: Schema;
    /** The property to change; none to add one. */
    prop?: PropertyDef | null;
    anchor: HTMLElement;
    /** Every database, for a relation's target. */
    databases: PageInfo[];
    onclose: () => void;
    onerror: (e: unknown) => void;
    onsaved?: (schema: Schema) => void;
    /** Opened from a table's column: whether that column wraps its long cells (Notion's "Wrap
     *  content", in the column's menu). It's the view's, and saved with the rest, on Save. */
    wrap?: boolean;
    onwrap?: (on: boolean) => void;
  } = $props();
  // svelte-ignore state_referenced_locally
  let wrapping = $state(!!wrap);

  // svelte-ignore state_referenced_locally
  const start: PropertyDef = prop
    ? structuredClone($state.snapshot(prop))
    : {
        id: shortId(),
        name: "",
        kind: { type: "text" },
        options: [],
        position: Math.max(0, ...schema.properties.map((p) => p.position)) + 1,
        description: null,
      };
  let def = $state<PropertyDef>(start);
  // svelte-ignore state_referenced_locally
  const isNew = !prop;
  /** A relation that isn't one yet (a new property, or one of another type being made one): its
   *  database and whether it's two-way can still be chosen. Once saved, they're fixed. */
  // svelte-ignore state_referenced_locally
  const freshRelation = prop?.kind.type !== "relation";
  let twoWay = $state(true);
  // svelte-ignore state_referenced_locally
  let twinName = $state(schema.title || t("Related"));
  let check = $state<FormulaCheck | null>(null);
  let confirmDelete = $state(false);

  const uid = `prop-${shortId()}`;

  // The keyboard goes back to what the form was opened from when a key closed it.
  // svelte-ignore state_referenced_locally
  const focus = keyboardReturn(anchor);
  onMount(() => focus.watch());
  function close() {
    onclose();
    focus.back();
  }

  /** Wider for what needs it: a formula, and a status's options with their groups. */
  const width = (type: PropertyDef["kind"]["type"]) => (type === "formula" ? 380 : type === "status" ? 360 : 320);

  const COLOR_NAMES: Record<(typeof COLORS)[number], string> = {
    default: t("Default"),
    gray: t("Gray"),
    brown: t("Brown"),
    orange: t("Orange"),
    yellow: t("Yellow"),
    green: t("Green"),
    blue: t("Blue"),
    purple: t("Purple"),
    pink: t("Pink"),
    red: t("Red"),
  };
  const COLOR_OPTIONS = COLORS.map((c) => ({ value: c, label: COLOR_NAMES[c], swatch: `tag-${c}` }));
  const STATUS_GROUPS = [
    { value: "toDo" as const, label: t("To-do") },
    { value: "inProgress" as const, label: t("In progress") },
    { value: "complete" as const, label: t("Complete") },
  ];

  /** A status option's place among the groups; every option of another type is in one. */
  const rank = (o: SelectOption) => (def.kind.type === "status" ? STATUS_GROUPS.findIndex((g) => g.value === (o.group ?? "toDo")) : 0);
  /** Options kept in order, a status's by group (stable within one). */
  function byGroup(options: SelectOption[]): SelectOption[] {
    return options.map((o, i) => ({ o, i })).sort((a, b) => rank(a.o) - rank(b.o) || a.i - b.i).map((x) => x.o);
  }
  // A status's options as a board shows them: by group (one saved before they were kept so).
  def.options = byGroup(def.options);

  /** Puts an option at place `to` among the others, kept within its status group. */
  function moveOption(id: string, to: number) {
    const o = def.options.find((x) => x.id === id);
    if (!o) return;
    const rest = def.options.filter((x) => x.id !== id);
    /** Where the options of group `r` and after begin. */
    const groupStart = (r: number) => {
      const i = rest.findIndex((x) => rank(x) >= r);
      return i < 0 ? rest.length : i;
    };
    const at = Math.min(Math.max(to, groupStart(rank(o))), groupStart(rank(o) + 1));
    rest.splice(at, 0, o);
    def.options = rest;
    seeded = false;
  }

  function dropOption(id: string, drop: Drop) {
    const rest = def.options.filter((x) => x.id !== id);
    const before = drop.before ? rest.findIndex((x) => x.id === drop.before) : -1;
    moveOption(id, before < 0 ? rest.length : before);
  }

  /** The arrow keys on an option's handle move it a place, and the keyboard stays on it. */
  async function handleKey(e: KeyboardEvent, id: string) {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    const i = def.options.findIndex((x) => x.id === id);
    moveOption(id, e.key === "ArrowUp" ? i - 1 : i + 1);
    await tick();
    optionList?.querySelector<HTMLElement>(`[data-card="${id}"] .option-handle`)?.focus();
  }

  /** The options a status was started with here, while they're still as given. */
  let seeded = false;
  function setType(type: KindName) {
    // Back to the type it had: with the settings it had (a relation's database, a formula).
    def.kind = prop && prop.kind.type === type ? ($state.snapshot(prop.kind) as PropertyDef["kind"]) : newKind(type, schema);
    // A status always has options to pick from: one made from a type without any starts with
    // the core's three, shown here to be changed before it's saved. Another type picked
    // instead takes them away again.
    if (type === "status" && def.options.length === 0) {
      def.options = statusDefaults();
      seeded = true;
    } else if (seeded && type !== "status") {
      def.options = [];
      seeded = false;
    }
  }
  /** A property that had values of another type: they stay as they were typed. */
  const retyped = $derived(!!prop && prop.kind.type !== def.kind.type);

  const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();
  /** Another property has the name typed: formulas find properties by name, so it's refused.
   *  (A name it already had is left alone.) */
  const nameTaken = $derived(!!def.name.trim() && !same(def.name, prop?.name ?? "") && schema.properties.some((p) => p.id !== def.id && same(p.name, def.name)));
  /** A name no other property has: `name`, or `name 2`, `name 3`… */
  function freeName(name: string): string {
    const taken = (n: string) => schema.properties.some((p) => p.id !== def.id && same(p.name, n));
    if (!taken(name)) return name;
    let n = 2;
    while (taken(`${name} ${n}`)) n++;
    return `${name} ${n}`;
  }

  const hasOptions = $derived(def.kind.type === "select" || def.kind.type === "multiSelect" || def.kind.type === "status");
  /** What's wrong with an option's name, by its ID: blank, or the same as one before it. */
  const optionProblems = $derived.by(() => {
    const out = new Map<string, "blank" | "same">();
    if (!hasOptions) return out;
    def.options.forEach((o, i) => {
      if (!o.name.trim()) out.set(o.id, "blank");
      else if (def.options.slice(0, i).some((x) => same(x.name, o.name))) out.set(o.id, "same");
    });
    return out;
  });
  /** An option that was there has been taken off: the rows that had it lose it on Save. */
  const optionsRemoved = $derived(hasOptions && !!prop && prop.options.some((o) => !def.options.some((x) => x.id === o.id)));

  const relations = $derived(schema.properties.filter((p) => p.kind.type === "relation" && p.id !== def.id));
  let targetSchema = $state<Schema | null>(null);
  $effect(() => {
    const k = def.kind;
    const rel = k.type === "rollup" ? schema.properties.find((p) => p.id === k.relation) : null;
    const db = rel?.kind.type === "relation" ? rel.kind.database : null;
    if (!db) {
      targetSchema = null;
      return;
    }
    void client.database(db).then((s) => (targetSchema = s)).catch(onerror);
  });
  /** A rollup with a relation of this database to sum up; without one it can't be saved. */
  const rollupReady = $derived(def.kind.type !== "rollup" || relations.some((r) => def.kind.type === "rollup" && r.id === def.kind.relation));
  /** The property a rollup reads, in the related database. */
  const rollupTarget = $derived.by(() => {
    const k = def.kind;
    return k.type === "rollup" ? targetSchema?.properties.find((p) => p.id === k.target) : undefined;
  });

  let checking: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const k = def.kind;
    if (k.type !== "formula") return;
    const expression = k.expression;
    clearTimeout(checking);
    checking = setTimeout(async () => {
      if (!expression.trim()) {
        check = null;
        return;
      }
      try {
        check = await client.checkFormula(schema.database, expression);
      } catch (e) {
        onerror(e);
      }
    }, 200);
  });

  function typeName(r: FormulaCheck["result"]): string {
    if (!r) return "";
    if (r.type === "list") return t("list of {type}", { type: typeName(r.item) });
    return { any: t("a value"), number: t("a number"), text: t("text"), bool: t("a checkbox"), date: t("a date"), person: t("a person"), page: t("a page") }[r.type] ?? r.type;
  }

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
    let n = def.options.length + 1;
    while (def.options.some((o) => same(o.name, t("Option {n}", { n })))) n++;
    const o: SelectOption = {
      id: shortId(),
      name: t("Option {n}", { n }),
      color: COLORS[(def.options.length + 1) % COLORS.length]!,
      group: def.kind.type === "status" ? "toDo" : null,
      // After the last one: a count would repeat a position once one has been removed.
      position: Math.max(-1, ...def.options.map((x) => x.position)) + 1,
    };
    def.options = [...def.options, o];
    // A status's new one is a to-do: last of those, not after the done ones.
    moveOption(o.id, def.options.length);
    void focusOption(def.options.findIndex((x) => x.id === o.id));
  }

  /** Enter in an option's name goes on to the next one (a new one after the last) rather than
   *  saving the whole form, as a list is typed. */
  function optionKey(e: KeyboardEvent, i: number) {
    if (e.key !== "Enter" || e.isComposing) return;
    e.preventDefault();
    if (i === def.options.length - 1) addOption();
    else void focusOption(i + 1);
  }

  let formulaInput = $state<HTMLTextAreaElement | null>(null);

  /** Puts `prop("name")` where the cursor is in the formula (replacing a selection), and leaves
   *  the cursor after it, in the formula, so typing goes on there. */
  function insertProp(name: string) {
    if (def.kind.type !== "formula") return;
    // A quote or a backslash in the name is escaped, so the text still ends where it should.
    const text = `prop("${name.replace(/[\\"]/g, "\\$&")}")`;
    const expr = def.kind.expression;
    const el = formulaInput;
    const from = el && document.activeElement === el ? el.selectionStart : expr.length;
    const to = el && document.activeElement === el ? el.selectionEnd : expr.length;
    def.kind = { ...def.kind, expression: expr.slice(0, from) + text + expr.slice(to) };
    const caret = from + text.length;
    // Once the field shows the new text, before anything else is typed.
    void tick().then(() => {
      if (!formulaInput) return;
      formulaInput.focus();
      formulaInput.setSelectionRange(caret, caret);
    });
  }

  /** Why Save waits, if it does. */
  const blocked = $derived((def.kind.type === "formula" && !!check?.error) || nameTaken || optionProblems.size > 0 || !rollupReady);

  async function save() {
    if (blocked) return;
    if (!def.name.trim()) def.name = isNew ? freeName(KINDS.find((k) => k.type === def.kind.type)?.label ?? t("Property")) : (prop?.name ?? t("Property"));
    try {
      const twin = freshRelation && def.kind.type === "relation" && twoWay ? twinName : null;
      const next = $state.snapshot(def) as PropertyDef;
      next.name = next.name.trim();
      // In the order they're listed, each with a place of its own.
      next.options = next.options.map((o, i) => ({ ...o, name: o.name.trim(), position: i }));
      const s = await client.putProperty(schema.database, next, twin);
      if (onwrap && wrapping !== !!wrap) onwrap(wrapping);
      onsaved?.(s);
      close();
    } catch (e) {
      onerror(e);
    }
  }

  async function remove() {
    if (!prop) return;
    try {
      const s = await client.deleteProperty(schema.database, prop.id);
      onsaved?.(s);
      close();
    } catch (e) {
      onerror(e);
    }
  }
</script>

<Popover {anchor} label={isNew ? t("New property") : t("Edit {name}", { name: prop?.name ?? "" })} onclose={close} width={width(def.kind.type)}>
  <form
    class="prop-form"
    onsubmit={(e) => {
      e.preventDefault();
      void save();
    }}
  >
    <div class="prop-form-body">
      <PropertyHead
        bind:name={def.name}
        types={kindList()}
        type={def.kind.type === "title" ? "text" : def.kind.type}
        icon={kindIcon(def.kind)}
        typeLabel={kindLabel(def.kind)}
        locked={def.kind.type === "title"}
        ontype={setType}
      />
      {#if nameTaken}<p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Another property has this name.")}</p>{/if}
      {#if retyped}<p class="prop-form-note prop-form-aside">{t("The values already in it aren't converted: they stay as they were typed.")}</p>{/if}

      {#if def.kind.type === "number"}
        {@const k = def.kind}
        <div class="prop-section">
          <div class="prop-section-label">{t("Format")}</div>
          <div class="prop-setting">
            <span class="prop-setting-label" aria-hidden="true">{t("Show as")}</span>
            <Select label={t("Number format")} value={k.format} options={NUMBER_FORMATS} search={t("Search for a format")} onchange={(f) => (def.kind = { ...k, format: f })} />
          </div>
        </div>
      {:else if def.kind.type === "select" || def.kind.type === "multiSelect" || def.kind.type === "status"}
        {@const status = def.kind.type === "status"}
        <div class="prop-section" bind:this={optionList} data-drop="options">
          <div class="prop-section-label">{t("Options")}</div>
          {#each def.options as o, i (o.id)}
            <div class="option-edit" class:status data-card={o.id}>
              <button
                type="button"
                class="icon-btn option-handle"
                aria-label={t("Move {name}", { name: o.name })}
                title={t("Drag to move")}
                aria-keyshortcuts="ArrowUp ArrowDown"
                use:draggable={{ id: o.id, ondrop: dropOption, source: () => optionList?.querySelector<HTMLElement>(`[data-card="${o.id}"]`) ?? null, label: o.name, place: true }}
                onkeydown={(e) => handleKey(e, o.id)}><Icon name="grip-vertical" size={14} /></button
              >
              <span class="option-colour">
                <Select label={t("Colour of {name}", { name: o.name })} value={o.color} options={COLOR_OPTIONS} onchange={(c) => (def.options[i]!.color = c)} />
              </span>
              <input
                class="input"
                aria-label={t("Option name")}
                aria-invalid={optionProblems.has(o.id) ? true : undefined}
                bind:value={def.options[i]!.name}
                oninput={() => (seeded = false)}
                onkeydown={(e) => optionKey(e, i)}
              />
              {#if status}
                <Select boxed label={t("Group of {name}", { name: o.name })} value={o.group ?? "toDo"} options={STATUS_GROUPS} onchange={(g) => {
                    def.options[i]!.group = g;
                    // To the end of its new group, where a board shows it.
                    moveOption(o.id, def.options.length);
                  }} />
              {/if}
              <!-- A status always has an option to be: its last one stays. -->
              <button
                type="button"
                class="icon-btn"
                aria-label={t("Remove {name}", { name: o.name })}
                title={t("Remove")}
                disabled={status && def.options.length === 1}
                onclick={() => {
                  def.options = def.options.filter((x) => x.id !== o.id);
                  seeded = false;
                }}
              >
                <Icon name="x" size={14} />
              </button>
            </div>
          {/each}
          <button type="button" class="menu-item prop-add-row" onclick={addOption}><Icon name="plus" />{t("Add an option")}</button>
          {#if [...optionProblems.values()].includes("blank")}
            <p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Give every option a name.")}</p>
          {:else if optionProblems.size}
            <p class="prop-form-problem" role="alert"><Icon name="circle-alert" size={14} />{t("Two options have the same name.")}</p>
          {/if}
          {#if optionsRemoved}<p class="prop-form-note">{t("Rows that have an option taken off here lose it when this is saved.")}</p>{/if}
        </div>
      {:else if def.kind.type === "relation"}
        {@const k = def.kind}
        <div class="prop-section">
          <div class="prop-section-label">{t("Relation")}</div>
          <div class="prop-setting">
            <span class="prop-setting-label" aria-hidden="true">{t("Related to")}</span>
            <Select
              label={t("Related database")}
              value={k.database}
              options={databases.map((d) => ({ value: d.id, label: d.title || t("Untitled") }))}
              onchange={(d) => (def.kind = { ...k, database: d })}
              disabled={!freshRelation}
            />
          </div>
          <div class="prop-setting">
            <span class="prop-setting-label" aria-hidden="true">{t("Limit")}</span>
            <Select
              label={t("Limit")}
              value={k.single ? "one" : "any"}
              options={[
                { value: "any", label: t("No limit") },
                { value: "one", label: plural(1, "{n} page", "{n} pages") },
              ]}
              onchange={(v) => (def.kind = { ...k, single: v === "one" })}
            />
          </div>
          {#if freshRelation}
            <div class="prop-setting prop-switch">
              <label class="prop-setting-label" for="{uid}-two-way">{t("Show on the other database too")}</label>
              <Switch id="{uid}-two-way" checked={twoWay} onchange={(v) => (twoWay = v)} />
            </div>
            {#if twoWay}
              <div class="prop-setting">
                <label class="prop-setting-label" for="{uid}-twin">{t("Its name there")}</label>
                <input id="{uid}-twin" class="input" placeholder={schema.title || t("Related")} bind:value={twinName} />
              </div>
            {/if}
          {/if}
        </div>
      {:else if def.kind.type === "rollup"}
        {@const k = def.kind}
        <div class="prop-section">
          <div class="prop-section-label">{t("Rollup")}</div>
          {#if relations.length === 0}
            <p class="prop-form-note">{t("A rollup sums up a relation. Add a relation first.")}</p>
          {:else}
            <div class="prop-setting">
              <span class="prop-setting-label" aria-hidden="true">{t("Relation")}</span>
              <!-- Another relation leads to another database: the property read starts again at its title. -->
              <Select
                label={t("Relation")}
                value={k.relation}
                options={relations.map((r) => ({ value: r.id, label: r.name }))}
                placeholder={t("Choose a relation")}
                onchange={(r) => (def.kind = { ...k, relation: r, target: "title", function: rollupsFor({ type: "title" }).some((f) => f.value === k.function) ? k.function : "count_all" })}
              />
            </div>
            <div class="prop-setting">
              <span class="prop-setting-label" aria-hidden="true">{t("Property")}</span>
              <Select
                label={t("Property")}
                value={k.target}
                options={(targetSchema?.properties ?? []).map((p) => ({ value: p.id, label: p.name, icon: kindIcon(p.kind) }))}
                onchange={(id) => {
                  // A sum of dates means nothing: a function that doesn't fit the new property goes back to a count.
                  const fits = rollupsFor(targetSchema?.properties.find((p) => p.id === id)?.kind).some((f) => f.value === k.function);
                  def.kind = { ...k, target: id, function: fits ? k.function : "count_all" };
                }}
              />
            </div>
            <div class="prop-setting">
              <span class="prop-setting-label" aria-hidden="true">{t("Calculate")}</span>
              <Select label={t("Calculate")} value={k.function} options={rollupsFor(rollupTarget?.kind, k.function)} onchange={(f) => (def.kind = { ...k, function: f })} />
            </div>
          {/if}
        </div>
      {:else if def.kind.type === "formula"}
        {@const k = def.kind}
        <div class="prop-section">
          <div class="prop-section-label">{t("Formula")}</div>
          <textarea
            bind:this={formulaInput}
            class="input formula-input"
            rows="4"
            spellcheck="false"
            aria-label={t("Formula")}
            placeholder={'prop("Points") * 2'}
            value={k.expression}
            oninput={(e) => (def.kind = { ...k, expression: (e.currentTarget as HTMLTextAreaElement).value })}
          ></textarea>
          {#if check?.error}
            <p class="formula-check error" role="alert"><Icon name="circle-alert" size={14} /> {check.error.message}</p>
          {:else if check?.result}
            <p class="formula-check ok"><Icon name="circle-check" size={14} /> {t("Gives {type}", { type: typeName(check.result) })}</p>
          {/if}
          {#if schema.properties.some((p) => p.id !== def.id)}
            <div class="prop-form-note">{t("Put in a property:")}</div>
            <div class="formula-props">
              {#each schema.properties.filter((p) => p.id !== def.id) as p (p.id)}
                <!-- Pressing a chip leaves the focus (and a phone's keyboard) in the formula. -->
                <button type="button" class="chip tag-default" onpointerdown={(e) => e.preventDefault()} onclick={() => insertProp(p.name)}>{p.name}</button>
              {/each}
            </div>
          {/if}
        </div>
      {:else if def.kind.type === "uniqueId"}
        {@const k = def.kind}
        <div class="prop-section">
          <div class="prop-section-label">{t("ID")}</div>
          <div class="prop-setting">
            <label class="prop-setting-label" for="{uid}-prefix">{t("Prefix")}</label>
            <input
              id="{uid}-prefix"
              class="input"
              placeholder={t("e.g. TASK")}
              value={k.prefix ?? ""}
              oninput={(e) => (def.kind = { ...k, prefix: (e.currentTarget as HTMLInputElement).value.trim() || null })}
            />
          </div>
        </div>
      {/if}

      {#if onwrap && !isNew}
        <div class="prop-section">
          <div class="prop-setting prop-switch">
            <label class="prop-setting-label prop-wrap-label" for="{uid}-wrap"><Icon name="wrap-text" size={16} />{t("Wrap content")}</label>
            <Switch
              id="{uid}-wrap"
              checked={wrapping}
              onchange={(on) => (wrapping = on)}
            />
          </div>
        </div>
      {/if}

      {#if !isNew && def.kind.type !== "title"}
        <div class="prop-section">
          {#if confirmDelete}
            <div class="prop-delete-confirm" role="alert">
              <span>{t("Its values go from every row too.")}</span>
              <button type="button" class="btn small danger solid" onclick={remove}>{t("Delete property")}</button>
            </div>
          {:else}
            <button type="button" class="menu-item danger" onclick={() => (confirmDelete = true)}><Icon name="trash-2" />{t("Delete property")}</button>
          {/if}
        </div>
      {/if}
    </div>

    <div class="form-actions prop-form-foot">
      <button type="button" class="btn small ghost" onclick={close}>{t("Cancel")}</button>
      <button type="submit" class="btn small primary" disabled={blocked}>{isNew ? t("Add") : t("Save")}</button>
    </div>
  </form>
</Popover>
