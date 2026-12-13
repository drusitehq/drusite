<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A formula's LaTeX, edited: building blocks to insert (a fraction, a root, a power …), the LaTeX,
  and the formula as it will show, drawn as it's typed. ⌘↵ saves (in a line, ↵ too; ⇧↵ is a new
  line); Escape or Cancel leaves it as it was. Saved empty, the formula goes.
-->
<script lang="ts">
  import { onMount, tick } from "svelte";

  import { renderMath } from "../../editor/math";
  import { t } from "../i18n/i18n";
  import Popover from "../ui/Popover.svelte";

  let {
    anchor,
    latex,
    display,
    isNew = false,
    onsave,
    ondelete,
    onclose,
  }: {
    anchor: HTMLElement;
    latex: string;
    /** A formula block (on a line of its own), rather than one in a line. */
    display: boolean;
    /** Just inserted: Cancel takes it away again. */
    isNew?: boolean;
    onsave: (latex: string) => void;
    ondelete: () => void;
    onclose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let value = $state(latex);
  let field: HTMLTextAreaElement;
  let preview: HTMLElement;
  const mac = /Mac|iPhone|iPad/.test(navigator.platform);

  /** The building blocks: what each puts in, with `□` where the selection (or the cursor) goes. */
  const PARTS: { label: string; title: string; insert: string }[] = [
    { label: "a⁄b", title: "Fraction", insert: "\\frac{□}{b}" },
    { label: "√", title: "Square root", insert: "\\sqrt{□}" },
    { label: "ⁿ√", title: "Root", insert: "\\sqrt[n]{□}" },
    { label: "xⁿ", title: "Superscript", insert: "{□}^{n}" },
    { label: "xₙ", title: "Subscript", insert: "{□}_{n}" },
    { label: "·", title: "Dot", insert: "\\cdot " },
    { label: "(⋮)", title: "Vector", insert: "\\begin{pmatrix} □ \\\\ b \\end{pmatrix}" },
    { label: "a⃗", title: "Vector arrow", insert: "\\vec{□}" },
    { label: "×", title: "Cross product", insert: "\\times " },
    { label: "±", title: "Plus or minus", insert: "\\pm " },
    { label: "π", title: "Pi", insert: "\\pi " },
    { label: "≠", title: "Not equal", insert: "\\neq " },
    { label: "≤", title: "Less than or equal", insert: "\\leq " },
    { label: "≥", title: "Greater than or equal", insert: "\\geq " },
    { label: "( )", title: "Brackets", insert: "\\left( □ \\right)" },
    { label: "Σ", title: "Sum", insert: "\\sum_{i=1}^{n} □" },
  ];

  /** The parts' names, in the app's language. */
  const titles: Record<string, string> = {
    get Fraction() { return t("Fraction"); },
    get "Square root"() { return t("Square root"); },
    get Root() { return t("Root"); },
    get Superscript() { return t("Superscript"); },
    get Subscript() { return t("Subscript"); },
    get Dot() { return t("Dot"); },
    get Vector() { return t("Vector"); },
    get "Vector arrow"() { return t("Vector arrow"); },
    get "Cross product"() { return t("Cross product"); },
    get "Plus or minus"() { return t("Plus or minus"); },
    get Pi() { return t("Pi"); },
    get "Not equal"() { return t("Not equal"); },
    get "Less than or equal"() { return t("Less than or equal"); },
    get "Greater than or equal"() { return t("Greater than or equal"); },
    get Brackets() { return t("Brackets"); },
    get Sum() { return t("Sum"); },
  };

  onMount(() => {
    void tick().then(() => {
      field?.focus();
      field?.setSelectionRange(value.length, value.length);
    });
  });

  $effect(() => {
    if (preview) renderMath(preview, value || "\\;", true);
  });

  /** Puts a building block in at the selection, the selected text where its `□` is. */
  async function insert(part: string) {
    const start = field.selectionStart;
    const end = field.selectionEnd;
    const selected = value.slice(start, end);
    const hole = part.indexOf("□");
    const text = part.replace("□", selected);
    value = value.slice(0, start) + text + value.slice(end);
    await tick();
    field.focus();
    // The cursor where the selection went in, or after the block when there's no hole.
    const at = hole < 0 ? start + text.length : start + hole + selected.length;
    field.setSelectionRange(hole >= 0 && !selected ? start + hole : at, at);
  }

  function save() {
    const v = value.trim();
    if (v === "") ondelete();
    else onsave(v);
  }

  function key(e: KeyboardEvent) {
    if (e.key !== "Enter") return;
    if (e.metaKey || e.ctrlKey || (!display && !e.shiftKey)) {
      e.preventDefault();
      save();
    }
  }

  function cancel() {
    if (isNew) ondelete();
    else onclose();
  }
</script>

<Popover {anchor} label={t("LaTeX formula")} onclose={cancel} width={440}>
  <div class="formula-editor">
    <div class="formula-title">{t("LaTeX formula")}</div>
    <div class="formula-parts" role="toolbar" aria-label={t("Building blocks")}>
      {#each PARTS as part (part.title)}
        <button type="button" class="formula-part" title={titles[part.title]} aria-label={titles[part.title]} onmousedown={(e) => e.preventDefault()} onclick={() => void insert(part.insert)}>{part.label}</button>
      {/each}
    </div>
    <textarea
      bind:this={field}
      bind:value
      class="formula-field"
      data-autofocus
      rows={display ? 4 : 2}
      spellcheck="false"
      autocapitalize="off"
      autocomplete="off"
      aria-label={t("LaTeX")}
      onkeydown={key}
    ></textarea>
    <div class="formula-preview" aria-label={t("Preview")} bind:this={preview}></div>
    <div class="formula-actions">
      {#if !isNew}<button type="button" class="btn" onclick={ondelete}>{t("Delete formula")}</button>{/if}
      <button type="button" class="btn" onclick={cancel}>{t("Cancel")}</button>
      <button type="button" class="btn primary" onclick={save}>{t("Save")} <kbd>{mac ? "⌘" : "Ctrl"} ↵</kbd></button>
    </div>
  </div>
</Popover>
