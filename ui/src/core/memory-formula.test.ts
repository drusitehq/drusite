// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { formulaType } from "./memory-formula";
import type { PropertyDef, PropertyKind } from "./types";

const prop = (id: string, name: string, kind: PropertyKind) => ({ id, name, kind, options: [], position: 0 }) as unknown as PropertyDef;

const properties = [
  prop("title", "Name", { type: "title" }),
  prop("est", "Estimate", { type: "number", format: "number" } as PropertyKind),
  prop("done", "Done", { type: "checkbox" }),
  prop("due", "Due", { type: "date" }),
  prop("tags", "Tags", { type: "multiSelect" }),
  prop("double", "Double", { type: "formula", expression: 'prop("Estimate") * 2' }),
];

const type = (expression: string) => formulaType(expression, properties);

describe("the in-memory formula checker", () => {
  it("gives arithmetic a number", () => {
    expect(type('prop("Estimate") * 2')).toEqual({ type: "number" });
    expect(type("1 + 2 ^ 3 - -4 / 5 % 6")).toEqual({ type: "number" });
    expect(type("round(prop(\"Estimate\") / 3)")).toEqual({ type: "number" });
  });

  it("gives a comparison or a logical one a checkbox", () => {
    expect(type('prop("Estimate") > 3')).toEqual({ type: "bool" });
    expect(type('prop("Done") and not prop("Done") || 1 == 2')).toEqual({ type: "bool" });
  });

  it("gives joined quoted text text", () => {
    expect(type('"Due " + prop("Name")')).toEqual({ type: "text" });
    expect(type('"a" + 1')).toEqual({ type: "text" });
  });

  it("gives prop(\"X\") X's type", () => {
    expect(type('prop("Due")')).toEqual({ type: "date" });
    expect(type('prop("Tags")')).toEqual({ type: "list", item: { type: "text" } });
    expect(type('prop("Double")')).toEqual({ type: "number" });
    expect(type('prop("Done") ? "yes" : "no"')).toEqual({ type: "text" });
    expect(type('if(prop("Done"), 1, 2)')).toEqual({ type: "number" });
  });

  it("says any where it can't tell, and never refuses", () => {
    expect(type('prop("Missing") + 1')).toEqual({ type: "any" });
    expect(type("1 +")).toEqual({ type: "any" });
    expect(type('"open')).toEqual({ type: "any" });
    expect(type("")).toEqual({ type: "any" });
  });
});
