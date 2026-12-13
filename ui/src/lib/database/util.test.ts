// SPDX-License-Identifier: AGPL-3.0-or-later

// What's typed into a cell, read: a number that isn't one is refused rather than saved as an
// empty cell, a percentage is typed as it shows, a web address gets its scheme, and an email is
// checked. Which cells have something to show, which rollups fit a property, and every number
// format the core has is offered.

import { describe, expect, it } from "vitest";

import type { Cell, NumberFormat, PropertyDef, PropertyKind } from "../../core/types";
import { NUMBER_FORMATS, editText, hasValue, isEmail, otherAddress, parseNumber, parseTyped, phoneLink, rollupsFor, statusDefaults, webAddress } from "./util";

const number = (format: NumberFormat = "number"): PropertyKind => ({ type: "number", format });
const cell = (over: Partial<Cell>): Cell => ({ property: "p", value: null, text: "", pages: [], computed: null, error: null, ...over }) as Cell;
const prop = (kind: PropertyKind, options: PropertyDef["options"] = []): PropertyDef => ({ id: "p", name: "Prop", kind, options, position: 1, description: null });

describe("a typed number", () => {
  it("is read with its sign, its commas and its format's own symbol", () => {
    expect(parseNumber("42")).toBe(42);
    expect(parseNumber("-3.5")).toBe(-3.5);
    expect(parseNumber("−3.5")).toBe(-3.5);
    expect(parseNumber("1,234,567.5")).toBe(1234567.5);
    expect(parseNumber("$1,200", "dollar")).toBe(1200);
    expect(parseNumber("₹500", "rupee")).toBe(500);
    expect(parseNumber("CHF 12.50", "franc")).toBe(12.5);
    expect(parseNumber("R$ 9", "real")).toBe(9);
    expect(parseNumber("kr 100", "krona")).toBe(100);
    expect(parseNumber("(250)", "dollar")).toBe(-250);
    expect(parseNumber(".5")).toBe(0.5);
  });

  it("a comma that isn't grouping thousands is a decimal one", () => {
    expect(parseNumber("1,500")).toBe(1500);
    expect(parseNumber("1,5")).toBe(1.5);
    expect(parseNumber("1.234,56")).toBe(1234.56);
  });

  it("anything else isn't a number", () => {
    for (const text of ["abc", "42 kg", "soon", "-", "1.2.3", "1,23,4", "$", "e5"]) expect(parseNumber(text), text).toBeNull();
  });

  it("isn't saved as an empty cell when it can't be read", () => {
    // The bug: 42 edited to "42 kg" cleared the cell, as if it had been emptied.
    for (const text of ["42 kg", "abc", "₹five"]) {
      const read = parseTyped(number(), text);
      expect(read.error, text).toBeTruthy();
      expect("value" in read, text).toBe(false);
    }
    expect(parseTyped(number("duration"), "soon").error).toBeTruthy();
    // Emptied on purpose still clears it.
    expect(parseTyped(number(), "  ")).toEqual({ value: null });
    expect(parseTyped(number(), "42")).toEqual({ value: { type: "number", value: 42 } });
  });

  it("a percentage is typed, and edited, as it shows", () => {
    expect(parseTyped(number("percent"), "30")).toEqual({ value: { type: "number", value: 0.3 } });
    expect(parseTyped(number("percent"), "30%")).toEqual({ value: { type: "number", value: 0.3 } });
    expect(parseTyped(number("percent"), "7")).toEqual({ value: { type: "number", value: 0.07 } });
    expect(editText(cell({ value: { type: "number", value: 0.25 } }), number("percent"))).toBe("25%");
    expect(editText(cell({ value: { type: "number", value: 0.07 } }), number("percent"))).toBe("7%");
    // What it edits as reads back to what it was.
    expect(parseTyped(number("percent"), editText(cell({ value: { type: "number", value: 0.125 } }), number("percent")))).toEqual({ value: { type: "number", value: 0.125 } });
  });

  it("a duration is typed in words, with colons, or as minutes", () => {
    expect(parseTyped(number("duration"), "1 h 05 min")).toEqual({ value: { type: "number", value: 3900 } });
    expect(parseTyped(number("duration"), "1:05:00")).toEqual({ value: { type: "number", value: 3900 } });
    expect(parseTyped(number("duration"), "42")).toEqual({ value: { type: "number", value: 2520 } });
  });
});

describe("a typed link", () => {
  it("a web address without its scheme gets https://", () => {
    expect(webAddress("example.com")).toBe("https://example.com");
    expect(webAddress("  www.example.com/a?b=1#c ")).toBe("https://www.example.com/a?b=1#c");
    expect(webAddress("localhost:3000/x")).toBe("https://localhost:3000/x");
    expect(webAddress("example.com:8080")).toBe("https://example.com:8080");
    expect(webAddress("https://example.com/garden")).toBe("https://example.com/garden");
    expect(webAddress("http://example.com")).toBe("http://example.com");
  });

  it("an IP address and a machine on the network are hosts too", () => {
    // The bug: 192.168.1.1 was refused (its last part is one character) while 192.168.1.10 was kept.
    expect(webAddress("192.168.1.1")).toBe("https://192.168.1.1");
    expect(webAddress("192.168.1.10")).toBe("https://192.168.1.10");
    expect(webAddress("10.0.0.5:8080")).toBe("https://10.0.0.5:8080");
    expect(webAddress("127.0.0.1:3000/admin?x=1")).toBe("https://127.0.0.1:3000/admin?x=1");
    expect(webAddress("[::1]:3000")).toBe("https://[::1]:3000");
    expect(webAddress("nas:8080")).toBe("https://nas:8080");
    expect(webAddress("nas:8080/files")).toBe("https://nas:8080/files");
    expect(parseTyped({ type: "url" }, "192.168.1.1")).toEqual({ value: { type: "url", value: "https://192.168.1.1" } });
    // A name alone, a number and a version aren't addresses.
    for (const text of ["nas", "nas:", "3.14", "1.2.34", "256.1.1.1", "1.2.3.4.5", "nas:8080 later"]) expect(webAddress(text), text).toBeNull();
  });

  it("an address of another kind is kept as it was typed, and isn't a link", () => {
    for (const text of ["obsidian://open?vault=Notes&file=Plan", "ftp://files.example.com/a.zip", "slack://channel?team=T1&id=C1", "tel:+15550102000"]) {
      expect(webAddress(text), text).toBeNull();
      expect(otherAddress(text), text).toBe(text);
      expect(parseTyped({ type: "url" }, ` ${text} `)).toEqual({ value: { type: "url", value: text } });
    }
    // Nothing that runs where it's followed, no password in a web address, and no prose.
    for (const text of ["javascript:alert(1)", "JavaScript:alert(1)", "data:text/html,<b>x</b>", "https://user:pw@example.com", "http://", "note: buy milk", "obsidian:", "ftp://", "hello"]) {
      expect(otherAddress(text), text).toBeNull();
      expect(parseTyped({ type: "url" }, text).error, text).toBeTruthy();
    }
  });

  it("what isn't a web address is refused, not kept as a link that goes nowhere", () => {
    for (const text of ["hello", "two words.com", "ftp://example.com", "javascript:alert(1)", "https://user:pw@example.com", "ada@example.com"]) expect(webAddress(text), text).toBeNull();
    expect(parseTyped({ type: "url" }, "hello").error).toBeTruthy();
    expect(parseTyped({ type: "url" }, "example.com")).toEqual({ value: { type: "url", value: "https://example.com" } });
  });

  it("an email is checked", () => {
    expect(isEmail("ada@example.com")).toBe(true);
    for (const text of ["ada", "ada@", "ada@example", "ada @example.com", "a@b@c.com"]) expect(isEmail(text), text).toBe(false);
    expect(parseTyped({ type: "email" }, "ada at example").error).toBeTruthy();
    expect(parseTyped({ type: "email" }, " ada@example.com ")).toEqual({ value: { type: "email", value: "ada@example.com" } });
  });

  it("a phone number dials its digits", () => {
    expect(phoneLink("+1 (555) 010-2000")).toBe("tel:+15550102000");
    expect(phoneLink("ask at the desk")).toBeNull();
    expect(parseTyped({ type: "phone" }, "ask at the desk")).toEqual({ value: { type: "phone", value: "ask at the desk" } });
  });
});

describe("whether a cell has something to show", () => {
  const options = [{ id: "a", name: "A", color: "red" as const, group: null, position: 0 }];

  it("an option since deleted is nothing", () => {
    expect(hasValue(prop({ type: "select" }, options), cell({ value: { type: "select", value: "a" }, text: "A" }))).toBe(true);
    expect(hasValue(prop({ type: "select" }, options), cell({ value: { type: "select", value: "gone" }, text: "" }))).toBe(false);
    // Its text is ", " from the core: two names that aren't there any more.
    expect(hasValue(prop({ type: "multiSelect" }, options), cell({ value: { type: "multiSelect", value: ["gone", "too"] }, text: ", " }))).toBe(false);
    expect(hasValue(prop({ type: "multiSelect" }, options), cell({ value: { type: "multiSelect", value: ["gone", "a"] }, text: ", A" }))).toBe(true);
  });

  it("a worked-out value, an error and a number count; nothing doesn't", () => {
    expect(hasValue(prop({ type: "formula", expression: "1" }), cell({ computed: { type: "number", value: 1 }, text: "1" }))).toBe(true);
    expect(hasValue(prop({ type: "formula", expression: "x" }), cell({ error: "no such property" }))).toBe(true);
    expect(hasValue(prop(number()), cell({ value: { type: "number", value: 0 }, text: "0" }))).toBe(true);
    expect(hasValue(prop({ type: "text" }), cell({}))).toBe(false);
    expect(hasValue(prop({ type: "text" }), undefined)).toBe(false);
    expect(hasValue(prop({ type: "people" }), cell({ value: { type: "people", value: [] } }))).toBe(false);
  });
});

describe("a property's settings", () => {
  it("every number format the core has is offered, once, the currencies in a group of their own", () => {
    // NumberFormat::ALL has 40 (crates/drusite-model/src/database.rs).
    expect(NUMBER_FORMATS).toHaveLength(40);
    expect(new Set(NUMBER_FORMATS.map((f) => f.value)).size).toBe(40);
    expect(NUMBER_FORMATS.filter((f) => f.group).map((f) => [f.value, f.group])).toEqual([
      ["number", "Numbers"],
      ["dollar", "Currencies"],
    ]);
    expect(NUMBER_FORMATS.find((f) => f.value === "rupee")).toMatchObject({ hint: "₹", keywords: "INR ₹" });
    for (const f of NUMBER_FORMATS) expect(f.label, f.value).toBeTruthy();
  });

  it("a rollup offers the functions that fit the property it reads", () => {
    const values = (kind: PropertyKind) => rollupsFor(kind).map((r) => r.value);
    expect(values({ type: "text" })).not.toContain("sum");
    expect(values({ type: "text" })).not.toContain("earliest_date");
    expect(values({ type: "text" })).toContain("count_all");
    expect(values(number())).toContain("sum");
    expect(values(number())).not.toContain("checked");
    expect(values({ type: "date" })).toContain("date_range");
    expect(values({ type: "checkbox" })).toContain("percent_checked");
    // A formula can give anything; the function already chosen stays listed.
    expect(values({ type: "formula", expression: "" })).toHaveLength(22);
    expect(rollupsFor({ type: "text" }, "sum").map((r) => r.value)).toContain("sum");
  });

  it("a new status starts with an option in each group", () => {
    const made = statusDefaults();
    expect(made.map((o) => o.group)).toEqual(["toDo", "inProgress", "complete"]);
    expect(new Set(made.map((o) => o.id)).size).toBe(3);
  });
});
