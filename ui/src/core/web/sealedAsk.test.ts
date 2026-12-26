// SPDX-License-Identifier: AGPL-3.0-or-later

import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => vi.fn());
vi.mock("./server", () => {
  class ServerError extends Error {
    constructor(
      readonly status: number,
      readonly code: string | null,
      message: string,
    ) {
      super(message);
    }
  }
  return { api, ask: vi.fn(async () => {}), askStatus: vi.fn(async () => ({ embeddingModel: "m" })), workspaces: vi.fn(async () => []), ServerError };
});

import type { Here } from "./sealedAsk";
import { background, handle, keepServerAiOff } from "./sealedAsk";
import * as server from "./server";

/** A core that answers as the real one does: per workspace, and not once its AI is off. */
function fake(open = "A") {
  const state = { open, off: new Set<string>(), calls: [] as string[], jobs: new Map<string, string>(), written: [] as string[], toKeep: false };
  const core = {
    asksHere: () => true,
    serverAiHere: () => !state.off.has(state.open),
    askHere(op: string, json: string): string {
      const a = JSON.parse(json);
      state.calls.push(`${op} ${a.workspace}`);
      const no = (message: string) => JSON.stringify({ err: { code: "invalid", message } });
      const yes = (ok: unknown) => JSON.stringify({ ok });
      if (op === "refused") return state.off.add(a.workspace), yes(null);
      if (op === "serverAi") return a.enabled ? state.off.delete(a.workspace) : state.off.add(a.workspace), yes(null);
      if (op === "meetingAsked") return state.jobs.set(a.job, a.page), yes(null);
      if (op === "meetingOver") return state.jobs.delete(a.job), yes(null);
      if (a.workspace !== state.open) return no("switched");
      if (/^(prompt|wanted|meetingNotes)$/.test(op) && state.off.has(a.workspace)) return no("off");
      if (op === "wanted") return yes([`text of ${state.open}`]);
      if (op === "offToKeep") return yes(state.toKeep);
      if (op === "prompt") return yes({ system: "", messages: [], sources: [], numbered: [], blocks: [] });
      if (op === "meetingArrived" || op === "meetingProgress") {
        const mine = state.jobs.get(a.job) === a.page;
        if (mine && op === "meetingArrived") state.written.push(a.page);
        return yes(mine);
      }
      return yes(null);
    },
  };
  const here = { core, workspace: open, emit: vi.fn(), after: vi.fn(), asking: new Map() } as unknown as Here;
  return { state, here };
}

const sent = () => api.mock.calls.filter(([, path]) => String(path).endsWith("/embed"));

beforeEach(() => {
  api.mockReset();
  vi.mocked(server.ask).mockClear();
});

describe("Ask in an encrypted workspace, in the browser", () => {
  it("sends no text of a workspace opened meanwhile", async () => {
    const { state, here } = fake();
    api.mockImplementation(async (_method: string, path: string) => {
      if (!path.endsWith("/embed")) return [];
      state.open = "B";
      return { model: "m", vectors: [[1]] };
    });
    await expect(background(here)).rejects.toMatchObject({ message: "switched" });
    expect(sent()).toEqual([["POST", "/api/v1/workspaces/A/embed", { texts: ["text of A"] }]]);
  });

  it("sends no prompt once the server says an owner turned its AI off", async () => {
    const { state, here } = fake();
    api.mockRejectedValue(new server.ServerError(503, "not_opted_in", "no"));
    const ask = { type: "ask", request: "r", question: "q", conversation: null, today: null, page: null, model: null } as unknown as Parameters<typeof handle>[1];
    await expect(handle(here, ask)).rejects.toMatchObject({ message: "off" });
    expect(server.ask).not.toHaveBeenCalled();
    expect(state.off.has("A")).toBe(true);
  });

  it("writes and takes only the meetings it asked for", async () => {
    const { state, here } = fake();
    state.jobs.set("mine", "page");
    const job = (job: string, page: string) => ({ job, page, state: "done", error: null, progress: null, resultVersion: 1, resultKey: "", result: "x" });
    api.mockImplementation(async (method: string, path: string) => {
      if (path.endsWith("/embed")) throw new Error("offline");
      return method === "GET" ? [job("other", "page"), job("mine", "elsewhere"), job("mine", "page")] : null;
    });
    await background(here);
    expect(state.written).toEqual(["page"]);
    expect(api.mock.calls.filter(([m]) => m === "DELETE")).toHaveLength(1);
    expect(state.jobs.size).toBe(0);
  });

  it("keeps an earlier choice in the workspace only if it was an owner's", async () => {
    const { state, here } = fake();
    state.toKeep = true;
    api.mockRejectedValue(new server.ServerError(503, "server_ai_off", "no"));
    await keepServerAiOff(here);
    expect(state.off.has("A")).toBe(false);
    api.mockRejectedValue(new server.ServerError(503, "not_opted_in", "no"));
    await keepServerAiOff(here);
    expect(state.off.has("A")).toBe(true);
  });
});
