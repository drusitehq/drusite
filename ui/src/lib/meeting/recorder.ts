// SPDX-License-Identifier: AGPL-3.0-or-later

// Recording a meeting. The browser's own recorder, which the apps' webviews have too: audio in
// small pieces every few seconds, a level meter, pause and resume. Speech only needs a low rate,
// so an hour is about 15 MB.

export interface Recording {
  bytes: Blob;
  mime: string;
  name: string;
  seconds: number;
}

/** What went wrong getting the microphone, in words, with where to fix it. */
export function micProblem(e: unknown): string {
  const name = (e as { name?: string }).name ?? "";
  if (name === "NotAllowedError" || name === "SecurityError") {
    const ua = navigator.userAgent;
    const where = /iPhone|iPad/.test(ua)
      ? "Settings › Drusite › Microphone"
      : /Android/.test(ua)
        ? "Settings › Apps › Drusite › Permissions › Microphone"
        : /Macintosh/.test(ua) && !("chrome" in window)
          ? "System Settings › Privacy & Security › Microphone"
          : /Windows/.test(ua)
            ? "Settings › Privacy & security › Microphone, and turn on “Let desktop apps access your microphone”"
            : "your browser's settings for this site";
    return `Drusite can't use the microphone. Allow it in ${where}.`;
  }
  if (name === "NotFoundError" || name === "OverconstrainedError") return "No microphone was found. Plug one in, or choose another in your system's sound settings.";
  if (name === "NotReadableError") return "The microphone is busy: another app may be using it.";
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") return "This browser can't record. Upload a recording instead.";
  return `The microphone couldn't start: ${(e as Error).message ?? String(e)}`;
}

/** The kinds of recording a browser makes, best first: small, and readable by the server. */
const TYPES = ["audio/webm;codecs=opus", "audio/ogg;codecs=opus", "audio/mp4;codecs=mp4a.40.2", "audio/mp4", "audio/webm"];

const extension = (mime: string) => (mime.includes("mp4") ? "m4a" : mime.includes("ogg") ? "ogg" : "webm");

export class Recorder {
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

  /** How loud it is now, 0 to 1. */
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

  /** Whether nothing has been heard for 30 seconds (a muted or wrong microphone). */
  silent(): boolean {
    return !this.paused && this.quietSince !== null && Date.now() - this.quietSince > 30_000;
  }

  /** The microphone's name, for "No sound from …". */
  device(): string {
    return this.stream?.getAudioTracks()[0]?.label || "the microphone";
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
    const stamp = new Date().toISOString().slice(0, 16).replace(/[:T]/g, "-");
    return { bytes: new Blob(this.chunks, { type: mime }), mime, name: `meeting-${stamp}.${extension(mime)}`, seconds };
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

/** A file as base64, without reading it all into a string by hand. */
export function base64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).replace(/^data:[^,]*,/, ""));
    reader.onerror = () => reject(reader.error ?? new Error("the file couldn't be read"));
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
