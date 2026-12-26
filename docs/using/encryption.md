# End-to-end encryption

Each workspace is **standard** or **end-to-end encrypted**.

- In a **standard** workspace, your server can read your pages. That's what lets its search,
  Ask and meeting jobs work there, and any agent you connect. It still encrypts everything it stores, with its own
  keys.
- In an **end-to-end encrypted** workspace, only your devices and the people you share with can
  read it. Your server stores what it can't open. Its operator, a stolen backup or a leaked
  database shows who is in the workspace, how many pages there are and when they change, but not
  what they say. Agents still work there, with a [token made in the app](agents.md#a-token-for-an-encrypted-workspace)
  that carries the workspace's key: your server opens the workspace only while the agent uses it.

You choose when you make a workspace, unless your server decides for everyone. An owner can
convert a workspace either way later. The details, and what encryption doesn't protect against,
are in [the security design](../security/e2ee.md). For whoever runs the server, there's
[the admin's view](../self-hosting/e2ee.md).

## Setting up

The first time you make or join an encrypted workspace, your device sets up your keys and shows
your **recovery key**: 24 words.

- **Keep the recovery key somewhere safe**: a password manager, or printed. It's the only way
  into your encrypted workspaces if you lose every device. Nobody can recover it for you, not
  your server's admin and not Drusite.
- Drusite asks for three of the words to check you saved them. You can skip this, and Settings →
  Security reminds you until you do.
- You can make a new recovery key any time in Settings → Security. The old words stop working. If you
  later remove a device from another device than the one you did this on, it asks you to make a new
  recovery key there first: it can't tell your new one from one your server made up.

Signing in is separate from your keys. Changing your password, adding a passkey or moving to a
company login never touches them.

## Adding a device

Sign in on the new device as usual. It then shows **Open your encrypted workspaces**:

- **Approve from another device**: your devices that have the keys show "A new device wants your
  keys", with the device's name, what it runs on and when it asked, and list it under Settings →
  Security → Devices asking for your keys (with a row in the sidebar) until it's approved,
  rejected, cancelled or runs out after 30 minutes. On one of them, choose **Compare codes**.
  Check that both screens show the same six-digit code. Choose **The codes match** on the new device
  and approve on the other, in either order. If they differ, reject it and choose **They're
  different** on the new device: someone else may be trying to get your keys.
  - **Not now** puts the popup away and leaves the request in the list, for any of your devices.
  - If another device is already comparing codes, the request says which; **Check it here
    instead** moves it to this one. When the new device had already shown its code, it asks again
    by itself, with a new code to compare.
  - The new device keeps waiting wherever you go in the app, even after a restart, and says when
    it's approved or rejected. See [Notifications](notifications.md) for when other devices hear
    about it.
  - Both devices and your server need Drusite 0.14.1 or later. With an older one, the new device says
    it couldn't check whose keys it was given, and doesn't take them.
- **Use your recovery key**: type the 24 words.

Until then, the new device opens your standard workspaces as usual, and shows encrypted ones as
waiting for your keys. A browser counts as a device, and signing out of one forgets its keys.

A device approved after your keys were replaced reads everything, including what devices you
signed out of since, and agent tokens, wrote before. It learns your earlier keys from your other
devices; any of them with Drusite 0.7.2 or later gives them the next time it's online. Until
then, those changes wait on the new device, and appear by themselves once it has them.

## Losing a device

In Settings → Security → Devices with your keys, **Remove** the lost device. Your other device then
replaces your keys and the keys of every workspace you're in. The lost device keeps what it already
had, but can't read anything written afterwards.

A phone you reinstalled, or signed out of and back into, keeps its earlier sign-in in the list
under the same name until you remove it. Security marks those as **an earlier sign-in** and shows
when each signed in, and **Remove them** removes all of one device's earlier sign-ins at once, so
your keys are replaced once rather than once each. Don't remove the sign-in you're using on that
device: it's the newest one.

Lost every device? Sign in on a new one and use your recovery key. Lost the recovery key too?
Your private pages, and encrypted workspaces only you were in, are gone for good. Shared
workspaces can be given back: in Settings → Security, choose **Lost every device and your
recovery key?**, then **Start over**. You get new keys and a new recovery key. The other members
see that your safety code changed, and once one of them accepts it (Members → your name), you
have the workspace again, history included.

## Sharing

Inviting people works as in a standard workspace. A person's keys come from a member's device
that's online, usually within seconds of them joining. With [roles from
groups](workspaces.md#roles-from-groups), someone a group would add waits until an owner approves
them (Settings → Members → Groups → **Waiting for approval**); only then does a device give them
the key. Someone who leaves the group is out at once, and the key is replaced.

Members and the Share panel show each person's **safety code**. If you need to be sure nobody,
your server included, is listening in, compare codes with the person in person or on a call,
then mark them as verified. If someone's code changes, Drusite tells you before sharing anything
with their new key.

Codes changed in Drusite 0.14: they now cover all of a person's keys. Both of you need 0.14 or later
for your codes to match, and people you had verified show as not verified until you compare the new
ones. Nothing stops being shared meanwhile.

Removing someone replaces the workspace's keys, so they can't read anything written after. They
keep what their devices already had.

## Converting a workspace

In Workspace settings → General, an owner can turn end-to-end encryption on or off.

- The members' devices do the work, in the background, while they're open. Nobody has to stop
  writing.
- It runs in the desktop and phone apps. The browser shows the progress but can't convert.
- **Turning it on**: the server's AI, search, agents and meeting jobs stop reading the
  workspace. Search and Ask move to your devices. An owner can let the server's AI read pages
  when asked (Workspace settings → AI). Agents that connected through the server need a new
  [token made in the app](agents.md#a-token-for-an-encrypted-workspace), which carries the key.
  On a 0.14.1 server it takes apps from 0.14.1: older ones leave the work to the others, so the
  private pages of someone who has only an older app are encrypted once they update it. A file that
  someone only named on a page, without having it, doesn't open there afterwards: add it again.
- **Turning it off**: the server can read the workspace again. It takes the newest app and server
  (0.14 or later). Your devices check that someone in the workspace turned it off, and don't take the
  server's word for it: if it says the workspace isn't encrypted any more and can't show that, they
  stop syncing it and say so. Your notes stay on them. Members' apps older than 0.14 don't check.
  If it was turned off before 0.14, a device that missed it may say this too: remove the workspace
  from that device and open it again.
- A device that never had the workspace opens it once turning encryption on has got as far as the
  workspace itself, usually within a minute.

## Leaving Drusite

[**Export**](export.md) (Workspace settings → General) makes a zip on your device of every page
you can read, as Markdown and CSV, in the layout Notion's own export uses. It works the same for
encrypted workspaces, because your device does it. Notion, Drusite and many other tools can
import it.

## For server admins

- **What an admin can do**: see who is in each workspace, how many pages there are, and when
  they change; remove people and accounts; turn encryption features off for the whole server
  (`[e2ee]` in the server's config).
- **What an admin can't do**: read an encrypted workspace, or recover one for someone who lost
  their devices and recovery key. A sign-in link from `drusite-server account recover` gets
  someone back into their account and standard workspaces, not their encrypted ones.
- **Backups**: see [backups and restore](../self-hosting/keys-and-backups.md#who-can-read-a-backup).
