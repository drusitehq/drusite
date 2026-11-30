## 1.1.1

**The desktop app remembers its window.** On macOS, Windows and Linux, Drusite now opens at the
size and place you left it, maximized or full screen if it was, including after an update
restarts it. If the screen it was on is no longer connected, it opens on one that is, shrunk to
fit. On Linux under Wayland the desktop places windows, so only the size, maximized and full screen
are kept. [More](https://docs.drusite.pranavajk.com/using/install.html#the-window)

**Upgrading:** in any order. Nothing about the server, sync or the formats changed. The server
image and Helm chart are published at 1.1.1 to keep one version everywhere, with no changes.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Agent device | `drusite-agent-<version>-<target>`: Linux (x86_64, arm64), macOS (Apple silicon), Windows; or the image `ghcr.io/pranavajk1/drusite-agent` |
| Server | the image `ghcr.io/pranavajk1/drusite-server`, and the Helm chart `oci://ghcr.io/pranavajk1/charts/drusite` |

Check the files against `SHA256SUMS`.
