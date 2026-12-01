## 1.3.0

**Agents can do what you can.** Your server's `/mcp` has 40 tools, up from 14: rename, move,
duplicate and restore pages; set a page's icon, cover, description and properties; insert,
replace and delete parts of a page; add, change and delete a database's rows, properties and
views; write a journal day (`write_journal`); and read and draw on a canvas. Every tool keeps to
the token's permissions, can be undone, and works in end-to-end encrypted workspaces. Nothing is
deleted for good: pages and rows go to the trash. `docs/using/agents.md` lists them all.

**Icons, covers and descriptions.** Above a page's title: **Add icon** (an emoji, or a picture),
**Add cover** (a gradient or a picture, which you can reposition) and **Add description**. They
work on pages, databases and canvases, show in the sidebar, the breadcrumb, search and a
database's views, and sync like the rest of the page, encrypted in an encrypted workspace.

**Calendars.** **Settings → Calendars** connects Google, Outlook and Microsoft 365, Nextcloud, any
CalDAV server, or a calendar's address (webcal or `.ics`). The sidebar shows your next events, and
**View all** lists two weeks, with **Join** for video calls. An event opens its meeting notes,
made the first time with its title, date and attendees. Connections belong to your account; what
they sign in with is sealed on your server, and events are never stored there. Google and
Microsoft need your server's admin to register an app first: see
`docs/self-hosting/calendars.md`.

**Opening a journal day no longer makes an entry.** **Today**, or a day picked in the calendar,
opens ready to write, with the date and your template's content. The entry is made the moment you
write in it, pick a mood or set a property; look and leave, and nothing is kept, so browsing days
no longer leaves empty entries behind.

**"Let your server's AI read pages when asked" stays on.** The desktop and phone apps read the
server's answer wrongly and noted the choice as off at every sign-in and restart, so Ask stopped
using your server's AI in encrypted workspaces. They read it right now; the server always kept
your choice.

**Smaller downloads.** Release builds leave out debugging data: the Android APK goes from 281 MB
to 54 MB, and the Linux downloads should shrink the same way.

**The Android icon is whole.** Samsung's and other launchers' masks cut off its tips; it now sits
inside every mask, with a themed (monochrome) version too.

Also: AI providers in Settings are cards, as tokens are, and **Turn off end-to-end encryption** is
a red button.

**Upgrading:** the server first, then the apps. The server adds its calendar tables when it
starts.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/pranavajk1/drusite-server`, and the Helm chart `oci://ghcr.io/pranavajk1/charts/drusite` |

Check the files against `SHA256SUMS`.
