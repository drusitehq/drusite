## 1.3.6

**The journal by year and month in the sidebar.** Under **Journal**, entries are now grouped by
year, then by month, newest first, each group with its count ("November · 12"), instead of one
long list. This year and this month start open and older ones folded; the sidebar remembers
what you open and fold. Opening an entry, from Today, Journals or anywhere else, opens its year
and month. The groups come from each entry's Date, not its title, and they're only how the
sidebar shows the journal: entries are stored, synced and found as before, and the journal is
still one database.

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
