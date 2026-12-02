## 1.3.2

**Drusite has moved.** The project is now at
[github.com/drusitehq/drusite](https://github.com/drusitehq/drusite), and its documentation at
[docs.drusite.dev](https://docs.drusite.dev). The apps check for updates there, and their links
(About, the release page, the Welcome page a new install makes) lead there. Links to the old
repository still work: GitHub redirects them.

**Server images and the Helm chart** are published to `ghcr.io/drusitehq`. Every earlier release
was copied there with the same digests and signatures, and also stays at `ghcr.io/pranavajk1`.
To move an existing install, change `ghcr.io/pranavajk1` to `ghcr.io/drusitehq` in your Compose
file or Helm values; the chart's default image is now the new one. Releases up to 1.3.1 are signed
as `pranavajk1/drusite`, from 1.3.2 as `drusitehq/drusite`: `docs/self-hosting/releases.md` has a
`cosign verify` command that accepts both.

A Welcome page made by an earlier version keeps its old documentation links; edit them, or delete
the page.

Nothing else changes: no new features, and no database migration.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/drusitehq/drusite-server`, and the Helm chart `oci://ghcr.io/drusitehq/charts/drusite` |

Check the files against `SHA256SUMS`.
