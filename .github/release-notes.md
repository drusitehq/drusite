## Drusite 1.0

**End-to-end encrypted workspaces.** Each workspace is standard or end-to-end encrypted. In an
encrypted one, only your devices and the people you share with can read it: your server stores
what it can't open. Search, Ask and agents still work, on your devices. Owners can convert a
workspace either way. [What it means for you](https://github.com/pranavajk1/drusite/blob/main/docs/guide/encryption.md) ·
[the security design](https://github.com/pranavajk1/drusite/blob/main/docs/security/e2ee.md).

- Your keys, a 24-word recovery key, and new devices approved with a six-digit code.
- Sharing, private pages and guests in encrypted workspaces, with new keys whenever someone loses access.
- Agent devices: `drusite agent` serves MCP for encrypted workspaces, from wherever your agents run.
- Export a workspace from your device, in Notion's Markdown & CSV layout.
- Delete your account from Settings → Account & sync.

**Upgrading: the server first, then the apps.** Encrypted workspaces need a 1.0 server and 1.0
apps. Standard workspaces keep working with older apps until 1.1.

**From 1.0, the formats are stable.** Sync protocol 2 and every sealed format are 1.0's. A
format changes only through its version bytes, and every 1.x app reads what any 1.x app wrote.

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
