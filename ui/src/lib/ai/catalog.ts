// SPDX-License-Identifier: AGPL-3.0-or-later

// Every model this person can use, grouped by provider: the server's, their account's and this
// device's. The model menu in Ask and the defaults in Settings › AI both draw from it.
//
// A model is named by where it runs, its provider and its own ID: `server:lab/big-model`,
// `account:<id>/gpt-5`, `device:<id>/llama3.2`.

import type { CoreClient } from "../../core/client";
import type { AccountAi, AiKindInfo, AiModel, AiProvider, AiUse } from "../../core/types";
import { t } from "../i18n/i18n";

/** The kinds of provider, as the core describes them (the browser build has none of its own). */
export const KINDS: AiKindInfo[] = [
  { kind: "anthropic", label: "Anthropic", defaultBaseUrl: "https://api.anthropic.com/v1", needsKey: true, embeds: false },
  { kind: "openAi", label: "OpenAI", defaultBaseUrl: "https://api.openai.com/v1", needsKey: true, embeds: true },
  { kind: "google", label: "Google Gemini", defaultBaseUrl: "https://generativelanguage.googleapis.com/v1beta", needsKey: true, embeds: true },
  { kind: "mistral", label: "Mistral", defaultBaseUrl: "https://api.mistral.ai/v1", needsKey: true, embeds: true },
  { kind: "openRouter", label: "OpenRouter", defaultBaseUrl: "https://openrouter.ai/api/v1", needsKey: true, embeds: true },
  { kind: "openAiCompatible", get label() { return t("OpenAI-compatible"); }, defaultBaseUrl: null, needsKey: false, embeds: true },
];

export const USE_LABEL: Record<AiUse, string> = {
  get chat() { return t("Chat"); },
  get embeddings() { return t("Embeddings"); },
  get transcription() { return t("Transcription"); },
  get other() { return t("Not used"); },
};

/**
 * What a new provider shows in Ask at first: everything it lists for chat and transcription
 * when that's 12 models or fewer; nothing when there are more (OpenRouter lists hundreds).
 */
export function firstShown(listed: AiModel[]): AiModel[] {
  const useful = listed.filter((m) => m.usedFor === "chat" || m.usedFor === "transcription");
  return listed.filter((m) => m.usedFor === "chat").length <= 12 ? useful : [];
}

export type Place = "server" | "account" | "device";

export const PLACE_LABEL: Record<Place, string> = {
  get server() { return t("Server"); },
  get account() { return t("Account"); },
  get device() { return t("This device"); },
};

export interface CatalogModel {
  ref: string;
  id: string;
  name: string;
  usedFor: AiUse;
}

export interface CatalogGroup {
  place: Place;
  provider: string;
  name: string;
  models: CatalogModel[];
}

export interface Catalog {
  groups: CatalogGroup[];
  account: AccountAi;
  /** This device's providers; none in the browser. */
  device: AiProvider[];
  /** Whether this build keeps providers on the device (not the browser). */
  deviceAvailable: boolean;
}

export const refOf = (place: Place, provider: string, model: string) => `${place}:${provider}/${model}`;

/** The parts of a model reference, or null if it isn't one. */
export function parseRef(ref: string): { place: Place; provider: string; model: string } | null {
  const m = /^(server|account|device):([^/]+)\/(.+)$/.exec(ref);
  return m ? { place: m[1] as Place, provider: m[2]!, model: m[3]! } : null;
}

const shown = (m: AiModel): CatalogModel["name"] => m.name?.trim() || m.id;

function group(place: Place, provider: string, name: string, models: AiModel[]): CatalogGroup {
  return {
    place,
    provider,
    name,
    models: models.map((m) => ({ ref: refOf(place, provider, m.id), id: m.id, name: shown(m), usedFor: m.usedFor ?? "chat" })),
  };
}

/** Everything, from the server and this device. Never throws: what can't be read is left out. */
export async function loadCatalog(client: CoreClient): Promise<Catalog> {
  const [account, device] = await Promise.all([
    client.accountAi().catch(
      (e: unknown): AccountAi => ({
        signedIn: false,
        message: (e as { message?: string }).message ?? String(e),
        server: [],
        account: [],
        accountsEnabled: false,
        accountsPrivate: false,
        choices: { chat: null, summaries: null, transcription: null },
        serverDefaults: { chat: null, summaries: null, transcription: null },
      }),
    ),
    client.ai().catch(() => ({ available: false, kinds: [], providers: [], features: [] })),
  ]);
  const groups = [
    ...account.server.map((p) => group("server", p.id, p.name, p.models)),
    ...account.account.map((p) => group("account", p.id, p.name, p.models ?? [])),
    ...device.providers.map((p) => group("device", p.id, p.name, p.models ?? [])),
  ];
  return { groups, account, device: device.providers, deviceAvailable: device.available };
}

/** The groups, with only the models that do `use`, and no empty groups. */
export function forUse(groups: CatalogGroup[], use: AiUse): CatalogGroup[] {
  return groups
    .map((g) => ({ ...g, models: g.models.filter((m) => m.usedFor === use) }))
    .filter((g) => g.models.length > 0);
}

export function findModel(groups: CatalogGroup[], ref: string | null): { group: CatalogGroup; model: CatalogModel } | null {
  if (!ref) return null;
  for (const group of groups) {
    const model = group.models.find((m) => m.ref === ref);
    if (model) return { group, model };
  }
  return null;
}

/** The model a feature starts with: the account's choice when it's here, else the server's. */
export function defaultRef(c: Catalog, feature: "chat" | "summaries" | "transcription"): string | null {
  const use: AiUse = feature === "transcription" ? "transcription" : "chat";
  const usable = forUse(c.groups, use);
  const candidates = [c.account.choices[feature], feature === "summaries" ? c.account.choices.chat : null, c.account.serverDefaults[feature]];
  for (const r of candidates) if (r && findModel(usable, r)) return r;
  return usable[0]?.models[0]?.ref ?? null;
}

/** Why a chosen model can't be used here, in a sentence, or null if it can. */
export function unavailable(c: Catalog, ref: string | null): string | null {
  if (!ref || findModel(c.groups, ref)) return null;
  const parts = parseRef(ref);
  if (parts?.place === "device" && !c.device.some((p) => p.id === parts.provider)) return t("Set up on another device");
  return t("Isn't available any more");
}
