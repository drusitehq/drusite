<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A workspace's mark: its emoji, or its name's first letter on the accent's soft tint. -->
<script lang="ts">
  let { name, icon, size = 20 }: { name: string; icon: string; size?: number } = $props();
  const letter = $derived((name.trim()[0] ?? "?").toUpperCase());
</script>

<span class="workspace-mark-letter" class:emoji={!!icon} style:--mark-size="{size}px" aria-hidden="true">{icon || letter}</span>
