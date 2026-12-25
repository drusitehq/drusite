// SPDX-License-Identifier: AGPL-3.0-or-later

// A page's own properties as the database's cells know them, and back.

import { describe, expect, it } from "vitest";

import type { PropertyValue, SelectOption } from "../../core/types";
import { asCell, keepUnseen, kindFor, ownText, ownValue, pageKindList, propertyKey } from "./own";

const option = (id: string, name: string): SelectOption => ({ id, name, color: "blue", group: null, position: 0 });
const [a, b] = [option("a", "Kitchen"), option("b", "Garden")];

describe("a page's own property", () => {
  it("is kept plain where it always was, so older apps still read it", () => {
    expect(ownValue(kindFor("date"), { type: "date", value: { start: "2026-12-24", end: null } })).toEqual({ type: "date", value: "2026-12-24" });
    expect(ownValue(kindFor("number"), { type: "number", value: 4 })).toEqual({ type: "number", value: 4 });
    expect(ownValue(kindFor("text"), null)).toEqual({ type: "text", value: "" });
  });

  it("keeps its type with nothing in it", () => {
    for (const type of ["number", "date", "select", "people", "url"] as const) {
      const v = ownValue(kindFor(type), null);
      expect(v).toMatchObject({ type: "typed", value: { kind: { type }, value: null } });
      expect(ownText(v)).toBe("");
      expect(asCell({ name: "X", value: v }).def.kind.type).toBe(type);
    }
  });

  it("carries only the options chosen, and is offered all of them", () => {
    const v = ownValue(kindFor("multiSelect"), { type: "multiSelect", value: ["b"] }, [a, b]) as Extract<PropertyValue, { type: "typed" }>;
    expect(v.value.options).toEqual([b]);
    expect(ownText(v)).toBe("Garden");
    expect(asCell({ name: "Where", value: v }).def.options).toEqual([b]);
    expect(asCell({ name: "Where", value: v }, [a, b]).def.options).toEqual([a, b]);
  });

  it("is only to be read when Drusite fills it in", () => {
    const made: PropertyValue = { type: "typed", value: { kind: kindFor("createdTime"), value: { type: "number", value: new Date(2026, 11, 24, 10, 30).getTime() }, options: [] } };
    const { cell } = asCell({ name: "Made", value: made });
    expect(cell.value).toBeNull();
    expect(cell.computed).toEqual({ type: "date", value: { start: "2026-12-24T10:30", end: null } });
    expect(cell.text).toContain("2026");
  });

  it("is of any kind but those that need a database, and of one name in any case", () => {
    const kinds = pageKindList().flatMap((g) => g.options.map((o) => o.value));
    expect(kinds).toHaveLength(16);
    expect(kinds).not.toContain("formula");
    expect(propertyKey(" Status ")).toBe(propertyKey("STATUS"));
  });

  it("loses no option to a list that didn't have it", () => {
    const [c, d] = [option("c", "Shed"), option("d", "Loft")];
    const names = (o: SelectOption[]) => o.map((x) => `${x.id}:${x.name}`);
    // The form had a and b; b was taken off, and c was made elsewhere meanwhile.
    expect(names(keepUnseen([a], new Set(["a", "b"]), [a, b, c]))).toEqual(["a:Kitchen", "c:Shed"]);
    // Saved before the list was read: everything stays, and the new one is made.
    expect(names(keepUnseen([{ ...d, id: "local" }], new Set(), [a, b]))).toEqual([":Loft", "a:Kitchen", "b:Garden"]);
    // One made here by a name that's there already is that one.
    expect(names(keepUnseen([{ ...d, id: "", name: "garden" }], new Set(), [b]))).toEqual(["b:garden"]);
    // Renamed to a name one unseen has: both stay, to be told apart by the person.
    expect(names(keepUnseen([a, { ...b, name: "Shed" }], new Set(["a", "b"]), [a, b, c]))).toEqual(["a:Kitchen", "b:Shed", "c:Shed"]);
  });
});
