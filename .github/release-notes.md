## 1.4.0

**Pages in pages, as in Notion.** A page made inside another page now shows in its text, as a
line with its icon and title that opens it, wherever it was made: the `/` menu, the sidebar's +,
an agent or another device. So does a full-page database. The line follows the page when it's
renamed or moved, and pages you already have get theirs the first time you open them. Deleting
the line moves the page to the trash, and undo brings it back. Journal entries, database rows and
a canvas's pages don't get lines.

**`@` mentions and `[[`.** Type `@` to mention a page, a database, a person in the workspace, or
today, tomorrow or yesterday; `[[` mentions a page too. A page mention keeps up with the page's
name and opens it.

**Also new:** each page lists its **backlinks**, the pages that link to it or mention it.
Hovering a link to a page shows a preview of it. The `/` menu gains **Page**, **Full-page
database**, **Link to page**, **Linked view of database** and **Turn into page**. Inline
databases get a search box and **Open as full page**. Markdown, export, Notion import, publishing
and the MCP tools all know about page lines and mentions.

**Fixed:** on iPad and Android tablets the top bar and sidebar no longer sit under the status bar.

**Update every device.** Older apps show a page line as an empty line and a mention as a blank.

**Servers:** no migration.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/drusitehq/drusite-server`, and the Helm chart `oci://ghcr.io/drusitehq/charts/drusite` |

Check the files against `SHA256SUMS`.
