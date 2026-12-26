# Security model

What protects your notes, layer by layer, and where the details are. To report a vulnerability,
see [SECURITY.md](https://github.com/drusitehq/drusite/blob/main/SECURITY.md).

## On devices

- Every device keeps its copy in a **SQLCipher** database, encrypted with a random key kept by the
  operating system: the login Keychain on macOS and iOS, the Credential Manager on Windows, the
  desktop's keyring on Linux, Android's keystore. The web app keeps an encrypted copy in the
  browser's private file system, with its key wrapped by the browser.
- A **meeting recording** is a plain audio file in the app's data folder while it's made, and until
  it's kept with its page or deleted. On macOS and Linux only your account on the computer can
  read it, or the folder it's in.
- A device signs in with tokens **bound to a key that never leaves it** (DPoP), so a stolen token
  is useless elsewhere. Access tokens last minutes; devices unused for a month are signed out.
- A sign-in provider's **SCIM tokens** are kept only as hashes, made and revoked by the server's
  admins, and good only for that provider's `/scim/v2/<provider>`. A **back-channel logout** is
  taken only when the provider's key signed it, for Drusite's client, at most 10 minutes ago, and
  never twice.
- Signing out, or being signed out from another device, deletes the device's copy.

## In transit

Everything goes over HTTPS and a WebSocket under it, through your [reverse proxy](../self-hosting/reverse-proxy.md).
Plain HTTP is refused except for `localhost`.

## On the server

- **Standard workspaces** are sealed at rest with a key per workspace, which the
  [master key](../self-hosting/keys-and-backups.md) wraps. The database and the bucket alone open
  nothing; with the master key, the server (and so its operator) can read them. That's what lets
  it search, answer Ask and serve agents.
- **End-to-end encrypted workspaces** are sealed on the members' devices. The server can't read
  them, and neither can its operator, a stolen backup or a leaked database. It still learns who is
  in a workspace, how many pages there are, their sizes, and when they change. An agent token a
  member makes in the app carries a workspace's key: the server opens that workspace only while
  the token is presented, keeps nothing readable, and a database or backup alone opens nothing.
  Whoever holds the token, or runs the server while it's used, can read the workspace
  ([details](../security/e2ee.md#69-agent-tokens-that-carry-their-key)).
- **Who may do what** is a [Cedar](https://www.cedarpolicy.com) policy checked on every request,
  repeated by PostgreSQL's **row-level security**. The server refuses to run as a database role
  that row-level security doesn't apply to, unless
  [`[database] allow_rls_bypass`](config.md#database-allow-rls-bypass) says otherwise.
- **Files** of a standard workspace go to those who can read a page that has them, as access to
  that page is now: a file on a private page is as private as the page, and access to it ends when
  access to the page does. A file is named by a hash of its content, which isn't a secret, so
  writing that name on a page gives nobody the file: the page counts once whoever wrote it there
  is known to have had the file, having sent it to the workspace or being able to read a page that
  had it. Downloads, published pages, agents and meeting jobs all go by this. Files already on
  pages when a server is updated to 0.14.1 count as having been put there by someone who had them,
  since nothing says otherwise. In a page that was end-to-end encrypted, the file's key on the
  page is what shows it.
- **Search data**: for standard workspaces the database holds each block's words and vectors,
  derived from the text, but never the text itself. Turn server search off to keep them out.
- **AI**: what's sent to which provider is recorded without the text, and page text is treated as
  data, never instructions. People's own provider keys are sealed with a key of their account's.
  See [AI providers](../self-hosting/ai.md#what-goes-where).
- **Fonts** people install are checked before they're kept (their first bytes, their size, and
  that they unpack within bounds and their tables parse; anything else is refused), then sealed
  with a key of their account's in the file store. See [Fonts](../using/fonts.md).
- **HEIC and HEIF pictures** (a Mac's screenshots, an iPhone's photos) are decoded by Drusite's
  own pure-Rust code: on devices that can't show them, and on the server when an agent opens one
  through `/mcp`. A picture over 16,384 px a side or 100 megapixels is refused before it's
  decoded, and so is a 10-bit one (a Mac's HDR screenshots), which that code can't read. On a Mac
  or an iPhone the system's own ImageIO decodes them instead, and the apps there show the file as
  WebKit draws it. What's shown is a JPEG made from it; the stored file is never changed.
- **Agents** delete nothing for good: at most, if allowed, they move pages to the trash. What each
  may do is checked on every call, and every change they make is recorded and can be undone. The
  MCP library's own debug logs, which hold page text, are kept out of the logs.
- **Published pages** carry no JavaScript and a strict Content Security Policy, and links are long
  random tokens.

## Supply chain

Releases are built only on GitHub, from a merged pull request. Images and the Helm chart are signed
with cosign and carry an SBOM and build provenance, and an image with a high or critical
vulnerability that has a fix isn't published ([scanning](../security/scanning.md)); desktop
updates are signed with the release key and checked by the app before installing. Third-party
actions are pinned to commits, and dependencies are checked with `cargo deny` and `cargo vet`.

## The details

- [End-to-end encryption design](../security/e2ee.md): the threat model, what the operator can
  and can't see, the keys, the formats and the protocols, with what it doesn't defend against.
- [For the independent review](../security/review.md): the scope and the open questions for an
  outside review.
- [The admin's view of encryption](../self-hosting/e2ee.md).
