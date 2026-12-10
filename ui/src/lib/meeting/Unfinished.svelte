<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A recording the app didn't get to finish (it was closed, crashed, or the phone ended it while
  recording), offered back when the app opens: "A recording from 14:05 (32 min) wasn't
  finished. Transcribe it · Delete". The apps' recorders write to disk as they go, so what was
  recorded is all there. Transcribe it goes on as Stop would have: into the meeting's page (or a
  new one, if that page is gone), with the models chosen when it started.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient, UnfinishedRecording } from "../../core/client";
  import { dayAt, formatDate, formatTime, today } from "../../core/time";
  import type { PageId } from "../../core/types";
  import { defaultRef, loadCatalog } from "../ai/catalog";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import { recordingName } from "./recorder";
  import { type Choice, meetingTitle, process, type RecordingMeta, session } from "./session.svelte";

  let {
    client,
    onopen,
    onerror,
  }: {
    client: CoreClient;
    onopen: (page: PageId) => void;
    onerror: (e: unknown) => void;
  } = $props();

  let left = $state<UnfinishedRecording[]>([]);
  let busy = $state(false);

  onMount(() => {
    void client.recorder
      ?.unfinished()
      .then((list) => (left = list))
      .catch(() => {});
  });

  // Not while a meeting is being recorded: one thing at a time.
  const first = $derived(session.recorder ? null : (left[0] ?? null));

  /** "14:05", or "27 Nov, 14:05" on another day. */
  function when(ms: number): string {
    const time = formatTime(ms, { hour: "2-digit", minute: "2-digit" });
    if (dayAt(ms) === today()) return time;
    return t("{date}, {time}", { date: formatDate(ms, { day: "numeric", month: "short" }), time });
  }

  /** "32 min", "1 h 5 min", "under a minute". */
  function length(seconds: number): string {
    const m = Math.round(seconds / 60);
    if (m < 1) return t("under a minute");
    if (m < 60) return plural(m, "{n} min", "{n} min");
    return m % 60 ? t("{hours} h {minutes} min", { hours: Math.floor(m / 60), minutes: m % 60 }) : plural(Math.floor(m / 60), "{n} h", "{n} h");
  }

  function meta(r: UnfinishedRecording): Partial<RecordingMeta> {
    try {
      return JSON.parse(r.meta) as Partial<RecordingMeta>;
    } catch {
      return {};
    }
  }

  async function pageFor(r: UnfinishedRecording, m: Partial<RecordingMeta>): Promise<PageId> {
    if (m.page) {
      try {
        await client.openPage(m.page);
        void client.closePage(m.page);
        return m.page;
      } catch {
        // Deleted since: a new meeting takes it.
      }
    }
    const made = meetingTitle(new Date(r.startedAt));
    return (await client.startMeeting(m.title ?? made.title, m.at ?? made.at)).id;
  }

  async function choiceFor(m: Partial<RecordingMeta>): Promise<Choice> {
    if (m.choice?.transcription && m.choice.summaries) return m.choice;
    const catalog = await loadCatalog(client);
    const transcription = defaultRef(catalog, "transcription");
    const summaries = defaultRef(catalog, "summaries");
    if (!transcription || !summaries) throw new Error(t("Choose a transcription model and a chat model in Settings › AI, then try again."));
    return { transcription, summaries, language: null };
  }

  async function transcribe(r: UnfinishedRecording) {
    busy = true;
    try {
      const m = meta(r);
      const choice = await choiceFor(m);
      const page = await pageFor(r, m);
      left = left.filter((x) => x.id !== r.id);
      onopen(page);
      const extension = r.path.split(".").pop() || "audio";
      // The page's bar shows how it goes from here.
      void process(client, page, { path: r.path, id: r.id, mime: r.mime, name: recordingName(new Date(r.startedAt), extension), seconds: r.seconds }, choice).catch(() => {});
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function remove(r: UnfinishedRecording) {
    busy = true;
    try {
      await client.recorder?.delete(r.id);
      left = left.filter((x) => x.id !== r.id);
      const page = meta(r).page;
      // Its page said it was recording; it isn't any more.
      if (page) void client.setMeetingStatus(page, null).catch(() => {});
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if first}
  <div class="toast toast-rich meeting-unfinished" role="status">
    <Icon name="mic" />
    <span class="toast-text">{t("A recording from {when} ({length}) wasn't finished.", { when: when(first.startedAt), length: length(first.seconds) })}</span>
    <span class="toast-actions">
      <button class="toast-action" disabled={busy} onclick={() => transcribe(first)}>{t("Transcribe it")}</button>
      <button class="toast-action" disabled={busy} onclick={() => remove(first)}>{t("Delete")}</button>
    </span>
  </div>
{/if}
