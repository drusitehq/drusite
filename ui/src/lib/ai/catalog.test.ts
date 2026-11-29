// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { type Catalog, defaultRef, forUse, parseRef, unavailable } from "./catalog";

const model = (id: string, usedFor: "chat" | "transcription" | "embeddings") => ({ id, name: null, usedFor, embeddings: usedFor === "embeddings", manual: false });

const catalog = (choices: Partial<Catalog["account"]["choices"]> = {}): Catalog => ({
  groups: [
    {
      place: "server",
      provider: "lab",
      name: "Home lab",
      models: [
        { ref: "server:lab/big", id: "big", name: "big", usedFor: "chat" },
        { ref: "server:lab/whisper", id: "whisper", name: "whisper", usedFor: "transcription" },
      ],
    },
    { place: "device", provider: "d1", name: "Ollama", models: [{ ref: "device:d1/llama3.2:3b", id: "llama3.2:3b", name: "llama3.2:3b", usedFor: "chat" }] },
  ],
  account: {
    signedIn: true,
    message: null,
    server: [{ id: "lab", name: "Home lab", kind: "openAiCompatible", models: [model("big", "chat"), model("whisper", "transcription")] }],
    account: [],
    accountsEnabled: true,
    accountsPrivate: false,
    choices: { chat: null, summaries: null, transcription: null, ...choices },
    serverDefaults: { chat: "server:lab/big", summaries: "server:lab/big", transcription: "server:lab/whisper" },
  },
  device: [{ id: "d1", kind: "openAiCompatible", name: "Ollama", baseUrl: "http://localhost:11434/v1", keyHint: null, models: [] }],
  deviceAvailable: true,
});

describe("the model catalogue", () => {
  it("parses references with slashes and colons in model IDs", () => {
    expect(parseRef("account:abc/gemini/gemini-3.5-flash")).toEqual({ place: "account", provider: "abc", model: "gemini/gemini-3.5-flash" });
    expect(parseRef("device:d1/llama3.2:3b")?.model).toBe("llama3.2:3b");
    expect(parseRef("lab/big")).toBeNull();
  });

  it("starts with the account's choice when it's here, else the server's", () => {
    expect(defaultRef(catalog(), "chat")).toBe("server:lab/big");
    expect(defaultRef(catalog({ chat: "device:d1/llama3.2:3b" }), "chat")).toBe("device:d1/llama3.2:3b");
    // Chosen on another device: not here, so the server's.
    expect(defaultRef(catalog({ chat: "device:other/x" }), "chat")).toBe("server:lab/big");
    // Summaries follow chat unless chosen.
    expect(defaultRef(catalog({ chat: "device:d1/llama3.2:3b" }), "summaries")).toBe("device:d1/llama3.2:3b");
    expect(defaultRef(catalog(), "transcription")).toBe("server:lab/whisper");
  });

  it("keeps a feature to the models that do it, and says why one can't be used", () => {
    expect(forUse(catalog().groups, "transcription").map((g) => g.models.map((m) => m.id))).toEqual([["whisper"]]);
    expect(unavailable(catalog(), "device:other/x")).toBe("Set up on another device");
    expect(unavailable(catalog(), "server:lab/gone")).toBe("Isn't available any more");
    expect(unavailable(catalog(), "server:lab/big")).toBeNull();
  });
});
