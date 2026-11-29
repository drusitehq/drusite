// SPDX-License-Identifier: AGPL-3.0-or-later

// The meeting this window is recording, if any, and what happens after: the audio saved with the
// meeting's page, then transcribed and summarised with the models chosen when it started. The
// status the meeting's page shows comes from its row (so every device sees it); this only adds
// the recording itself, which only this device has.

import type { CoreClient } from "../../core/client";
import type { PageId } from "../../core/types";
import { base64, type Recording, Recorder } from "./recorder";

export interface Choice {
  transcription: string;
  summaries: string;
  language: string | null;
}

interface Session {
  page: PageId | null;
  recorder: Recorder | null;
  choice: Choice | null;
  /** Ticks while recording, so the time and level redraw. */
  tick: number;
  problem: string | null;
}

export const session = $state<Session>({ page: null, recorder: null, choice: null, tick: 0, problem: null });

let timer: ReturnType<typeof setInterval> | null = null;

/**
 * Starts recording, then makes the meeting's page with `makePage` (so a microphone that can't be
 * used leaves no empty meeting behind). Throws with words when the microphone can't be used.
 */
export async function startRecording(client: CoreClient, makePage: () => Promise<PageId>, choice: Choice): Promise<PageId> {
  if (session.recorder) throw new Error("A meeting is already being recorded. Stop it first.");
  const recorder = new Recorder();
  await recorder.start();
  let page: PageId;
  try {
    page = await makePage();
  } catch (e) {
    recorder.discard();
    throw e;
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
  if (session.recorder) e.preventDefault();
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
  const recording = await recorder.stop();
  finishSession();
  await process(client, page, recording, choice);
}

/** Stops recording and throws it away. */
export function discardRecording(client: CoreClient): void {
  const page = session.page;
  session.recorder?.discard();
  finishSession();
  if (page) void client.setMeetingStatus(page, null).catch(() => {});
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Saves a recording (or an uploaded file) with the meeting, then has it transcribed. */
export async function process(client: CoreClient, page: PageId, file: Recording | File, choice: Choice): Promise<void> {
  const bytes = file instanceof File ? file : file.bytes;
  const name = file instanceof File ? file.name : file.name;
  const mime = (file instanceof File ? file.type : file.mime) || "audio/webm";
  try {
    await client.setMeetingStatus(page, "Saving the recording…");
    const kind = await client.attachMeetingAudio(page, name, mime, await base64(bytes));
    if (kind.type !== "attachment") throw new Error("The recording couldn't be saved.");
    await transcribe(client, page, { blob: kind.blob, name: kind.name, mime: kind.mime }, choice);
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    await client.setMeetingStatus(page, `Failed: ${message}`).catch(() => {});
    throw e;
  }
}

/** Starts transcribing. A recording on its way to the server is waited for, for a while. */
export async function transcribe(
  client: CoreClient,
  page: PageId,
  audio: { blob: string; name: string; mime: string },
  choice: Choice,
): Promise<void> {
  const here = choice.transcription.startsWith("device:");
  if (!here) await client.setMeetingStatus(page, "Uploading the recording…");
  for (let tries = 0; ; tries++) {
    try {
      await client.transcribeMeeting({ page, ...audio, ...choice });
      return;
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      // Still syncing: the page or the file hasn't reached the server.
      if (!here && /hasn't reached the server/.test(message) && tries < 90) {
        await sleep(2000);
        continue;
      }
      throw e;
    }
  }
}
