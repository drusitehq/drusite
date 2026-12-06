// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { CoreError } from "./client";
import { friendlyError } from "./errors";

describe("friendlyError", () => {
  it("never shows the bridge's or the engine's own words", () => {
    for (const raw of [
      "invalid args `command` for command `core`: UUID parsing failed: invalid length: found 0",
      new TypeError("Cannot read properties of undefined (reading 'id')"),
      "command core not found",
      new Error("called `Option::unwrap()` on a `None` value"),
    ]) {
      const shown = friendlyError(raw);
      expect(shown).toMatch(/^Something went wrong\. Try again/);
      expect(shown).not.toMatch(/`|UUID|undefined|unwrap/);
    }
  });

  it("puts the core's internal errors in plain words", () => {
    expect(friendlyError(new CoreError({ code: "internal", message: "the meeting vanished" }))).not.toContain("vanished");
    expect(friendlyError(new CoreError({ code: "storage", message: "SQLITE_BUSY: database is locked" }))).toMatch(/couldn't read or save/);
    expect(friendlyError(new CoreError({ code: "unknownPage", message: "no page 0193…" }))).toMatch(/isn't here any more/);
  });

  it("keeps the core's messages about what a person did, as sentences", () => {
    expect(friendlyError(new CoreError({ code: "invalid", message: "the workspace has an icon called :rss: already" }))).toBe(
      "The workspace has an icon called :rss: already.",
    );
    expect(friendlyError(new CoreError({ code: "notHere", message: "the file is on its way from the server" }))).toBe(
      "The file is on its way from the server.",
    );
    expect(friendlyError(new Error("Choose a picture: a PNG, JPEG, GIF, WebP or SVG file."))).toBe(
      "Choose a picture: a PNG, JPEG, GIF, WebP or SVG file.",
    );
  });

  it("reads the core's errors that come as plain objects", () => {
    expect(friendlyError({ code: "internal", message: "no title" })).toMatch(/^Something went wrong/);
    expect(friendlyError({ code: "invalid", message: "that name is taken" })).toBe("That name is taken.");
    expect(friendlyError({ message: "The token has expired" })).toBe("The token has expired.");
  });

  it("says when the server can't be reached", () => {
    expect(friendlyError(new TypeError("Failed to fetch"))).toMatch(/couldn't reach the server/);
    expect(friendlyError(new TypeError("Load failed"))).toMatch(/couldn't reach the server/);
  });
});
