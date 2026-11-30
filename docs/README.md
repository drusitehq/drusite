# Drusite

Drusite is an open-source notes app with Notion's block model: pages made of blocks, databases
whose rows are pages, a journal, a canvas, and real-time sync between your devices and the
people you work with. It runs on macOS, Windows, Linux, Android and iOS, and in a browser. Your
notes live on a server you run, and each workspace can be **end-to-end encrypted**, so that
server stores what it can't read.

These docs cover two jobs:

- **Using Drusite.** [Install the apps](using/install.md), then read
  [Signing in and devices](using/sign-in.md) and
  [Workspaces, roles and sharing](using/workspaces.md).
- **Running a server.** Start with [Run a server in ten minutes](self-hosting/quick-start.md),
  then follow [Self-hosting: from zero to production](self-hosting/README.md) one page at a time.

Every setting and command is in the [Reference](reference/config.md). Those pages are made from
the code itself, and CI fails when the rest of these docs name a setting the code doesn't have,
so what you read here is what your version does.

## What it's made of

| Part | What it is |
|---|---|
| The apps | One app, built with Tauri 2, for every desktop and phone. It keeps a full, encrypted copy of your workspaces, so it works offline and syncs when it can. |
| The web app | The same app in a browser, served by your server. |
| `drusite-server` | The sync server: one binary, with PostgreSQL (with pgvector) and any S3-compatible object store. It handles sign-in, sharing, search, Ask, meetings, publishing and agents. |
| `drusite agent` | An optional agent device: a headless Drusite that serves MCP to AI agents for encrypted workspaces from its own synced copy. Agents can also reach encrypted workspaces through the server with a token made in the app. |

How these fit together is in [Architecture](reference/architecture.md).

## Versions

These docs are for **Drusite 1.2**. The server and the apps share one version number. A 1.x app
works with a 1.x server; when the two differ, update the server first
([Upgrading](self-hosting/upgrades.md)).

Drusite is licensed under the [AGPL-3.0-or-later](https://github.com/pranavajk1/drusite/blob/main/LICENSE).
Found something wrong in these docs? Every page has an edit button at the top right, or
[open an issue](https://github.com/pranavajk1/drusite/issues).
