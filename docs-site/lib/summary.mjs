// SPDX-License-Identifier: AGPL-3.0-or-later

// docs/SUMMARY.md is the table of contents, as it was for mdBook: it decides which pages are built
// and the sidebar's order and labels. A page's address comes from its file, as mdBook made it:
// `using/install.md` is `/using/install.html`. mdBook built a folder's `README.md` as the folder's
// `index.html`; Starlight builds `self-hosting/README.md` as `/self-hosting.html`, so the build
// also writes it to `/self-hosting/index.html` (astro.config.mjs), and both addresses work.

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const DOCS = fileURLToPath(new URL('../../docs/', import.meta.url));
export const REPO = 'https://github.com/drusitehq/drusite';

/** `self-hosting/README.md` → `self-hosting/index`; `using/install.md` → `using/install`. */
export function idOf(file) {
  return file.replace(/\.md$/, '').replace(/(^|\/)README$/, '$1index');
}

/** The page's address on the site. */
export function hrefOf(file) {
  const id = idOf(file);
  if (id === 'index') return '/';
  return `/${id.replace(/\/index$/, '')}.html`;
}

/** Folders whose README is a page: `self-hosting`. */
export function indexFolders() {
  return pageFiles()
    .filter((file) => file.endsWith('/README.md'))
    .map((file) => file.slice(0, -'/README.md'.length));
}

/**
 * The summary as a list: `{ kind: 'section', label }` for a `# Heading`, and
 * `{ kind: 'page', label, file, depth }` for each linked page, depth 0 at the left margin.
 */
export function readSummary() {
  const text = readFileSync(DOCS + 'SUMMARY.md', 'utf8');
  const entries = [];
  for (const line of text.split('\n')) {
    const heading = /^#\s+(.+)$/.exec(line);
    if (heading) {
      if (heading[1].trim() !== 'Summary') entries.push({ kind: 'section', label: heading[1].trim() });
      continue;
    }
    const link = /^(\s*)(?:-\s+)?\[([^\]]+)\]\(([^)]+\.md)\)\s*$/.exec(line);
    if (link) {
      entries.push({
        kind: 'page',
        label: link[2],
        file: link[3],
        depth: Math.floor(link[1].length / 2),
      });
    }
  }
  return entries;
}

/** The files the site builds, relative to docs/. */
export function pageFiles() {
  return readSummary()
    .filter((e) => e.kind === 'page')
    .map((e) => e.file);
}

/**
 * Starlight's sidebar from the summary. A page with pages under it (Sign-in methods, AI providers)
 * becomes a group that opens on the page itself, listed first as "Overview".
 */
export function sidebar() {
  const groups = [];
  let items = groups; // pages before the first section sit at the top level
  let parent = null;
  for (const entry of readSummary()) {
    if (entry.kind === 'section') {
      const group = { label: entry.label, items: [] };
      groups.push(group);
      items = group.items;
      parent = null;
      continue;
    }
    const link = { label: entry.label, slug: idOf(entry.file) };
    if (entry.depth === 0) {
      items.push(link);
      parent = { at: items.length - 1, list: items };
    } else if (parent) {
      let group = parent.list[parent.at];
      if (!('items' in group)) {
        group = { label: group.label, collapsed: false, items: [{ ...group, label: 'Overview' }] };
        parent.list[parent.at] = group;
      }
      group.items.push(link);
    }
  }
  return groups;
}
