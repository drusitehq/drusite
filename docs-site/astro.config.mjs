// SPDX-License-Identifier: AGPL-3.0-or-later

// docs.drusite.dev: Starlight, reading the Markdown in ../docs. Published to GitHub Pages by
// .github/workflows/docs.yml. `npm run dev` previews it at http://localhost:4321.

import { cpSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';
import starlight from '@astrojs/starlight';
import remarkDocs from './lib/remark-docs.mjs';
import { HIDDEN, SITE, canonicalOf } from './lib/search.mjs';
import { DOCS, REPO, indexFolders, pageFiles, sidebar } from './lib/summary.mjs';

// Old addresses that moved, kept working as mdBook's redirects did.
const REDIRECTS = {
  '/guide/encryption.html': '/using/encryption.html',
  '/guide/workspaces.html': '/using/workspaces.html',
};

/** Every file in docs/ that isn't Markdown (screenshots), relative to docs/. */
function assets(dir = DOCS) {
  return readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) return assets(full);
    return name.endsWith('.md') ? [] : [path.relative(DOCS, full)];
  });
}

function redirectPage(to) {
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Moved</title>
<meta http-equiv="refresh" content="0; url=${to}">
<link rel="canonical" href="${SITE}${to}">
<meta name="robots" content="noindex">
</head>
<body><p>This page moved to <a href="${to}">${to}</a>.</p></body>
</html>
`;
}

/** What mdBook did besides the pages: the redirects, and docs/'s other files at their paths. */
const mdbookCompat = {
  name: 'drusite-docs-compat',
  hooks: {
    'astro:server:setup': ({ server }) => {
      server.middlewares.use((req, res, next) => {
        const url = decodeURI((req.url ?? '').split('?')[0]);
        const folder = indexFolders().find((f) => url === `/${f}/` || url === `/${f}/index.html`);
        const to = REDIRECTS[url] ?? (folder && `/${folder}.html`);
        if (to) {
          res.writeHead(302, { Location: to }).end();
          return;
        }
        const file = path.join(DOCS, url);
        if (file.startsWith(DOCS) && !url.endsWith('.md') && assets().includes(path.relative(DOCS, file))) {
          res.end(readFileSync(file));
          return;
        }
        next();
      });
    },
    'astro:build:done': ({ dir }) => {
      const out = dir.pathname;
      for (const file of assets()) {
        mkdirSync(path.dirname(path.join(out, file)), { recursive: true });
        cpSync(path.join(DOCS, file), path.join(out, file));
      }
      // mdBook's address for a folder's README, which the folder's own address also serves.
      for (const folder of indexFolders()) {
        cpSync(path.join(out, `${folder}.html`), path.join(out, folder, 'index.html'));
      }
      for (const [from, to] of Object.entries(REDIRECTS)) {
        mkdirSync(path.dirname(path.join(out, from)), { recursive: true });
        writeFileSync(path.join(out, from), redirectPage(to));
      }
    },
  },
};

/** The pages search engines may list, at the addresses the pages give as their own. */
const listed = new Set(pageFiles().filter((file) => !HIDDEN.includes(file)).map(canonicalOf));

/** Astro's sitemap leaves out the `.html`: `/using/install` is `/using/install.html`. */
function sitemapAddress(url) {
  return new URL(url).pathname === '/' ? url : `${url.replace(/\/$/, '')}.html`;
}

export default defineConfig({
  site: SITE,
  // `using/install` is built as `using/install.html`, the address mdBook gave it, which released
  // apps link to.
  build: { format: 'file' },
  trailingSlash: 'ignore',
  devToolbar: { enabled: false },
  markdown: { remarkPlugins: [remarkDocs] },
  integrations: [
    starlight({
      title: 'Drusite',
      description:
        'Documentation for Drusite, an open-source notes app: using the apps, and running your own server.',
      logo: { src: './src/assets/icon.png', alt: '' },
      favicon: '/favicon.png',
      head: [
        { tag: 'link', attrs: { rel: 'apple-touch-icon', href: '/apple-touch-icon.png' } },
        { tag: 'meta', attrs: { name: 'color-scheme', content: 'light dark' } },
        {
          tag: 'meta',
          attrs: { name: 'theme-color', content: '#ffffff', media: '(prefers-color-scheme: light)' },
        },
        {
          tag: 'meta',
          attrs: { name: 'theme-color', content: '#1b1a1f', media: '(prefers-color-scheme: dark)' },
        },
      ],
      social: [{ icon: 'github', label: 'GitHub', href: REPO }],
      sidebar: sidebar(),
      customCss: ['./src/styles/theme.css'],
      components: {
        SocialIcons: './src/components/SocialIcons.astro',
        ThemeProvider: './src/components/ThemeProvider.astro',
        ThemeSelect: './src/components/ThemeSelect.astro',
      },
      lastUpdated: false,
      pagination: true,
    }),
    // In place of the one Starlight adds by itself.
    sitemap({
      filter: (url) => listed.has(sitemapAddress(url)),
      serialize: (item) => ({ ...item, url: sitemapAddress(item.url) }),
    }),
    mdbookCompat,
  ],
});
