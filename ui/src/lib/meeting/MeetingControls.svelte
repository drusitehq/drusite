<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A meeting's controls, at the end of its tab bar (the editor mounts them there, editor/meeting-
  host.ts), as Notion's Start transcribing sits by its tabs:

  - Nothing going on: Summarize (Regenerate once there's a summary) on the Summary tab, the
    settings (models, language, the computer's sound, Upload a recording), and Start
    transcribing (Resume transcribing once there's a recording).
  - Recording here: a red dot, the time, a level meter, Pause or Resume, Stop, and a menu to
    throw the recording away. Paused, the dot stops and says so.
  - Transcribing or summarizing (here or elsewhere): what it's doing, and Stop.
  - Failed: why, Try again, and the settings to choose another model.

  What it's doing comes from the meeting's row (its Status and the page's progress), so every
  device shows the same.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { BlockKind, PageId, PageInfo } from "../../core/types";
  import type { MeetingTabs } from "../../editor/meeting-host";
  import { type Catalog, findModel, forUse, loadCatalog } from "../ai/catalog";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Menu from "../ui/Menu.svelte";
  import Popover from "../ui/Popover.svelte";
  import { hint } from "../ui/hint";
  import MeetingSettings from "./MeetingSettings.svelte";
  import { clock } from "./recorder";
  import {
    type Choice,
    discardRecording,
    meetingTitle,
    prefs,
    process,
    savedChoice,
    session,
    startRecording,
    stopRecording,
    summarize,
    transcribe,
  } from "./session.svelte";

  let {
    client,
    page,
    tabs,
    onerror,
    onopen,
  }: {
    client: CoreClient;
    page: PageId;
    /** The tab bar's state; changes as tabs are switched and filled. */
    tabs: MeetingTabs;
    onerror: (e: unknown) => void;
    onopen: (page: PageId) => void;
  } = $props();

  /** The Status choice, and the words while something runs or when it failed. */
  let status = $state<string | null>(null);
  let progress = $state<string | null>(null);
  let catalog = $state<Catalog | null>(null);
  let choice = $state<Choice | null>(null);
  let canComputer = $state(false);
  let busy = $state(false);
  /** Summarize was pressed and hasn't started yet. */
  let asking = $state(false);

  let startButton = $state<HTMLButtonElement | null>(null);
  let settingsButton = $state<HTMLButtonElement | null>(null);
  let moreButton = $state<HTMLButtonElement | null>(null);
  let summaryButton = $state<HTMLButtonElement | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);
  /** What's open: the settings, the first-time word about consent, "no model", the recording's
   *  menu, or "replace the summary?". */
  let open = $state<null | "settings" | "consent" | "no-model" | "more" | "replace">(null);
  let openFrom = $state<HTMLElement | null>(null);
  /** Why the settings were opened, said at their top. */
  let settingsNote = $state<string | null>(null);

  function tip(node: HTMLElement, label: string) {
    hint(node, label);
    return { update: (l: string) => hint(node, l) };
  }

  function progressOf(pages: PageInfo[]): string | null {
    const p = pages.find((x) => x.id === page)?.properties.find((x) => x.name === "Meeting progress");
    return p?.value.type === "text" ? p.value.value : null;
  }

  async function refresh(pages?: PageInfo[]) {
    try {
      const { row } = await client.rowCells(page);
      const cell = row?.cells.find((c) => c.property === "status");
      status = cell?.value?.type === "status" ? cell.value.value : cell?.value?.type === "text" ? cell.value.value : null;
      progress = progressOf(pages ?? (await client.listPages()));
    } catch {
      status = null;
    }
  }

  onMount(() => {
    void refresh();
    void client.recorder
      ?.abilities()
      .then((a) => (canComputer = a.computerSound))
      .catch(() => {});
    void loadCatalog(client)
      .then((c) => {
        catalog = c;
        choice = savedChoice(c);
      })
      .catch(() => {});
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = client.subscribe((e) => {
      if (e.type === "pagesChanged") {
        progress = progressOf(e.pages);
        clearTimeout(timer);
        timer = setTimeout(() => void refresh(e.pages), 60);
      }
      if (e.type === "aiChanged")
        void loadCatalog(client).then((c) => {
          catalog = c;
          choice = savedChoice(c);
        });
    });
    // The page's ⋯ "Start transcribing" (App.svelte) asks for this page.
    const asked = (e: Event) => {
      if ((e as CustomEvent<{ page: PageId }>).detail.page === page) void start();
    };
    window.addEventListener("drusite:meeting-record", asked);
    return () => {
      stop();
      clearTimeout(timer);
      window.removeEventListener("drusite:meeting-record", asked);
    };
  });

  const recordingHere = $derived(session.page === page && session.recorder !== null);
  const recordingElsewhere = $derived(session.recorder !== null && session.page !== page);
  // The recorder isn't reactive itself: these follow the tick.
  const elapsed = $derived((session.tick, recordingHere ? clock(session.recorder!.elapsed()) : "00:00"));
  const level = $derived((session.tick, recordingHere ? session.recorder!.level() : 0));
  const paused = $derived((session.tick, recordingHere && session.recorder!.paused));
  const interrupted = $derived((session.tick, recordingHere && session.recorder!.interrupted));
  const silent = $derived((session.tick, recordingHere && session.recorder!.silent()));
  const problem = $derived((session.tick, recordingHere ? session.recorder!.problem : null));

  const failed = $derived(status === "failed");
  const working = $derived(status === "transcribing" || status === "summarizing");
  /** Recording on another device (or this one's recording was lost). */
  const recordingThere = $derived(status === "recording" && !recordingHere);
  const summarizing = $derived(status === "summarizing");
  /**
   * The row's progress as it's shown: it's stored in English (devices and the server write and
   * read it), so the ones Drusite writes are put in the app's language here; anything else shows
   * as it came.
   */
  function shownProgress(p: string): string {
    const known: Record<string, string> = {
      Recording: t("Recording"),
      "Saving the recording…": t("Saving the recording…"),
      "Uploading the recording…": t("Uploading the recording…"),
      "Transcribing…": t("Transcribing…"),
      "Summarizing…": t("Summarizing…"),
    };
    return known[p] ?? p;
  }

  const failure = $derived((progress ?? t("Something went wrong.")).replace(/^Failed:\s*/i, ""));
  const summaryFailed = $derived(/summar/i.test(progress ?? ""));
  const nothingToSummarize = $derived(!tabs.filled.transcript && !tabs.filled.notes);
  const transcribers = $derived(catalog ? forUse(catalog.groups, "transcription") : []);

  function openAt(what: typeof open, from: HTMLElement | null) {
    openFrom = from;
    open = what;
  }

  async function start() {
    if (session.recorder) {
      if (recordingElsewhere) onerror(new Error(t("A meeting is already being recorded. Stop it first.")));
      return;
    }
    if (!catalog) catalog = await loadCatalog(client).catch(() => null);
    if (!catalog) return onerror(new Error(t("Your models couldn't be loaded. Check your connection, then try again.")));
    choice ??= savedChoice(catalog);
    if (!choice.transcription || !findModel(transcribers, choice.transcription)) return openAt("no-model", startButton);
    if (!prefs.consented) return openAt("consent", startButton);
    busy = true;
    try {
      await startRecording(client, page, meetingTitle(), choice, canComputer && prefs.computerSound);
      // Notes are what you write while it records.
      tabs.show("notes");
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function stop() {
    try {
      await stopRecording(client);
      tabs.show("transcript");
    } catch (e) {
      onerror(e);
    }
  }

  /** What the meeting says when nothing runs, from what its tabs hold. */
  function settled(): string | null {
    return tabs.filled.summary ? "Done" : tabs.filled.transcript ? "Transcribed" : null;
  }

  function discard() {
    discardRecording(client, settled());
  }

  async function summarizeNow(confirmed = false) {
    // Busy from the press on, so another press (the models still loading) doesn't start it twice.
    if (asking) return;
    asking = true;
    try {
      if (!catalog) catalog = await loadCatalog(client);
      choice ??= savedChoice(catalog);
      if (!choice.summaries) {
        settingsNote = t("Choose a model to write the summary with.");
        return openAt("settings", settingsButton);
      }
      if (tabs.filled.summary && !confirmed) return openAt("replace", summaryButton);
      open = null;
      tabs.show("summary");
      // It says Summarizing… before this returns, so the bar shows it working from here on.
      await summarize(client, page, choice.summaries, settled());
    } catch (e) {
      onerror(e);
    } finally {
      asking = false;
    }
  }

  /** The newest recording without a transcript, else the newest, for Try again. */
  async function lastRecording(): Promise<{ blob: string; name: string; mime: string } | null> {
    const view = await client.openPage(page);
    void client.closePage(page);
    type Attachment = Extract<BlockKind, { type: "attachment" }>;
    const audio = view.blocks
      .map((b) => b.kind)
      .filter((k): k is Attachment => k.type === "attachment" && /^(audio|video)\//.test(k.mime));
    const last = audio.at(-1);
    return last ? { blob: last.blob, name: last.name, mime: last.mime } : null;
  }

  async function again() {
    if (summaryFailed) return summarizeNow(true);
    busy = true;
    try {
      if (!catalog) catalog = await loadCatalog(client);
      choice ??= savedChoice(catalog);
      const audio = await lastRecording();
      if (!audio) throw new Error(t("There's no recording to transcribe. Start transcribing, or upload one."));
      if (!choice.transcription) {
        settingsNote = t("Choose a model to transcribe with.");
        return openAt("settings", settingsButton);
      }
      await transcribe(client, page, audio, choice);
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function upload(file: File | undefined) {
    if (!file) return;
    open = null;
    if (!catalog) catalog = await loadCatalog(client).catch(() => null);
    if (!catalog) return;
    choice ??= savedChoice(catalog);
    if (!choice.transcription) return openAt("no-model", startButton);
    tabs.show("transcript");
    // The bar shows how it goes from here.
    void process(client, page, file, choice).catch(onerror);
  }
</script>

<div class="meeting-controls" class:recording={recordingHere}>
  {#if recordingHere}
    <div class="meeting-live" role="status" aria-label={paused ? t("Recording paused") : t("Recording")}>
      <span class="meeting-dot" class:paused aria-hidden="true"></span>
      <span class="meeting-time">{elapsed}</span>
      {#if !paused}<span class="meeting-level" aria-hidden="true"><span style:width="{Math.round(level * 100)}%"></span></span>{/if}
      {#if interrupted}
        <span class="meeting-note">{t("Paused for a call")}</span>
      {:else if paused}
        <span class="meeting-note">{t("Paused")}</span>
      {:else if silent}
        <span class="meeting-note warn" title={t("No sound from {device}. Check it isn't muted.", { device: session.recorder?.device() ?? "" })}>{t("No sound")}</span>
      {:else if problem}
        <span class="meeting-note warn" title={problem}>{problem}</span>
      {/if}
    </div>
    {#if paused}
      <button class="btn small" onclick={() => session.recorder?.resume()}><Icon name="play" size={14} />{t("Resume")}</button>
    {:else}
      <button class="btn small" onclick={() => session.recorder?.pause()}><Icon name="pause" size={14} />{t("Pause")}</button>
    {/if}
    <button class="btn small primary meeting-stop" onclick={stop}><Icon name="square" size={12} />{t("Stop")}</button>
    <button class="icon-btn meeting-more" bind:this={moreButton} use:tip={t("More")} onclick={() => openAt("more", moreButton)}>
      <Icon name="ellipsis" size={16} />
    </button>
  {:else if working}
    <div class="meeting-live" role="status">
      <Icon name="loader-circle" size={14} class="spin" />
      <span class="meeting-progress">{progress ? shownProgress(progress) : summarizing ? t("Summarizing…") : t("Transcribing…")}</span>
    </div>
    <button class="btn small ghost" onclick={() => client.stopMeeting(page).catch(onerror)}>{t("Stop")}</button>
  {:else if recordingThere}
    <div class="meeting-live" role="status">
      <span class="meeting-dot" aria-hidden="true"></span>
      <span class="meeting-progress">{t("Recording on another device")}</span>
    </div>
  {:else}
    {#if failed}
      <div class="meeting-live meeting-failed" role="alert">
        <Icon name="circle-alert" size={14} />
        <span class="meeting-progress" title={failure}>{summaryFailed ? t("The summary failed") : t("Transcribing failed")}</span>
      </div>
      <button class="btn small" disabled={busy || asking} onclick={again}>{t("Try again")}</button>
    {:else if tabs.shown === "summary"}
      <button
        class="btn small ghost meeting-summarize"
        bind:this={summaryButton}
        disabled={busy || asking}
        aria-disabled={nothingToSummarize}
        aria-label={tabs.filled.summary ? t("Regenerate") : t("Summarize")}
        use:tip={nothingToSummarize ? t("Transcribe a recording or write notes first") : tabs.filled.summary ? t("Write the summary again") : t("Summarize the notes and transcript")}
        onclick={() => {
          // Not disabled outright, so its hint still says why.
          if (!nothingToSummarize) void summarizeNow();
        }}
      >
        {#if asking}
          <Icon name="loader-circle" size={14} class="spin" />
        {:else}
          <Icon name={tabs.filled.summary ? "refresh-cw" : "sparkles"} size={14} />
        {/if}
        {tabs.filled.summary ? t("Regenerate") : t("Summarize")}
      </button>
    {/if}
    <button
      class="icon-btn meeting-settings"
      bind:this={settingsButton}
      use:tip={t("Transcription settings")}
      onclick={() => ((settingsNote = null), openAt("settings", settingsButton))}
    >
      <Icon name="sliders-horizontal" size={16} />
    </button>
    <button
      class="btn small primary meeting-start"
      bind:this={startButton}
      disabled={busy || recordingElsewhere}
      title={recordingElsewhere ? t("Another meeting is being recorded") : undefined}
      onclick={start}
    >
      <Icon name="mic" size={14} />{tabs.recorded ? t("Resume transcribing") : t("Start transcribing")}
    </button>
  {/if}
  {#if failed && !recordingHere && !working}
    <p class="meeting-failure" title={failure}>{failure}</p>
  {/if}
  <input
    bind:this={fileInput}
    type="file"
    hidden
    accept="audio/*,video/*,.m4a,.mp3,.wav,.flac,.ogg,.opus,.webm,.mp4,.mov"
    onchange={(e) => {
      void upload(e.currentTarget.files?.[0]);
      e.currentTarget.value = "";
    }}
  />
</div>

{#if open === "settings" && openFrom}
  <Popover anchor={openFrom} label={t("Transcription settings")} width={340} onclose={() => (open = null)}>
    <MeetingSettings
      {client}
      {catalog}
      {canComputer}
      note={settingsNote}
      {choice}
      onchange={(c) => (choice = c)}
      onupload={() => fileInput?.click()}
      onsettings={() => ((open = null), window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "ai" })))}
    />
  </Popover>
{:else if open === "consent" && openFrom}
  <Popover anchor={openFrom} label={t("Before you record")} width={320} onclose={() => (open = null)}>
    <div class="meeting-pop">
      <p class="meeting-pop-title">{t("Tell everyone you're recording")}</p>
      <p class="meeting-pop-text">{t("In many places the law asks for their consent. The audio is saved with this page, and sent to the model you chose to be transcribed.")}</p>
      <div class="meeting-pop-actions">
        <button class="btn small ghost" onclick={() => (open = null)}>{t("Cancel")}</button>
        <button
          class="btn small primary"
          onclick={() => {
            prefs.consent();
            open = null;
            void start();
          }}>{t("Start recording")}</button
        >
      </div>
    </div>
  </Popover>
{:else if open === "no-model" && openFrom}
  <Popover anchor={openFrom} label={t("No transcription model")} width={320} onclose={() => (open = null)}>
    <div class="meeting-pop">
      <p class="meeting-pop-title">{t("Nothing here transcribes audio yet")}</p>
      <p class="meeting-pop-text">{t("Add a provider that does: OpenAI, Mistral, Google and most self-hosted Whisper servers do.")}</p>
      <div class="meeting-pop-actions">
        <button class="btn small ghost" onclick={() => (open = null)}>{t("Not now")}</button>
        <button class="btn small primary" onclick={() => ((open = null), window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "ai" })))}
          >{t("Add a provider")}</button
        >
      </div>
    </div>
  </Popover>
{:else if open === "replace" && openFrom}
  <Popover anchor={openFrom} label={t("Write the summary again")} width={300} onclose={() => (open = null)}>
    <div class="meeting-pop">
      <p class="meeting-pop-title">{t("Write the summary again?")}</p>
      <p class="meeting-pop-text">{t("A new summary replaces this one, with any changes you made to it.")}</p>
      <div class="meeting-pop-actions">
        <button class="btn small ghost" onclick={() => (open = null)}>{t("Cancel")}</button>
        <button class="btn small primary" onclick={() => summarizeNow(true)}>{t("Regenerate")}</button>
      </div>
    </div>
  </Popover>
{:else if open === "more" && openFrom}
  <Menu
    anchor={openFrom}
    label={t("Recording")}
    onclose={() => (open = null)}
    items={[
      ...(recordingElsewhere && session.page ? [{ label: t("Go to the recording"), icon: "mic" as const, run: () => session.page && onopen(session.page) }] : []),
      { label: t("Discard the recording"), icon: "trash-2", danger: true, run: discard },
    ]}
  />
{/if}
