// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { choiceOf, cssFamily, fromWire, installedFamily, stack } from "./fonts";

describe("font choices", () => {
  it("names installed families apart from built-in fonts", () => {
    expect(installedFamily(choiceOf("Inter"))).toBe("Inter");
    expect(installedFamily("serif")).toBeNull();
    expect(installedFamily("default")).toBeNull();
  });

  it("falls back to a built-in font after an installed one", () => {
    expect(stack(choiceOf("Inter"), "pages")).toMatch(/^"Drusite Inter", ui-sans-serif/);
    expect(stack(choiceOf("Fira Code"), "code")).toMatch(/^"Drusite Fira Code", ui-monospace/);
  });

  it("has a stack for each built-in choice, and the default for anything else", () => {
    expect(stack("serif", "pages")).toContain("serif");
    expect(stack("mono", "pages")).toMatch(/monospace$/);
    expect(stack("system", "interface")).toMatch(/^system-ui/);
    expect(stack("default", "code")).toMatch(/^ui-monospace/);
    expect(stack("something else", "pages")).toMatch(/^ui-sans-serif/);
  });

  it("keeps a family name from breaking out of its quotes", () => {
    expect(cssFamily('Evil", red; x\\')).toBe("Drusite Evil, red; x");
    expect(stack(choiceOf('a"b'), "pages")).toMatch(/^"Drusite ab", /);
  });
});

describe("choices from any version", () => {
  it("reads choices by area", () => {
    expect(fromWire({ interface: "serif", pages: "font:Inter", code: "mono" })).toEqual({ interface: "serif", pages: "font:Inter", code: "mono" });
  });

  it("reads 1.3.3's body text as the pages' font, drops its headings' and starts the interface at the default", () => {
    expect(fromWire({ body: "serif", heading: "mono", code: "system" })).toEqual({ interface: "default", pages: "serif", code: "system" });
  });

  it("prefers pages over body when a server sends both", () => {
    expect(fromWire({ interface: "system", pages: "serif", body: "serif", heading: "default", code: "default" }).pages).toBe("serif");
    expect(fromWire(null)).toEqual({ interface: "default", pages: "default", code: "default" });
  });
});
