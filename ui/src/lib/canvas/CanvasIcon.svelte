<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- One of the canvas's icons (./icons.ts), or one of the app's: decorative, as Icon is. -->
<script lang="ts">
  import { ICONS, type IconName } from "../icons/icons";
  import { CANVAS_ICONS, type CanvasIconName } from "./icons";

  let { name, size = 16 }: { name: IconName | CanvasIconName; size?: number } = $props();
  const body = $derived((CANVAS_ICONS as Record<string, string>)[name] ?? (ICONS as Record<string, string>)[name] ?? "");
</script>

<svg
  class="icon"
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.75"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true">{@html body}</svg
>
