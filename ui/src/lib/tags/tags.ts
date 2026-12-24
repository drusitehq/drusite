// SPDX-License-Identifier: AGPL-3.0-or-later

// Tags as the UI lists them. A tag is its name, whatever its case: the same rules as the core's
// (`drusite_model::tag`), which has the last word. Everything here is read from the page list, so
// a tag is there while a page has it.

import type { Color, PageInfo, Tag } from "../../core/types";

/** The longest name a tag can have, as the core has it. */
export const MAX_TAG = 60;

/** A name as a tag keeps it; empty when nothing is left of it. */
export function cleanTag(name: string): string {
  const words = name
    .trim()
    .replace(/^#+/, "")
    .normalize("NFC")
    .replace(/[,\p{Cc}]/gu, " ")
    .split(/\s+/u)
    .filter(Boolean);
  return Array.from(words.join(" ")).slice(0, MAX_TAG).join("").trim();
}

/** What makes two names the same tag. */
export function tagKey(name: string): string {
  return cleanTag(name).toLowerCase().normalize("NFC");
}

export interface TagCount {
  name: string;
  color: Color;
  /** How many pages have it. */
  count: number;
}

/** Every tag of `pages`, by name. */
export function allTags(pages: Pick<PageInfo, "tags">[]): TagCount[] {
  const out = new Map<string, TagCount>();
  for (const tag of pages.flatMap((p) => p.tags)) {
    const key = tagKey(tag.name);
    const have = out.get(key);
    if (have) have.count += 1;
    else out.set(key, { ...tag, count: 1 });
  }
  return [...out.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** Whether a page has every one of `names`. */
export function hasTags(page: { tags: Tag[] }, names: string[]): boolean {
  return names.every((n) => page.tags.some((t) => tagKey(t.name) === tagKey(n)));
}

/** The newest pages first: an ID says when its page was made, a journal entry's its day. */
export function newest<T extends { id: string }>(pages: T[]): T[] {
  return [...pages].sort((a, b) => (a.id < b.id ? 1 : a.id > b.id ? -1 : 0));
}

/** Without case or accents, for finding a tag by a few letters. */
const fold = (s: string) =>
  s
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase();

/** The tags `query` finds: those that start with it, then those with a word that does, then those
 *  it's in; each lot by how many pages have them. All of them, by name, for an empty one. */
export function findTags(tags: TagCount[], query: string): TagCount[] {
  const q = fold(cleanTag(query));
  if (!q) return tags;
  const rank = (t: TagCount) => {
    const name = fold(t.name);
    if (name.startsWith(q)) return 0;
    if (name.split(/[^\p{L}\p{N}]+/u).some((w) => w.startsWith(q))) return 1;
    return name.includes(q) ? 2 : 3;
  };
  return tags
    .map((tag) => ({ tag, rank: rank(tag) }))
    .filter((x) => x.rank < 3)
    .sort((a, b) => a.rank - b.rank || b.tag.count - a.tag.count || a.tag.name.localeCompare(b.tag.name))
    .map((x) => x.tag);
}

/** The tag being typed at the end of a search ("soup #we"): what's before it, and its letters. */
export function typedTag(query: string): { before: string; letters: string } | null {
  const m = /(^|\s)#([^#]*)$/u.exec(query);
  return m ? { before: query.slice(0, m.index), letters: m[2]! } : null;
}
