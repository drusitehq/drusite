// SPDX-License-Identifier: AGPL-3.0-or-later

// Ask in an end-to-end encrypted workspace, in the browser (docs/phase11.md §6). The server can't
// read the workspace: this browser finds the blocks and keeps the chats (in the account's own
// document). A browser has no models of its own, so the server's model answers, unless an owner
// turned off the server's AI for the workspace. Loaded only for such a
// workspace.

import type { ApiError, AskStatus, AskUpdate, Command, Response } from "../types";
import * as server from "./server";
import type { WasmCore } from "./wasm/drusite_wasm.js";

const NO_MODEL =
  "An owner of this end-to-end encrypted workspace turned off your server's AI for it, and a browser has no models of its own. Turn it back on in Settings → AI, or ask in the Drusite app.";

/**
 * One of the core's Ask calls for an encrypted workspace (`askHere` in the wasm). It names the
 * workspace the work began in: the core refuses it once another is open, and refuses text for the
 * server once an owner turned its AI off.
 */
function call<T>(h: Here, op: string, args: object = {}): T {
  return ok<T>(h.core.askHere(op, JSON.stringify({ workspace: h.workspace, ...args })));
}

function ok<T>(json: string): T {
  const v = JSON.parse(json) as { ok?: T; err?: ApiError };
  if (v.err) throw v.err;
  return v.ok as T;
}

/** What this browser's chats need from the worker. */
export interface Here {
  core: WasmCore;
  workspace: string;
  /** Passes an update on to the page that asked. */
  emit: (request: string, update: AskUpdate) => void;
  /** Pushes what the core changed. */
  after: () => void;
  asking: Map<string, AbortController>;
}

/** A vector of `text` from the server's embedding model, and the vectors' name. */
async function embed(h: Here, texts: string[]): Promise<[string, number[][]] | null> {
  const r = await server.api<{ model: string; vectors: number[][] }>("POST", `/api/v1/workspaces/${h.workspace}/embed`, { texts }).catch((e: unknown) => {
    // An owner turned the server's AI off since this browser last heard: nothing more is sent.
    if (e instanceof server.ServerError && (e.code === "not_opted_in" || e.code === "server_ai_off")) call(h, "refused");
    return null;
  });
  return r ? [`server:${r.model}`, r.vectors] : null;
}

/**
 * An owner who turned the server's AI off with an app that kept the choice only on the server: kept
 * in the workspace now, where the server can't turn it on again. The server is asked whose choice it
 * was, since its own configuration can say no to every workspace.
 */
export async function keepServerAiOff(h: Here): Promise<void> {
  if (!call<boolean>(h, "offToKeep")) return;
  const why = await server.api("POST", `/api/v1/workspaces/${h.workspace}/embed`, { texts: [] }).catch((e: unknown) => e);
  if (!(why instanceof server.ServerError) || why.code !== "not_opted_in" || !call<boolean>(h, "offToKeep")) return;
  call(h, "serverAi", { enabled: false });
  h.after();
}

async function status(h: Here): Promise<AskStatus> {
  if (!h.core.serverAiHere())
    return {
      signedIn: true,
      available: false,
      message: NO_MODEL,
      reason: "no_device_model",
      model: null,
      modelRef: null,
      semantic: false,
      embeddingModel: null,
      indexing: 0,
      pageScope: true,
    };
  const s = await server.askStatus(h.workspace);
  return { signedIn: true, ...s, modelRef: s.modelRef ?? null, embeddingModel: s.embeddingModel ?? null, indexing: 0, pageScope: true };
}

interface Prompt {
  system: string;
  messages: unknown[];
  sources: unknown[];
  numbered: { n: number; page: string; block: string | null; title: string; missing: boolean }[];
  blocks: unknown[];
}

async function ask(h: Here, command: Extract<Command, { type: "ask" }>): Promise<void> {
  if (!h.core.serverAiHere()) throw { code: "unsupported", message: NO_MODEL } satisfies ApiError;
  const embedded = await embed(h, [command.question]);
  const vector = embedded?.[1][0];
  const prompt = call<Prompt>(h, "prompt", {
    question: command.question,
    conversation: command.conversation,
    today: command.today ?? "",
    page: command.page,
    model: vector && embedded[0],
    vector,
  });
  const conversation = command.conversation ?? crypto.randomUUID();
  const asked = crypto.randomUUID();
  const control = new AbortController();
  h.asking.set(command.request, control);
  let text = "";
  let model: string | null = null;
  let name: string | null = null;
  const send = (u: AskUpdate) => {
    if (!control.signal.aborted) h.emit(command.request, u);
  };
  const end = (error: string | null) => {
    h.asking.delete(command.request);
    try {
      const kept = call<{ message: string; cited: number[] }>(h, "answered", {
        conversation,
        question: command.question,
        asked,
        sources: prompt.sources,
        text,
        model: name,
        modelRef: model,
        error,
      });
      h.after();
      send(error ? { type: "failed", message: error } : { type: "done", message: kept.message, cited: kept.cited, model: name, modelRef: model });
    } catch (e) {
      send({ type: "failed", message: `The answer couldn't be saved: ${(e as ApiError).message ?? String(e)}` });
    }
  };
  await server.ask(
    h.workspace,
    { model: command.model ?? null, system: prompt.system, messages: prompt.messages, blocks: prompt.blocks },
    control.signal,
    (u) => {
      if (u.type === "started") {
        model = u.model;
        name = u.modelName;
        send({ ...u, conversation, title: command.question.trim().slice(0, 80), message: asked });
        send({ type: "sources", sources: prompt.numbered });
      } else if (u.type === "text") {
        text += u.text;
        send(u);
      } else if (u.type === "done") end(null);
      else if (u.type === "failed") end(u.message);
      else send(u);
    },
    "ask/prompted",
  );
}

/** Answers the Ask commands for an encrypted workspace; null for the rest. */
export async function handle(h: Here, command: Command): Promise<Response | null> {
  switch (command.type) {
    case "askStatus":
      return { type: "askStatus", status: await status(h) };
    case "conversations":
      return { type: "conversations", conversations: call(h, "conversations") };
    case "conversation":
      return { type: "conversation", conversation: call(h, "conversation", { id: command.id }) };
    case "renameConversation":
      call(h, "rename", { id: command.id, title: command.title });
      h.after();
      return { type: "done" };
    case "deleteConversation":
      call(h, "delete", { id: command.id });
      h.after();
      return { type: "done" };
    case "ask":
      await ask(h, command);
      return { type: "done" };
    // Meeting notes made on the server, with the opt-in: it can't read the recording or the
    // meeting's notes, so this browser sends them for this one job.
    case "transcribeMeeting": {
      if (command.transcription.startsWith("device:") || command.summaries?.startsWith("device:") || !h.core.serverAiHere())
        throw { code: "unsupported", message: NO_MODEL.replace("Ask", "Meeting notes") } satisfies ApiError;
      const audio = h.core.publishedFile(command.blob);
      if (!audio) throw { code: "notHere", message: "The recording isn't in this browser." } satisfies ApiError;
      const { notes, instructions } = call<{ notes: string; instructions: string | null }>(h, "meetingNotes", { page: command.page });
      call(h, "meetingStatus", { page: command.page, status: "Uploading…" });
      h.after();
      const base = `/api/v1/workspaces/${h.workspace}/meetings/${command.page}`;
      const { recording } = (await (await server.put(`${base}/recording`, audio)).json()) as { recording: string };
      const { type: _, ...m } = command;
      // The recording took a while to go up.
      call(h, "stillOn");
      const { job } = await server.api<{ job: string }>("POST", `${base}/transcribe`, { ...m, recording, notes, instructions });
      call(h, "meetingAsked", { job, page: command.page, blob: command.blob, summary: Boolean(command.summaries) });
      return { type: "done" };
    }
    // A summary, with the opt-in: the server can't read the page, so this browser sends the
    // transcript and the notes for this one job.
    case "summarizeMeeting": {
      if (command.summaries.startsWith("device:") || !h.core.serverAiHere())
        throw { code: "unsupported", message: NO_MODEL.replace("Ask", "Summaries") } satisfies ApiError;
      const { notes, transcript, instructions } = call<{ notes: string; transcript: string; instructions: string | null }>(h, "meetingNotes", {
        page: command.page,
      });
      if (!notes.trim() && !transcript.trim())
        throw { code: "invalid", message: "There's nothing to summarize yet: transcribe a recording or write some notes first." } satisfies ApiError;
      call(h, "meetingStatus", { page: command.page, status: "Summarizing…" });
      h.after();
      const base = `/api/v1/workspaces/${h.workspace}/meetings/${command.page}`;
      const { job } = await server.api<{ job: string }>("POST", `${base}/summarize`, { summaries: command.summaries, transcript, notes, instructions });
      call(h, "meetingAsked", { job, page: command.page, blob: null, summary: true });
      return { type: "done" };
    }
    // An owner lets the server's AI read pages when asked, or stops it.
    case "setServerAi": {
      await server.api("PUT", `/api/v1/workspaces/${h.workspace}/server-ai`, { enabled: command.enabled });
      // In the workspace itself, so every device goes by it and the server can't change it.
      call(h, "serverAi", { enabled: command.enabled });
      h.after();
      h.core.workspaceToJoin(JSON.stringify(await server.workspaces()));
      return ok(h.core.handle(JSON.stringify({ type: "listWorkspaces" })));
    }
    default:
      return null;
  }
}

/** Vectors for search by meaning, made by the server's embedding model with the owner's opt-in. */
async function vectors(h: Here): Promise<void> {
  const model = (await server.askStatus(h.workspace).catch(() => null))?.embeddingModel;
  if (!model) return;
  const name = `server:${model}`;
  for (let round = 0; round < 20; round++) {
    const texts = call<string[]>(h, "wanted", { model: name, max: 32 });
    if (texts.length === 0) return;
    const made = await embed(h, texts);
    if (!made || made[0] !== name) return;
    call(h, "made", { model: name, vectors: made[1] });
  }
}

/** Meeting notes the server made with the opt-in: their progress, then what they made (sealed to
 *  this account), into their pages. Only for jobs this browser asked for. */
async function meetings(h: Here): Promise<void> {
  const jobs = await server.api<
    { job: string; page: string; state: string; error: string | null; progress: string | null; resultVersion: number | null; resultKey: string | null; result: string | null }[]
  >("GET", `/api/v1/workspaces/${h.workspace}/meetings`);
  for (const j of jobs) {
    const over = j.result !== null || j.state === "failed" || j.state === "cancelled";
    const mine =
      j.result !== null
        ? call<boolean>(h, "meetingArrived", { page: j.page, job: j.job, version: j.resultVersion, key: j.resultKey, result: j.result })
        : call<boolean>(h, "meetingProgress", { page: j.page, job: j.job, status: j.state === "cancelled" ? null : (j.error ?? j.progress) });
    h.after();
    if (!over || !mine) continue;
    await server.api("DELETE", `/api/v1/workspaces/${h.workspace}/meetings/${j.page}/result`);
    call(h, "meetingOver", { job: j.job });
  }
}

/** What an encrypted workspace needs done now and then, with the opt-in. */
export async function background(h: Here): Promise<void> {
  if (!h.core.asksHere() || !h.core.serverAiHere()) return;
  await meetings(h).catch(() => {});
  await vectors(h);
}
