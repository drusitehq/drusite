# Contributing

Drusite is licensed under the AGPL-3.0-or-later, with an additional permission for app stores.
There's no CLA; commits must be signed.

[`CONTRIBUTING.md`](https://github.com/pranavajk1/drusite/blob/main/CONTRIBUTING.md) in the
repository has everything: the licence terms for contributions, every check CI runs and how to
run them, the server's tests with PostgreSQL and S3, the sync simulation, and building for phones.

## Building it

The Rust toolchain is pinned in `rust-toolchain.toml`; `rustup` installs it on first use. The
app embeds the built UI, so build the UI first:

```bash
(cd ui && npm ci && npm run build)
cargo test --workspace
cargo xtask budgets
```

Run the desktop app with the UI reloading as you edit:

```bash
(cd ui && npm run tauri dev)
```

`cd ui && npm run dev` runs the UI alone in a browser, against an in-memory core.

## Changing the docs

These pages live in [`docs/`](https://github.com/pranavajk1/drusite/tree/main/docs). Every page
has an edit button. [Keeping these docs current](docs.md) says how they're checked against the
code, and what to run when you change a setting or a command.
