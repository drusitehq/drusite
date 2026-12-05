## Unreleased

**Pages inside pages add no line.** A page or full-page database made inside another, from the
sidebar, the `/` menu, an agent or another device, is in the sidebar under it and adds nothing to
its text, as before 1.4.0. `/Page` and `/Full-page database` make the page and open it. Use `@` or
**Link to page** where you want a link. Deleting a line linking to a page deletes only the link,
never the page, and opening a page no longer adds lines. Lines added by 1.4.0 to 1.4.2 stay as
ordinary links. A device still on one of those versions keeps adding them, so update every device,
and the server for agents. **Turn into page** leaves a mention of the new page. Inline databases
and canvases are unchanged.

**Markdown formats when you close it.** Typing `*` no longer starts italics at once and hides the
star: `*text*`, `_text_`, `**text**`, `~~text~~` and `` `code` `` format when the closing mark is
typed, as in Notion and Typora, and what's typed next is plain. → at the end of a line's
formatting steps out of it, → and ← step in and out of inline code, and Escape makes what's typed
next plain. Paths, names and sums (`/usr/_local_/bin`, `snake_case`, `2*3*4`) stay as typed.
**Settings → Editor** now auto-closes only brackets and quotes.

**A formatting toolbar.** Selected text gets a toolbar above it: Turn into, bold, italic,
underline, strikethrough, inline code and link. Alt+F10 moves into it. On phones and tablets the
bar above the keyboard shows the same tools while text is selected.

**Links.** ⌘K (Ctrl+K) on selected text, or **Link** in the toolbar, links it to an address or a
page found by name; in a link, ⌘K edits it. Hovering a link shows its address with Copy, Edit and
Remove, and a click opens it, as in Notion. Pasting an address over selected text links the text,
and an address typed before Enter becomes a link too.

**Code blocks.** Highlighted in their language, or in the one detected: a shell command reads as
Shell. A toolbar at the top right picks the language, copies the code, wraps long lines (kept with
the block) and turns, duplicates or deletes the block. Empty code blocks no longer say "Press /
for blocks".

**Servers:** no migration. Update the server for agents to stop adding lines to parent pages.

## 1.4.2

**Templates.** Any page, or a row of any database, can be marked as a template: **Use as template**
in its "⋯" menu, and a **Template** badge shows by its title. A Templates database whose rows are
your templates works.

**Settings → Journal → New entries start from** lists only templates, named with where they are,
such as *Templates / Daily*, and says how to mark one when there are none. A new entry copies the
template's content, icon and cover. A template that's a row of the Journal database gives the entry
its values too, and isn't an entry itself: it's not on the calendar, in Journals or in Today. A
template picked in an earlier version is marked as one when the app first opens, so nothing
changes.

Agents can mark templates with `set_page_template`, and `read_page` shows `drusite-template: true`,
as the Markdown folder's frontmatter does.

**Servers:** no migration. The mark syncs like a page's icon, so an older server carries it; update
the server for agents to mark templates and to follow these rules.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/drusitehq/drusite-server`, and the Helm chart `oci://ghcr.io/drusitehq/charts/drusite` |

Check the files against `SHA256SUMS`.
