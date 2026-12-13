# Install the apps

Drusite is one app for every platform, plus the same app in a browser. Download it from the
[latest release](https://github.com/drusitehq/drusite/releases/latest). Each file's name has the
version in it; check them against the release's `SHA256SUMS` if you like.

| Platform | File | Updates |
|---|---|---|
| macOS 12.3 or newer (Apple silicon and Intel) | `Drusite-<version>-macos-universal.dmg` | In the app |
| Windows 10 and 11 (x64) | `Drusite-<version>-windows-x64-setup.exe` | In the app |
| Linux, any distribution (x86_64) | `Drusite-<version>-linux-x86_64.AppImage` | In the app |
| Debian, Ubuntu | `drusite_<version>_amd64.deb` | In the app (it asks for your password) |
| Fedora, openSUSE | `drusite-<version>.x86_64.rpm` | In the app (it asks for your password) |
| Arch | `drusite-<version>-x86_64.pkg.tar.zst` | The app links to the new package |
| Android (arm64) | `drusite-<version>-arm64.apk` | The app links to the new APK |
| iPhone and iPad | TestFlight | Through TestFlight |
| Any browser | Your server's address | With your server |

The desktop apps keep the key to their encrypted local copy in the system's key store, for your
user account on that computer only: the Keychain on macOS, the Credential Manager on Windows, and
your desktop's keyring on Linux.

## macOS

Open the `.dmg` and drag Drusite to Applications. Release builds are signed and notarized by
Apple, so it opens like any app. The first time you record a meeting, macOS asks for the
microphone, and, for the computer's sound, Screen & System Audio Recording.

## Windows

Run the `-setup.exe`. The installer isn't code-signed yet, so Windows SmartScreen may say
"Windows protected your PC": choose **More info**, then **Run anyway**. Updates installed from
inside the app don't ask again.

The keys to the app's local copy are in the Credential Manager, under Windows Credentials, as
`workspace.app.drusite.store` and `dpop.app.drusite.device`. Windows encrypts them for your
account and keeps them on this computer. Don't remove them: without them the local copy can't be
read.

## Linux

- **AppImage**: make it executable and run it:

  ```bash
  chmod +x Drusite-*-linux-x86_64.AppImage
  ./Drusite-*-linux-x86_64.AppImage
  ```

- **Debian and Ubuntu**: `sudo apt install ./drusite_*_amd64.deb`
- **Fedora and openSUSE**: `sudo dnf install ./drusite-*.x86_64.rpm` (or `zypper install`)
- **Arch**: `sudo pacman -U drusite-*-x86_64.pkg.tar.zst`

Drusite keeps its keys in your desktop's keyring, through the Secret Service: GNOME Keyring on
GNOME and most other desktops, KWallet on KDE Plasma, or KeePassXC with its Secret Service
integration on. The keyring unlocks when you sign in, and you can see the keys in Passwords and
Keys (Seahorse) or KWalletManager as "Drusite local store key" and "Drusite device key".

If the app says no keyring answered, you're on a desktop or window manager that doesn't start one.
Install GNOME Keyring (`gnome-keyring` on Debian, Ubuntu, Fedora and Arch) and sign out and in
again, or start it yourself in your session:

```bash
gnome-keyring-daemon --start --components=secrets
```

## Android

Download the `.apk` on the phone and open it. Android asks you to allow installs from your
browser (or files app) the first time. Obtainium can follow the GitHub releases and keep it
updated for you. The `.aab` in the release is for Google Play, not for installing by hand.

## iPhone and iPad

iOS builds are published through Apple's TestFlight. There's no file to install from GitHub.

## In a browser

Go to your server's address, such as `https://notes.example.com`, and sign in. The web app is the
full app and keeps an encrypted copy of your notes in the browser, so it works offline too.
A few things only an installed app can do; [the web app](../self-hosting/web-app.md#what-it-leaves-out)
lists them.

## The window

On macOS, Windows and Linux, Drusite opens where you left it: the same size and place, maximized
or full screen if it was. That includes restarting after an update. If the screen it was on is no
longer connected, it opens on one that is, shrunk to fit. It never comes back minimized.

Closing the window leaves Drusite running in the menu bar or the system tray, unless you turn that
off; it can also open at login. See
[Running in the background](notifications.md#running-in-the-background-computers).

The size and place are kept in `window-state.json`, in the app's settings folder:

| Platform | Folder |
|---|---|
| macOS | `~/Library/Application Support/app.drusite` |
| Windows | `%APPDATA%\app.drusite` |
| Linux | `~/.config/app.drusite` |

Delete the file to start at the default size again. On Linux under Wayland, the desktop decides
where windows go, so its place isn't kept; its size, maximized and full screen are.

## First start

Drusite opens straight into a workspace on the device, which works without a server, on a
**Welcome to Drusite** page: a short quick start, with links to these docs. It's an ordinary
page, so change it, move it or send it to the trash; once it's gone, it doesn't come back. After
that, Drusite opens on [Home](pages.md#home).

To keep your notes in sync with your other devices, sign in: **Settings → Account & sync**, give
the **Server address** (from whoever runs it), and sign in. The pages you already made, the
Welcome page among them, become a workspace in your account. See
[Signing in and devices](sign-in.md).

Don't have a server? [Run one in ten minutes](../self-hosting/quick-start.md).
