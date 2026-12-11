<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Adding or changing a property: its name and type (PropertyHead), then what the type needs, in a
  section of its own (options and their colours, a number format, the database a relation points
  at and whether it's two-way, a rollup's relation, property and function, a formula, checked as
  it's typed, an ID's prefix), then Delete property, and Cancel and Save.
-->
<script lang="ts">
  import { tick } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { FormulaCheck, PageInfo, PropertyDef, Schema, SelectOption } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import PropertyHead from "./PropertyHead.svelte";
  import { COLORS, kindList, KINDS, NUMBER_FORMATS, ROLLUPS, type KindName, kindIcon, kindLabel, newKind, shortId } from "./util";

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
     *  content", in the column's menu). It's the view's, saved as it's switched. */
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
  let twoWay = $state(true);
  // svelte-ignore state_referenced_locally
  let twinName = $state(schema.title || t("Related"));
  let check = $state<FormulaCheck | null>(null);
  let confirmDelete = $state(false);

  const uid = `prop-${shortId()}`;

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

  function setType(type: KindName) {
    def.kind = newKind(type, schema);
    if ((type === "select" || type === "multiSelect") && def.options.length === 0) def.options = [];
  }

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

  function addOption() {
    const o: SelectOption = {
      id: shortId(),
      name: t("Option {n}", { n: def.options.length + 1 }),
      color: COLORS[(def.options.length + 1) % COLORS.length]!,
      group: def.kind.type === "status" ? "toDo" : null,
      position: def.options.length,
    };
    def.options = [...def.options, o];
  }

  let formulaInput = $state<HTMLTextAreaElement | null>(null);

  /** Puts `prop("name")` where the cursor is in the formula (replacing a selection), and leaves
   *  the cursor after it, in the formula, so typing goes on there. */
  function insertProp(name: string) {
    if (def.kind.type !== "formula") return;
    const text = `prop("${name}")`;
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

  async function save() {
    if (!def.name.trim()) def.name = isNew ? (KINDS.find((k) => k.type === def.kind.type)?.label ?? t("Property")) : (prop?.name ?? t("Property"));
    if (def.kind.type === "formula" && check?.error) return;
    try {
      const twin = isNew && def.kind.type === "relation" && twoWay ? twinName : null;
      const s = await client.putProperty(schema.database, $state.snapshot(def) as PropertyDef, twin);
      onsaved?.(s);
      onclose();
    } catch (e) {
      onerror(e);
    }
  }

  async function remove() {
    if (!prop) return;
    try {
      const s = await client.deleteProperty(schema.database, prop.id);
      onsaved?.(s);
      onclose();
    } catch (e) {
      onerror(e);
    }
  }
</script>

<Popover {anchor} label={isNew ? t("New property") : t("Edit {name}", { name: prop?.name ?? "" })} {onclose} width={width(def.kind.type)}>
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

      {#if def.kind.type === "number"}
        {@const k = def.kind}
        <div class="prop-section">
          <div class="prop-section-label">{t("Format")}</div>
          <div class="prop-setting">
            <span class="prop-setting-label" aria-hidden="true">{t("Show as")}</span>
            <Select label={t("Number format")} value={k.format} options={NUMBER_FORMATS} onchange={(f) => (def.kind = { ...k, format: f })} />
          </div>
        </div>
      {:else if def.kind.type === "select" || def.kind.type === "multiSelect" || def.kind.type === "status"}
        {@const status = def.kind.type === "status"}
        <div class="prop-section">
          <div class="prop-section-label">{t("Options")}</div>
          {#each def.options as o, i (o.id)}
            <div class="option-edit" class:status>
              <span class="option-colour">
                <Select label={t("Colour of {name}", { name: o.name })} value={o.color} options={COLOR_OPTIONS} onchange={(c) => (def.options[i]!.color = c)} />
              </span>
              <input class="input" aria-label={t("Option name")} bind:value={def.options[i]!.name} />
              {#if status}
                <Select label={t("Group of {name}", { name: o.name })} value={o.group ?? "toDo"} options={STATUS_GROUPS} onchange={(g) => (def.options[i]!.group = g)} />
              {/if}
              <button type="button" class="icon-btn" aria-label={t("Remove {name}", { name: o.name })} title={t("Remove")} onclick={() => (def.options = def.options.filter((x) => x.id !== o.id))}>
                <Icon name="x" size={14} />
              </button>
            </div>
          {/each}
          <button type="button" class="menu-item prop-add-row" onclick={addOption}><Icon name="plus" />{t("Add an option")}</button>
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
              disabled={!isNew}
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
          {#if isNew}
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
              <Select label={t("Relation")} value={k.relation} options={relations.map((r) => ({ value: r.id, label: r.name }))} onchange={(r) => (def.kind = { ...k, relation: r })} />
            </div>
            <div class="prop-setting">
              <span class="prop-setting-label" aria-hidden="true">{t("Property")}</span>
              <Select
                label={t("Property")}
                value={k.target}
                options={(targetSchema?.properties ?? []).map((p) => ({ value: p.id, label: p.name }))}
                onchange={(t) => (def.kind = { ...k, target: t })}
              />
            </div>
            <div class="prop-setting">
              <span class="prop-setting-label" aria-hidden="true">{t("Calculate")}</span>
              <Select label={t("Calculate")} value={k.function} options={ROLLUPS} onchange={(f) => (def.kind = { ...k, function: f })} />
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
            <label class="prop-setting-label prop-wrap-label" for="{uid}-wrap"><Icon name="wrap-text" size={14} />{t("Wrap content")}</label>
            <Switch
              id="{uid}-wrap"
              checked={wrapping}
              onchange={(on) => {
                wrapping = on;
                onwrap(on);
              }}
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
      <button type="button" class="btn small ghost" onclick={onclose}>{t("Cancel")}</button>
      <button type="submit" class="btn small primary" disabled={def.kind.type === "formula" && !!check?.error}>{isNew ? t("Add") : t("Save")}</button>
    </div>
  </form>
</Popover>
