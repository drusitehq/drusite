# Security

## Reporting a vulnerability

Please report it privately, through GitHub's
[private vulnerability reporting](https://github.com/drusitehq/drusite/security/advisories/new),
not in a public issue. Say what you found, how to reproduce it, and what it lets someone do.

Reports are answered as soon as they can be. A fix is released as soon as it's ready, with an advisory
crediting you unless you'd rather not be named.

## In scope

- **End-to-end encryption**: anything that lets the server, its operator, or someone removed
  from a workspace read or change an encrypted workspace's content, or forge who wrote
  something, beyond what [`docs/security/e2ee.md`](docs/security/e2ee.md) says they can. That
  covers `crates/drusite-e2ee`, the devices' use of it in `crates/drusite-core`, and the server's
  checks in `crates/drusite-server`.
- **The server**: signing in, tokens (OAuth, DPoP), sessions, access between accounts and
  workspaces (roles, private and shared pages, guests), the MCP endpoint, published pages,
  attachments, and the server's at-rest encryption of standard workspaces.
- **The apps** (desktop, phones, browser): local storage of notes and keys, the Markdown folder,
  imports and exports, and updates.
- **Agent tokens**: making, rotating and revoking them, the keys an encrypted workspace's token
  carries, and what an agent can reach through `/mcp`.

## Out of scope

What `docs/security/e2ee.md` lists as not defended against, said there plainly:

- a compromised device that's unlocked;
- a server serving modified code to the browser version;
- a server substituting a public key, when safety codes weren't compared;
- a server handing out a key of its own to a device that has none of that workspace yet;
- a server withholding or delaying updates (availability);
- what the server can see by design: who is in which workspace, how many documents there are,
  their sizes to within padding, and when they change.

Also out of scope: denial of service by volume, findings that need a modified client on your own
account only, and reports from automated scanners without a demonstrated problem.

## Automated scanning

Every pull request is checked by CodeQL, zizmor, gitleaks and dependency review, beside CI's
supply-chain checks; the published image, a running server (OWASP ZAP) and the repository's
practices (OpenSSF Scorecard) are checked weekly. A release's image isn't published with a high or
critical vulnerability that has a fix (Trivy).
[`docs/security/scanning.md`](docs/security/scanning.md) says what each looks at and where its
results are.

## Supported versions

The latest release. Before 0.1, only the newest alpha gets fixes.
