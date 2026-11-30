# Check for Updates

**Settings → About** shows this app's version, its channel (Stable or Pre-releases), and your
server's version, with whether they match. **Check for updates** asks GitHub for the newest
release.

| Platform | What happens |
|---|---|
| macOS, Windows, Linux AppImage | **Install and restart**: the app downloads the update, checks its signature against the key built into it, installs it and restarts |
| Debian and Ubuntu (`.deb`), Fedora and openSUSE (`.rpm`) | The same, asking for your password to install |
| Arch | The app links to the new package; install it with `sudo pacman -U` |
| Android | **Download** opens the new APK; Android installs it. Obtainium can do this for you. |
| iPhone and iPad | Updates come through TestFlight |
| The web app | It updates when your server does |

An update that isn't signed with Drusite's release key is refused.

## Settings

- **Check automatically** (on by default): once a day, Drusite asks GitHub whether there's a newer
  version. Nothing about you or your notes is sent. When there is one, a notice says so; nothing
  is downloaded or installed until you choose to.
- **Get pre-releases**: alphas, betas and release candidates as well as stable releases. Off by
  default on stable builds. Nothing ever goes back to an older version.

## Your server's version

The app and the server share a version number. If your server is older than the app, some
features say they need the server updated; if it's newer, About suggests updating the app. Ask
whoever runs your server to [upgrade it](../self-hosting/upgrades.md) first when a minor version
comes out.
