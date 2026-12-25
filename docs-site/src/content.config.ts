// SPDX-License-Identifier: AGPL-3.0-or-later

// The pages are read where they are, in the repository's docs/, and only those docs/SUMMARY.md
// lists. They carry no frontmatter (the tests in crates/drusite-server/tests/docs.rs compare the
// generated ones byte for byte), so each page's title is taken from its first `# heading`, and
// what search engines are told about it from lib/search.mjs.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { defineCollection } from 'astro:content';
import { glob, type Loader } from 'astro/loaders';
import { docsSchema } from '@astrojs/starlight/schema';
import { searchData } from '../lib/search.mjs';
import { DOCS, REPO, idOf, pageFiles } from '../lib/summary.mjs';

function titleOf(file: string): string {
  const heading = /^#\s+(.+)$/m.exec(readFileSync(file, 'utf8'));
  return heading ? heading[1].replace(/`/g, '').trim() : path.basename(file, '.md');
}

function docsFolder(): Loader {
  const inner = glob({
    base: DOCS,
    pattern: pageFiles(),
    generateId: ({ entry }) => idOf(entry),
  });
  return {
    name: 'drusite-docs',
    load: (context) => {
      // Astro keeps a page from the last build while its file is the same, and would miss a change
      // to lib/search.mjs.
      context.store.clear();
      return inner.load({
        ...context,
        parseData: (props) => {
          const file = path.resolve(context.config.root.pathname, props.filePath ?? '');
          const relative = path.relative(DOCS, file).split(path.sep).join('/');
          return context.parseData({
            ...props,
            data: {
              title: titleOf(file),
              editUrl: `${REPO}/edit/main/docs/${relative}`,
              ...searchData(relative),
              ...props.data,
            },
          });
        },
      });
    },
  };
}

export const collections = {
  docs: defineCollection({ loader: docsFolder(), schema: docsSchema() }),
};
