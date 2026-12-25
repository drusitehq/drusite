// SPDX-License-Identifier: AGPL-3.0-or-later

// What an MCP client is set up with: the server's address and an agent's token, as the forms
// `TokenReveal` offers to copy. Both come from the server, and one of the forms is a command to
// run in a terminal, so neither goes into it (or on screen) unless it's plainly an address and a
// token: what a server sends must never be a command.

export type SetupForm = "json" | "claude" | "yaml";

/** What an address may have in it: nothing a shell reads as anything but text inside quotes. */
const ADDRESS = /^https?:\/\/[\w.\-:[\]]+(\/[\w.\-~:/%@+,=]*)?$/;
const TOKEN = /^[\w.\-~+/=]+$/;

/** `text` as an http or https address, or null when it isn't one, or holds more than one: no
 *  sign-in, query or fragment, and none of a shell's own characters. */
export function plainAddress(text: string): string | null {
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return null;
  }
  return ADDRESS.test(url.href) ? url.href : null;
}

export function plainToken(text: string): string | null {
  return TOKEN.test(text) ? text : null;
}

/** An argument in double quotes, which a POSIX shell, PowerShell and cmd all read the same, as
 *  long as nothing in it is special there: `plainAddress` and `plainToken` leave no such thing. */
function quoted(text: string): string {
  if (/["$`\\!\r\n]/.test(text)) throw new Error("not plain enough to quote");
  return `"${text}"`;
}

/** The setup in one form, or null when the address or the token isn't plainly one. */
export function agentSetup(form: SetupForm, address: string, secret: string): string | null {
  const url = plainAddress(address);
  const token = plainToken(secret);
  if (url === null || token === null) return null;
  const authorization = `Bearer ${token}`;
  switch (form) {
    case "json":
      return JSON.stringify({ mcpServers: { drusite: { type: "streamable-http", url, headers: { Authorization: authorization } } } }, null, 2);
    case "claude":
      return `claude mcp add --transport http drusite ${quoted(url)} --header ${quoted(`Authorization: ${authorization}`)}`;
    case "yaml":
      // A JSON string is a YAML one, escapes and all.
      return `mcp_servers:\n  drusite:\n    url: ${JSON.stringify(url)}\n    headers:\n      Authorization: ${JSON.stringify(authorization)}`;
  }
}
