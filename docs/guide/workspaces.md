# Workspaces, people and settings

## What's yours, and what's the workspace's

Some settings follow **you** into every workspace. Others belong to **one workspace** and apply
to everyone in it. Some are the **server's**, set by whoever runs it.

| Setting | Belongs to | Who changes it | Where |
|---|---|---|---|
| AI providers you add (their keys, models, the model each feature starts with) | You | You | Settings → AI |
| Agents connected through your server, and agents on this computer | You | You | Settings → Agents |
| Agent devices | You | You | Settings → Agents |
| Appearance, the Markdown folder | This device | You | Settings |
| Name and icon | The workspace | Owners | Settings → General |
| End-to-end encryption, on or off | The workspace | Owners | Settings → General |
| Letting the server's AI read pages when asked (encrypted workspaces) | The workspace | Owners | Settings → AI |
| Allowing agent devices | The workspace | Owners | Settings → AI |
| Analytics | The workspace | Owners | Settings → AI |
| Invite link, whether editors can invite, whether pages can be shared with guests | The workspace | Owners | Settings → Members |
| AI providers offered to everyone, sign-in methods, who can make accounts, encryption features | The server | Its admin | The server's config file |

Your AI providers are never shared with the other people in a workspace, and their keys never
leave your account.

## Roles

Everyone in a workspace is an **owner**, an **editor** or a **viewer**. The server checks the
role on every request, from every app and every agent.

| | Owner | Editor | Viewer |
|---|---|---|---|
| Read pages | ✓ | ✓ | ✓ |
| Write, move and share pages | ✓ | ✓ | |
| Invite people | ✓ | if owners allow it | |
| Invite owners, change roles, remove people | ✓ | | |
| Change the workspace's settings (above) | ✓ | | |
| Delete or restore the workspace | ✓ | | |

- A workspace always has an owner: the last one can't be demoted or removed. Make someone else
  an owner first.
- Editors and viewers can leave a workspace (Settings → General). An owner makes someone else
  an owner first.
- **Private pages and pages shared with some people** have their own access, *can edit* or *can
  view*, on top of the workspace role.
- **Guests** are people outside the workspace who were given some of its pages. They see only
  those pages.

## Accounts

How people get an account is up to the server:

- **Invitations.** An invitation to a workspace lets its email make an account, with any sign-in
  method the server has, unless the server turns that off (`[workspaces]
  invites_create_accounts`).
- **Signing up.** Off by default (`[auth] self_signup`). When it's on, anyone who can reach the
  server can make an account.
- **A company login (OIDC).** Each provider decides with `auto_create` whether a first sign-in
  makes an account.
- **The admin.** `drusite-server account create you@example.com` makes one and prints its first
  sign-in link.

**OIDC groups** decide who may sign in, not what they can do. With `allowed_groups = ["notes"]`
on a provider, only members of that group can sign in through it, checked at every sign-in, so
removing someone from the group locks them out. Roles in a workspace come only from invitations
and the invite link.

### Deleting your account

Settings → Account & sync → **Delete account**. Before anything goes, it shows what will happen:

- **Deleted for good**: your account, your sign-ins, your keys, your AI providers and Ask chats,
  your agents and agent devices, and the workspaces only you are in.
- **Kept**: workspaces you share with others, and what you wrote in them. Encrypted ones get new
  keys, as when someone is removed.
- If you're the last owner of a workspace that others are in, make someone else an owner first.

Notes already on your devices stay there until you sign out. Export anything you want to keep
first.

## Agents

Agents such as Claude Code can read your notes, and edit them if you let them. They can never
delete pages, and everything they change is listed in Settings → Agents, where you can undo it.
An agent acts as you: it reaches only what you can, and never more than you allowed.

- **Through your server** (standard workspaces): connect the agent to your server's `/mcp`
  address. It signs in through the browser and asks what it may do.
- **On this computer**: the desktop app can serve agents on the same computer while it's open.
- **Agent devices** (encrypted workspaces): your server can't read an encrypted workspace, so it
  can't serve agents for it. An agent device is a small Drusite of yours that runs where your
  agents do, holds keys for what you give it, and serves them MCP.

### Agent devices

In Settings → Agents → **Add an agent device**, you choose:

- **Which workspaces** it may read. The ticks are the only workspaces it gets keys for. It can't
  open any other, even another of yours.
- **Also your private pages, and pages shared with you**, in those workspaces. Off unless you
  tick it.
- **Can edit**, or read only. It can never do more than your own role allows.

You get a one-time code (good for 15 minutes) to start it with:

```bash
drusite agent run --address https://agents.example.com --server https://notes.example.com --code <the code>
```

or the `ghcr.io/pranavajk1/drusite-agent` image, or the Helm chart's `agentDevice` section. Then
approve it in Settings → Agents, checking the six-digit code, as with a new device. Agents
connect to it at `<address>/mcp`, and sign in through your server.

Members see each agent device that can read their workspace, and whose it is. An owner can turn
agent devices off for a workspace (Settings → AI → **Allow agent devices**), which takes their
keys away. Removing an agent device signs it out and replaces the keys it held.

## Exporting a workspace

Settings → General → **Export** makes a zip, on your device, of every page you can read in the
workspace: Markdown for pages, CSV for databases with each row as a page, and the files, laid
out as Notion's own export. Notion, Drusite and other tools import it. It works the same for an
encrypted workspace, since your device makes it.
