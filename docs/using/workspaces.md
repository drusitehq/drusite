# Workspaces, roles and sharing

## Workspaces

A workspace is a set of pages with its own members, trash and settings: say, *Personal* and
*Work*. Your account can have as many as you like.

- **The switcher** at the top of the sidebar lists your workspaces, with your role in each if
  you aren't the owner. ⌘⇧1 to ⌘⇧9 (Ctrl+Shift on Windows and Linux) switch to the first nine.
  It ends with **New workspace** and **Workspace settings**.
- **New workspace** asks for a name and an icon, and, if your server lets you choose, whether
  it's **standard** or **end-to-end encrypted** ([what that means](encryption.md)). New workspaces
  start empty.
- Only the open workspace syncs live. What you changed in the others still goes up, and what's new
  in them comes when you open them. Search, Ask and the Markdown folder cover the open workspace.
- A workspace marked **Only on this device** isn't in your account: it was made signed out, or it
  belongs to another account. Yours goes up the next time the app connects.
- **Settings → General → Remove from this device** deletes the workspace's copy on this device
  only. It's still in your account, and comes back when you open it again. Unsynced changes stop
  this, unless you choose to lose them.
- **Delete workspace** (owners only) asks you to type its name. It disappears from every member's
  switcher, and you can restore it for 30 days from **Settings → General → Deleted workspaces**;
  after that the server deletes it for good.

## Roles

Everyone in a workspace is an **owner**, an **editor** or a **viewer**. The server checks the role
on every request, from every app and every agent.

| | Owner | Editor | Viewer |
|---|---|---|---|
| Read pages, search, Ask | ✓ | ✓ | ✓ |
| Write, move, share and trash pages | ✓ | ✓ | |
| Version history: see, restore, name versions | ✓ | ✓ | |
| Publish to web | ✓ | ✓ | |
| Connect an agent | ✓ | up to editor | read only |
| Invite people | ✓ | if owners allow it | |
| Change roles, remove people | ✓ | | |
| Change the workspace's settings, delete it | ✓ | | |

- A workspace always has an owner: the last one can't leave or be demoted. Make someone else an
  owner first.
- Editors and viewers can leave a workspace (**Settings → General → Leave workspace**).
- An agent acts as you: it reaches only what you can, and never more than you allowed.

Roles come from invitations, invite links, owners' changes and, on a server with single sign-on,
groups at its identity provider (below).

## Roles from groups

On a server with single sign-on, owners can give a role to everyone in a group at the identity
provider: **Settings → Members → Groups → Add group**, with the group's name and the role (and the
**Sign-in provider**, if your server has more than one). Everyone
in the group joins with that role, and leaves when they leave the group, without signing in again.
You can add a group your server's admins opened to you; admins can add any group to workspaces
they own ([for admins](../self-hosting/groups.md)).

- In **Members**, someone who's there through a group shows "through *group*". You can raise
  their role above what the group gives, not lower it, and you can't remove them while the group
  keeps them in: change the group's role, or remove the group.
- The **lock** button beside them (**Keep if they leave their groups**) keeps them at their role
  even if they leave the group, and their row says "kept if they leave". Press it again to let
  their groups decide.
- **Recent changes from groups** lists who joined, changed role or left because of a group.
- A workspace always keeps an owner: the last one stays, even if they leave the group that made
  them one.
- In an [encrypted](encryption.md) workspace, someone a group would add **waits for approval**:
  approve them one by one, or **Approve N from** *group*, under **Waiting for approval**. Until
  then they're not a member and get no key. A group that would raise someone's role waits for
  approval too. Leaving the group still takes them out at once.

## Inviting people

**Settings → Members → Invite people**:

- **By email**, with a role. Each person gets a link that works once, for that email, for 7 days.
  If your server can send email, it sends it; if not, the app shows the link for you to send.
  Pending invitations can be sent again (**New link**, by anyone who could make the same
  invitation) or revoked.
- **An invite link** (off unless an owner turns it on): anyone with it joins as an editor or a
  viewer until it's turned off or reset. Owners can limit it to email domains; then only people
  whose address there is verified can join with it.

An invitation lets someone without an account make one, unless your server doesn't allow that.
Joining opens your server's "Join" page; once joined, the workspace appears in their switcher.

## Private pages and sharing a page

The sidebar has up to three sections:

- **Workspace**: pages every member sees.
- **Private**: pages only you see.
- **Shared with me**: pages someone shared with you alone, in their workspace or yours.

Move a page with a drag, or with its "…" menu (**Move to Private**, **Move to Workspace**). Moving
to Workspace says first how many pages everyone will see. Pages inside a page go with it. Moving a
page to Private also ends the invitations to it that nobody has used yet.

A page's **Share** button, **Invite** tab, lists who has access: "Everyone in Work", with **Can
edit**, **Can view** or **No access** ("Only the people listed below have it."), then each person
with **Can edit** or **Can view**. Add someone by email: a member gets access at once; someone
outside the workspace becomes a **guest**. A lock after a page's title marks a page that isn't for
everyone.

### Sharing a page with a group

A page that isn't for everyone (**No access** for everyone in the workspace) can also be shared
with a group: **Share with a group…** under the people, with **Can edit** or **Can view**.
Everyone in the group who is a member of the workspace has the page, and so does whoever joins the
group later; someone who leaves the group loses it, unless it was also shared with them by name.
The group's row says how many people it gives the page to (click it to see who), and each of them
shows "through *group*" with the role the group gives (change it on the group's row). To take the
page from one of them, take them out of the group, or the group off the page; someone also shared
with by name keeps what the group gives when you remove their name.

Two kinds of group:

- **Groups at your sign-in provider**: the ones mapped in the workspace
  ([Roles from groups](#roles-from-groups)), and the ones you're in that are in use on the server:
  mapped in any workspace, opened to someone, shared with already, or named in the server's
  config. Your provider decides who's in them. A group of yours that isn't offered (most of a
  directory's groups are for other apps) is offered once a server admin opens it to someone, you
  for instance.
- **Groups of this workspace**, made by its owners under **Settings → Members → Groups of this
  workspace**: **Make group**, then **Add a member…** to it. Renaming one changes nothing about
  who has what; deleting one takes away only what it gave.

A group share reaches the workspace's members only: someone in the group who isn't a member
doesn't get the page (invite them, or map the group to the workspace). In an encrypted workspace
the keys are still given person by person, and someone who leaves the group makes the page's key
change, as when someone is taken off a page.

## Guests

Guests are people outside the workspace who were given some of its pages. They see only those,
under **Shared with me**, and aren't in the member list.

| | Guest who can edit | Guest who can view |
|---|---|---|
| Read the page and the pages in it | ✓ | ✓ |
| Edit it, add pages in it, its version history | ✓ | |
| Share it further, publish it | | |
| Search and Ask | on their own devices, over what's shared with them | the same |

Owners can turn guests off for a workspace (**Settings → Members → Allow guests**); your server
may have them off everywhere. Pages then go to members only; someone who is a guest already keeps
the pages they have until they're taken off them. A link to a page a reader can't see shows as "No access", without
its title.

## Removing people

Owners remove people in **Settings → Members**. It takes effect at once on the server: their
open connections lose the workspace, and their agents' access to it ends. Each of their devices
deletes its copy the next time it connects. A device that stays offline keeps what it already
had, which no system can reach into. In an encrypted workspace, removing someone also replaces the
workspace's keys, so they can't read anything written afterwards.

Their past edits stay in history under their name. Pages they published stay published; owners
can unpublish them.
