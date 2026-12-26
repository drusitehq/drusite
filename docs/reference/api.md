# HTTP API

The apps, the web app and agents all talk to the server over HTTP. This is an overview of what's
there, for people running a server (what to route, what to monitor) and for anyone curious. The
API is the apps' own: it isn't promised stable between minor versions, except where it says so.
Agents should use [MCP](../self-hosting/agents.md).

All of it is under `public_url`. Everything except the health checks, the version, sign-in and
published pages needs a signed-in device: an access token bound to the device's key (`DPoP`), or
the web app's cookie.

## Open to anyone

| Path | |
|---|---|
| `GET /healthz`, `GET /readyz` | [Health checks](../self-hosting/observability.md#health-checks) |
| `GET /api/v1/version` | `{"version": "0.14.1", "protocol": 2}`; stable |
| `GET /api/v1/auth/methods` | The sign-in methods that are on |
| `/p/<token>` | A [published page](../self-hosting/publish.md), when published pages have no host of their own |
| `/robots.txt` | For crawlers |
| `/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server` | MCP's protected-resource metadata and the OAuth server's metadata, for agents |

## Signing in

| Path | |
|---|---|
| `/auth/…`, `/account` | The server's sign-in and account pages, in the browser |
| `/api/v1/auth/password/…`, `/api/v1/auth/passkeys/…`, `/api/v1/auth/magic-link/…` | The methods that are on (a method that's off has no routes) |
| `/api/v1/auth/oidc/<id>/start`, `/api/v1/auth/oidc/<id>/callback` | Single sign-on; the callback is the redirect URI to give your provider |
| `/api/v1/auth/recover` | Recovery and first sign-in links |
| `/oauth/authorize`, `/oauth/token`, `/oauth/revoke`, `/oauth/consent` | OAuth 2.1 for the apps and agents, with PKCE, DPoP and resource indicators |
| `/api/v1/account/…`, `/api/v1/me` | The account: sign-ins, devices, keys for encrypted workspaces (and, through `…/keys/earlier`, the earlier versions' keys, sealed), requests from new devices waiting for approval (`…/approvals`: each kept until it's approved, rejected, cancelled or runs out, after 30 minutes), agents, deleting it |

## Sync

`GET /api/v1/sync` upgrades to a WebSocket that carries every workspace a device syncs:
subscriptions, pushes and updates of [Loro](https://loro.dev) documents, sealed entries for
encrypted workspaces, and the key work devices do for each other. The protocol is versioned
(`protocol` in `/api/v1/version`); protocol 2 is stable for 0.x. Its messages are defined in
`crates/drusite-proto`.

Attachments go over plain HTTP beside it, under `/api/v1/workspaces/<id>/…`, bounded by
`[attachments] max_bytes` rather than the request timeout. `PUT …/attachments/<hash>` sends a file;
`GET` answers with it if a page the asker can read has it
([who gets a file](security.md#on-the-server)), else 404. It answers 503 (`not_ready`) while the
server is still going through a workspace's pages after the update to 0.14.1: ask again.

## Workspaces and features

| Path | |
|---|---|
| `/api/v1/workspaces`, `/api/v1/workspaces/<id>/members`, `…/invites`, `…/invite-link`, `…/settings`, `…/membership`, `/api/v1/join/<token>` | Workspaces, members and invitations |
| `DELETE /api/v1/workspaces/<id>`, `…/<id>/restore`, `/api/v1/workspaces/deleted` | Deleting a workspace, and restoring it within 30 days |
| `/api/v1/workspaces/<id>/trees`, `…/pages/<page>/access`, `…/pages/<page>/move` | Private pages and pages shared with some people or guests: who may open each, and moving a page between private and the workspace |
| `PUT …/pages/<page>/access/groups`, `DELETE …/access/groups/<group>` | [Sharing a page with a group](../using/workspaces.md#sharing-a-page-with-a-group): `{"id": "<group>"}` or `{"provider", "group"}` for a directory group, with a `role` |
| `POST /api/v1/workspaces/<id>/unknown-documents` | Which of the documents a device names this server doesn't have at all, for anyone. It lost those, so the device keeps its copies and sends them again |
| `/api/v1/workspaces/<id>/share-groups`, `…/<group>`, `…/<group>/members`, `…/<group>/members/<user>` | The groups a workspace's pages can be shared with; owners make, rename and delete its own, and put members in them |
| `/api/v1/workspaces/<id>/encryption` | Converting a workspace to [end-to-end encrypted](../security/e2ee.md): `GET …?checks=files` says how far it is, and `POST …/encryption/files` which of the files that documents name are really there |
| `/api/v1/workspaces/<id>/group-mappings`, `…/<mapping>`, `…/members/<user>/keep`, `…/membership-events` | [Roles from groups](../self-hosting/groups.md): a workspace's mappings (owners), with who waits for approval in an encrypted workspace; keeping a member whatever their groups say; and what groups changed |
| `POST /api/v1/workspaces/<id>/group-mappings/approve` | An owner approves people a group would add to an encrypted workspace: `{"users": [...]}` or `{"mapping": "<id>"}` for everyone it would add |
| `/api/v1/admin`, `/api/v1/admin/groups`, `…/groups/grants`, `…/groups/<provider>/<group>`, `/api/v1/admin/accounts`, `…/accounts/<user>/refresh` | The server's admins (`admin_groups`): whether you're one, the groups and whom they're opened to, taking a group out of every workspace, and an account's groups |
| `/api/v1/admin/scim/<provider>/tokens`, `…/tokens/<id>` | A provider's [SCIM](../self-hosting/scim.md) tokens, for admins: listing them (with the SCIM address and what was pushed), making one (shown once), revoking one |
| `/scim/v2/<provider>/Users`, `…/Groups`, `…/<id>`, `…/ServiceProviderConfig`, `…/ResourceTypes`, `…/Schemas` | SCIM 2.0, for a provider's SCIM client with its token: accounts and groups pushed to Drusite |
| `POST /api/v1/auth/oidc/<provider>/backchannel-logout` | A provider's [back-channel logout](../self-hosting/scim.md#back-channel-logout): a signed logout token signs that person out everywhere |
| `/api/v1/search` | Server search |
| `/api/v1/ask`, `/api/v1/workspaces/<id>/ask`, `…/conversations` | Ask your notes, and its saved conversations; answers stream as server-sent events |
| `/api/v1/workspaces/<id>/server-ai`, `…/embed` | An encrypted workspace's opt-in to the server's AI |
| `/api/v1/ai`, `/api/v1/ai/providers` | AI providers and models: the server's and the account's |
| `/api/v1/workspaces/<id>/ai-audit` | What was sent to which AI provider, for owners |
| `/api/v1/workspaces/<id>/meetings…` | Meeting jobs: transcribing a recording (`…/<page>/transcribe`), and a summary when asked (`…/<page>/summarize`) |
| `/api/v1/calendars`, `…/events`, `…/caldav`, `…/feed`, `…/nextcloud`, `…/oauth/<google\|microsoft>`, `…/oauth/callback`, `…/shown/<calendar>`, `…/accounts/<id>` | Connected calendars: what's connected, connecting one (OAuth, CalDAV, a Nextcloud's login flow, a feed), showing or hiding a calendar, disconnecting; and the events of a range, fetched when asked and never stored |
| `/api/v1/workspaces/<id>/shares` | Published pages, of those the asker can read |
| `/api/v1/workspaces/<id>/views`, `…/analytics`, `…/view-history`, `…/pages/<page>/analytics`, `…/updates` | Analytics and the Updates feed |
| `/api/v1/workspaces/<id>/agent-activity`, `…/page` | What agents changed, for undo (in an encrypted workspace a device undoes it, then posts `…/<call>/undone`). `…/page` lists it a page at a time, newest first: `limit` (up to 100), `before` and `beforeId` (the last call shown), `q` (words in the summary; an encrypted workspace's sealed summaries pass, for the device to search), `agent`, `since` and `until` (Unix milliseconds), `undone`; it answers `{items, next, agents}`, `next` being where the next page starts and `agents` (on the first page) the agents there are |
| `/api/v1/fonts`, `…/choices`, `…/<id>`, `…/<id>/file` | The account's [fonts](../using/fonts.md): which font the interface, pages and code show in (`PUT …/choices` with `interface`, `pages`, `code`; 0.4.3's `body`, `heading`, `code` still work, and answers carry `body` and `heading` for its apps), installing one (`POST`, the file in base64; checked, up to 10 MB), fetching a file (`{hash, data}`), removing one |
| `/api/v1/agent-tokens` | The account's agents through `/mcp`: making a token (with its key, for an encrypted workspace), listing them, changing what one may do (`PATCH …/<id>`), rotating one (`POST …/<id>/rotate`: a new secret, and new keys, for the same entry; the old one is refused at once), revoking one |
| `/mcp` | MCP over Streamable HTTP, for agents |

## Every request

- An `X-Request-Id` comes back on every response, and is in the server's log.
- Ordinary requests have [`[server] request_timeout_secs`](config.md#server-request-timeout-secs)
  (30 s); the sync WebSocket, Ask's streams, attachments, meeting recordings and font uploads
  don't.
- Who may do what is decided by a [Cedar](https://www.cedarpolicy.com) policy, and repeated by
  PostgreSQL's row-level security. See the [security model](security.md).
