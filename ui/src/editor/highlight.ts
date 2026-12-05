// SPDX-License-Identifier: AGPL-3.0-or-later

// Syntax highlighting for code blocks, with highlight.js. It loads on its own, the first time a
// page shows a code block (`codeblock.ts`), so the web app's first download doesn't grow with it.
// It only reads the code: what it finds becomes the editor's decorations, never the page's text.

import hljs from "highlight.js/lib/core";
import type { LanguageFn } from "highlight.js";
import bash from "highlight.js/lib/languages/bash";
import c from "highlight.js/lib/languages/c";
import cpp from "highlight.js/lib/languages/cpp";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import graphql from "highlight.js/lib/languages/graphql";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import lua from "highlight.js/lib/languages/lua";
import makefile from "highlight.js/lib/languages/makefile";
import markdown from "highlight.js/lib/languages/markdown";
import nginx from "highlight.js/lib/languages/nginx";
import nix from "highlight.js/lib/languages/nix";
import powershell from "highlight.js/lib/languages/powershell";
import python from "highlight.js/lib/languages/python";
import ruby from "highlight.js/lib/languages/ruby";
import rust from "highlight.js/lib/languages/rust";
import sql from "highlight.js/lib/languages/sql";
import swift from "highlight.js/lib/languages/swift";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";

import { LANGUAGES, quickGuess } from "./languages";

const MODULES: Record<string, LanguageFn> = {
  bash,
  c,
  cpp,
  css,
  diff,
  dockerfile,
  go,
  graphql,
  ini,
  java,
  javascript,
  json,
  lua,
  makefile,
  markdown,
  nginx,
  nix,
  powershell,
  python,
  ruby,
  rust,
  sql,
  swift,
  typescript,
  xml,
  yaml,
};
for (const [name, fn] of Object.entries(MODULES)) hljs.registerLanguage(name, fn);

/** A stretch of the code and the class it's drawn with (`hljs-keyword`, …). */
export interface Token {
  from: number;
  to: number;
  className: string;
}

interface TreeNode {
  scope?: string;
  children: (string | TreeNode)[];
}

/**
 * highlight.js's names for the languages detection chooses among: the common ones it tells apart
 * well. The rest (Nix, Markdown, which a note's text resembles, and the like) only when chosen.
 */
const NOT_GUESSED = new Set(["diff", "nix", "markdown", "graphql", "nginx", "makefile", "lua", "powershell", "dockerfile"]);
const DETECTABLE = LANGUAGES.map((l) => l.hljs).filter((h): h is string => !!h && !NOT_GUESSED.has(h));

/**
 * The language of `code` when its block doesn't say: Drusite's id for it, or null for plain
 * text. A short or unclear snippet stays plain rather than getting a wrong guess.
 */
export function detect(code: string): string | null {
  const quick = quickGuess(code);
  if (quick) return quick;
  if (code.trim().length < 12) return null;
  const r = hljs.highlightAuto(code.slice(0, 4000), DETECTABLE);
  if (!r.language || r.relevance < 6) return null;
  return LANGUAGES.find((l) => l.hljs === r.language)?.id ?? null;
}

/** The tokens of `code` in highlight.js's language `language`. */
export function tokens(code: string, language: string): Token[] {
  if (!hljs.getLanguage(language)) return [];
  const result = hljs.highlight(code, { language, ignoreIllegals: true });
  const root = (result as unknown as { _emitter?: { rootNode?: TreeNode } })._emitter?.rootNode;
  const out: Token[] = [];
  if (!root) return out;
  let pos = 0;
  const walk = (node: TreeNode, scopes: string[]) => {
    // A language inside another (CSS in HTML) is a container, not a colour.
    const here = node.scope && !node.scope.startsWith("language:") ? [...scopes, node.scope] : scopes;
    for (const child of node.children) {
      if (typeof child === "string") {
        if (here.length && child.length) out.push({ from: pos, to: pos + child.length, className: classes(here) });
        pos += child.length;
      } else walk(child, here);
    }
  };
  walk(root, []);
  return out;
}

/** highlight.js's classes for nested scopes: `title.function` is `hljs-title function_`. */
function classes(scopes: string[]): string {
  const scope = scopes[scopes.length - 1]!;
  const [head, ...rest] = scope.split(".");
  return [`hljs-${head}`, ...rest.map((r, i) => `${r}${"_".repeat(i + 1)}`)].join(" ");
}
