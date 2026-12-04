## 1.3.5

**No limit on installed fonts.** An account can install as many font files as it likes; the
40-file cap is gone, so a large family such as one with every weight and italic installs in
full. Each file is still checked, and still up to 10 MB.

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
