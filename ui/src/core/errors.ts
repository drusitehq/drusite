// SPDX-License-Identifier: AGPL-3.0-or-later

// What a person reads when something fails: a sentence in plain words, never an internal detail
// ("invalid args `command` for command `core`: UUID parsing failed…"). The core's own messages for
// things a person can act on are written for people and are kept; what's internal (a crash, the
// store, an edit that lost its place, a request the app itself got wrong) gets a sentence of its
// own. The original always goes to the console, for whoever is debugging.

import { t } from "../lib/i18n/i18n";
import { CoreError } from "./client";
import type { ApiError } from "./types";

const tryAgain = () => t("Something went wrong. Try again, and if it keeps happening, restart Drusite.");

/** The core's codes whose messages are about Drusite's insides, not about what the person did. */
const INTERNAL: Partial<Record<CoreError["code"], string>> = {
  get internal() { return tryAgain(); },
  get storage() { return t("Drusite couldn't read or save its data on this device. Try again, and if it keeps happening, restart Drusite."); },
  get unknownPage() { return t("That page isn't here any more: it may have been deleted on another device."); },
  get unknownBlock() { return t("That part of the page changed while you were editing it. Try again."); },
  get invalidPosition() { return t("That part of the page changed while you were editing it. Try again."); },
  get pageNotOpen() { return t("That page was closed before the change was saved. Open it and try again."); },
  get reloaded() { return t("The page was reloaded from its last saved state, so that last change wasn't kept. Try it again."); },
};

/** Messages that are a program's, not a person's: from the app's bridge to the core, or the engine. */
const TECHNICAL = [
  /invalid args/i,
  /\bcommand [`'"]?\w+[`'"]? not found/i,
  /parsing failed/i,
  /\bunwrap\b|panicked|stack backtrace/i,
  /cannot read propert|is not a function|is not defined|undefined|null\b/i,
  /`[^`]+`/,
  /::/,
];

/** The browser's words for "the network request didn't happen". */
const NETWORK = /failed to fetch|load failed|networkerror|network request failed|err_internet|err_network/i;

/** A message as a sentence: a capital first letter and a full stop. */
function sentence(text: string): string {
  const t = text.trim();
  if (!t) return tryAgain();
  const capital = t[0]!.toUpperCase() + t.slice(1);
  return /[.!?…)]$/.test(capital) ? capital : `${capital}.`;
}

/** What to tell a person about `error`, in plain words. */
export function friendlyError(error: unknown): string {
  if (error instanceof CoreError) {
    const canned = INTERNAL[error.code];
    if (canned) return canned;
    return TECHNICAL.some((r) => r.test(error.message)) ? tryAgain() : sentence(error.message);
  }
  // The core's error as a plain object (from the server's API, or a worker), not yet wrapped.
  if (error && typeof error === "object" && !(error instanceof Error) && "message" in error && typeof error.message === "string") {
    if ("code" in error && typeof error.code === "string") return friendlyError(new CoreError(error as ApiError));
    return friendlyError(error.message);
  }
  const text = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  if (NETWORK.test(text)) return t("Drusite couldn't reach the server. Check the connection and try again.");
  if (!text || TECHNICAL.some((r) => r.test(text))) return tryAgain();
  return sentence(text);
}

/** `friendlyError`, with the original logged for debugging. */
export function reportError(error: unknown): string {
  console.error(error);
  return friendlyError(error);
}
