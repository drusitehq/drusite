# Accounts, sign-up and invitations

Who may **make** an account is separate from how they [sign in](sign-in.md). There are four ways
an account comes to exist, and you choose which are open.

| Way | Open by default | Controlled by |
|---|---|---|
| The admin makes it | Always | `drusite-server account create` |
| An invitation to a workspace or a page | Yes | [`[workspaces] invites_create_accounts`](../reference/config.md#workspaces-invites-create-accounts) |
| First sign-in through an OIDC provider | No | Each provider's [`auto_create`](../reference/config.md#auth-oidc-id-auto-create) |
| Signing up on the sign-in page | No | [`[auth] self_signup`](../reference/config.md#auth-self-signup) |

## The admin makes it

```bash
drusite-server account create sam@example.com --name "Sam Rivera"
```

It prints a one-time sign-in link, good for 24 hours (`--ttl-minutes`). Send it to Sam. Opening
it signs Sam in once, on the account page, where they add a passkey or a password (whichever the
server has on). The email isn't marked verified until Sam proves it some other way, such as a
magic link or an OIDC provider that verified it.

## Invitations

Workspace owners (and editors, if owners allow it) invite people from **Settings → Members →
Invite people**, and anyone who can edit a page can share it with someone outside the workspace,
who becomes a **guest**. An invitation:

- works once, for **that email**, for 7 days;
- lets that one email make an account with any sign-in method the server has on, **even with
  `self_signup` off**;
- through OIDC, needs the provider's email to be verified and to match the invitation's;
- can't let in someone a provider's `allowed_groups` or `allowed_email_domains` keep out.

If the server can send [email](email.md), it sends the invitation; if not, the app shows the link
to copy and send yourself. Only a hash of each link is kept, so the link is shown once.

To allow only people who already have an account:

```toml
[workspaces]
invites_create_accounts = false
```

### Invite links

Owners can also turn on a workspace's **invite link**: anyone with it joins as an editor or a
viewer, never an owner, until it's turned off or reset. An invite link doesn't make accounts by
itself: it needs an existing account, or whatever sign-up the server allows.

It can be limited to email domains. Then only an account whose address is **verified** can join
with it: one that has signed in with a magic link, or that a provider made with a verified email.
Signing up with a password or a passkey doesn't verify the address: on a server with neither magic
links nor a provider, invite people by email instead.

### Guests

Guests see only the pages shared with them, with **Can edit** or **Can view**. Owners can turn
guests off for their workspace; the server's admin can turn them off everywhere:

```toml
[workspaces]
guests = false
```

## OIDC

With `auto_create = true` on a provider, anyone who can sign in there gets an account here on
their first sign-in. Limit that with the provider's own access rules, `allowed_groups` or
`allowed_email_domains`. See [Single sign-on](oidc.md).

## Self sign-up

```toml
[auth]
self_signup = true
```

Then anyone who can reach the server can make an account with a passkey, a password or a magic
link. Turn it on only for a server meant to be open, or one only trusted people can reach.

## Roles

Accounts don't have roles; workspace memberships do. Everyone in a workspace is an **owner**, an
**editor** or a **viewer**, set by the invitation or invite link they joined with, by owners, or by
[groups at your identity provider](groups.md). [Workspaces, roles and
sharing](../using/workspaces.md#roles) has what each can do. Whoever runs the server administers it
from the command line and the config; with single sign-on, the members of a provider's
[`admin_groups`](groups.md) are its admins in the apps too, for groups.

## Removing people

- From a workspace: owners remove them in **Settings → Members**. It takes effect at once on the
  server; their devices delete their copy when they next connect. Someone a
  [group](groups.md) keeps in is removed by taking them out of the group, or the group out of the
  workspace.
- The whole account: people delete their own in **Settings → Account & sync → Delete account**.
  Drusite has no server command to delete someone else's account; remove them from every workspace,
  and stop them signing in (at the OIDC provider, or by removing their sign-in methods with them).
