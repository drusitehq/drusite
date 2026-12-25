// SPDX-License-Identifier: AGPL-3.0-or-later

// What search engines are told about each page. The pages in docs/ carry no frontmatter, so it's
// kept here, by file. Every page needs a description of its own, unless it's in HIDDEN;
// scripts/check-search.mjs checks the built site for that.

import { hrefOf } from './summary.mjs';

export const SITE = 'https://docs.drusite.dev';

/**
 * `description`: a sentence or two for the search result, at most 160 characters.
 * `title`: the browser tab's and the search result's, where the page's own heading says too little
 * away from the sidebar, or another page has the same one. The heading on the page stays as it is.
 */
export const PAGES = {
  'README.md': {
    title: 'Drusite documentation: install, use and self-host',
    description:
      'Install and use Drusite, the open-source notes app with Notion’s pages and databases, and run your own server with Docker Compose or Kubernetes.',
  },

  'using/install.md': {
    title: 'Install the apps on desktop and mobile',
    description:
      'Download Drusite for macOS, Windows, Linux, Android, iPhone and iPad, or open it in a browser. What each file is, and how each app updates.',
  },
  'using/sign-in.md': {
    description:
      'Sign in to your Drusite server from any app, see and sign out your devices, and bring your notes back from a device if the server is lost.',
  },
  'using/offline.md': {
    description:
      'Read, write and search your notes without a connection. How Drusite syncs when it’s back, and what happens when two devices change the same thing.',
  },
  'using/workspaces.md': {
    description:
      'Keep notes in separate workspaces, invite people and guests, give them roles, and share a single page with a person or a group.',
  },
  'using/settings.md': {
    description:
      'Which Drusite settings belong to a device, your account, a workspace or the server, who can change each, and how language and time zone work.',
  },
  'using/fonts.md': {
    title: 'Change and install fonts',
    description:
      'Choose fonts for Drusite’s interface, pages and code, install your own, and have them on every device you sign in on.',
  },
  'using/encryption.md': {
    title: 'End-to-end encrypted workspaces',
    description:
      'Encrypt a workspace so your server can’t read it. Setting up, adding or losing a device, sharing, and converting a workspace either way.',
  },
  'using/pages.md': {
    description:
      'Write with blocks, Markdown shortcuts, tables, formulas and columns. Add properties, tags and templates, link pages, and restore old versions.',
  },
  'using/databases.md': {
    title: 'Databases: views, properties and formulas',
    description:
      'Notion-style databases in Drusite: table, board, calendar, list and gallery views, with filters, sorts, relations, rollups and formulas.',
  },
  'using/journal.md': {
    title: 'The daily journal',
    description:
      'Keep a journal with an entry for every day, a mood, a calendar of past entries and a template for new ones.',
  },
  'using/canvas.md': {
    title: 'The canvas: a whiteboard for your notes',
    description:
      'Draw on an endless canvas with sticky notes, shapes, connectors, ink, images and frames, beside cards of your own pages.',
  },
  'using/search-and-ask.md': {
    title: 'Search and Ask your notes',
    description:
      'Search your notes offline by words or tags, or by meaning with an embedding model, and ask questions answered from your own pages.',
  },
  'using/meetings.md': {
    title: 'Meeting notes: record, transcribe and summarize',
    description:
      'Record a meeting or upload a recording, get a transcript in the page, and a summary with decisions and action items.',
  },
  'using/calendars.md': {
    title: 'Connect your calendars',
    description:
      'See events from Google Calendar, Outlook, Nextcloud, iCloud or any CalDAV calendar beside your notes, and take meeting notes from an event.',
  },
  'using/notifications.md': {
    description:
      'Get reminders before meetings and when a new device asks for your keys, and choose whether Drusite keeps running when its window is closed.',
  },
  'using/import.md': {
    title: 'Import from Notion, Obsidian or Markdown',
    description:
      'Move from Notion to Drusite with an export or Notion’s API: what each way keeps, and what doesn’t come across. Import an Obsidian vault too.',
  },
  'using/publishing.md': {
    title: 'Publish pages to the web',
    description:
      'Publish a page, or a page and its subpages, as a read-only website. Add a password or an end date, and choose whether search engines list it.',
  },
  'using/agents.md': {
    title: 'Connect Claude Code and other agents over MCP',
    description:
      'Let Claude Code, Codex, Cursor or any MCP client read and edit your notes, with only the permissions you give it, and undo what it changed.',
  },
  'using/markdown-folder.md': {
    title: 'Sync notes with a Markdown folder',
    description:
      'Keep a workspace as plain Markdown files on your computer, in step both ways, to edit in any editor or keep in Git.',
  },
  'using/updates.md': {
    description:
      'See which version of Drusite you have, update the app on each platform, and choose between stable releases and pre-releases.',
  },
  'using/export.md': {
    title: 'Export your notes and leave',
    description:
      'Export a workspace as Markdown and CSV that Notion and other tools can import, and what each copy of your notes is good for.',
  },

  'self-hosting/README.md': {
    description:
      'What you need to self-host Drusite, what the server stores and where, and the steps from a first try to a server other people rely on.',
  },
  'self-hosting/quick-start.md': {
    title: 'Run your own notes server in ten minutes',
    description:
      'Start a complete Drusite server on your own computer with Docker Compose, make an account and open the app, in five steps.',
  },
  'self-hosting/docker-compose.md': {
    title: 'Self-host with Docker Compose',
    description:
      'Run a Drusite notes server on one machine with Docker Compose: PostgreSQL, SeaweedFS, HTTPS with Caddy, and day-to-day commands.',
  },
  'self-hosting/helm.md': {
    title: 'Self-host on Kubernetes with Helm',
    description:
      'Install the Drusite server on Kubernetes with its Helm chart, your own PostgreSQL and an S3-compatible store. Secrets, values and replicas.',
  },
  'self-hosting/postgres.md': {
    description:
      'Use your own or a managed PostgreSQL with pgvector for Drusite: the role and database, connections, migrations and backups.',
  },
  'self-hosting/storage.md': {
    description:
      'Set up SeaweedFS, MinIO, AWS S3 or another S3-compatible store for the files and recordings in your Drusite notes.',
  },
  'self-hosting/keys-and-backups.md': {
    description:
      'What Drusite’s master key protects, where to keep it, how to rotate it, and how to back up a server, restore it and test the restore.',
  },
  'self-hosting/reverse-proxy.md': {
    description:
      'Put Drusite behind Caddy, nginx, Traefik or a Cloudflare Tunnel: what the proxy must do, example configs, and how to check that it works.',
  },
  'self-hosting/sign-in.md': {
    description:
      'Turn on passkeys, passwords, magic links or single sign-on for your Drusite server, set how long sign-ins last, and help someone locked out.',
  },
  'self-hosting/oidc.md': {
    description:
      'Set up single sign-on for Drusite with Authentik, Keycloak, Google or any OpenID Connect provider, and how accounts are matched.',
  },
  'self-hosting/groups.md': {
    title: 'Workspace roles from sign-in groups',
    description:
      'Give people roles in Drusite workspaces from their groups at Authentik, Keycloak or another OIDC provider, and take them away the same way.',
  },
  'self-hosting/scim.md': {
    title: 'SCIM provisioning and back-channel logout',
    description:
      'Provision Drusite accounts and groups with SCIM from Authentik, Okta, Entra ID or Keycloak, and sign people out everywhere at once.',
  },
  'self-hosting/accounts.md': {
    description:
      'Choose who can make an account on your Drusite server: made by the admin, by invitation, through single sign-on, or open sign-up.',
  },
  'self-hosting/email.md': {
    title: 'Set up email over SMTP',
    description:
      'Give your Drusite server an SMTP server for sign-in links and invitations, check that it works, and what happens without one.',
  },
  'self-hosting/ai.md': {
    description:
      'Connect Drusite to any AI provider or your own local models, for the whole server or one person, and see what text goes where. AI is optional.',
  },
  'self-hosting/search.md': {
    title: 'Set up search by meaning',
    description:
      'Add semantic search to your Drusite server with an embedding model, change the model later, and what the database holds.',
  },
  'self-hosting/ask.md': {
    title: 'Set up Ask your notes',
    description:
      'Let people ask questions of their own notes and get answers with links to the source. The models it needs, its limits and its privacy.',
  },
  'self-hosting/meetings.md': {
    title: 'Set up meeting transcription',
    description:
      'Transcribe and summarize meetings on your own Drusite server: the models it needs, size limits, privacy, and testing the setup.',
  },
  'self-hosting/calendars.md': {
    title: 'Set up Google, Outlook and CalDAV calendars',
    description:
      'Let people on your Drusite server connect Google Calendar, Microsoft 365, Nextcloud and other CalDAV calendars, and what the server keeps.',
  },
  'self-hosting/agents.md': {
    title: 'The MCP server for AI agents',
    description:
      'How Drusite’s built-in MCP server works: signing agents in, tokens, permissions and what they can reach. For people who run a server.',
  },
  'self-hosting/publish.md': {
    title: 'Set up publishing to the web',
    description:
      'Choose where your Drusite server puts published pages, such as a host of their own, who may publish, and what readers get.',
  },
  'self-hosting/web-app.md': {
    description:
      'Your Drusite server serves the full notes app in a browser, with an encrypted offline copy. How it works, and what a browser can’t do.',
  },
  'self-hosting/e2ee.md': {
    description:
      'What end-to-end encrypted workspaces mean for whoever runs the Drusite server: what you can and can’t see, settings, features and backups.',
  },
  'self-hosting/observability.md': {
    description:
      'Watch a Drusite server with liveness and readiness checks, JSON logs, metrics and traces.',
  },
  'self-hosting/upgrades.md': {
    title: 'Upgrading a server',
    description:
      'Upgrade a self-hosted Drusite server safely: what to do first, which releases need the server before the apps, and going back.',
  },
  'self-hosting/releases.md': {
    description:
      'Drusite’s stable releases and pre-releases, how the apps follow each, and how to verify the apps, server image and Helm chart you run.',
  },
  'self-hosting/troubleshooting.md': {
    title: 'Troubleshooting a self-hosted server',
    description:
      'Fix a Drusite server that won’t start, isn’t ready, or has trouble with its proxy, sign-in or sync, starting from the message it shows.',
  },

  'reference/config.md': {
    description:
      'Every setting of drusite-server, with its type, default and environment variable, and how to set it from a TOML file or a secret.',
  },
  'reference/cli.md': {
    description:
      'Common Drusite server tasks from the command line: check a config, make or recover an account, make a master key, and migrate the database.',
  },
  'reference/cli/drusite-server.md': {
    title: 'drusite-server commands',
    description:
      'Every drusite-server command, with its arguments, defaults and environment variables.',
  },
  'reference/helm-values.md': {
    description:
      'Every value of the Drusite Helm chart, with its default and what it does.',
  },
  'reference/api.md': {
    description:
      'An overview of the HTTP API between Drusite’s apps and server: which paths to route and monitor, sign-in, sync and workspaces.',
  },
  'reference/architecture.md': {
    description:
      'How Drusite is built: local-first apps, documents that merge without conflicts, the Rust crates, the sync server, and encrypted workspaces.',
  },
  'reference/security.md': {
    description:
      'What protects your notes in Drusite on your devices, in transit and on the server, and how its releases and dependencies are secured.',
  },
  'security/e2ee.md': {
    title: 'End-to-end encryption design',
    description:
      'The design of Drusite’s end-to-end encryption: threat model, what the server can see, keys, formats and protocols, and what it doesn’t promise.',
  },
  'security/review.md': {
    title: 'For an independent security review',
    description:
      'Where to start when reviewing Drusite’s end-to-end encryption: the code in scope, the questions already known, and how to run it.',
  },
  'security/scanning.md': {
    description:
      'The automatic security checks on Drusite’s code, dependencies and images: what runs when, where results show, and what happens next.',
  },

  'project/contributing.md': {
    title: 'Contributing to Drusite',
    description:
      'How to contribute to Drusite: the licence, no CLA, signed commits, and where to find the checks and setup.',
  },
  'project/docs.md': {
    description:
      'How Drusite’s documentation is generated from the code, checked in CI, built and written.',
  },
  'project/history.md': {
    description:
      'The plans Drusite was built from, phase by phase, kept as a record of what was decided and why.',
  },
};

/**
 * Pages kept for the project's own use, which would only mislead someone arriving from a search:
 * how releases are made, and plans that say what was meant at the time. They stay on the site and
 * in its own search, but ask search engines not to list them.
 */
export const HIDDEN = ['releasing.md', 'phase7.md', 'phase8.md', 'phase9.md', 'phase10.md', 'phase11.md'];

/** The one address search engines should use for a page: the one the site's own links use. */
export function canonicalOf(file) {
  return SITE + hrefOf(file);
}

/** The frontmatter that puts all this in a page's `<head>`, over Starlight's own. */
export function searchData(file) {
  const { title, description } = PAGES[file] ?? {};
  const url = canonicalOf(file);
  const head = [
    // Starlight would give the home page's as /index.html.
    { tag: 'link', attrs: { rel: 'canonical', href: url } },
    { tag: 'meta', attrs: { property: 'og:url', content: url } },
  ];
  if (title) {
    const full = title.includes('Drusite') ? title : `${title} | Drusite`;
    head.push({ tag: 'title', content: full });
    head.push({ tag: 'meta', attrs: { property: 'og:title', content: title } });
  }
  if (HIDDEN.includes(file)) head.push({ tag: 'meta', attrs: { name: 'robots', content: 'noindex' } });
  return description ? { description, head } : { head };
}
