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
| iPhone and iPad | Updates come from the App Store, or TestFlight for test builds; the app doesn't check |
| The web app | It updates when your server does |

An update that isn't signed with Drusite's release key is refused.

## Settings

- **Check automatically** (on by default): a few seconds after it starts, every four hours while
  it's open, and when you come back to it after an hour or more, Drusite asks GitHub whether
  there's a newer version. Nothing about you or your notes is sent. When there is one, a notice
  says so, with **Install and restart** (or **Download**, on Android and other installs that
  can't update themselves) and **What's new**; **Update available** stays at the bottom of the
  sidebar until it's installed, even after **Later**. Nothing is downloaded or installed until you
  choose to.
- **Get pre-releases**: alphas, betas and release candidates as well as stable releases. Off by
  default on stable builds. Nothing ever goes back to an older version.

An app installed before 0.10.0 calls itself 1.x (releases were renumbered to 0.x then), so it
sees 0.10.0 and later as older and doesn't offer them. Install the new version over it once, by
hand; your notes stay.

## Your server's version

The app and the server share a version number. If your server is older than the app, some
features say they need the server updated; if it's newer, About suggests updating the app. Ask
whoever runs your server to [upgrade it](../self-hosting/upgrades.md) first when a minor version
comes out.
