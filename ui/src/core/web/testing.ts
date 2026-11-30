// SPDX-License-Identifier: AGPL-3.0-or-later

// For the browser tests only (built in with VITE_DRUSITE_TEST): the WebAssembly core, reached
// the way `e2e/helpers.ts` reaches the in-memory one, so the same tests compare what the page
// shows with what the core holds.

import type { Transport } from "../client";
import { WELCOME_TITLE } from "../memory-welcome";
import type { Block, Command, PageId, Response } from "../types";

/**
 * Most tests start from an empty page, as the in-memory core's "blank" first start does
 * (`e2e/helpers.ts` sets this): the real core's Welcome page gives way to one, once.
 */
async function blankStart(transport: Transport, made: Response): Promise<Response> {
  if ((window as { drusiteFirstStart?: string }).drusiteFirstStart !== "blank") return made;
  if (made.type !== "pages" || made.pages.length !== 1 || made.pages[0]!.title !== WELCOME_TITLE) return made;
  const page = made.pages[0]!.id;
  await transport.call({ type: "deletePage", page });
  await transport.call({ type: "deleteForever", page });
  await transport.call({ type: "createPage", parent: null, title: "" });
  return transport.call({ type: "listPages" });
}

export interface TestCore {
  /** The pages the UI has open. */
  openPages(): PageId[];
  /** A page's blocks as the core holds them. */
  blocks(page: PageId): Promise<Block[]>;
  handle(command: Command): Promise<Response>;
  /** The core's WebAssembly memory, in bytes, when this tab holds the store. */
  wasmMemory(): Promise<number>;
}

/** Wraps `transport`, counting the pages the UI opens through it. */
export function testCore(transport: Transport, wasmMemory: () => Promise<number>): { transport: Transport; core: TestCore } {
  const open = new Map<PageId, number>();
  const counted: Transport = {
    ...transport,
    async call(command) {
      let r = await transport.call(command);
      if (command.type === "welcome") r = await blankStart(transport, r);
      if (command.type === "openPage") open.set(command.page, (open.get(command.page) ?? 0) + 1);
      if (command.type === "closePage") {
        const n = (open.get(command.page) ?? 0) - 1;
        if (n > 0) open.set(command.page, n);
        else open.delete(command.page);
      }
      return r;
    },
  };
  const core: TestCore = {
    openPages: () => [...open.keys()],
    async blocks(page) {
      // Opening it once more and closing again leaves the UI's view of it as it was.
      const r = await transport.call({ type: "openPage", page });
      await transport.call({ type: "closePage", page });
      return r.type === "opened" ? r.view.blocks : [];
    },
    handle: (command) => transport.call(command),
    wasmMemory,
  };
  return { transport: counted, core };
}
