// SPDX-License-Identifier: AGPL-3.0-or-later

// The in-memory core's formula checker: the type a formula gives, as the Rust checker
// (`drusite-db`'s `formula::check` with `compute::Types`) tells it, for the simple formulas the
// UI's tests and the web demo write. Arithmetic gives a number, a comparison a checkbox, joining
// quoted text text, `prop("X")` X's type. What it can't tell is `any`, and it never refuses a
// formula: the real checker is the one that says what's wrong.

import type { FormulaType, PropertyDef } from "./types";

const ANY: FormulaType = { type: "any" };
const NUMBER: FormulaType = { type: "number" };
const TEXT: FormulaType = { type: "text" };
const BOOL: FormulaType = { type: "bool" };
const DATE: FormulaType = { type: "date" };
const list = (item: FormulaType): FormulaType => ({ type: "list", item });

/** A property's type as a formula sees it: `compute::Types::prop`. */
function propType(p: PropertyDef, properties: PropertyDef[], nested: boolean): FormulaType {
  const k = p.kind;
  switch (k.type) {
    case "title":
    case "text":
    case "select":
    case "status":
    case "url":
    case "email":
    case "phone":
      return TEXT;
    case "number":
    case "uniqueId":
      return NUMBER;
    case "multiSelect":
    case "files":
      return list(TEXT);
    case "date":
    case "createdTime":
    case "editedTime":
      return DATE;
    case "checkbox":
      return BOOL;
    case "people":
      return list({ type: "person" });
    case "createdBy":
    case "editedBy":
      return { type: "person" };
    case "relation":
      return list({ type: "page" });
    case "rollup":
      if (k.function === "show_original" || k.function === "show_unique") return list(ANY);
      if (k.function === "earliest_date" || k.function === "latest_date" || k.function === "date_range") return DATE;
      return NUMBER;
    case "formula":
      // A formula naming another is as far as it goes: one naming a third is `any`, so two
      // naming each other can't loop.
      return nested ? ANY : formulaType(k.expression, properties, true);
  }
}

type Token = { kind: "num" | "str" | "name" | "op"; text: string };

function tokens(src: string): Token[] | null {
  const out: Token[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i]!;
    if (/\s/.test(c)) {
      i++;
    } else if (/[0-9]/.test(c) || (c === "." && /[0-9]/.test(src[i + 1] ?? ""))) {
      const m = /^[0-9]*\.?[0-9]+(?:e[+-]?[0-9]+)?/i.exec(src.slice(i))!;
      out.push({ kind: "num", text: m[0] });
      i += m[0].length;
    } else if (c === '"') {
      let j = i + 1;
      let text = "";
      while (j < src.length && src[j] !== '"') {
        if (src[j] === "\\") j++;
        text += src[j] ?? "";
        j++;
      }
      if (j >= src.length) return null;
      out.push({ kind: "str", text });
      i = j + 1;
    } else if (/[A-Za-z_]/.test(c)) {
      const m = /^[A-Za-z_][A-Za-z0-9_]*/.exec(src.slice(i))!;
      out.push({ kind: "name", text: m[0] });
      i += m[0].length;
    } else {
      const two = src.slice(i, i + 2);
      const op = ["==", "!=", "<=", ">=", "&&", "||"].includes(two) ? two : c;
      if (op.length === 1 && !"+-*/%^<>!?:,.()[]".includes(op)) return null;
      out.push({ kind: "op", text: op });
      i += op.length;
    }
  }
  return out;
}

const NUMERIC = new Set(["abs", "ceil", "floor", "round", "sqrt", "cbrt", "exp", "ln", "log10", "log2", "sign", "pi", "e", "toNumber", "length", "sum", "mean", "median", "min", "max", "dateBetween", "minute", "hour", "day", "date", "week", "month", "year", "timestamp", "count", "findIndex"]);
const TEXTUAL = new Set(["concat", "join", "format", "upper", "lower", "replace", "replaceAll", "substring", "repeat", "padStart", "padEnd", "link", "style", "unstyle", "formatDate", "trim", "id", "name", "email"]);
const BOOLEAN = new Set(["contains", "test", "empty", "includes", "some", "every", "and", "or", "not"]);
const DATED = new Set(["now", "today", "dateAdd", "dateSubtract", "dateStart", "dateEnd", "parseDate", "fromTimestamp", "dateRange"]);

/** What `name(args)` (or `args[0].name(rest)`) gives. */
function callType(name: string, args: FormulaType[]): FormulaType {
  if (name === "if" || name === "ifs") {
    // `if(c, a, b)`, `ifs(c1, a1, c2, a2, …, else)`: the branches' type, when they agree.
    const branches = name === "if" ? args.slice(1) : [...args.filter((_, i) => i % 2 === 1), args[args.length - 1]!];
    return same(branches);
  }
  if (name === "concat" && args.every((a) => a.type === "list")) return args[0] ?? list(ANY);
  if (NUMERIC.has(name)) return NUMBER;
  if (TEXTUAL.has(name)) return TEXT;
  if (BOOLEAN.has(name)) return BOOL;
  if (DATED.has(name)) return DATE;
  if (["filter", "sort", "reverse", "unique", "slice", "flat"].includes(name) && args[0]?.type === "list") return args[0];
  if (["first", "last", "at", "find"].includes(name) && args[0]?.type === "list") return args[0].item;
  return ANY;
}

/** The one type all of `types` are, or `any`. */
function same(types: FormulaType[]): FormulaType {
  const [first, ...rest] = types;
  if (!first) return ANY;
  return rest.every((t) => JSON.stringify(t) === JSON.stringify(first)) ? first : ANY;
}

/** The type `expression` gives over a database with these `properties`: `any` if it can't tell. */
export function formulaType(expression: string, properties: PropertyDef[], nested = false): FormulaType {
  const toks = tokens(expression);
  if (!toks || toks.length === 0) return ANY;
  let at = 0;
  const peek = (): Token | undefined => toks[at];
  const isOp = (text: string) => peek()?.kind === "op" && peek()!.text === text;
  const isWord = (text: string) => peek()?.kind === "name" && peek()!.text === text;
  const expect = (text: string) => {
    if (!isOp(text)) throw new Error(text);
    at++;
  };

  const args = (): FormulaType[] => {
    expect("(");
    const out: FormulaType[] = [];
    if (!isOp(")")) {
      out.push(ternary());
      while (isOp(",")) {
        at++;
        out.push(ternary());
      }
    }
    expect(")");
    return out;
  };

  function primary(): FormulaType {
    const tok = toks![at++];
    if (!tok) throw new Error("end");
    if (tok.kind === "num") return NUMBER;
    if (tok.kind === "str") return TEXT;
    if (tok.kind === "name") {
      if (tok.text === "true" || tok.text === "false") return BOOL;
      if (tok.text === "prop" && isOp("(")) {
        at++;
        const name = peek();
        if (name?.kind !== "str") throw new Error("prop");
        at++;
        expect(")");
        const p = properties.find((q) => q.name === name.text);
        return p ? propType(p, properties, nested) : ANY;
      }
      if (isOp("(")) return callType(tok.text, args());
      return tok.text === "pi" || tok.text === "e" ? NUMBER : ANY;
    }
    if (tok.text === "(") {
      const inner = ternary();
      expect(")");
      return inner;
    }
    if (tok.text === "[") {
      const items: FormulaType[] = [];
      if (!isOp("]")) {
        items.push(ternary());
        while (isOp(",")) {
          at++;
          items.push(ternary());
        }
      }
      expect("]");
      return list(items.length ? same(items) : ANY);
    }
    throw new Error(tok.text);
  }

  function postfix(): FormulaType {
    let t = primary();
    while (isOp(".")) {
      at++;
      const name = toks![at++];
      if (name?.kind !== "name") throw new Error(".");
      t = isOp("(") ? callType(name.text, [t, ...args()]) : callType(name.text, [t]);
    }
    return t;
  }

  function unary(): FormulaType {
    if (isOp("-") || isOp("+")) {
      at++;
      unary();
      return NUMBER;
    }
    if (isOp("!") || isWord("not")) {
      at++;
      unary();
      return BOOL;
    }
    return postfix();
  }

  function power(): FormulaType {
    const base = unary();
    if (!isOp("^")) return base;
    at++;
    power();
    return NUMBER;
  }

  function product(): FormulaType {
    let t = power();
    while (isOp("*") || isOp("/") || isOp("%")) {
      at++;
      power();
      t = NUMBER;
    }
    return t;
  }

  function sum(): FormulaType {
    let t = product();
    while (isOp("+") || isOp("-")) {
      const plus = toks![at++]!.text === "+";
      const right = product();
      // `+` joins text when either side is text; otherwise it, and `-`, add numbers. A date
      // can't be added to (dateAdd does that).
      if (plus && (t.type === "text" || right.type === "text")) t = TEXT;
      else if (t.type === "any" || right.type === "any") t = ANY;
      else t = NUMBER;
    }
    return t;
  }

  function comparison(): FormulaType {
    let t = sum();
    while (["==", "!=", "<", ">", "<=", ">="].some(isOp)) {
      at++;
      sum();
      t = BOOL;
    }
    return t;
  }

  function and(): FormulaType {
    let t = comparison();
    while (isOp("&&") || isWord("and")) {
      at++;
      comparison();
      t = BOOL;
    }
    return t;
  }

  function or(): FormulaType {
    let t = and();
    while (isOp("||") || isWord("or")) {
      at++;
      and();
      t = BOOL;
    }
    return t;
  }

  function ternary(): FormulaType {
    const cond = or();
    if (!isOp("?")) return cond;
    at++;
    const yes = ternary();
    expect(":");
    const no = ternary();
    return same([yes, no]);
  }

  try {
    const t = ternary();
    return at === toks.length ? t : ANY;
  } catch {
    return ANY;
  }
}
