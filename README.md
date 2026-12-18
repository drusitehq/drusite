# Drusite

An open-source notes app with Notion's block model: pages of blocks, databases whose rows are
pages, a journal, a canvas, meeting notes, and real-time sync between your devices and the people
you work with. One app for macOS, Windows, Linux, Android and iOS, and the same app in a browser.
Your notes live on a server you run, and any workspace can be **end-to-end encrypted**, so that
server stores what it can't read.

**[Documentation](https://docs.drusite.dev/)** ·
[Install](https://docs.drusite.dev/using/install.html) ·
[Self-hosting](https://docs.drusite.dev/self-hosting/) ·
[Configuration reference](https://docs.drusite.dev/reference/config.html) ·
[Releases](https://github.com/drusitehq/drusite/releases)

![A page in Drusite](docs/images/page.png)

## What's in it

- **Pages and databases** as in Notion: blocks you drag, turn into others and set side by side in
  columns, callouts, LaTeX formulas; table, board, calendar, list and gallery views, relations,
  rollups and Notion's formula language. [Import from Notion](https://docs.drusite.dev/using/import.html)
  keeps your pages, databases and formulas.
- **Local-first sync**: every device keeps a full, encrypted copy, works offline, and merges
  edits from anyone without conflicts. Version history for every page.
- **Workspaces you share**, with owners, editors, viewers, guests and private pages. Share a
  page with people or groups, and give roles by your sign-in provider's groups, kept current
  over SCIM.
- **End-to-end encrypted workspaces**: only your devices and the people you share with can read
  them. [What it means for you](https://docs.drusite.dev/using/encryption.html) ·
  [the security design](docs/security/e2ee.md).
- **AI that's yours to choose**: search by meaning, Ask your notes and meeting notes, with any
  provider (Anthropic, OpenAI, Google, Mistral, OpenRouter) or your own models (Ollama, vLLM,
  LiteLLM and anything OpenAI-compatible). Drusite works fully without AI.
- **Agents**: any MCP client (Claude Code, Codex, Hermes Agent, your own) can read and edit your notes, and see
  the pictures in them, in standard and end-to-end encrypted workspaces alike, through your server's `/mcp`. They never delete anything
  for good (at most, if you allow it, they move pages to the trash), and every change can be undone.
- **A journal, a canvas, publishing to the web, and a Markdown folder** that keeps your pages as
  plain files on your computer, both ways.
- **In 18 languages**, following your device's language and time zone or the ones you choose:
  English, Hindi, Bengali, Marathi, Telugu, Tamil, Gujarati, Kannada, Malayalam, Punjabi, Odia,
  Spanish, French, German, Portuguese (Brazil), Japanese, Korean and Chinese (Simplified).

| A database as a board | The canvas |
|---|---|
| ![A task board](docs/images/board.png) | ![A canvas](docs/images/canvas.png) |

## Download

Drusite 0.12.4. Every release is on the [releases page](https://github.com/drusitehq/drusite/releases/latest),
with `SHA256SUMS`.

| Platform | Download |
|---|---|
| macOS (Apple silicon and Intel) | [Drusite-0.12.4-macos-universal.dmg](https://github.com/drusitehq/drusite/releases/download/v0.12.4/Drusite-0.12.4-macos-universal.dmg) |
| Windows (x64) | [Drusite-0.12.4-windows-x64-setup.exe](https://github.com/drusitehq/drusite/releases/download/v0.12.4/Drusite-0.12.4-windows-x64-setup.exe) |
| Linux (x86_64) | [AppImage](https://github.com/drusitehq/drusite/releases/download/v0.12.4/Drusite-0.12.4-linux-x86_64.AppImage) · [.deb](https://github.com/drusitehq/drusite/releases/download/v0.12.4/drusite_0.12.4_amd64.deb) · [.rpm](https://github.com/drusitehq/drusite/releases/download/v0.12.4/drusite-0.12.4.x86_64.rpm) · [Arch](https://github.com/drusitehq/drusite/releases/download/v0.12.4/drusite-0.12.4-x86_64.pkg.tar.zst) |
| Android (arm64) | [drusite-0.12.4-arm64.apk](https://github.com/drusitehq/drusite/releases/download/v0.12.4/drusite-0.12.4-arm64.apk) |
| iPhone and iPad | TestFlight |
| Browser | Your server's address |
| Server | `ghcr.io/drusitehq/drusite-server:0` and the Helm chart `oci://ghcr.io/drusitehq/charts/drusite` |

[Installing](https://docs.drusite.dev/using/install.html) has the details for each
platform.

## Run your own server

PostgreSQL with pgvector, an S3-compatible store and the server, on one machine with Docker
Compose:

```bash
git clone --depth 1 https://github.com/drusitehq/drusite.git
cd drusite/deploy/compose
./setup.sh
docker compose up -d
docker compose run --rm drusite account create you@example.com
```

Open the link it prints, add a passkey or a password, and go to `http://localhost:8080`. From
there, [Self-hosting](https://docs.drusite.dev/self-hosting/) takes you to production:
your own database and store, HTTPS, single sign-on, email, AI, backups and upgrades, with
[Kubernetes](https://docs.drusite.dev/self-hosting/helm.html) too.

## Building from source

The Rust toolchain is pinned in `rust-toolchain.toml`. The app embeds the built UI, so build it
first:

```bash
(cd ui && npm ci && npm run build)
cargo test --workspace
(cd ui && npm run tauri dev)     # the desktop app, reloading the UI as you edit
```

[Architecture](https://docs.drusite.dev/reference/architecture.html) explains the
crates; [`CONTRIBUTING.md`](CONTRIBUTING.md) lists every check CI runs.

## Contributing

Issues and pull requests are welcome. There's no CLA: contributions are licensed under the same
terms as the project, and commits must be signed. See [`CONTRIBUTING.md`](CONTRIBUTING.md). To
report a vulnerability, see [`SECURITY.md`](SECURITY.md).

## Licence

[AGPL-3.0-or-later](LICENSE), with an additional permission for app stores
([`APP-STORE-EXCEPTION.md`](APP-STORE-EXCEPTION.md), a draft until it has been reviewed).

## Trademarks

The name "Drusite" and its logo are not covered by the licence. Use them freely to refer to
Drusite, but a modified version needs its own name. See [`TRADEMARKS.md`](TRADEMARKS.md).
