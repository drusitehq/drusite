# Releases and update channels

Every release is published on [GitHub](https://github.com/drusitehq/drusite/releases) with the
apps for every platform, `SHA256SUMS`, and the server image and Helm chart at
the same version.

## Stable releases and pre-releases

- A **release** is what Check for Updates offers everyone. Its image is tagged with its version
  and moves `0.13`, `0` and `latest` to it.
- A **pre-release** (an alpha, beta or release candidate, such as `0.11.0-beta.1`) is offered only
  to people who turn on **Get pre-releases** in Settings → About. Its image gets only its own tag,
  so `0` and `latest` never move to a pre-release.

| To run | Use the tag |
|---|---|
| Every 0.x release as you restart or pull | `0` |
| Every patch of 0.13 | `0.13` |
| Exactly one version, upgraded when you choose | `0.13.1` (or pin a digest) |
| A pre-release | its own version, such as `0.11.0-beta.1` |

`latest` follows the newest release across major versions; prefer `0`.

## In the apps

**Settings → About** shows the app's version, the channel (Stable or Pre-releases), and the
server's version, with whether they match.

- **Check automatically** (on by default): when it starts, every four hours while it's open, and
  when it's come back to, the app asks GitHub whether there's a newer version. Nothing about the
  person or their notes is sent. Off, it never contacts GitHub unless someone presses **Check for
  updates**. iPhone and iPad update from the App Store or TestFlight, and don't check GitHub.
- **Get pre-releases**: off by default on stable builds, on by default on pre-release builds. It
  never offers an older version than the one running.

What happens on each platform is in [Check for Updates](../using/updates.md). A fork that ships
its own builds points its apps at its own releases with the build-time variable
`DRUSITE_RELEASES_REPO` (default `drusitehq/drusite`).

## Verifying what you run

Check downloaded files against the release's `SHA256SUMS`:

```bash
sha256sum --ignore-missing -c SHA256SUMS
```

The desktop apps check every in-app update's signature against the key built into them, and
refuse anything else.

Before a release's image is tagged, Trivy scans it: an image with a high or critical vulnerability
that has a fix isn't published, and neither is its chart.

The images and the chart are signed with cosign by the workflow that built them, and carry an SBOM
and build provenance:

```bash
cosign verify ghcr.io/drusitehq/drusite-server:0 \
  --certificate-identity-regexp '^https://github.com/(drusitehq|pranavajk1)/drusite/\.github/workflows/image\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

The same works for `ghcr.io/drusitehq/charts/drusite`. The repository was `pranavajk1/drusite` until
0.4.1, so the signatures of those releases name it; the pattern accepts both. Their images and
charts are also still at `ghcr.io/pranavajk1`, unchanged, for installs that name it.

## How releases are made

By merging a release pull request that changes the version; nothing is built on anyone's own
machine. [Releasing](../releasing.md) has the details.
