## 1.4.1

**Agents on this computer** are listed with a **Connect an agent…** button, as AI providers are;
the form to connect one opens only from it, and closes once the agent is connected or on Cancel.

**Installed fonts** are listed one row per family, such as *SF Pro Text · 16 styles · 34 MB*, that
opens into its files, each with Remove, and **Remove family…**. **Install a font…** sits by the
heading, and a filter shows once there are six families or more.

**Fixed:**
- On iPhone, the `@` menu keeps the line being typed above the keyboard's bar, and shows page titles whole.
- Page titles and descriptions wrap at any width instead of being cut off, on narrow tablets and the iPhone Duo too.
- On Android, Settings and the editor stay below the status bar when the keyboard opens, and the formatting bar shows above the keyboard again.
- On iPhone, the top bar and Settings stay in view when the keyboard opens near the bottom of the screen.
- The top bar's "⋯" keeps clear of the status bar's icons on the iPhone Duo, on both screens.
- On Android 17 and later, an AI provider on your own network (`http://10.0.2.2`, a server at home) works: Drusite asks for the local network permission it needs, instead of timing out.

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
