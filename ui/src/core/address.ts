// SPDX-License-Identifier: AGPL-3.0-or-later

// A provider's address as typed: what's wrong with it, and the address probably meant. The same
// checks and words as the core's (`drusite_ai::check_address`), so the form can say it as you
// type, before anything is saved.

import { t } from "../lib/i18n/i18n";

export type AddressProblem = { message: string; suggestion: string | null };

export function checkAddress(typed: string): AddressProblem | null {
  const s = typed.trim();
  if (s === "") return { message: t("Type the provider's address, such as https://example.com/v1."), suggestion: null };
  if (/\s/.test(s)) return { message: t("The address has a space in it."), suggestion: null };
  const lower = s.toLowerCase();
  for (const scheme of ["https", "http"]) {
    for (const broken of [`${scheme}//`, `${scheme}:/`, `${scheme}:`]) {
      if (lower.startsWith(broken) && !lower.startsWith(`${scheme}://`)) {
        const fixed = `${scheme}://${s.slice(broken.length).replace(/^\/+/, "")}`;
        const message = broken.endsWith("//")
          ? t("The address is missing a colon after {scheme}. Did you mean {fixed}?", { scheme, fixed })
          : t("The address needs two slashes after {scheme}:. Did you mean {fixed}?", { scheme, fixed });
        return { message, suggestion: fixed };
      }
    }
  }
  const at = lower.indexOf("://");
  if (at < 0) {
    const fixed = `https://${s.replace(/^\/+/, "")}`;
    return { message: t("Addresses start with https:// or http://. Did you mean {fixed}?", { fixed }), suggestion: fixed };
  }
  const scheme = lower.slice(0, at);
  if (scheme !== "https" && scheme !== "http") return { message: t("Addresses start with https:// or http://."), suggestion: null };
  let url: URL;
  try {
    url = new URL(s);
  } catch {
    return { message: t("“{address}” isn't a web address. Addresses look like https://example.com/v1.", { address: s }), suggestion: null };
  }
  if (!url.hostname) return { message: t("The address has no server name after https://."), suggestion: null };
  return null;
}

/** A warning (not an error) for plain http over the internet, where a key travels unencrypted. */
export function unencryptedWarning(typed: string): string | null {
  let url: URL;
  try {
    url = new URL(typed.trim());
  } catch {
    return null;
  }
  if (url.protocol !== "http:") return null;
  const h = url.hostname.toLowerCase().replace(/^\[|\]$/g, "");
  const local =
    h === "localhost" ||
    !h.includes(".") ||
    /^(10\.|127\.|192\.168\.|169\.254\.|172\.(1[6-9]|2\d|3[01])\.)/.test(h) ||
    h === "::1" ||
    /^f[cd]/.test(h) ||
    [".local", ".lan", ".internal", ".home.arpa", ".svc", ".localhost"].some((x) => h.endsWith(x));
  return local ? null : t("Your key will be sent unencrypted. Use https:// unless this is on your own network.");
}
