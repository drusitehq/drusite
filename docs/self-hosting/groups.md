# Roles from groups

With [single sign-on](oidc.md), groups at your identity provider can give roles in workspaces:
"everyone in `eng` is an editor in *Engineering*". Adding someone to the group at the provider
gives them the role; taking them out takes it away, without them signing in again. Invitations and
invite links work beside it, as before.

## How it fits together

| | Who decides | Where |
|---|---|---|
| Who may sign in | The provider's `allowed_groups`, `allowed_email_domains` | [Server config](oidc.md#every-setting) |
| Who the server's admins are | The provider's `admin_groups` | Server config |
| Which groups a workspace owner may use | Server admins open groups to people | **Settings → Groups** (admins only) |
| What role a group gives in a workspace | The workspace's owners | **Settings → Members → Groups** |

- **Server admins** are the members of a provider's `admin_groups`. They see **Settings → Groups**:
  the groups people have, whom each is opened to and where it's mapped, and any account's groups
  as the provider last sent them. They can map any group in workspaces they own.
- **Opening a group** to someone lets them map it in workspaces *they own*, and nowhere else. On a
  server shared by several teams or organizations, an owner can't pull in a group that isn't
  theirs.
- **A mapping** is a workspace's: group, provider, and the role it gives (owner, editor or viewer).
  At most 100 per workspace.

## What a member's role is

Each membership records why it exists: directly (an invitation, an invite link, an owner's choice,
or making the workspace) and once for each group that maps to it. The role is the highest of them.

- **Leaving a group** removes only that group's part. Someone who is also a member directly stays,
  at that role. Someone who is in only through groups leaves the workspace when they leave the last
  one.
- **A group's role is a floor.** An owner can raise someone above what their group gives (which
  keeps them, as below), but not below it, and can't remove them while the group keeps them in. Change the mapping, or take them
  out of the group at the provider.
- **Keeping someone.** On a member who is there through a group, the lock button keeps them at their
  role even if they leave the group (a direct part). Press it again to let the groups decide.
- **The last owner** is never demoted or removed by a group. If it would happen, they stay an owner
  directly, and **Recent changes from groups** says so.
- **Members can't leave** a workspace their group keeps them in: the group decides.

Owners see each change a group made (joined, role changed, left, kept as the last owner) under
**Settings → Members → Groups → Recent changes from groups**.

## When groups are read

- **At every sign-in**, from the ID token.
- **Again on a schedule**, every `refresh_groups_minutes` (60 by default), with the provider's
  refresh token. This needs `offline_access` in the provider's `scopes`; the provider then gives
  Drusite a refresh token, which it keeps sealed with the account's data key. Without it, groups are
  read only at sign-in, and a person who stays signed in keeps their roles until they sign in
  again.

When groups are read again:

- **The provider refuses the refresh token** (`invalid_grant`: the account was disabled or deleted
  there, or its access was revoked): Drusite drops that person's groups from the provider, which
  takes away every role they gave, and **signs them out of every device and browser**.
- **They're in none of `allowed_groups` any more**: the same.
- **The provider can't be reached, or answers with an error**: nothing changes, and it's tried again
  within 15 minutes. An outage never takes anyone's roles away.
- **The answer has no groups claim** (no ID token, and userinfo without the claim): the groups from
  the last read are kept, and the admins' page says why.

A changed mapping is applied in the background to everyone it concerns, by whichever server
replica gets to it first; a restart part-way loses nothing.

## The groups claim

`groups_claim` names the claim, in the ID token or userinfo:

- a name, such as `groups` (Authentik, Keycloak with the Group Membership mapper) or a namespaced
  one (`https://example.com/groups`, as Auth0 does);
- or a dot path, such as `realm_access.roles` for Keycloak's realm roles.

Its value may be a list of names, one name, or an object whose keys are the names (Zitadel's
`urn:zitadel:iam:org:project:roles`). Groups are matched exactly as the provider sends them, so
use names that don't change, or the provider's IDs (Entra ID sends group object IDs). Up to 500
groups are kept per account; the ones mapped, opened or named in the settings come first.

**Entra ID** sends no groups claim when someone is in too many groups (the "overage"); Drusite then
asks Microsoft Graph with the sign-in's access token, which needs `GroupMember.Read.All`. Better
still, set the app registration to send only the groups assigned to the application.

## Setting it up

1. Add `offline_access` to the provider's scopes, and the admins' group:

   ```toml
   [auth.oidc.authentik]
   display_name = "Authentik"
   issuer = "https://auth.example.com/application/o/drusite/"
   client_id = "CLIENT-ID"
   client_secret_file = "/run/secrets/oidc-authentik"
   auto_create = true
   scopes = ["openid", "email", "profile", "offline_access"]
   admin_groups = ["drusite-admins"]
   ```

2. At the provider, let the client have refresh tokens:
   - **Authentik**: on the provider, add the `offline_access` scope mapping
     ("authentik default OAuth Mapping: OpenID 'offline_access'") to its selected scopes, and,
     from 2026.11, allow both the `authorization_code` and `refresh_token` grant types (a provider
     with none allowed refuses every sign-in as "otherwise malformed").
   - **Keycloak**: `offline_access` is a default optional client scope, and users have the
     `offline_access` role by default. The Group Membership mapper should be on for the ID token
     and userinfo.
   - **Entra ID**: `offline_access` needs nothing more.
3. Sign in as a member of `drusite-admins`. **Settings → Groups** lists the groups people have
   signed in with. Open groups to the owners who need them, or map them in your own workspaces.
4. In a workspace: **Settings → Members → Groups → Add group**.

An admin can look up any account's groups under **Settings → Groups → An account's groups**, see
when they were read and whether the last read failed, and read them again at once.

## Encrypted workspaces

Groups can't give roles in an [end-to-end encrypted](e2ee.md) workspace yet: a provider that could
add members on its own could have the workspace's key wrapped to anyone. Mappings are refused there,
and a workspace with mappings can't be converted to encrypted until they're removed.
