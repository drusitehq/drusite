// SPDX-License-Identifier: AGPL-3.0-or-later

// Checks what the built site (dist/) tells search engines: every page in docs/SUMMARY.md has a
// title and a description of its own (lib/search.mjs), one address, the same in the page and in the
// sitemap, and the hidden pages are left out. Run after `npm run build`: `npm run check`.

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { HIDDEN, PAGES, canonicalOf } from '../lib/search.mjs';
import { hrefOf, pageFiles } from '../lib/summary.mjs';

const DIST = fileURLToPath(new URL('../dist/', import.meta.url));
const LONGEST = 160; // search results cut a description at about this many characters

const problems = [];
const files = pageFiles();
const shown = files.filter((f) => !HIDDEN.includes(f));

for (const file of [...Object.keys(PAGES), ...HIDDEN]) {
  if (!files.includes(file)) problems.push(`lib/search.mjs names ${file}, which isn't in docs/SUMMARY.md`);
}

const seen = { title: new Map(), description: new Map() };
function unique(kind, value, file) {
  const other = seen[kind].get(value);
  if (other) problems.push(`${file} has the same ${kind} as ${other}: "${value}"`);
  else seen[kind].set(value, file);
}

for (const file of files) {
  const href = hrefOf(file);
  const html = readFileSync(DIST + (href === '/' ? 'index.html' : href.slice(1)), 'utf8');
  const all = (pattern) => [...html.matchAll(pattern)].map((m) => m[1]);

  const canonical = all(/<link rel="canonical" href="([^"]*)"/g);
  if (canonical.length !== 1 || canonical[0] !== canonicalOf(file)) {
    problems.push(`${file}: its canonical address is ${canonical.join(', ') || 'missing'}, not ${canonicalOf(file)}`);
  }
  const noindex = /<meta name="robots" content="noindex"/.test(html);
  if (noindex !== HIDDEN.includes(file)) problems.push(`${file}: noindex is ${noindex}`);
  if (HIDDEN.includes(file)) continue;

  const titles = all(/<title>([^<]*)<\/title>/g);
  if (titles.length !== 1) problems.push(`${file} has ${titles.length} titles`);
  unique('title', titles[0], file);

  const description = PAGES[file]?.description;
  if (!description) {
    problems.push(`${file} has no description: add one to docs-site/lib/search.mjs`);
    continue;
  }
  if (description.length > LONGEST) {
    problems.push(`${file}: its description has ${description.length} characters, more than ${LONGEST}`);
  }
  unique('description', description, file);
  if (all(/<meta name="description" content="([^"]*)"/g).join() !== description) {
    problems.push(`${file}: its description isn't the page's`);
  }
}

const sitemap = readFileSync(`${DIST}sitemap-0.xml`, 'utf8');
const listed = new Set([...sitemap.matchAll(/<loc>([^<]*)<\/loc>/g)].map((m) => m[1]));
const wanted = new Set(shown.map(canonicalOf));
for (const url of wanted) if (!listed.has(url)) problems.push(`the sitemap leaves out ${url}`);
for (const url of listed) if (!wanted.has(url)) problems.push(`the sitemap lists ${url}`);

if (problems.length) {
  console.error(problems.join('\n'));
  console.error(`\n${problems.length} problem(s).`);
  process.exit(1);
}
console.log(`${shown.length} pages for search engines, each with its own title, description and address; ${HIDDEN.length} hidden.`);
