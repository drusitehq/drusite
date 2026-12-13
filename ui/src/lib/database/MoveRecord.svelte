<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Moving a record among many, as Flowplan's "Move record": a step up or down, to the top or the
  end, or before or after a record chosen by name. For a long list, where dragging the record
  there means a long drag. The order is the database's own, which every view without a sort shows.
-->
<script lang="ts">
  import { plural, t } from "../i18n/i18n";
  import Modal from "../ui/Modal.svelte";
  import Select from "../ui/Select.svelte";

  let {
    records,
    view,
    rows,
    onmove,
    onclose,
  }: {
    /** The records moved (in the view's order): their IDs and titles. */
    records: { id: string; title: string }[];
    /** The view's name. */
    view: string;
    /** The records the view shows, in order: the moved ones among them. */
    rows: { id: string; title: string }[];
    /** Puts the records, together, just before `before` (or at the end, with null). */
    onmove: (before: string | null) => Promise<void>;
    onclose: () => void;
  } = $props();

  let position = $state<"before" | "after">("before");
  let reference = $state<string>("");
  let busy = $state(false);

  const moved = $derived(new Set(records.map((r) => r.id)));
  /** Where the first of them is, and the last: one record steps up and down from there. */
  const at = $derived(rows.findIndex((r) => moved.has(r.id)));
  const end = $derived(rows.findLastIndex((r) => moved.has(r.id)));
  const others = $derived(rows.filter((r) => !moved.has(r.id)));
  /** How many of the others come before the first of them. */
  const ahead = $derived(at < 0 ? -1 : rows.slice(0, at).filter((r) => !moved.has(r.id)).length);
  const one = $derived(records.length === 1);
  /** Next to each other already: none of the others between them. */
  const together = $derived(at >= 0 && end - at + 1 === records.length);
  const name = (r: { title: string }) => r.title || t("Untitled");

  async function move(before: string | null, close = false) {
    if (busy) return;
    busy = true;
    try {
      await onmove(before);
      if (close) onclose();
    } finally {
      busy = false;
    }
  }

  /** The record that comes after the place `i` of the others (none: the end). */
  const beforeOther = (i: number): string | null => others[i]?.id ?? null;

  function here() {
    const i = others.findIndex((r) => r.id === reference);
    if (i < 0) return;
    void move(beforeOther(position === "before" ? i : i + 1), true);
  }
</script>

<Modal title={t("Move record")} {onclose} size="sm">
  <div class="modal-body move-record">
    <p>
      {one
        ? t("Arrange “{record}” in the view “{view}”.", { record: name(records[0] ?? { title: "" }), view })
        : plural(records.length, "Arrange {n} records in the view “{view}”.", "Arrange {n} records in the view “{view}”.", { view })}
    </p>
    <p class="muted">{t("Views without a sort show records in this order. Records the view hides keep their places.")}</p>
    <div class="move-record-steps">
      <button class="btn" disabled={busy || at < 0 || (ahead === 0 && together)} onclick={() => void move(beforeOther(0))}>{t("To the top")}</button>
      {#if one}
        <button class="btn" disabled={busy || ahead <= 0} onclick={() => void move(beforeOther(ahead - 1))}>{t("Up")}</button>
        <button class="btn" disabled={busy || ahead < 0 || ahead >= others.length} onclick={() => void move(beforeOther(ahead + 1))}>{t("Down")}</button>
      {/if}
      <button class="btn" disabled={busy || at < 0 || (end === rows.length - 1 && together)} onclick={() => void move(null)}>{t("To the end")}</button>
    </div>
    <label class="move-record-field">
      <span>{t("Position")}</span>
      <Select
        boxed
        value={position}
        label={t("Position")}
        options={[
          { value: "before", label: t("Before the record") },
          { value: "after", label: t("After the record") },
        ]}
        onchange={(v) => (position = v)}
      />
    </label>
    <label class="move-record-field">
      <span>{t("Reference record")}</span>
      <Select
        boxed
        value={reference}
        label={t("Reference record")}
        placeholder={t("Choose record…")}
        search={others.length > 8 ? t("Search records") : undefined}
        options={others.map((r) => ({ value: r.id, label: name(r) }))}
        onchange={(v) => (reference = v)}
      />
    </label>
  </div>
  <div class="modal-foot">
    <button class="btn primary" disabled={busy || !reference} onclick={here}>{t("Move here")}</button>
  </div>
</Modal>
