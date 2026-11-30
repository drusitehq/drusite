// SPDX-License-Identifier: AGPL-3.0-or-later

// Which links Drusite opens outside the app: the same answers as `drusite_core::links`.

import { describe, expect, it } from "vitest";

import { isWebLink, linkedPage } from "./links";

describe("isWebLink", () => {
  it.each([
    "https://docs.drusite.pranavajk.com/using/pages.html",
    "http://example.com",
    "HTTPS://Example.com/a?b=c#d",
    "  https://example.com/  ",
    "mailto:someone@example.com",
    "mailto:someone@example.com?subject=Hi",
  ])("opens %s", (url) => expect(isWebLink(url)).toBe(true));

  it.each([
    "",
    "example.com",
    "/relative/path",
    "drusite:page/01J0000000000000000000000",
    "javascript:alert(1)",
    "JavaScript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "file:///etc/passwd",
    "ftp://example.com/",
    "vscode://file/etc/passwd",
    "tel:+15555550100",
    "smb://server/share",
    "http://",
    "https://user:pass@example.com/",
    "https://bank.example@evil.example/",
    "mailto:",
  ])("refuses %s", (url) => expect(isWebLink(url)).toBe(false));
});

describe("linkedPage", () => {
  it("reads a link to a page", () => {
    expect(linkedPage("drusite:page/abc")).toBe("abc");
    expect(linkedPage("drusite:page/")).toBeNull();
    expect(linkedPage("https://example.com")).toBeNull();
  });
});
