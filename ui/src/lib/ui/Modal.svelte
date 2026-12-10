<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A dialog over the app. On desktops it's a centred card; on phones a sheet from the bottom
  (`sheet`) or the whole screen (`full`), as the Notion apps do. Escape and the backdrop close it,
  the focus goes into it, and comes back to where it was when it closes.

  It moves to <body> (see `portal`), so it sits over the whole window wherever it's opened from: a
  confirm opened inside Settings once took its sheet's styles (a `max-width` on the section's
  children), and showed at the window's left with only a band of it dimmed.
-->
<script lang="ts">
  import { onMount, type Snippet } from "svelte";

  import { openLayer } from "../back";
  import { portal } from "./floating";
  import { t } from "../i18n/i18n";
  import Icon from "./Icon.svelte";

  let {
    title,
    label,
    onclose,
    size = "md",
    phone = "sheet",
    head = true,
    class: cls = "",
    children,
  }: {
    /** Shown in the head, and names the dialog. */
    title?: string;
    /** The dialog's name when there's no visible title. */
    label?: string;
    onclose: () => void;
    size?: "sm" | "md" | "lg" | "palette";
    phone?: "sheet" | "full";
    head?: boolean;
    class?: string;
    children: Snippet;
  } = $props();

  const uid = `modal-${Math.random().toString(36).slice(2, 9)}`;
  let dialog: HTMLDivElement;

  onMount(() => {
    const before = document.activeElement as HTMLElement | null;
    // Its first field, if it marks one (`data-autofocus`): focused here, once the dialog has moved
    // to <body>, since moving an element takes its focus away.
    const first = dialog.querySelector<HTMLElement>("[data-autofocus]");
    if (first) first.focus({ preventScroll: true });
    else if (!dialog.contains(document.activeElement)) dialog.focus({ preventScroll: true });
    // The device's Back closes it.
    const dismiss = openLayer(() => onclose());
    return () => {
      dismiss();
      before?.focus?.({ preventScroll: true });
    };
  });

  function key(e: KeyboardEvent) {
    if (e.key === "Escape" && !e.defaultPrevented) {
      e.stopPropagation();
      onclose();
      return;
    }
    // Tab stays in the dialog: from its last control to its first, and back.
    if (e.key === "Tab" && !e.defaultPrevented) {
      const focusable = [
        ...dialog.querySelectorAll<HTMLElement>(
          'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ].filter((el) => {
        if (el.tabIndex < 0 || !el.checkVisibility()) return false;
        // A group of radio buttons is one stop, its checked one (or its first), as browsers do.
        if (el instanceof HTMLInputElement && el.type === "radio" && el.name) {
          const group = [...dialog.querySelectorAll<HTMLInputElement>(`input[type="radio"][name="${CSS.escape(el.name)}"]`)];
          return el === (group.find((r) => r.checked) ?? group[0]);
        }
        return true;
      });
      if (!focusable.length) return;
      // Moved here rather than left to the browser: Safari's Tab skips buttons unless its
      // setting says otherwise, which would leave a dialog of buttons with nowhere to go.
      e.preventDefault();
      const at = focusable.indexOf(document.activeElement as HTMLElement);
      const next = at === -1 ? (e.shiftKey ? focusable.length - 1 : 0) : (at + (e.shiftKey ? -1 : 1) + focusable.length) % focusable.length;
      focusable[next]!.focus();
    }
  }
</script>

<!-- The dialog moves to <body>; this stays in its place (see `portal`). -->
<div class="portal-home" hidden>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="modal-backdrop modal-{size}" use:portal onclick={onclose} onkeydown={key}>
    <div
      bind:this={dialog}
      class="modal modal-{size} phone-{phone} {cls}"
      role="dialog"
      aria-modal="true"
      aria-labelledby={title ? `${uid}-title` : undefined}
      aria-label={title ? undefined : label}
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
    >
      {#if head && title}
        <div class="modal-head">
          <span class="sheet-grabber" aria-hidden="true"></span>
          <h2 id="{uid}-title" class="modal-title">{title}</h2>
          <button class="icon-btn modal-close" aria-label={t("Close")} onclick={onclose}><Icon name="x" size={18} /></button>
        </div>
      {/if}
      {@render children()}
    </div>
  </div>
</div>
