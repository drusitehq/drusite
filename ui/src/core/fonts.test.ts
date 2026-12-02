// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { choiceOf, cssFamily, installedFamily, stack } from "./fonts";

describe("font choices", () => {
  it("names installed families apart from built-in fonts", () => {
    expect(installedFamily(choiceOf("Inter"))).toBe("Inter");
    expect(installedFamily("serif")).toBeNull();
    expect(installedFamily("default")).toBeNull();
  });

  it("falls back to a built-in font after an installed one", () => {
    expect(stack(choiceOf("Inter"), "body")).toMatch(/^"Drusite Inter", ui-sans-serif/);
    expect(stack(choiceOf("Fira Code"), "code")).toMatch(/^"Drusite Fira Code", ui-monospace/);
  });

  it("has a stack for each built-in choice, and the default for anything else", () => {
    expect(stack("serif", "body")).toContain("serif");
    expect(stack("mono", "body")).toMatch(/monospace$/);
    expect(stack("system", "heading")).toMatch(/^system-ui/);
    expect(stack("default", "code")).toMatch(/^ui-monospace/);
    expect(stack("something else", "body")).toMatch(/^ui-sans-serif/);
  });

  it("keeps a family name from breaking out of its quotes", () => {
    expect(cssFamily('Evil", red; x\\')).toBe("Drusite Evil, red; x");
    expect(stack(choiceOf('a"b'), "body")).toMatch(/^"Drusite ab", /);
  });
});
