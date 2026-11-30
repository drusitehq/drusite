# Agents: MCP and agent devices

AI agents such as Claude Code, or any client of the Model Context Protocol, can read people's
notes and, if allowed, edit them. There are three places that serve them:

| Serves | For | Where it runs |
|---|---|---|
| The server's `/mcp` | Standard workspaces, and end-to-end encrypted ones through a token that carries their key | Your server, on by default |
| An **agent device** | End-to-end encrypted workspaces (and standard ones), from its own synced copy | Wherever the agent runs: a container beside it, a home server, a laptop |
| The desktop app's local MCP | Whatever the app has open | The person's computer, while the app is open |

The tools are the same everywhere: `list_workspaces`, `list_pages`, `read_page`, `read_journal`,
`search`, `create_page`, `append_to_page`, `update_page`, `delete_page`, `publish_page`,
`query_database`, `add_row`, `update_row` and `create_database`. **Nothing is deleted for good**:
`delete_page` only moves pages to the trash, and only for an agent allowed to. Every change an
agent makes is recorded, and people undo it from **Settings → Agents**. How people connect agents
is in [Agents and MCP](../using/agents.md).

## The server's `/mcp`

Agents connect to `https://notes.example.com/mcp` (MCP over Streamable HTTP). With Claude Code:

```bash
claude mcp add --transport http drusite https://notes.example.com/mcp
```

The agent signs in through the browser as an app does, using a
[Client ID Metadata Document](https://datatracker.ietf.org/doc/draft-ietf-oauth-client-id-metadata-document/),
so there's no registration step. A consent page then asks the person:

- which workspace it can see;
- read only, or read and edit (never more than their own role);
- whether it may edit journal entries (off unless allowed);
- whether it may move pages to the trash (off unless allowed);
- whether it may publish pages to the web (off unless allowed).

People change these later in **Settings → Agents**, without a new token; the server checks them on
every call. Its tokens are good at `/mcp` only (RFC 8707). An agent that can't open a browser, such
as one on a server, uses a token made in the app (**Settings → Agents → Make a token**) or on the
account page (`/account` → Agents → Make a token), sent as `Authorization: Bearer <token>`.
Disconnecting an agent ends its access at once.

```toml
[agents]
enabled = true                      # false turns /mcp off
max_token_days = 365                # the longest an account-page token can last
# allow_insecure_client_ids = false # development only
```

When the server fetches a client's metadata document it refuses addresses on private networks,
unless `allow_insecure_client_ids` is on (only for testing a client on your own machine). Your
proxy must pass `/mcp`, `/oauth/…` and `/.well-known/oauth-protected-resource` through to the
server.

## Encrypted workspaces through `/mcp`

The server can't read an [end-to-end encrypted workspace](e2ee.md) by itself. A headless agent
(a bot on a server, say) uses one through the server's own `/mcp` with a **token made in the app**:
the person's device puts the workspace's key in the token, wrapped so that only the token opens
it. The server keeps that wrap, the token's public keys and the hash it looks the token up by:
nothing that opens the workspace without the token itself. On each request it opens the key with
the token presented, decrypts only what the call needs, answers, and drops it. There's still one
copy of the notes, the encrypted one in your database; nothing readable is written to the
database, the object store or the logs, and search decrypts and scans in the request instead of
keeping an index.

- **One person's token, for the workspaces they chose.** It reads what everyone in the workspace
  can, not their private pages. A token from the account page carries no key, so it can't open
  encrypted workspaces.
- **Edits are sealed and signed** with the token's own key, which the person's device certified,
  so other members' devices check them like any device's. They're listed in What agents changed,
  sealed, and undone from a member's device.
- **Key changes**: when the workspace's key is replaced, the device that replaces it gives the new
  key to every live token. Revoking a token, or its running out, deletes its keys at once and
  replaces the workspace's key without it.
- **Members see it** in the workspace's member list, with whose it is.
- **Publishing** a page uploads a readable copy of that one page, as publishing from the app does.

What this trusts: whoever runs your server while an agent uses it could capture the token and read
that workspace, and so could whoever holds the token. [The security design](../security/e2ee.md#69-agent-tokens-that-carry-their-key)
has the details. If that's more trust than you want to put in the server, use an agent device.

The MCP library's own logs show every request and result in full at debug level, so the server
holds them at `warn` whatever `RUST_LOG` says.

## Agent devices

An **agent device** is the other way to serve agents for an encrypted workspace: a small, headless
Drusite that belongs to one person. It's approved like a new phone, holds keys for only the
workspaces that person gives it, keeps an encrypted copy of them, and serves the same MCP tools
from wherever it runs. It's an option, not a requirement: use it when the agent shouldn't depend
on your server to open the workspace.

What an agent device can reach:

- **Only the workspaces ticked** when it was added. It gets keys for those and nothing else, not
  even the person's other workspaces.
- **Private pages and pages shared with the person**, in those workspaces, only if that box was
  ticked.
- **Read only, or edit up to the person's own role.** The server checks again on every push.
- It never gets the person's root key, so it can't approve other devices, and it **can't publish**.

Agents sign in to it through your server, with the same consent page, the same list in Settings →
Agents and the same revocation. The server's `/mcp` points agents at the agent device for the
workspaces it serves.

### Running one

The person starts in the app: **Settings → Agents → Add an agent device**, picks what it may
read, and gets a one-time enrollment code (good for 15 minutes). Then, wherever it should run:

**As a binary** (from the release's `drusite-agent-<version>-<target>` archives):

```bash
drusite agent run \
  --address https://agents.example.com \
  --server https://notes.example.com \
  --code ABCDE-FGHJK
```

**As a container**, with its store key made once and kept:

```bash
openssl rand -hex 32 > agent-store-key
docker run -d --name drusite-agent --restart unless-stopped -p 8790:8790 \
  -v drusite-agent:/data \
  -e DRUSITE_AGENT_STORE_KEY="$(cat agent-store-key)" \
  -e DRUSITE_AGENT_ADDRESS=https://agents.example.com \
  -e DRUSITE_AGENT_SERVER=https://notes.example.com \
  -e DRUSITE_AGENT_CODE=ABCDE-FGHJK \
  ghcr.io/pranavajk1/drusite-agent:1
```

The image runs `drusite agent run`, keeps its data in `/data` and listens on `0.0.0.0:8790`.

**On Kubernetes**: the chart's [`agentDevice` values](../reference/helm-values.md#an-agent-device).

On its first start it enrolls, then waits: the app shows "A new device wants your keys" with a
six-digit code, and the agent device logs the same code. When they match, **Approve**. After that
the code isn't needed; the agent device signs in with its own key.

- `--address` is where agents reach it, as they'll name it. Its MCP endpoint is `<address>/mcp`,
  so put it behind HTTPS like the server.
- Its **store key** (64 hex digits) encrypts its copy. Give it in `DRUSITE_AGENT_STORE_KEY`, or a
  file named by `--store-key-file`; with neither, `enroll` makes one in its data folder. Keep it
  with the data folder: without it, the copy can't be opened and the agent device must be added
  again.
- `drusite agent status` says what it is: its server, its name, how many workspaces it reads, and
  whether it may edit.

Every flag and variable is in the [`drusite agent` reference](../reference/cli/drusite-agent.md).

### Who controls it

Whoever controls an agent device's host can read what it holds: that's the point of it. Members of
a workspace see each agent device that can read it, and whose it is. Owners can turn agent devices
off for their workspace (**Settings → AI → Allow agent devices**), which takes their keys away.
You can turn them off for the whole server:

```toml
[e2ee]
agent_devices = false
```

Removing an agent device signs it out and replaces every key it held.
