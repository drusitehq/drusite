// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import type { Filter, PropertyDef } from "../../core/types";
import { type Naming, complete, filterKind, filterOf, newRule, opsFor, resolveDay, ruleCount, ruleOp, ruleSummary, rulesOf, valuesFor, withOp } from "./filters";

const prop = (id: string, type: string, extra: Partial<PropertyDef> = {}): PropertyDef =>
  ({ id, name: id[0]!.toUpperCase() + id.slice(1), kind: type === "number" ? { type, format: "number" } : type === "uniqueId" ? { type, prefix: null } : { type }, options: [], position: 0, description: null, ...extra }) as PropertyDef;

const status = prop("status", "status", {
  options: [
    { id: "todo", name: "To do", color: "gray", group: "toDo", position: 1 },
    { id: "doing", name: "Doing", color: "blue", group: "inProgress", position: 2 },
    { id: "done", name: "Done", color: "green", group: "complete", position: 3 },
  ],
});
const tags = prop("tags", "multiSelect", { options: [{ id: "t1", name: "Design", color: "pink", group: null, position: 1 }] });
const props = [prop("title", "title"), status, tags, prop("owner", "people"), prop("editor", "editedBy"), prop("due", "date"), prop("edited", "editedTime"), prop("cost", "number"), prop("shipped", "checkbox"), prop("link", "url"), prop("files", "files"), prop("score", "formula")];
const ada = { id: "ada@example.org", name: "Ada", email: "ada@example.org" };

const naming: Naming = {
  property: (id) => props.find((p) => p.id === id),
  person: (id) => (id.toLowerCase() === ada.id ? ada : undefined),
  me: () => ada,
  page: () => "A page",
  kind: (p) => filterKind(p),
};
const cond = (property: string, op: string, value: unknown = null): Filter => ({ type: "condition", property, op, value }) as Filter;

describe("how a property is filtered", () => {
  it("goes by what its values are", () => {
    const kinds = Object.fromEntries(props.map((p) => [p.id, filterKind(p)]));
    expect(kinds).toEqual({
      title: "text",
      status: "option",
      tags: "options",
      owner: "people",
      // Who edited it is a person, not their name as text.
      editor: "person",
      due: "date",
      edited: "date",
      cost: "number",
      shipped: "checkbox",
      link: "text",
      files: "files",
      score: "text",
    });
  });

  it("filters a formula by what it gives", () => {
    expect(filterKind(props.at(-1), "number")).toBe("number");
    expect(filterKind(props.at(-1), "date")).toBe("date");
  });

  it("offers each kind its own conditions", () => {
    expect(opsFor("person").map((o) => o.value)).toEqual(["equals", "notEquals", "isEmpty", "isNotEmpty"]);
    expect(opsFor("people").map((o) => o.value)).toEqual(["contains", "notContains", "isEmpty", "isNotEmpty"]);
    expect(opsFor("date").map((o) => o.value)).toEqual(["equals", "before", "after", "onOrBefore", "onOrAfter", "between", "within", "isEmpty", "isNotEmpty"]);
    expect(opsFor("files").map((o) => o.value)).toEqual(["isEmpty", "isNotEmpty"]);
    expect(opsFor("number")[0]!.label).toBe("=");
  });
});

describe("a filter as rules", () => {
  it("reads none, one condition, and a group", () => {
    expect(rulesOf(null)).toEqual({ join: "and", rules: [] });
    expect(rulesOf(cond("cost", "greater", { type: "number", value: 3 })).rules).toHaveLength(1);
    const or: Filter = { type: "or", filters: [cond("cost", "isEmpty"), cond("shipped", "equals", { type: "checkbox", value: true })] };
    expect(rulesOf(or).join).toBe("or");
    expect(ruleCount(or)).toBe(2);
  });

  it("round-trips what it reads", () => {
    const f: Filter = {
      type: "or",
      filters: [cond("cost", "isEmpty"), { type: "and", filters: [cond("due", "onOrAfter", { type: "relative", value: "today" }), cond("due", "onOrBefore", { type: "date", value: "2026-12-31" })] }, { type: "and", filters: [cond("cost", "greater", { type: "number", value: 1 })] }],
    };
    expect(filterOf(rulesOf(f))).toEqual(f);
  });

  it("reads a pair of on-or-after and on-or-before as one \"between\" rule", () => {
    const pair: Filter = { type: "and", filters: [cond("due", "onOrAfter", { type: "date", value: "2026-12-01" }), cond("due", "onOrBefore", { type: "date", value: "2026-12-31" })] };
    const rules = rulesOf({ type: "and", filters: [pair] });
    expect(rules.rules).toEqual([{ type: "between", property: "due", from: { type: "date", value: "2026-12-01" }, to: { type: "date", value: "2026-12-31" } }]);
    expect(ruleOp(rules.rules[0]!)).toBe("between");
    // At the top level the same two conditions are two rules: a pair is only a pair as a group.
    expect(rulesOf(pair).rules.map((r) => r.type)).toEqual(["condition", "condition"]);
  });

  it("keeps a group it can't take apart as it is", () => {
    const group: Filter = { type: "or", filters: [cond("cost", "isEmpty"), cond("cost", "equals", { type: "number", value: 0 })] };
    const rules = rulesOf({ type: "and", filters: [group] });
    expect(rules.rules).toEqual([{ type: "group", filter: group }]);
    expect(filterOf(rules)).toEqual({ type: "and", filters: [group] });
  });

  it("makes no filter of no rules", () => {
    expect(filterOf({ join: "or", rules: [] })).toBeNull();
  });
});

describe("a new rule", () => {
  it("filters nothing until it has a value", () => {
    for (const p of props) {
      const kind = filterKind(p);
      const rule = newRule(p, kind);
      // A checkbox has only two answers, and files only "is empty": those say something at once.
      expect(complete(rule), p.id).toBe(kind === "checkbox" || kind === "files");
    }
  });

  it("is complete once its value is chosen or typed", () => {
    expect(complete({ type: "condition", property: "title", op: "contains", value: { type: "text", value: "  " } })).toBe(false);
    expect(complete({ type: "condition", property: "title", op: "contains", value: { type: "text", value: "a" } })).toBe(true);
    expect(complete({ type: "condition", property: "due", op: "thisMonth", value: null })).toBe(true);
    expect(complete({ type: "between", property: "due", from: { type: "relative", value: "today" }, to: null })).toBe(false);
  });
});

describe("changing a rule's condition", () => {
  const is = { type: "condition" as const, property: "due", op: "equals" as const, value: { type: "date" as const, value: "2026-12-12" } };

  it("keeps the day from \"is\" to \"is before\", and as the range's first day", () => {
    expect(withOp(is, "before", "date")).toEqual({ ...is, op: "before" });
    expect(withOp(is, "between", "date")).toEqual({ type: "between", property: "due", from: is.value, to: null });
  });

  it("turns \"is within\" into one of the spans, and back", () => {
    const within = withOp(is, "within", "date");
    expect(within).toEqual({ type: "condition", property: "due", op: "pastWeek", value: null });
    expect(ruleOp(within)).toBe("within");
    expect(withOp(within, "equals", "date")).toEqual({ type: "condition", property: "due", op: "equals", value: null });
  });

  it("drops the value for \"is empty\"", () => {
    expect(withOp(is, "isEmpty", "date")).toEqual({ type: "condition", property: "due", op: "isEmpty", value: null });
  });
});

describe("what a pill says", () => {
  const says = (f: Filter) => ruleSummary(rulesOf(f).rules[0]!, naming);

  it("names the option, the person and the day", () => {
    expect(says(cond("status", "equals", { type: "id", value: "done" }))).toBe("Done");
    expect(says(cond("status", "notEquals", { type: "id", value: "done" }))).toBe("Is not Done");
    expect(says(cond("status", "equals", { type: "id", value: "inProgress" }))).toBe("In progress");
    expect(says(cond("editor", "equals", { type: "id", value: "ADA@example.org" }))).toBe("Ada");
    expect(says(cond("owner", "contains", { type: "id", value: "me" }))).toBe("Me");
    expect(says(cond("due", "equals", { type: "relative", value: "today" }))).toBe("Today");
    expect(says(cond("due", "thisMonth"))).toBe("This month");
    expect(says(cond("files", "isNotEmpty"))).toBe("Is not empty");
    expect(says(cond("cost", "greaterOrEqual", { type: "number", value: 5 }))).toBe("≥ 5");
  });

  it("says nothing while the rule waits for its value", () => {
    expect(says(cond("title", "contains", { type: "text", value: "" }))).toBe("");
    expect(says(cond("status", "equals"))).toBe("");
  });
});

describe("a relative day", () => {
  it("is counted from today", () => {
    expect(resolveDay({ type: "relative", value: "tomorrow" }, "2026-12-31")).toBe("2027-01-01");
    expect(resolveDay({ type: "relative", value: "oneWeekAgo" }, "2026-03-03")).toBe("2026-02-24");
    expect(resolveDay({ type: "date", value: "2026-05-05" }, "2026-12-31")).toBe("2026-05-05");
  });

  it("counts months as the calendar does, as both cores do", () => {
    expect(resolveDay({ type: "relative", value: "oneMonthFromNow" }, "2026-01-31")).toBe("2026-02-28");
    expect(resolveDay({ type: "relative", value: "oneMonthFromNow" }, "2028-01-31")).toBe("2028-02-29");
    expect(resolveDay({ type: "relative", value: "oneMonthAgo" }, "2026-03-31")).toBe("2026-02-28");
    expect(resolveDay({ type: "relative", value: "oneMonthAgo" }, "2027-01-15")).toBe("2026-12-15");
    expect(resolveDay({ type: "relative", value: "oneMonthFromNow" }, "2026-12-12")).toBe("2027-01-12");
  });
});

describe("a row made in a filtered view", () => {
  const and = (...filters: Filter[]): Filter => ({ type: "and", filters });

  it("gets what each \"is\" and \"contains\" rule asks for", () => {
    const f = and(
      cond("status", "equals", { type: "id", value: "doing" }),
      cond("tags", "contains", { type: "id", value: "t1" }),
      cond("owner", "contains", { type: "id", value: "ada@example.org" }),
      cond("shipped", "equals", { type: "checkbox", value: true }),
      cond("due", "equals", { type: "relative", value: "tomorrow" }),
      cond("cost", "equals", { type: "number", value: 4 }),
    );
    expect(valuesFor(f, naming, "2026-12-12")).toEqual([
      { property: "status", value: { type: "status", value: "doing" } },
      { property: "tags", value: { type: "multiSelect", value: ["t1"] } },
      { property: "owner", value: { type: "people", value: [ada] } },
      { property: "shipped", value: { type: "checkbox", value: true } },
      { property: "due", value: { type: "date", value: { start: "2026-12-13", end: null } } },
      { property: "cost", value: { type: "number", value: 4 } },
    ]);
  });

  it("gets a status group's first status", () => {
    expect(valuesFor(cond("status", "equals", { type: "id", value: "complete" }), naming, "2026-12-12")).toEqual([{ property: "status", value: { type: "status", value: "done" } }]);
  });

  it("gets nothing from rules that don't name one value", () => {
    const f = and(cond("status", "notEquals", { type: "id", value: "done" }), cond("cost", "greater", { type: "number", value: 4 }), cond("due", "thisWeek"), cond("editor", "equals", { type: "id", value: "ada@example.org" }));
    expect(valuesFor(f, naming, "2026-12-12")).toEqual([]);
  });

  it("gets nothing when any one of the rules would do", () => {
    const f: Filter = { type: "or", filters: [cond("status", "equals", { type: "id", value: "doing" }), cond("shipped", "equals", { type: "checkbox", value: true })] };
    expect(valuesFor(f, naming, "2026-12-12")).toEqual([]);
  });
});
