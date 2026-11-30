// SPDX-License-Identifier: AGPL-3.0-or-later

// The Welcome page's blocks for the in-memory core, read from the same Markdown the real core
// makes it from (crates/drusite-core/src/welcome.md). Only what that file uses is read: `##`
// headings, `- ` items, paragraphs, and `[links](…)`, `**bold**` and `` `code` `` inside them.

import markdown from "../../../crates/drusite-core/src/welcome.md?raw";

import type { BlockKind } from "./types";

/** The page's title, as the real core's `welcome::TITLE`. */
export const WELCOME_TITLE = "Welcome to Drusite";

export interface WelcomeBlock {
  kind: BlockKind;
  text: string;
  /** Per character: its link, bold and code. */
  marks: { link?: string; bold?: true; code?: true }[];
}

function inline(source: string): Pick<WelcomeBlock, "text" | "marks"> {
  let text = "";
  const marks: WelcomeBlock["marks"] = [];
  const add = (s: string, m: WelcomeBlock["marks"][number]) => {
    text += s;
    for (let i = 0; i < s.length; i++) marks.push({ ...m });
  };
  const pattern = /\[([^\]]+)\]\(([^)]+)\)|\*\*([^*]+)\*\*|`([^`]+)`/g;
  let at = 0;
  for (const m of source.matchAll(pattern)) {
    add(source.slice(at, m.index), {});
    if (m[1] !== undefined) add(m[1], { link: m[2]! });
    else if (m[3] !== undefined) add(m[3], { bold: true });
    else add(m[4]!, { code: true });
    at = m.index + m[0].length;
  }
  add(source.slice(at), {});
  return { text, marks };
}

export function welcomeBlocks(): WelcomeBlock[] {
  return markdown
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => {
      if (line.startsWith("## ")) return { kind: { type: "heading", level: "h2" }, ...inline(line.slice(3)) } as WelcomeBlock;
      if (line.startsWith("- ")) return { kind: { type: "bulleted" }, ...inline(line.slice(2)) } as WelcomeBlock;
      return { kind: { type: "paragraph" }, ...inline(line) } as WelcomeBlock;
    });
}
