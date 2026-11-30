# Install the apps

Drusite is one app for every platform, plus the same app in a browser. Download it from the
[latest release](https://github.com/pranavajk1/drusite/releases/latest). Each file's name has the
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

> **Windows and Linux in 1.0.0.** The desktop app keeps the key to its encrypted local copy in the
> system's key store. 1.0.0 has that only for macOS, iOS and Android: on Windows and Linux the app
> can't open its notes, and says "this platform has no store key support yet". Use
> [the web app](#in-a-browser) on those computers until a release adds it.

## macOS

Open the `.dmg` and drag Drusite to Applications. Release builds are signed and notarized by
Apple, so it opens like any app. The first time you record a meeting, macOS asks for the
microphone, and, for the computer's sound, Screen & System Audio Recording.

## Windows

Run the `-setup.exe`. The installer isn't code-signed yet, so Windows SmartScreen may say
"Windows protected your PC": choose **More info**, then **Run anyway**. Updates installed from
inside the app don't ask again.

## Linux

- **AppImage**: make it executable and run it:

  ```bash
  chmod +x Drusite-*-linux-x86_64.AppImage
  ./Drusite-*-linux-x86_64.AppImage
  ```

- **Debian and Ubuntu**: `sudo apt install ./drusite_*_amd64.deb`
- **Fedora and openSUSE**: `sudo dnf install ./drusite-*.x86_64.rpm` (or `zypper install`)
- **Arch**: `sudo pacman -U drusite-*-x86_64.pkg.tar.zst`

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

## First start

Drusite opens straight into a workspace on the device, which works without a server. To keep
your notes in sync with your other devices, sign in: **Settings → Account & sync**, give the
**Server address** (from whoever runs it), and sign in. The pages you already made become a
workspace in your account. See [Signing in and devices](sign-in.md).

Don't have a server? [Run one in ten minutes](../self-hosting/quick-start.md).
