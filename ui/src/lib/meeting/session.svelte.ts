// SPDX-License-Identifier: AGPL-3.0-or-later

// The meeting this window is recording, if any, and what happens after: the audio saved with the
// meeting's page, then transcribed with the model chosen. A summary is written only when the
// person asks for it (`summarize`), from the transcript and the notes. The status the meeting's
// page shows comes from its row (so every device sees it); this only adds the recording itself,
// which only this device has.
//
// In the apps the platform records (see `NativeMeetingRecorder`), and the finished file goes to
// the core by its path. In the browser, the browser records, and the bytes go over as base64.

import type { CoreClient } from "../../core/client";
import type { PageId } from "../../core/types";
import { type Catalog, defaultRef, findModel, forUse } from "../ai/catalog";
import { base64, BrowserRecorder, type MeetingRecorder, NativeMeetingRecorder, type Recording } from "./recorder";

export interface Choice {
  transcription: string;
  /** The model a summary is written with, when asked for. */
  summaries: string | null;
  language: string | null;
}

/** What's kept beside a native recording, to finish it if the app stops first. */
export interface RecordingMeta {
  page: PageId | null;
  title: string;
  /** Local, `YYYY-MM-DDTHH:MM`. */
  at: string;
  choice: Choice;
}

interface Session {
  page: PageId | null;
  recorder: MeetingRecorder | null;
  choice: Choice | null;
  /** Ticks while recording, so the time and level redraw. */
  tick: number;
  problem: string | null;
}

export const session = $state<Session>({ page: null, recorder: null, choice: null, tick: 0, problem: null });

// ---- This device's choices for meetings, kept on the device ----

const KEYS = {
  transcription: "drusite.meetings.transcription",
  summaries: "drusite.meetings.summaries",
  language: "drusite.meetings.language",
  computer: "drusite.meetings.computerSound",
  consent: "drusite.meetings.consent",
};

function stored(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key: string, value: string | null): void {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Private browsing: the choice lasts as long as the window.
  }
}

export const prefs = {
  get consented(): boolean {
    return stored(KEYS.consent) === "1";
  },
  consent(): void {
    store(KEYS.consent, "1");
  },
  get computerSound(): boolean {
    return stored(KEYS.computer) === "1";
  },
  set computerSound(on: boolean) {
    store(KEYS.computer, on ? "1" : "0");
  },
  get language(): string {
    return stored(KEYS.language) ?? "";
  },
  set language(l: string) {
    store(KEYS.language, l || null);
  },
  set transcription(ref: string | null) {
    store(KEYS.transcription, ref);
  },
  set summaries(ref: string | null) {
    store(KEYS.summaries, ref);
  },
};

/** The chat models a summary can be written with: those in the same place as `transcription`
 *  when it's on this device (both run here), else any on the server or in the account. */
export function summarisers(catalog: Catalog, transcription: string | null) {
  const here = transcription?.startsWith("device:") ?? false;
  return forUse(catalog.groups, "chat").filter((g) => (g.place === "device") === here);
}

/** The models this device uses for meetings: the ones chosen here, while they're still offered,
 *  else the defaults. */
export function savedChoice(catalog: Catalog): Choice {
  const pick = (key: string, use: "transcription" | "chat", feature: "transcription" | "summaries") => {
    const kept = stored(key);
    const groups = forUse(catalog.groups, use);
    return kept && findModel(groups, kept) ? kept : defaultRef(catalog, feature);
  };
  const transcription = pick(KEYS.transcription, "transcription", "transcription");
  let summaries = pick(KEYS.summaries, "chat", "summaries");
  const fits = summarisers(catalog, transcription);
  if (!findModel(fits, summaries)) summaries = fits[0]?.models[0]?.ref ?? null;
  return { transcription: transcription ?? "", summaries, language: prefs.language || null };
}

// ---- Recording ----

let timer: ReturnType<typeof setInterval> | null = null;

/** `Meeting, 7 Dec 2026, 14:05` and its local `YYYY-MM-DDTHH:MM`, for a meeting made now. */
export function meetingTitle(now = new Date()): { title: string; at: string } {
  const date = now.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  const time = now.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  const pad = (n: number) => String(n).padStart(2, "0");
  const at = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}T${pad(now.getHours())}:${pad(now.getMinutes())}`;
  return { title: `Meeting, ${date}, ${time}`, at };
}

/**
 * Starts recording into a meeting's page: `target`, or the page `target()` makes once the
 * microphone works (so a microphone that can't be used leaves no empty meeting behind). Throws
 * with words when the microphone can't be used. `computerSound` mixes in what the computer plays,
 * where the app can (desktops).
 */
export async function startRecording(
  client: CoreClient,
  target: PageId | (() => Promise<PageId>),
  meeting: { title: string; at: string },
  choice: Choice,
  computerSound = false,
): Promise<PageId> {
  if (session.recorder) throw new Error("A meeting is already being recorded. Stop it first.");
  const native = client.recorder;
  let recorder: MeetingRecorder;
  const known = typeof target === "function" ? null : target;
  const meta = (page: PageId | null): string => JSON.stringify({ page, ...meeting, choice } satisfies RecordingMeta);
  if (native) {
    const r = new NativeMeetingRecorder(native, () => void stopRecording(client).catch(() => {}));
    await r.start(computerSound, meta(known));
    recorder = r;
  } else {
    const r = new BrowserRecorder();
    await r.start();
    recorder = r;
  }
  let page: PageId;
  if (known) page = known;
  else {
    try {
      page = await (target as () => Promise<PageId>)();
    } catch (e) {
      recorder.discard();
      throw e;
    }
    if (native) void native.note(meta(page)).catch(() => {});
  }
  session.page = page;
  session.recorder = recorder;
  session.choice = choice;
  session.problem = null;
  timer = setInterval(() => (session.tick += 1), 250);
  void client.setMeetingStatus(page, "Recording").catch(() => {});
  window.addEventListener("beforeunload", warnBeforeLeaving);
  return page;
}

function warnBeforeLeaving(e: BeforeUnloadEvent) {
  // The apps' recorder keeps going and is offered back; the browser's would be lost.
  if (session.recorder instanceof BrowserRecorder) e.preventDefault();
}

function finishSession(): void {
  if (timer) clearInterval(timer);
  timer = null;
  session.recorder = null;
  session.page = null;
  window.removeEventListener("beforeunload", warnBeforeLeaving);
}

/** Stops recording, then saves and transcribes it. */
export async function stopRecording(client: CoreClient): Promise<void> {
  const { recorder, page, choice } = session;
  if (!recorder || !page || !choice) return;
  // Cleared first, so a second Stop (the bar's and Android's notification's at once) does nothing.
  finishSession();
  const recording = await recorder.stop();
  await process(client, page, recording, choice);
}

/** Stops recording and throws it away. `was` is what the meeting said before (Transcribed, when
 *  an earlier recording was), else nothing. */
export function discardRecording(client: CoreClient, was: string | null = null): void {
  const page = session.page;
  session.recorder?.discard();
  finishSession();
  if (page) void client.setMeetingStatus(page, was).catch(() => {});
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Saves a recording (or an uploaded file) with the meeting, at the end of its Transcript tab,
 *  then has it transcribed under it. */
export async function process(client: CoreClient, page: PageId, file: Recording | File, choice: Choice): Promise<void> {
  const name = file.name;
  const mime = (file instanceof File ? file.type : file.mime) || "audio/webm";
  try {
    await client.setMeetingStatus(page, "Saving the recording…");
    const kind =
      !(file instanceof File) && "path" in file
        ? await client.attachMeetingRecording(page, file.path, name, mime)
        : await client.attachMeetingAudio(page, name, mime, await base64(file instanceof File ? file : file.bytes));
    if (kind.type !== "attachment") throw new Error("The recording couldn't be saved.");
    await transcribe(client, page, { blob: kind.blob, name: kind.name, mime: kind.mime }, choice);
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    await client.setMeetingStatus(page, `Failed: ${message}`).catch(() => {});
    throw e;
  }
}

/** Waits, for a while, for the page or the recording to reach the server, then asks again. */
async function untilSynced(here: boolean, ask: () => Promise<void>): Promise<void> {
  for (let tries = 0; ; tries++) {
    try {
      await ask();
      return;
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      if (!here && /hasn't reached the server/.test(message) && tries < 90) {
        await sleep(2000);
        continue;
      }
      throw e;
    }
  }
}

/** Starts transcribing a recording. A recording on its way to the server is waited for. */
export async function transcribe(
  client: CoreClient,
  page: PageId,
  audio: { blob: string; name: string; mime: string },
  choice: Choice,
): Promise<void> {
  const here = choice.transcription.startsWith("device:");
  if (!here) await client.setMeetingStatus(page, "Uploading the recording…");
  await untilSynced(here, () =>
    client.transcribeMeeting({ page, ...audio, transcription: choice.transcription, summaries: null, language: choice.language }),
  );
}

/** Starts writing a meeting's summary from its transcript and notes, in place of the Summary
 *  tab's. A page on its way to the server is waited for. The meeting says Summarizing… at once,
 *  as Uploading does for a transcript: the server's own word only arrives as it syncs back (in an
 *  end-to-end encrypted workspace, when the app next asks, every half minute), and until then
 *  the bar would offer Summarize again, each press starting it over. `was` is what the meeting
 *  said before, put back if it can't start. */
export async function summarize(client: CoreClient, page: PageId, summaries: string, was: string | null): Promise<void> {
  // A model on this device says so itself, at once, and puts back what was there if stopped.
  const here = summaries.startsWith("device:");
  if (!here) await client.setMeetingStatus(page, "Summarizing…");
  try {
    await untilSynced(here, () => client.summarizeMeeting(page, summaries));
  } catch (e) {
    if (!here) await client.setMeetingStatus(page, was).catch(() => {});
    throw e;
  }
}
