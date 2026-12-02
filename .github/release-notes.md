## 1.3.1

**Ready for the project's move.** Drusite's repository is moving to the `drusitehq` organisation
on GitHub. After the move, GitHub lists each release's page and files there, and apps up to 1.3.0
open release links only at the old address: **View release**, and the update buttons on Android
and Arch, would do nothing. From 1.3.1 the apps open them at either address. The desktop updater
keeps working either way.

Update to 1.3.1 before the move, on every device, so that the next release's links open. Nothing
else changes: no new features, no change to your notes, and the server needs no upgrade (it may
stay at 1.3.0).

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/pranavajk1/drusite-server`, and the Helm chart `oci://ghcr.io/pranavajk1/charts/drusite` |

Check the files against `SHA256SUMS`.
