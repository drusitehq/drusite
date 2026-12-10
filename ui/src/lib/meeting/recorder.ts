// SPDX-License-Identifier: AGPL-3.0-or-later

// Recording a meeting. In the apps, the platform's own recorder (`NativeMeetingRecorder`), which
// goes on with the screen locked or the window hidden and writes to disk as it goes. In the
// browser, the browser's recorder (`BrowserRecorder`): audio in small pieces every few seconds,
// kept in memory, so the tab has to stay open. Both give a level meter, pause and resume, and
// the same words when something's wrong.

import type { NativeRecorder, NativeStatus } from "../../core/client";
import { clockAt } from "../../core/time";
import { t } from "../i18n/i18n";

/** A finished recording: bytes from the browser, or a file the app's recorder wrote. */
export type Recording = { mime: string; name: string; seconds: number } & ({ bytes: Blob } | { path: string; id: string });

/** What the meeting bar and the rest of the UI need from either recorder. */
export interface MeetingRecorder {
  readonly paused: boolean;
  /** Paused by the system (a phone call on iOS): "Paused for a call. Resume". */
  readonly interrupted: boolean;
  /** Something the person should know that didn't stop the recording. */
  readonly problem: string | null;
  pause(): void;
  resume(): void;
  /** Seconds recorded, pauses left out. */
  elapsed(): number;
  /** How loud it is now, 0 to 1. */
  level(): number;
  /** Whether nothing has been heard for 30 seconds (a muted or wrong microphone). */
  silent(): boolean;
  /** The microphone's name, for "No sound from …". */
  device(): string;
  stop(): Promise<Recording>;
  discard(): void;
}

/** `meeting-2026-11-28-14-05.ext`, from when it started, on the app's clock (core/time). */
export function recordingName(started: Date, extension: string): string {
  return `meeting-${clockAt(started).replace(/[T:]/g, "-")}.${extension}`;
}

const QUIET = 0.06;
const QUIET_FOR_MS = 30_000;

/** What went wrong getting the microphone, in words, with where to fix it. */
export function micProblem(e: unknown): string {
  const name = (e as { name?: string }).name ?? "";
  if (name === "NotAllowedError" || name === "SecurityError") {
    const ua = navigator.userAgent;
    const where = /iPhone|iPad/.test(ua)
      ? t("Settings › Drusite › Microphone")
      : /Android/.test(ua)
        ? t("Settings › Apps › Drusite › Permissions › Microphone")
        : /Macintosh/.test(ua) && !("chrome" in window)
          ? t("System Settings › Privacy & Security › Microphone")
          : /Windows/.test(ua)
            ? t("Settings › Privacy & security › Microphone, and turn on “Let desktop apps access your microphone”")
            : t("your browser's settings for this site");
    return t("Drusite can't use the microphone. Allow it in {where}.", { where });
  }
  if (name === "NotFoundError" || name === "OverconstrainedError") return t("No microphone was found. Plug one in, or choose another in your system's sound settings.");
  if (name === "NotReadableError") return t("The microphone is busy: another app may be using it.");
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") return t("This browser can't record. Upload a recording instead.");
  return t("The microphone couldn't start: {message}", { message: (e as Error).message ?? String(e) });
}

/** The kinds of recording a browser makes, best first: small, and readable by the server. */
const TYPES = ["audio/webm;codecs=opus", "audio/ogg;codecs=opus", "audio/mp4;codecs=mp4a.40.2", "audio/mp4", "audio/webm"];

const extension = (mime: string) => (mime.includes("mp4") ? "m4a" : mime.includes("ogg") ? "ogg" : "webm");

export class BrowserRecorder implements MeetingRecorder {
  readonly interrupted = false;
  readonly problem: string | null = null;
  private stream: MediaStream | null = null;
  private recorder: MediaRecorder | null = null;
  private context: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private chunks: Blob[] = [];
  private startedAt = 0;
  private pausedFor = 0;
  private pausedAt: number | null = null;
  private quietSince: number | null = null;

  /** Asks for the microphone and starts. Throws with words from `micProblem`. */
  async start(): Promise<void> {
    if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") throw new Error(micProblem(null));
    try {
      this.stream = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 },
      });
    } catch (e) {
      throw new Error(micProblem(e));
    }
    const mimeType = TYPES.find((t) => MediaRecorder.isTypeSupported?.(t));
    this.recorder = new MediaRecorder(this.stream, { ...(mimeType ? { mimeType } : {}), audioBitsPerSecond: 32_000 });
    this.recorder.ondataavailable = (e) => {
      if (e.data.size > 0) this.chunks.push(e.data);
    };
    this.recorder.start(5000);
    this.startedAt = Date.now();
    try {
      this.context = new AudioContext();
      const source = this.context.createMediaStreamSource(this.stream);
      this.analyser = this.context.createAnalyser();
      this.analyser.fftSize = 1024;
      source.connect(this.analyser);
    } catch {
      // No meter: recording still works.
    }
  }

  get paused(): boolean {
    return this.pausedAt !== null;
  }

  pause(): void {
    if (this.recorder?.state !== "recording") return;
    this.recorder.pause();
    this.pausedAt = Date.now();
  }

  resume(): void {
    if (this.recorder?.state !== "paused") return;
    this.recorder.resume();
    if (this.pausedAt !== null) this.pausedFor += Date.now() - this.pausedAt;
    this.pausedAt = null;
  }

  /** Seconds recorded, pauses left out. */
  elapsed(): number {
    if (!this.startedAt) return 0;
    const now = this.pausedAt ?? Date.now();
    return Math.max(0, (now - this.startedAt - this.pausedFor) / 1000);
  }

  level(): number {
    if (!this.analyser || this.paused) return 0;
    const data = new Float32Array(this.analyser.fftSize);
    this.analyser.getFloatTimeDomainData(data);
    let sum = 0;
    for (const v of data) sum += v * v;
    const rms = Math.sqrt(sum / data.length);
    if (rms > 0.01) this.quietSince = null;
    else this.quietSince ??= Date.now();
    return Math.min(1, rms * 6);
  }

  silent(): boolean {
    return !this.paused && this.quietSince !== null && Date.now() - this.quietSince > QUIET_FOR_MS;
  }

  device(): string {
    return this.stream?.getAudioTracks()[0]?.label || t("the microphone");
  }

  /** Stops, and gives the recording. */
  async stop(): Promise<Recording> {
    const recorder = this.recorder;
    const seconds = this.elapsed();
    if (recorder && recorder.state !== "inactive") {
      await new Promise<void>((done) => {
        recorder.onstop = () => done();
        recorder.stop();
      });
    }
    this.release();
    const mime = (recorder?.mimeType || "audio/webm").split(";")[0]!;
    return { bytes: new Blob(this.chunks, { type: mime }), mime, name: recordingName(new Date(this.startedAt), extension(mime)), seconds };
  }

  /** Stops without keeping anything. */
  discard(): void {
    if (this.recorder && this.recorder.state !== "inactive") this.recorder.stop();
    this.chunks = [];
    this.release();
  }

  private release(): void {
    for (const t of this.stream?.getTracks() ?? []) t.stop();
    void this.context?.close().catch(() => {});
    this.stream = null;
    this.context = null;
    this.analyser = null;
  }
}

/**
 * The platform's recorder, seen from here. It's asked how things are a few times a second; the
 * clock runs on between answers so it ticks smoothly.
 */
export class NativeMeetingRecorder implements MeetingRecorder {
  private last: NativeStatus = { recording: true, seconds: 0, level: 0, paused: false };
  private lastAt = Date.now();
  private name = t("the microphone");
  private quietSince: number | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;
  private started = new Date();
  private id = "";
  private note: string | null = null;
  private done = false;

  /** `onstopped` runs when the recording is stopped outside the app (Android's notification). */
  constructor(
    private readonly native: NativeRecorder,
    private readonly onstopped: () => void,
  ) {}

  /** Starts, asking for the microphone the first time. Throws with the platform's words. */
  async start(computerSound: boolean, meta: string): Promise<void> {
    const started = await this.native.start(computerSound, meta);
    this.id = started.id;
    this.name = started.device || this.name;
    this.note = started.problem ?? null;
    this.started = new Date();
    this.lastAt = Date.now();
    this.timer = setInterval(() => void this.poll(), 400);
  }

  private async poll(): Promise<void> {
    try {
      const status = await this.native.status();
      if (this.done) return;
      this.last = status;
      this.lastAt = Date.now();
      if (status.device) this.name = status.device;
      if (status.level > QUIET || status.paused) this.quietSince = null;
      else this.quietSince ??= Date.now();
      if (status.stopped) {
        this.done = true;
        this.onstopped();
      }
    } catch {
      // A missed answer: the next one will do.
    }
  }

  get paused(): boolean {
    return this.last.paused;
  }

  get interrupted(): boolean {
    return this.last.interrupted ?? false;
  }

  get problem(): string | null {
    return this.last.problem ?? this.note;
  }

  pause(): void {
    this.last = { ...this.last, seconds: this.elapsed(), paused: true };
    this.lastAt = Date.now();
    void this.native.pause().then(() => this.poll());
  }

  resume(): void {
    void this.native
      .resume()
      .then(() => {
        this.last = { ...this.last, paused: false, interrupted: false };
        this.lastAt = Date.now();
        return this.poll();
      })
      .catch((e: unknown) => (this.note = e instanceof Error ? e.message : String(e)));
  }

  elapsed(): number {
    const running = this.last.paused ? 0 : (Date.now() - this.lastAt) / 1000;
    return this.last.seconds + Math.min(running, 1);
  }

  level(): number {
    return this.last.paused ? 0 : this.last.level;
  }

  silent(): boolean {
    return !this.paused && this.quietSince !== null && Date.now() - this.quietSince > QUIET_FOR_MS;
  }

  device(): string {
    return this.name;
  }

  private release(): void {
    this.done = true;
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
  }

  async stop(): Promise<Recording> {
    this.release();
    const finished = await this.native.stop();
    const extension = finished.path.split(".").pop() || "audio";
    return { path: finished.path, id: finished.id || this.id, mime: finished.mime, name: recordingName(this.started, extension), seconds: finished.seconds };
  }

  discard(): void {
    this.release();
    void this.native.discard().catch(() => {});
  }
}

/** A file as base64, without reading it all into a string by hand. */
export function base64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).replace(/^data:[^,]*,/, ""));
    reader.onerror = () => reject(reader.error ?? new Error(t("the file couldn't be read")));
    reader.readAsDataURL(blob);
  });
}

/** `12:04`, or `1:02:03`. */
export function clock(seconds: number): string {
  const s = Math.floor(seconds);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${String(m).padStart(2, "0")}:${ss}`;
}
