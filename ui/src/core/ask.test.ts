// SPDX-License-Identifier: AGPL-3.0-or-later

// Asking the in-memory core, as the real one answers.

import { expect, it } from "vitest";

import { MemoryCore } from "./memory";
import type { Event } from "./types";

it("keeps what an answer had written when it's stopped", async () => {
  const core = new MemoryCore();
  const { transport } = core;
  let written = "";
  let conversation = "";
  const stopped = new Promise<void>((resolve) => {
    transport.subscribe((event: Event) => {
      if (event.type !== "ask") return;
      if (event.update.type === "started") conversation = event.update.conversation;
      if (event.update.type !== "text" || written) return;
      written = event.update.text;
      void transport.call({ type: "cancelAsk", request: "r" }).then(() => resolve());
    });
  });
  await transport.call({ type: "ask", request: "r", conversation: null, question: "What about bread?", today: "2026-12-24", page: null, model: null });
  await stopped;
  const r = await transport.call({ type: "conversation", id: conversation });
  if (r.type !== "conversation") throw new Error(r.type);
  expect(r.conversation.messages.map((m) => m.role)).toEqual(["user", "assistant"]);
  expect(r.conversation.messages[1]!.text).toBe(written);
});
