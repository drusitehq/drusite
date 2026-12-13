<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The formatting bar a phone shows above its keyboard, since a phone has no shortcuts. While text
  is selected it shows what the toolbar over a selection shows with a mouse (Turn into, bold,
  italic, underline, strikethrough, inline code, link; `editor/selection-toolbar.ts`): the system's
  own menu sits on the selection here, so nothing floats there. It sits
  on top of the on-screen keyboard: iOS keeps the layout viewport when the keyboard opens and
  shrinks only the visual viewport, so the bar follows `visualViewport`; Android resizes the
  window, and the same sum comes out at zero.
-->
<script lang="ts">
  import { onMount } from "svelte";
  import type { Command } from "prosemirror-state";
  import type { EditorView } from "prosemirror-view";

  import { toolbar } from "../editor/commands";
  import { openCursorMenu } from "../editor/handle";
  import { FORMATS, formattable, markActive, openTurnInto, selectedKind, turnInto } from "../editor/selection-toolbar";
  import { inTable } from "../editor/table";
  import { t } from "./i18n/i18n";
  import Icon from "./ui/Icon.svelte";
  import { windowShrunk } from "./ui/keyboard";

  let { view }: { view: EditorView } = $props();

  let keyboard = $state(0);
  /** Text is selected: the bar shows formatting for it. */
  let selecting = $state(false);
  /** Which formatting the selection has, by name. */
  let active = $state<Record<string, boolean>>({});
  let turnLabel = $state(t("Turn into"));
  /** In a table's cell: no Turn into, and no block kinds. */
  let cell = $state(false);

  function readSelection() {
    const state = view.state;
    cell = inTable(state);
    selecting = formattable(state);
    if (!selecting) return;
    active = Object.fromEntries(FORMATS.map((f) => [f.name, !!f.mark && markActive(state, f.mark)]));
    turnLabel = selectedKind(state)?.label ?? t("Turn into");
  }

  onMount(() => {
    // The selection changes with the system's handles, which ProseMirror reads a moment later.
    const changed = () => setTimeout(readSelection);
    document.addEventListener("selectionchange", changed);
    view.dom.addEventListener("keyup", changed);
    readSelection();
    return () => {
      document.removeEventListener("selectionchange", changed);
      view.dom.removeEventListener("keyup", changed);
    };
  });

  function turnIntoMenu(e: PointerEvent) {
    e.preventDefault();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    openTurnInto(
      r,
      selectedKind(view.state)?.kind ?? null,
      (kind) => {
        turnInto(kind)(view.state, view.dispatch);
        view.focus();
        readSelection();
      },
      undefined,
      false,
    );
  }
  /** The keyboard is up: it covers the window (iOS, Android 15+), or it shrank it (older Android). */
  let up = $state(false);

  onMount(() => {
    const vv = window.visualViewport;
    if (!vv) return;
    const place = () => {
      // Where the bar sits: above the keyboard, in the terms of the box fixed elements are placed
      // in. That box is the root's client height: iOS's innerHeight can be a little shorter, and
      // the bar would then sit partly behind the keyboard.
      keyboard = Math.max(0, Math.round(document.documentElement.clientHeight - vv.height - vv.offsetTop));
      // Whether the keyboard is up: what's visible is shorter than the window, wherever iOS has
      // moved it to, or the keyboard shrank the window (Android).
      up = window.innerHeight - vv.height > 120 || windowShrunk();
      document.documentElement.style.setProperty("--keyboard", `${keyboard}px`);
      // Where the keyboard covers the window rather than shrinking it (Android 15 and later draw
      // edge to edge), the editor has to keep the cursor above the keyboard and this bar itself.
      const bar = 64;
      view.setProps({ scrollMargin: { top: 64, left: 5, right: 5, bottom: keyboard + bar } });
      if (up && view.hasFocus()) {
        const caret = view.coordsAtPos(view.state.selection.head);
        const limit = vv.offsetTop + vv.height - bar;
        if (caret.bottom > limit) window.scrollBy({ top: caret.bottom - limit + 8 });
      }
    };
    place();
    vv.addEventListener("resize", place);
    vv.addEventListener("scroll", place);
    // Where the keyboard shrinks the window (Android, since the app gives the keyboard's room
    // back: MainActivity.kt), the visual viewport can report it before the window's own height
    // changes: look again once it has.
    window.addEventListener("resize", place);
    return () => {
      vv.removeEventListener("resize", place);
      vv.removeEventListener("scroll", place);
      window.removeEventListener("resize", place);
      document.documentElement.style.removeProperty("--keyboard");
    };
  });

  // pointerdown, not click: a click would take the focus from the editor and close the keyboard.
  function run(command: Command) {
    return (e: PointerEvent) => {
      e.preventDefault();
      command(view.state, view.dispatch, view);
      // The link form takes the focus for its own field.
      if (!document.activeElement?.closest(".link-editor")) view.focus();
      readSelection();
    };
  }

  /** Types a `/`, after a space if needed, which opens the block menu. */
  function blocks(e: PointerEvent) {
    e.preventDefault();
    const { state } = view;
    const at = state.selection.$from;
    const before = at.parent.textBetween(Math.max(0, at.parentOffset - 1), at.parentOffset);
    view.dispatch(state.tr.insertText(before === "" || /\s/.test(before) ? "/" : " /"));
    view.focus();
  }

  function blockMenu(e: PointerEvent) {
    e.preventDefault();
    openCursorMenu(view, e.currentTarget as HTMLElement);
  }

  function hide(e: PointerEvent) {
    e.preventDefault();
    view.dom.blur();
  }
</script>

<div class="phone-toolbar" class:keyboard-up={up} class:away={!up} role="toolbar" aria-label={t("Formatting")}>
  {#if selecting}
  {#if !cell}
  <button class="tb-turn" aria-label={t("Turn into")} aria-haspopup="menu" onpointerdown={turnIntoMenu}>{turnLabel}<Icon name="chevron-down" size={16} /></button>
  <span class="tb-sep"></span>
  {/if}
  {#each FORMATS as f (f.name)}
    <button aria-label={f.name} aria-pressed={active[f.name] ?? false} class:on={active[f.name]} onpointerdown={run(f.run)}><Icon name={f.icon} size={20} /></button>
  {/each}
  <button aria-label={t("Hide keyboard")} class="hide" onpointerdown={hide}><Icon name="keyboard-off" size={20} /></button>
  {:else}
  {#if !cell}
  <button aria-label={t("Add a block")} onpointerdown={blocks}><Icon name="plus" size={20} /></button>
  <!-- The block's menu: on a phone the margin is too narrow for a handle beside each block. -->
  <button aria-label={t("Block menu")} aria-haspopup="menu" onpointerdown={blockMenu}><Icon name="grip-vertical" size={20} /></button>
  <span class="tb-sep"></span>
  <button aria-label={t("Heading")} onpointerdown={run(toolbar.heading)}><Icon name="heading" size={20} /></button>
  <button aria-label={t("Bulleted list")} onpointerdown={run(toolbar.toggleKind("bulleted"))}><Icon name="list" size={20} /></button>
  <button aria-label={t("To-do")} onpointerdown={run(toolbar.toggleKind("todo"))}><Icon name="square-check" size={20} /></button>
  {/if}
  <button aria-label={t("Bold")} onpointerdown={run(toolbar.bold)}><Icon name="bold" size={20} /></button>
  <button aria-label={t("Italic")} onpointerdown={run(toolbar.italic)}><Icon name="italic" size={20} /></button>
  <button aria-label={t("Outdent")} onpointerdown={run(toolbar.outdent)}><Icon name="list-indent-decrease" size={20} /></button>
  <button aria-label={t("Indent")} onpointerdown={run(toolbar.indent)}><Icon name="list-indent-increase" size={20} /></button>
  <span class="tb-sep"></span>
  <button aria-label={t("Undo")} onpointerdown={run(toolbar.undo)}><Icon name="undo-2" size={20} /></button>
  <button aria-label={t("Redo")} onpointerdown={run(toolbar.redo)}><Icon name="redo-2" size={20} /></button>
  <button aria-label={t("Hide keyboard")} class="hide" onpointerdown={hide}><Icon name="keyboard-off" size={20} /></button>
  {/if}
</div>
