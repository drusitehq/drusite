// SPDX-License-Identifier: AGPL-3.0-or-later

// A drag let go outside every target: with `home` it lands at the nearest end of the list it came
// from (a phone's option list scrolls out from under the finger held at its edge), without it
// nowhere.

import { afterEach, beforeAll, describe, expect, it } from "vitest";

import { type Drop, draggable } from "./drag";

beforeAll(() => {
  // jsdom has neither pointer events nor hit-testing.
  globalThis.PointerEvent ??= class extends MouseEvent {
    pointerType = "mouse";
  } as never;
  document.elementsFromPoint ??= () => [];
});

afterEach(() => {
  document.body.innerHTML = "";
});

/** A list of three cards, 40px apart from y = 100, each dragged by a handle. */
function list(home: boolean) {
  const drops: Drop[] = [];
  const el = document.createElement("div");
  el.dataset.drop = "options";
  const ids = ["a", "b", "c"];
  for (const [i, id] of ids.entries()) {
    const card = document.createElement("div");
    card.dataset.card = id;
    card.getBoundingClientRect = () => ({ top: 100 + i * 40, height: 40, bottom: 140 + i * 40, left: 0, right: 200, width: 200, x: 0, y: 100 + i * 40, toJSON() {} });
    const handle = document.createElement("button");
    card.append(handle);
    el.append(card);
    draggable(handle, { id, ondrop: (_, d) => drops.push(d), source: () => card, label: id, place: true, home });
  }
  document.body.append(el);
  return { drops, handle: (id: string) => el.querySelector<HTMLElement>(`[data-card="${id}"] button`)! };
}

function drag(handle: HTMLElement, toY: number) {
  const at = (type: string, y: number, target: EventTarget) => target.dispatchEvent(new PointerEvent(type, { bubbles: true, clientX: 10, clientY: y, button: 0, pointerType: "mouse" }));
  at("pointerdown", 110, handle);
  at("pointermove", 130, window);
  at("pointermove", toY, window);
  at("pointerup", toY, window);
}

describe("letting go outside every target", () => {
  it("with home, lands last when below the list, first when above it", () => {
    const { drops, handle } = list(true);
    drag(handle("a"), 900);
    expect(drops.at(-1)).toEqual({ target: "options", before: null, source: "options" });
    drag(handle("c"), 10);
    expect(drops.at(-1)).toEqual({ target: "options", before: "a", source: "options" });
  });

  it("without home, lands nowhere (a board's card let go off the board)", () => {
    const { drops, handle } = list(false);
    drag(handle("a"), 900);
    expect(drops).toEqual([]);
  });
});

describe("text while a card is held", () => {
  it("can't be selected from the press to the release, and what was selected is let go", () => {
    const { handle } = list(false);
    const text = document.createElement("p");
    text.textContent = "In progress 0";
    document.body.append(text);
    window.getSelection()!.selectAllChildren(text);
    const at = (type: string, y: number, target: EventTarget) => target.dispatchEvent(new PointerEvent(type, { bubbles: true, clientX: 10, clientY: y, button: 0, pointerType: "mouse" }));
    at("pointerdown", 110, handle("a"));
    expect(String(window.getSelection())).toBe("");
    expect(document.documentElement.classList.contains("holding-card")).toBe(true);
    const start = new Event("selectstart", { cancelable: true, bubbles: true });
    text.dispatchEvent(start);
    expect(start.defaultPrevented).toBe(true);
    at("pointermove", 130, window);
    at("pointerup", 130, window);
    expect(document.documentElement.classList.contains("holding-card")).toBe(false);
    const after = new Event("selectstart", { cancelable: true, bubbles: true });
    text.dispatchEvent(after);
    expect(after.defaultPrevented).toBe(false);
  });
});
