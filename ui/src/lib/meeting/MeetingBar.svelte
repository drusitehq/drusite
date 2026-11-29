<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The bar at the top of a meeting's page. While this device records it: a red dot, the time, a
  level meter, Pause and Stop; "Paused for a call. Resume" after a phone call on iOS. Otherwise, where the meeting is up to, from its row's Status (so
  every device shows the same): Transcribing: part 3 of 7, Summarising, or what failed, with Try
  again and Choose another model. Nothing once it's done.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { BlockKind, PageId } from "../../core/types";
  import ModelMenu from "../ai/ModelMenu.svelte";
  import { type Catalog, defaultRef, forUse, loadCatalog } from "../ai/catalog";
  import Icon from "../ui/Icon.svelte";
  import { clock } from "./recorder";
  import { discardRecording, session, stopRecording, transcribe } from "./session.svelte";

  let {
    client,
    page,
    onerror,
  }: {
    client: CoreClient;
    page: PageId;
    onerror: (e: unknown) => void;
  } = $props();

  let status = $state<string | null>(null);
  let audio = $state<{ blob: string; name: string; mime: string } | null>(null);
  let retrying = $state(false);
  let catalog = $state<Catalog | null>(null);
  let other = $state<string | null>(null);

  async function refresh() {
    try {
      const { row } = await client.rowCells(page);
      const cell = row?.cells.find((c) => c.property === "status");
      status = cell?.value?.type === "text" ? cell.value.value : null;
    } catch {
      status = null;
    }
  }

  /** The recording in the page's Transcript tab, for Try again. */
  async function findAudio() {
    try {
      const view = await client.openPage(page);
      void client.closePage(page);
      const kind = view.blocks.map((b) => b.kind).find((k): k is Extract<BlockKind, { type: "attachment" }> => k.type === "attachment" && /^(audio|video)\//.test(k.mime));
      audio = kind ? { blob: kind.blob, name: kind.name, mime: kind.mime } : null;
    } catch {
      audio = null;
    }
  }

  onMount(() => {
    void refresh();
    const stop = client.subscribe((e) => {
      if (e.type === "pagesChanged") void refresh();
    });
    return stop;
  });

  const recording = $derived(session.page === page && session.recorder !== null);
  const failed = $derived(status?.startsWith("Failed") ?? false);
  const working = $derived(!!status && !failed && !["Done", "Stopped", "Recording"].includes(status));
  const elapsed = $derived((session.tick, recording ? clock(session.recorder!.elapsed()) : "00:00"));
  const level = $derived((session.tick, recording ? session.recorder!.level() : 0));
  const silent = $derived((session.tick, recording && session.recorder!.silent()));
  // The recorder isn't reactive itself: these follow the tick.
  const paused = $derived((session.tick, recording && session.recorder!.paused));
  const interrupted = $derived((session.tick, recording && session.recorder!.interrupted));
  const problem = $derived((session.tick, recording ? session.recorder!.problem : null));

  $effect(() => {
    if (failed) {
      void findAudio();
      void loadCatalog(client).then((c) => {
        catalog = c;
        other = defaultRef(c, "transcription");
      });
    }
  });

  async function stop() {
    try {
      await stopRecording(client);
    } catch (e) {
      onerror(e);
    }
  }

  async function again(transcription?: string) {
    if (!audio || !catalog) return;
    retrying = true;
    try {
      const t = transcription ?? defaultRef(catalog, "transcription");
      const here = t?.startsWith("device:") ?? false;
      const s = forUse(catalog.groups, "chat").filter((g) => (g.place === "device") === here)[0]?.models[0]?.ref;
      const summaries = (() => {
        const d = defaultRef(catalog, "summaries");
        return d && d.startsWith("device:") === here ? d : s;
      })();
      if (!t || !summaries) throw new Error("Choose a transcription model and a chat model in Settings › AI.");
      await transcribe(client, page, audio, { transcription: t, summaries, language: null });
    } catch (e) {
      onerror(e);
    } finally {
      retrying = false;
    }
  }
</script>

{#if recording}
  <div class="meeting-bar recording" role="status" aria-label="Recording">
    <span class="meeting-dot" aria-hidden="true"></span>
    <span class="meeting-time">{elapsed}</span>
    <span class="meeting-level" aria-hidden="true"><span style:width="{Math.round(level * 100)}%"></span></span>
    {#if interrupted}
      <span class="meeting-warn">Paused for a call.</span>
    {:else if silent}
      <span class="meeting-warn">No sound from {session.recorder?.device()}. Check it isn't muted.</span>
    {:else if problem}
      <span class="meeting-warn">{problem}</span>
    {:else if paused}
      <span class="meeting-warn">Paused</span>
    {/if}
    <span class="meeting-gap"></span>
    {#if paused}
      <button class="btn small" onclick={() => session.recorder?.resume()}><Icon name="circle-dot" size={14} />Resume</button>
    {:else}
      <button class="btn small" onclick={() => session.recorder?.pause()}><Icon name="square" size={14} />Pause</button>
    {/if}
    <button class="btn small primary" onclick={stop}>Stop</button>
    <button class="btn small ghost" aria-label="Discard the recording" title="Discard the recording" onclick={() => discardRecording(client)}>
      <Icon name="trash-2" size={14} />
    </button>
  </div>
{:else if working}
  <div class="meeting-bar" role="status">
    <Icon name="loader-circle" size={14} class="spin" />
    <span>{status}</span>
    <span class="meeting-gap"></span>
    <button class="btn small ghost" onclick={() => client.stopMeeting(page).catch(onerror)}>Stop</button>
  </div>
{:else if failed}
  <div class="meeting-bar failed" role="alert">
    <Icon name="circle-alert" size={14} />
    <span class="meeting-failure">{status}</span>
    <span class="meeting-gap"></span>
    {#if audio}
      <button class="btn small" disabled={retrying} onclick={() => again()}>Try again</button>
      {#if catalog && forUse(catalog.groups, "transcription").length > 1}
        <ModelMenu
          groups={forUse(catalog.groups, "transcription")}
          label="Choose another model"
          value={other}
          valueName="Choose another model"
          onpick={(r) => {
            other = r;
            void again(r);
          }}
        />
      {/if}
    {/if}
  </div>
{/if}
