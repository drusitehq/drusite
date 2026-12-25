# Provisioning with SCIM, and back-channel logout

[Roles from groups](groups.md) reads someone's groups when they sign in, and again on a schedule.
That leaves a gap: someone taken out of a group keeps its role until the next read, up to
`refresh_groups_minutes` later. With SCIM, the sign-in provider instead **pushes** each change to
Drusite the moment it happens:

- **Accounts** arrive before anyone signs in, so a group mapped in a workspace gives its role to
  everyone in it at once.
- **Taking someone out of a group** takes away that group's role within seconds.
- **Deactivating someone** at the provider signs them out of every device and browser, and takes
  away every role their groups gave. They can't sign in through the provider until they're active
  again.

**Back-channel logout** is the other half: when someone signs out at the provider, or an admin
ends their sessions there, the provider tells Drusite, which signs them out of every device too.

Both are server to server, so nothing changes for people using Drusite.

## Turning SCIM on

1. In the provider's settings, set `scim = true`:

   ```toml
   [auth.oidc.authentik]
   display_name = "Authentik"
   issuer = "https://auth.example.com/application/o/drusite/"
   client_id = "CLIENT-ID"
   client_secret_file = "/run/secrets/oidc-authentik"
   scim = true
   admin_groups = ["drusite-admins"]
   ```

2. Restart the server, and sign in as a server admin (a member of `admin_groups`).
3. Open **Settings → Groups**. Under the provider, **Provisioning (SCIM)** shows the address its
   SCIM client sends to, `https://notes.example.com/scim/v2/<id>`. Choose **New SCIM token…**,
   name it, and **Make token**.
4. Copy the address and the token into the provider's SCIM client (below). The token is shown
   once: Drusite keeps only a fingerprint of it. **Revoke** stops a token at once. A provider can
   have up to 10 tokens, so a new one can be set up before the old one is revoked.

The page then counts the accounts and groups the provider has pushed, and when each token was
last used.

## What SCIM changes

- **Groups come from SCIM.** With `scim = true`, the groups that give roles are the ones the
  provider pushes, not those in its tokens. Each is known by the ID Drusite gave it, and shown by
  its name, so **renaming a group keeps its mappings**. Map and open groups by their name, as
  before. The groups claim still decides `allowed_groups` at sign-in, and `admin_groups` matches
  either (a pushed group counts by its name only while no other pushed group has that name).
- **Turning SCIM on keeps what was mapped.** Until the provider pushes its first group, the groups
  claim still gives roles. When it pushes a group, mappings and grants of that name made from the
  claim follow the pushed group, as do the pages shared with it; anyone the push leaves out loses
  what the group gave. Turning SCIM off again leaves mappings of pushed groups behind: map those
  groups again by their claim names. Accounts deactivated by then stay without roles from groups;
  turn SCIM on again to make one active.
- **Accounts are linked, not taken over.** A pushed account joins an existing Drusite account with
  the same email only if that account already signs in through this provider with that email, or
  if the provider has `link_by_verified_email` on and the account's email is verified. Otherwise
  the push is refused (`409`), and the provider's log says why: anyone who can give themselves
  that email at the provider would otherwise get the account. With no account by that email, one
  is made. An account a server admin disabled stays disabled.
- **The first sign-in** through the provider lands in the account its push made, even with
  `auto_create` off. Keep emails unique at the provider, as SCIM expects.
- **Memberships made in Drusite stay.** When the provider replaces a group's whole member list,
  only what the group gives changes. Someone also invited directly, or kept by an owner, stays.
- **Deactivating an account** ends what its groups give even when the provider pushes accounts only,
  and the groups come from its tokens.
- **Deleting a group** at the provider takes it out of every workspace that maps it.
- **Deleting an account** at the provider is the same as deactivating it: their Drusite account
  stays, with its notes, but loses every role its groups gave, and can't sign in through the
  provider. If the provider sends the account again, it's the same Drusite account.
- **Other ways in.** Deactivating someone at the provider stops their sign-ins through it, and
  takes away their admin rights, but not a password, passkey or magic link they set up on Drusite
  itself. Turn those off (`[auth.password] enabled`, `[auth.passkeys] enabled`,
  `[auth.magic_link] enabled`) where the provider should be the only way in.
- **Encrypted workspaces**: someone a pushed group would add waits for an owner's approval, as
  with any group ([Encrypted workspaces](groups.md#encrypted-workspaces)).

Changes are applied in the background by whichever server replica gets to them first, and tried
again a minute later if one fails, as with groups read at sign-in.

## The provider's side

The SCIM client needs the address and the token from step 3. Drusite understands SCIM 2.0's
Users and Groups: create, read, list with an `eq` filter, replace and PATCH. It doesn't do bulk
requests, or `sw`, `co` or `and` filters, which no provider below needs. A list of groups
without a filter leaves out their members (ask for one group, or filter, to get them).

### Authentik

Tested with Authentik 2026.11.

1. **Applications → Providers → Create → SCIM Provider**. URL: the SCIM address. Token: the
   token. Under **Attribute mapping**, keep the default `authentik default SCIM Mapping: User`
   and `…: Group` (without them, Authentik syncs nothing and logs "No mappings configured").
2. Open Drusite's application, and add the SCIM provider under **Backchannel Providers**.

Authentik syncs everyone when the provider is saved, and each change after that within seconds.

### Okta

In the app integration: **General → Provisioning: SCIM**, then **Provisioning → Integration**:

- SCIM connector base URL: the SCIM address
- Unique identifier field for users: `userName`
- Supported provisioning actions: Push New Users, Push Profile Updates, Push Groups
- Authentication mode: HTTP Header, with the token as the Bearer token

Then turn on **To App: Create Users, Update User Attributes, Deactivate Users**, and push the
groups you want under **Push Groups**.

### Microsoft Entra ID

In the enterprise application: **Provisioning → Automatic**. Tenant URL: the SCIM address. Secret
token: the token. **Test Connection**, then start provisioning. Entra ID sends `active` as the
string `"False"` and looks people up by `userName`; Drusite reads both.

### Keycloak

Keycloak has no SCIM client of its own: its SCIM support takes accounts in, it doesn't push them
out. A community extension does. Several exist, and they differ in which Keycloak versions they
build against and how they're licensed, so check the one you choose has a recent release for
your Keycloak version. Point it at the SCIM address with the token as a bearer token.

Drusite's tests send the requests Okta's and Entra ID's documentation shows (their lookups,
PATCH forms and member changes), but neither has been run against a real Okta or Entra tenant
yet, nor have the Keycloak extensions. Each speaks standard SCIM 2.0; if one sends something
Drusite refuses, the provider's provisioning log shows Drusite's reason.

## Back-channel logout

Drusite takes [OpenID Connect Back-Channel Logout 1.0](https://openid.net/specs/openid-connect-backchannel-1_0.html)
logout tokens at

```text
https://notes.example.com/api/v1/auth/oidc/<id>/backchannel-logout
```

for every provider, with nothing to turn on. A logout token must be signed with the provider's
key (fetched from its discovery document), be for Drusite's `client_id`, carry the logout event,
be at most 10 minutes old, and not have been used before. It may name the person (`sub`) or the
provider's session (`sid`, which Drusite keeps from each sign-in). Whoever it names is signed out
of every device and browser.

- **Authentik**: in Drusite's OAuth2/OpenID provider, set **Logout URI** to the address above, and
  **Logout Method** to Back-channel. Tested with 2026.11.
- **Keycloak**: in Drusite's client, turn **Front channel logout** off and set **Backchannel logout
  URL** to the address above. Tested with Keycloak 26. With `offline_access` in the provider's
  `scopes`, Keycloak keeps only an offline session for Drusite's sign-in, so a sign-out there
  sends Drusite nothing: someone disabled at Keycloak is then signed out at the next read of their
  groups (`refresh_groups_minutes`) instead. Choose which matters more to you: groups read again
  on a schedule, or a sign-out at Keycloak signing out of Drusite at once.
- **Okta** and **Entra ID** don't document back-channel logout for OpenID Connect apps.
  Deactivating someone through SCIM signs them out instead.

## Troubleshooting

| What you see | Why |
|---|---|
| The provider's log: `401`, `a valid SCIM token is needed` | The token is wrong, revoked, or for another provider. Make a new one. |
| The provider's log: `409`, `a Drusite account has that email and doesn't sign in through this provider, so it isn't linked …` | Someone has a Drusite account with that email that doesn't sign in through this provider. Have them sign in through the provider once (if `link_by_verified_email` allows it), or delete that account, and the next sync links it. |
| The provider's log: `404` | `scim = true` isn't set for that provider, or the address names another provider's ID. |
| A group mapped by name: `the provider hasn't sent a group by that name (through SCIM)` | It hasn't been pushed yet, or the provider pushes only the groups assigned to the application. |
| Someone deactivated at the provider can't sign in: `your account was deactivated at the sign-in provider` | Reactivate them there; the next push lets them in. |
| A sign-out at Keycloak doesn't sign out of Drusite | `offline_access` is in Keycloak's `scopes` (see above), or **Front channel logout** is still on. |
