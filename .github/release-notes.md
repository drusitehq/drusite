## 1.1.0

**The desktop app on Windows and Linux.** 1.0.0's desktop app couldn't open its notes on Windows
or Linux ("this platform has no store key support yet"). 1.1.0 keeps its keys in the Credential
Manager on Windows and in your desktop's keyring on Linux (GNOME Keyring, KWallet or KeePassXC,
through the Secret Service). 1.0.0 on those computers can't update itself, so download 1.1.0 below
and install it over it. On Linux with no keyring running, the app says what to install.

- Closing "Add a property" on a database row's page no longer hides the page's text until it's
  opened again.
- The MCP tool `update_row` renames a row when given its title column, as `update_page` does.
- [Documentation](https://pranavajk1.github.io/drusite/): installing, using, self-hosting, and the
  configuration and command references.

**Upgrading:** in any order. Nothing about the server, sync or the formats changed. Apps from
before 1.0 still sync standard workspaces on sync protocol 1; a release that stops will say so
first.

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
