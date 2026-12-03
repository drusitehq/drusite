## 1.3.4

**Fonts by area.** Settings → Appearance → Fonts now chooses a font for three areas: the
**interface** (the sidebar and page list, settings, menus and dialogs), **pages** (everything in
a page: title, headings, text, tables, database cells, canvas text) and **code**. Your 1.3.3
choices carry over: the body text's font becomes the pages' font, headings now follow the page
(their separate font is gone), and the interface starts at Default. 1.3.3 apps keep working with
a 1.3.4 server, and the other way round.

**Markdown and brackets close themselves, as in Obsidian.** Typing `*`, `_`, `` ` ``, `~`, `=`,
`"`, `(` or `[` adds its closing partner, with the cursor between. Text typed between `*`, `**`,
`***`, `` ` `` or `~~` is formatted as you type; typing the closer at the end stops it, and
Backspace straight after puts the Markdown back. With text selected, typing one wraps it.
Backspace in an empty pair deletes both. Block shortcuts (`* `, `" `, `[] `, ```` ```js ````)
still work, and `2*3` or `snake_case` stay as typed. Switch it off in **Settings → Editor**.

**Fixes:**
- The web app keeps what you're typing when the tab holding your notes closes.
- The Markdown folder no longer loses a file saved in place while a round runs.
- A meeting transcribed on the server in an encrypted workspace drops its readable copy before
  it shows as done.

**Servers:** a database migration adds the interface's font to each account's choices; it runs
on start, as usual.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/drusitehq/drusite-server`, and the Helm chart `oci://ghcr.io/drusitehq/charts/drusite` |

Check the files against `SHA256SUMS`.
