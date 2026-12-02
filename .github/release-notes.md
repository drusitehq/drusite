## 1.3.3

**Type Markdown and it formats as you go.** `*italic*`, `**bold**`, `***both***`, `` `code` ``,
`~~strikethrough~~`, `[text](url)` links, and web addresses that link themselves. At the start of
a line: `>` for a quote, any `N.` for a numbered list, `- [ ]` for a to-do, ```` ```lang ```` for
a code block in that language, `***` for a divider. Backspace right after one undoes it. Pasting
plain-text Markdown gives formatted blocks. The full list is under "Typing in Markdown" in the
guide's [Pages](https://docs.drusite.dev/using/pages.html) section.

Two shortcuts change: `> ` now makes a quote, as in Markdown (a toggle is `/toggle`), and
```` ``` ```` becomes a code block after a space or Enter, so the language can be typed first.

**Fonts.** Settings → Appearance → Fonts chooses the font for body text, headings and code, and
installs your own (`.woff2`, `.woff`, `.ttf`, `.otf`). Both are kept in your account on the
server, so every signed-in device shows the same. The server checks each file before keeping it.
Installed fonts are sealed with your account's key, but aren't end-to-end encrypted: the server
has to read a font to check it.

**Settings:** the AI provider list no longer touches the Add a provider button.

**Servers:** a database migration adds the fonts tables; it runs on start, as usual.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/drusitehq/drusite-server`, and the Helm chart `oci://ghcr.io/drusitehq/charts/drusite` |

Check the files against `SHA256SUMS`.
