// SPDX-License-Identifier: AGPL-3.0-or-later

// AI in the in-memory core, for tests and for working on the UI in a plain browser: providers on
// "this device", a stand-in server with models of its own, providers in "the account", and each
// feature's choice. Nothing is reached: listing a provider's models gives the same made-up list
// every time, and answers come from `MemoryCore`'s word matching.

import { checkAddress } from "./address";
import type {
  AccountAi,
  AiChoice,
  AiChoices,
  AiFeature,
  AiKindInfo,
  AiModel,
  AiProvider,
  ApiError,
  Command,
  Response,
  ServerAiProvider,
} from "./types";

function fail(code: ApiError["code"], message: string): never {
  throw { code, message } satisfies ApiError;
}

/** The kinds of provider, as the native core describes them. */
export const AI_KINDS: AiKindInfo[] = [
  { kind: "anthropic", label: "Anthropic", defaultBaseUrl: "https://api.anthropic.com/v1", needsKey: true, embeds: false },
  { kind: "openAi", label: "OpenAI", defaultBaseUrl: "https://api.openai.com/v1", needsKey: true, embeds: true },
  { kind: "google", label: "Google Gemini", defaultBaseUrl: "https://generativelanguage.googleapis.com/v1beta", needsKey: true, embeds: true },
  { kind: "mistral", label: "Mistral", defaultBaseUrl: "https://api.mistral.ai/v1", needsKey: true, embeds: true },
  { kind: "openRouter", label: "OpenRouter", defaultBaseUrl: "https://openrouter.ai/api/v1", needsKey: true, embeds: true },
  { kind: "openAiCompatible", label: "OpenAI-compatible", defaultBaseUrl: null, needsKey: false, embeds: true },
];

const model = (id: string, name: string | null, usedFor: AiModel["usedFor"]): AiModel => ({
  id,
  name,
  usedFor,
  embeddings: usedFor === "embeddings",
  manual: false,
});

/** What any provider "lists" here. */
const LISTED: AiModel[] = [
  model("model-large", "Large model", "chat"),
  model("model-small", "Small model", "chat"),
  model("text-embedding-small", null, "embeddings"),
  model("whisper-1", null, "transcription"),
  model("tts-1", null, "other"),
];

/** The stand-in server's own provider, as `[ask.chat]` would make it. */
const SERVER: ServerAiProvider = {
  id: "ask",
  name: "This server",
  kind: "openAiCompatible",
  models: [model("memory", "Memory", "chat"), model("memory-whisper", "Memory transcription", "transcription")],
};

type Kept = AiProvider & { key: string | null };

/** A model ready to answer: its reference and name. */
export type Picked = { ref: string; name: string };

export class MemoryAi {
  private device: Kept[] = [];
  private features = new Map<AiFeature, AiChoice>();
  private account: Kept[] = [];
  private choices: AiChoices = { chat: null, summaries: null, transcription: null };

  constructor(private readonly changed: () => void) {}

  private checked(kind: AiKindInfo["kind"], baseUrl: string | null, key: string | null) {
    const info = AI_KINDS.find((k) => k.kind === kind) ?? fail("invalid", "unknown kind");
    const url = baseUrl?.trim() || null;
    if (url) {
      const problem = checkAddress(url);
      if (problem) fail("invalid", problem.message);
    }
    if (!url && !info.defaultBaseUrl) fail("invalid", "An OpenAI-compatible provider needs its address, such as https://example.com/v1.");
    if (info.needsKey && !key) fail("invalid", `${info.label} needs an API key.`);
    return { info, url };
  }

  private save(list: Kept[], c: Extract<Command, { type: "saveAiProvider" | "saveAccountAiProvider" }>) {
    const old = c.id ? list.find((p) => p.id === c.id) : undefined;
    if (c.id && !old) fail("invalid", "no such provider");
    const moved = !!old && (old.baseUrl ?? null) !== (c.baseUrl?.trim() || null);
    let key = c.apiKey === null ? (old?.key ?? null) : c.apiKey.trim() || null;
    // A key goes only to the address it was saved for (the account's rule, on the server).
    const dropped = c.type === "saveAccountAiProvider" && moved && c.apiKey === null && !!old?.key;
    if (dropped) key = null;
    const { info, url } = this.checked(c.kind, c.baseUrl, key);
    const provider: Kept = {
      id: old?.id ?? crypto.randomUUID(),
      kind: c.kind,
      name: c.name.trim() || info.label,
      baseUrl: url,
      keyHint: key ? `…${key.slice(-4)}` : null,
      key,
      models: old?.models ?? [],
    };
    const next = old ? list.map((p) => (p.id === old.id ? provider : p)) : [...list, provider];
    const { key: _, ...shown } = provider;
    return { next, shown, dropped };
  }

  private shown(list: Kept[]): AiProvider[] {
    return list.map(({ key: _, ...p }) => p);
  }

  /** Every model that can answer a chat here, as `place:provider/model`. */
  private chatModels(): Picked[] {
    const out: Picked[] = [];
    for (const m of SERVER.models) if (m.usedFor === "chat") out.push({ ref: `server:${SERVER.id}/${m.id}`, name: m.name ?? m.id });
    for (const p of this.account)
      for (const m of p.models) if (m.usedFor === "chat") out.push({ ref: `account:${p.id}/${m.id}`, name: m.name ?? m.id });
    for (const p of this.device)
      for (const m of p.models) if (m.usedFor === "chat") out.push({ ref: `device:${p.id}/${m.id}`, name: m.name ?? m.id });
    return out;
  }

  /** The model a new chat starts with. */
  defaultChat(): Picked {
    const all = this.chatModels();
    return all.find((m) => m.ref === this.choices.chat) ?? all[0]!;
  }

  /** The model that answers when `wanted` is asked for, and what to say if it can't. */
  pick(wanted: string | null, wantedName: string | null): { model: Picked; notice: string | null } {
    const found = wanted ? this.chatModels().find((m) => m.ref === wanted) : undefined;
    if (found) return { model: found, notice: null };
    const model = this.defaultChat();
    if (!wanted) return { model, notice: null };
    const name = wantedName ?? wanted.slice(wanted.indexOf("/") + 1);
    return { model, notice: `${name} isn't available any more, so this answer uses ${model.name}.` };
  }

  /** Answers an AI command, or undefined for any other. */
  handle(command: Command): Response | undefined {
    switch (command.type) {
      case "ai":
        return {
          type: "ai",
          available: true,
          kinds: AI_KINDS,
          providers: this.shown(this.device),
          features: (["chat", "embeddings"] as const).map((feature) => ({ feature, choice: this.features.get(feature) ?? null })),
        };
      case "saveAiProvider": {
        const { next, shown } = this.save(this.device, command);
        this.device = next;
        const info = AI_KINDS.find((k) => k.kind === command.kind);
        if (!info?.embeds && this.features.get("embeddings")?.provider === shown.id) this.features.delete("embeddings");
        this.changed();
        return { type: "aiProviderSaved", provider: shown };
      }
      case "deleteAiProvider":
        if (!this.device.some((p) => p.id === command.id)) fail("invalid", "no such provider");
        this.device = this.device.filter((p) => p.id !== command.id);
        for (const [f, c] of this.features) if (c.provider === command.id) this.features.delete(f);
        this.changed();
        return { type: "done" };
      case "setAiFeature": {
        const c = command.choice;
        if (c) {
          const p = this.device.find((x) => x.id === c.provider) ?? fail("invalid", "no such provider");
          const info = AI_KINDS.find((k) => k.kind === p.kind);
          if (command.feature === "embeddings" && !info?.embeds) fail("invalid", `${info?.label} doesn't make embeddings`);
          if (!c.model.trim()) fail("invalid", "pick a model");
          this.features.set(command.feature, { provider: c.provider, model: c.model.trim() });
        } else {
          this.features.delete(command.feature);
        }
        this.changed();
        return { type: "done" };
      }
      case "aiModels":
        if (!this.device.some((p) => p.id === command.provider)) fail("invalid", "no such provider");
        return { type: "aiModels", models: LISTED };
      case "setAiModels": {
        const p = this.device.find((x) => x.id === command.provider) ?? fail("invalid", "no such provider");
        p.models = command.models;
        this.changed();
        return { type: "done" };
      }
      case "testAiProvider":
      case "testAccountAiProvider":
        return {
          type: "aiCheck",
          steps: [{ what: "Models", ok: true, detail: `It offers ${LISTED.length} models (a preview: nothing was reached)`, millis: 0 }],
        };
      case "accountAi": {
        const ai: AccountAi = {
          signedIn: true,
          message: null,
          server: [SERVER],
          account: this.shown(this.account),
          accountsEnabled: true,
          accountsPrivate: true,
          choices: { ...this.choices },
          serverDefaults: { chat: `server:${SERVER.id}/memory`, summaries: `server:${SERVER.id}/memory`, transcription: `server:${SERVER.id}/memory-whisper` },
        };
        return { type: "accountAi", ai };
      }
      case "saveAccountAiProvider": {
        const { next, shown, dropped } = this.save(this.account, command);
        this.account = next;
        this.changed();
        return { type: "accountAiProviderSaved", provider: shown, keyDropped: dropped };
      }
      case "deleteAccountAiProvider":
        if (!this.account.some((p) => p.id === command.id)) fail("account", "not found");
        this.account = this.account.filter((p) => p.id !== command.id);
        this.changed();
        return { type: "done" };
      case "accountAiModels":
        if (command.provider === SERVER.id) return { type: "aiModels", models: SERVER.models };
        if (!this.account.some((p) => p.id === command.provider)) fail("account", "not found");
        return { type: "aiModels", models: LISTED };
      case "setAccountAiModels": {
        const p = this.account.find((x) => x.id === command.provider) ?? fail("account", "not found");
        p.models = command.models;
        this.changed();
        return { type: "done" };
      }
      case "setAiChoice":
        this.choices = { ...this.choices, [command.feature]: command.model };
        this.changed();
        return { type: "done" };
      default:
        return undefined;
    }
  }
}
