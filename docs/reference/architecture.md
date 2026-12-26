# Architecture

Drusite is local-first: every device holds a full, encrypted copy of the workspaces it syncs, and
edits there first. The server is where devices meet, and where the work that needs every page
(server search, Ask, meeting jobs, publishing, agents) happens for standard workspaces.

```text
 ┌──────────────────── Device (desktop, phone, browser) ───────────────────┐
 │  UI (Svelte 5)                                                          │
 │    │  Core API (generated TypeScript types)                             │
 │  drusite-core ── Loro documents ── SQLCipher store (key in the OS)      │
 │    │  search (words, and meaning with a model), Markdown folder, MCP    │
 └────┼────────────────────────────────────────────────────────────────────┘
      │ WebSocket: sync protocol 2 (drusite-proto), DPoP-bound tokens
 ┌────┼──────────────────────── drusite-server ────────────────────────────┐
 │  axum: sign-in, sync hub, search, Ask, AI, meetings, publish, MCP       │
 │  Cedar policy ─ row-level security                                      │
 └──┬───────────────────────┬──────────────────────┬───────────────────────┘
    │                       │                      │
 PostgreSQL 16+        S3-compatible store     Key source
 + pgvector            (attachments,           (env, file, or
 (accounts, documents,  recordings)             OpenBao/Vault Transit)
  history, search)
```

## The documents

- **One Loro document per page**, holding its blocks, plus **one document per workspace** holding
  the page tree, titles, properties, database schemas and row values. Loro is a CRDT: edits from
  any number of devices merge without a central lock, and every change is kept, which is where
  version history comes from.
- **Restricted pages** (private, or shared with some people) are listed in tree documents of
  their own, which only the people they're shared with can sync.
- The **block model** follows Notion's: pages of blocks, databases whose rows are pages, with
  Notion's property types and formula language.

## The crates

| Crate | Job |
|---|---|
| `drusite-model` | IDs, the page and block schema, schema versioning |
| `drusite-crdt` | The block model on Loro: one document per page, plus the workspace document |
| `drusite-proto` | The sync protocol |
| `drusite-formula` | Notion's formula language: parser, type checker, evaluator |
| `drusite-db` | Databases: views computed (formulas, rollups, relations, filters, groups), rows as Markdown |
| `drusite-markdown` | Markdown in and out |
| `drusite-core` | The client engine and the Core API the UI talks to: the store, sync, search, Ask, import and export, the Markdown folder |
| `drusite-e2ee` | End-to-end encryption's keys and formats, with golden test vectors; no I/O |
| `drusite-ai` | The AI provider interface and its adapters: chat, embeddings, transcription |
| `drusite-audio` | Audio decoding and cutting for meeting transcription |
| `drusite-image` | HEIC and HEIF pictures (a Mac's screenshots, an iPhone's photos) as JPEG, for screens and agents that can't show them: in Rust, or with ImageIO on a Mac or an iPhone |
| `drusite-mcp` | The MCP tools, shared by the server and the desktop app |
| `drusite-dpop` | Proof-of-possession tokens (DPoP) for devices |
| `drusite-server` | The server binary |
| `drusite-app` | The Tauri 2 shell: the Core API over Tauri; meeting reminders, and on computers the menu bar or tray and running in the background |
| `tauri-plugin-drusite` | Platform code: keys in the Keychain or Android's keystore, signing in through the system browser, recording, the system's notifications (no push service) |
| `drusite-wasm` | The browser adapter: the core as WebAssembly |
| `xtask` | Repository tooling: performance budgets, bindings, version bumps, the docs |
| `ui/` | The frontend (TypeScript and Svelte 5), which reaches the core only through `ui/src/core/client.ts`; its translations are in `ui/src/lib/i18n` |

## The server

One binary with its modules inside:

- **Sign-in** (`auth`): passkeys, passwords with TOTP, magic links and OIDC, all ending in an
  OAuth 2.1 authorization for the app, with DPoP-bound tokens.
- **Roles from groups** (`groups`): workspace roles mapped from an OIDC provider's groups, read at
  each sign-in and again by a background worker with the provider's refresh token, or pushed by
  the provider over SCIM 2.0 (`auth::scim`). A provider's back-channel logout signs someone out
  everywhere.
- **Sharing with groups** (`share_groups`): a page's tree shared with a directory group or one
  made in the workspace, settled into each member's row of `page_access`, so every check reads one
  row however large the group.
- **Calendars** (`calendars`): calendars people connect, fetched when a device asks for events;
  no event is stored.
- **Sync** (`sync`): a hub per workspace that takes pushes, checks them against the policy,
  stores them, and fans them out; it compacts each document's log into snapshots. When someone's
  access changes, the server closes their connections, and their devices connect again. A device
  lists the private and shared pages it can reach once the server has welcomed it (and again once
  it has joined a workspace), so a change that comes while it's reconnecting is never missed.
- **Files** (`attachments`, `files`): uploads, and who may have a file of a standard workspace. As
  each change to a document comes, the server records which files it names (`file_places`) and
  whether its writer had them, and gives a file out only through such a place in a document the
  asker can read. Documents from before it kept this are looked through once, in the background.
- **Keys** (`keys`, `crypto`): each standard workspace has its own key, wrapped by the master key;
  everything stored is sealed with it.
- **Policy** (`policy`): who may do what is a Cedar policy, checked on every request, and repeated
  in PostgreSQL by row-level security, so a bug in one is caught by the other.
- **Search** (`search`): a background indexer writing words (`tsvector`) and vectors (pgvector)
  for standard workspaces.
- **Ask, AI and meetings** (`ask`, `ai`, `meetings`): retrieval, prompts and streaming answers;
  the model catalog; meeting jobs that resume after a restart, a few at once on each server and one
  for each person, with those on people's own providers in a line of their own.
- **Publish** (`publish`): server-rendered HTML for published pages, optionally on a listener of
  its own.
- **MCP** (`mcp`): the agents' endpoint, with OAuth consent and an activity log for undo.
- **The web app** (`web`): the built UI, served at `/`.

It keeps no state of its own between requests, so it scales out behind a load balancer.

## End-to-end encrypted workspaces

For an encrypted workspace, devices seal every document entry and file before it leaves them, and
the server stores and relays what it can't open, checking signatures and membership but never
contents. Search, Ask and meetings move to the devices. Agents use the server's `/mcp` with a
token that carries the workspace's key, opened only for each request. The
design is in [End-to-end encryption](../security/e2ee.md).
