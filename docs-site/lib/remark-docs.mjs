// SPDX-License-Identifier: AGPL-3.0-or-later

// The pages in docs/ are written to read well on GitHub too: each starts with a `# Title`, and
// links between them name the `.md` file. On the site, Starlight shows the title itself, so the
// first heading is dropped, and each link is pointed at the page's address (`using/install.md` →
// `/using/install.html`). A link out of docs/ (`../../SECURITY.md`) goes to the file on GitHub.

import path from 'node:path';
import { DOCS, REPO, hrefOf } from './summary.mjs';

const ROOT = path.resolve(DOCS, '..');

function visit(node, fn) {
  fn(node);
  if (node.children) for (const child of node.children) visit(child, fn);
}

function rewrite(url, from) {
  if (!url || url.startsWith('#') || url.startsWith('/') || /^[a-z][a-z0-9+.-]*:/i.test(url)) {
    return url;
  }
  const [target, fragment] = url.split('#');
  const hash = fragment === undefined ? '' : `#${fragment}`;
  const file = path.resolve(path.dirname(from), decodeURI(target));
  const inDocs = path.relative(DOCS, file);
  if (inDocs.startsWith('..') || path.isAbsolute(inDocs)) {
    const inRepo = path.relative(ROOT, file).split(path.sep).join('/');
    return `${REPO}/blob/main/${inRepo}${hash}`;
  }
  const relative = inDocs.split(path.sep).join('/');
  if (relative.endsWith('.md')) return hrefOf(relative) + hash;
  // Pictures and other files are published at their own paths, as mdBook did.
  return `/${relative}${hash}`;
}

export default function remarkDocs() {
  return (tree, file) => {
    const from = file.path ?? file.history?.[0];
    if (!from || !path.resolve(from).startsWith(DOCS)) return;
    const first = tree.children.findIndex((n) => n.type === 'heading' && n.depth === 1);
    if (first !== -1) tree.children.splice(first, 1);
    visit(tree, (node) => {
      if (node.type === 'link' || node.type === 'definition') {
        node.url = rewrite(node.url, path.resolve(from));
      }
    });
  };
}
