# Signing in and devices

## Signing in

In **Settings → Account & sync**, give your server's address, such as `https://notes.example.com`,
and choose **Sign in**. The app opens your server's sign-in page in your browser (in the web app,
the page itself), where you sign in with whatever your server offers:

- a **passkey**, stored by your password manager, phone or computer;
- an **email and password**, perhaps with a code from an authenticator app;
- a **link by email** (a magic link);
- **single sign-on** through your organization's identity provider.

Then the browser hands you back to the app, which starts syncing. The app never sees your
password: the server gives it tokens tied to a key that stays on the device.

The first device you sign in with brings its workspace to your account, with the Welcome page
it opened on. A device you add later opened on a Welcome page of its own; if you haven't changed
it, the device gives it up for your account's notes, so your account has one Welcome page, not
one per device. A workspace you make later starts empty.

If you don't have an account, the server's owner can make one, or invite you to a workspace;
[how accounts are made](../self-hosting/accounts.md) depends on the server.

## Your account page

Your server's `/account` page, such as `https://notes.example.com/account`, is where you:

- add or remove passkeys, set or change a password, and set up an authenticator app;
- see the devices signed in to your account, and sign any of them out;
- see the agents you've connected, and make tokens for agents that can't open a browser (for an
  end-to-end encrypted workspace, make the token in the app instead: Settings → Agents, which
  puts the workspace's key in it).

## Devices

Each app you sign in on, and each browser you use the web app in, is a device. A device stays
signed in while it's used, and signs in again after a month unused or a year in any case (your
server may set other limits).

What signing out does to the notes on it depends on the device:

- **An app keeps them.** You can go on reading and writing, and they sync when you sign in again,
  to the same server or another. To take a workspace off a device, use
  [**Remove from this device**](workspaces.md#workspaces).
- **A browser deletes its copy**, as it may not be yours: when you sign out in it, and the next
  time it connects if you signed it out from another device. If it has notes your server doesn't,
  or can't reach your server to check, it says so first, and signs out only if you choose
  **Sign out anyway**. When its sign-in just runs out, or its server was lost, it keeps its copy
  and offers to sign in again.

If you sign in with an account that isn't in the open workspace, the app keeps the workspace on the
device and says it isn't syncing. Sign in with the account it belongs to, or ask one of its owners
to invite you.

## If your server is lost

Your devices each have a full copy of your notes, so they are safe without the server, and can
bring everything back to a new one:

1. Set up the new server, at the old address or another. (If there's a backup, whoever runs it
   [restores that](../self-hosting/keys-and-backups.md#restoring) first.)
2. On the device with the newest notes, open **Settings → Account & sync** and sign in. If it's
   still signed in to the old address, sign out first. In a browser don't sign out, as that
   deletes its copy: a browser can only bring notes back to a server at the same address.
3. Leave it open until it says **Synced**. Every workspace on it goes up, not only the open one.
4. Sign in on your other devices. What only they had is merged in.

[What comes back, and what doesn't](../self-hosting/keys-and-backups.md#without-a-backup-from-peoples-devices)
matters most for workspaces you share: the first person to sign in with one becomes its owner.

With single sign-on, your server may check your groups at the identity provider again while
you're signed in. If your account there is disabled, or you're taken out of the groups allowed to
use Drusite, every device and browser is signed out ([for admins](../self-hosting/groups.md#when-groups-are-read)).
Some providers tell Drusite at once: when your account is deactivated there, or you sign out
there, you're signed out of Drusite everywhere too ([SCIM and back-channel
logout](../self-hosting/scim.md)). Signing in through that provider then says "your account was
deactivated at the sign-in provider" until it's active again.

If you use [encrypted workspaces](encryption.md), a new device also needs your keys: you approve
it from a device you already have, or use your recovery key. Signing in and your keys are
separate: changing your password, adding a passkey or moving to single sign-on never touches
your keys.

## Locked out

Lost every way to sign in? Ask whoever runs your server for a recovery link
(`drusite-server account recover`). It signs you in once, so you can add a passkey or a password.
It gets you back into your account and your standard workspaces; encrypted workspaces also need
one of your devices or your recovery key.

## Deleting your account

**Settings → Account & sync → Delete account** shows what will happen before anything goes:

- **Deleted for good**: your account, your sign-ins, your keys, your AI providers and Ask chats,
  your agents and their tokens, and the workspaces only you are in.
- **Kept**: workspaces you share with others, and what you wrote in them. Encrypted ones get new
  keys, as when someone is removed.
- If you're the last owner of a workspace that others are in, make someone else an owner first.

Notes in the apps on your devices stay there until you remove the app. Browsers delete their copy.
[Export](export.md) anything you want to keep first.
