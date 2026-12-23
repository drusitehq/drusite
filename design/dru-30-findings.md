# DRU-30: what goes wrong when the server is lost

Tested on 0.12.4 with real servers on this Mac: the Mac app, an Android phone (emulator), an iPhone
(simulator), a browser, and scripted devices (`crates/drusite-server/tests/recovery.rs`).

The rule the fixes follow: **a device never deletes notes just because a server doesn't know them.**

## Deletes notes

| # | What happens | Seen on |
| --- | --- | --- |
| 1 | Private pages, and pages shared with some people, are deleted from the device when it connects to a new, wiped or restored server. Their Markdown files go too. | Mac tests, browser, Android, iPhone |
| 2 | Signing in at the same address with an account that isn't in the workspace deletes the device's copy, pages that never synced included ("You were removed from Personal…"). It also hits the real owner when another member signs in first on a rebuilt server. | Mac, tests |
| 3 | Signing out in a browser while the server can't be reached deletes everything there, with no warning. | Browser |

## Never uploads, while it says "Synced"

| # | What happens |
| --- | --- |
| 4 | Server wiped at the same address: the second device to sign in neither gets the first one's new pages nor sends its own. |
| 5 | Server restored from an older backup: pages made after the backup never go up again. |
| 6 | Only the open workspace uploads. Others wait until they're opened, and nothing says so. |
| 7 | Files waiting to upload go to the workspace that's open, not the one they're in, so another workspace's pictures are missing on the new server. |
| 8 | An end-to-end encrypted workspace goes up **readable** to a new server. On a server that only takes encrypted workspaces it never goes up, and nothing says so. |
| 9 | Files the device never opened aren't on it, so they can't come back from it. |

Found while turning the tests into real ones:

| # | What happens |
| --- | --- |
| 19 | Files wait up to 30 seconds after their workspace, or a restored server, is ready for them. One the server refuses is sent again and again without a pause. |
| 20 | In the installed apps, removing a member or leaving a workspace works but then shows "unexpected answer". |

## Markdown folder

| # | What happens |
| --- | --- |
| 10 | Turning the folder off and on, or choosing an old one, puts old text over newer edits and brings deleted pages back. |
| 11 | Choosing another workspace's folder mixes the two workspaces, with no warning. |
| 12 | From the folder alone, databases lose their properties and views, and canvases become pages. |
| 13 | Git's conflict markers are read in as the page's text. |
| 18 | The app's record of a folder's files isn't kept per workspace: two workspaces with folders wipe each other's, and files of the same name collide. |

All of these are fixed on `fix/dru-30-note-recovery`, except what the docs now explain instead: 9, 16,
and canvases in 12, which come back from the folder as pages of their text.

One part of 10 remains: a folder without a record (last used before this version, or a fresh Git clone)
can't say which side is newer, so its files win, and the pages' history has what was there. The docs
say so.

Older than this work, and fixed with it:

| # | What happens |
| --- | --- |
| 23 | When PostgreSQL drops its connections (a restart), notices sent before the server listens again are lost. Someone taken out of a workspace, or whose role changed, hears of it only at their next connection. |
| 24 | A page made private while someone's device was away leaves the device's list, and its text stays stored there. |
| 25 | A page that takes long to open takes the focus from what was opened over it meanwhile: after ⌘K, what's typed goes into the page. |

## Only on the server (gone with it)

Members and their roles, invitations, who a page is shared with, published links, agent tokens,
Ask chats (standard workspaces), calendar accounts, AI providers and fonts kept in the account.
The first account to sign in with a copy of a workspace becomes its owner, even if it was a viewer.

## Wording and docs

| # | What happens |
| --- | --- |
| 14 | Raw messages: "io: Peer disconnected", "The server signed this device out (invalid_grant: …)". |
| 15 | Two workspaces both named "Personal" can't be told apart. |
| 16 | Identity provider rebuilt too: people are told an account with their email already exists. The setting that fixes it (`link_by_verified_email`) isn't mentioned. |
| 17 | The docs say signing a device out deletes its copy (only browsers do that), and nothing explains recovering from a device, or how the offline copy, the Markdown folder and git differ. |
| 21 | A solid red button ("Delete", "Sign out anyway") turns white on pale pink under the pointer. |
| 22 | A long error in Settings runs off the edge of a phone's screen. |
