// SPDX-License-Identifier: AGPL-3.0-or-later

// Checks the built site (dist/): every link and picture between its pages points at a file that's
// there, and every address mdBook served still is: each page in docs/SUMMARY.md at its `.html`
// address (a README at its folder's `index.html`), the redirects, and the screenshots.
// Run after `npm run build`: `npm run check`.

import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { pageFiles } from '../lib/summary.mjs';

const DIST = fileURLToPath(new URL('../dist/', import.meta.url));

/** Whether GitHub Pages would answer this path with a file. */
function served(pathname) {
  const file = path.join(DIST, decodeURIComponent(pathname));
  if (pathname.endsWith('/')) return existsSync(path.join(file, 'index.html'));
  if (existsSync(file) && statSync(file).isFile()) return true;
  return existsSync(`${file}.html`);
}

function htmlFiles(dir = DIST) {
  return readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) return name === 'pagefind' ? [] : htmlFiles(full);
    return name.endsWith('.html') ? [full] : [];
  });
}

const problems = [];

const old = [
  ...pageFiles().map((f) => '/' + f.replace(/\.md$/, '.html').replace(/(^|\/)README\.html$/, '$1index.html')),
  '/',
  '/self-hosting/',
  '/guide/encryption.html',
  '/guide/workspaces.html',
];
for (const address of old) {
  if (!served(address)) problems.push(`mdBook's address ${address} isn't served`);
}

let links = 0;
for (const file of htmlFiles()) {
  const html = readFileSync(file, 'utf8');
  const page = '/' + path.relative(DIST, file).split(path.sep).join('/');
  const ids = new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1]));
  for (const [, attr, raw] of html.matchAll(/\s(href|src)="([^"]*)"/g)) {
    const url = raw.replace(/&amp;/g, '&');
    if (!url || /^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith('//')) continue;
    links++;
    const resolved = new URL(url, `https://docs.drusite.dev${page}`);
    if (!served(resolved.pathname)) {
      problems.push(`${page}: ${attr}="${url}" points at nothing`);
      continue;
    }
    // A fragment on a link to another page: that page has the heading or anchor.
    if (resolved.hash && attr === 'href') {
      const target = resolved.pathname === page ? null : resolved.pathname;
      let targetIds = ids;
      if (target) {
        let f = path.join(DIST, decodeURIComponent(target));
        if (target.endsWith('/')) f = path.join(f, 'index.html');
        else if (!existsSync(f) || !f.endsWith('.html')) f = existsSync(f) ? f : `${f}.html`;
        if (!f.endsWith('.html')) continue;
        targetIds = new Set([...readFileSync(f, 'utf8').matchAll(/\sid="([^"]+)"/g)].map((m) => m[1]));
      }
      const id = decodeURIComponent(resolved.hash.slice(1));
      if (id && !targetIds.has(id)) problems.push(`${page}: ${url} has no #${id} there`);
    }
  }
}

if (problems.length) {
  console.error(problems.join('\n'));
  console.error(`\n${problems.length} problem(s).`);
  process.exit(1);
}
console.log(`${htmlFiles().length} pages, ${links} internal links and pictures, ${old.length} old addresses: all there.`);
