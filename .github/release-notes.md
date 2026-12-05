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
