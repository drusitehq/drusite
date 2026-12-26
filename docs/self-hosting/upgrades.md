# Upgrading

The server and the apps share one version, `major.minor.patch`.

- **Patch releases** (0.3.0 → 0.3.1) are fixes. Upgrade any time; when one needs the server
  first, its release notes say so.
- **Minor releases** (0.3 → 0.4) add features. **Upgrade the server first, then the apps.** A
  newer app on an older server says which features need the server updated; an older app on a
  newer server keeps working.
- **Major releases** (0.x → 1.0) can change what's stored. Their release notes say what to do.

From 0.1, sync protocol 2 and every sealed format are stable: a format changes only through its
version bytes, and every 0.x app reads what any 0.x app wrote.

## Before you upgrade

1. Read the release notes on the [releases page](https://github.com/drusitehq/drusite/releases).
   The top says what the release brings and anything you must do.
2. [Back up](keys-and-backups.md) the database and the bucket.
3. Check the new version accepts your config, without starting it. With Docker Compose:

   ```bash
   DRUSITE_VERSION=0.14.1 docker compose run --rm drusite check-config
   ```

   Elsewhere, run the new image's `check-config` with the same config and secret files the server
   reads. Unknown keys are errors, so a renamed setting shows here rather than at start-up.

## Upgrading

**Docker Compose**: set the version in `.env` (`DRUSITE_VERSION=0.14.1`), or leave it at `0` for
the newest 0.x, then:

```bash
docker compose pull drusite
docker compose up -d
```

**Helm**:

```bash
helm upgrade drusite oci://ghcr.io/drusitehq/charts/drusite --version 0.14.1 -n drusite -f values.yaml
```

The server applies new database migrations when it starts, before it listens. With several
replicas, the first pod to start runs them while the others wait for the lock. To migrate as a
separate step, set `[database] migrate_on_start = false` and run `drusite-server migrate` with the
new image first.

After the update to 0.14.1, the server goes through every page of the standard workspaces once, to see
which files are on it (it gives a file only to those who can read a page that has it). It does so in
the background, the pages people ask for first: seconds, or a few minutes for tens of thousands of
pages. Until a workspace's are done, a picture or file that isn't on a device yet may take a little
longer to appear there.

## Going back

Migrations only go forward. To go back to an older version, restore the database and bucket
backups you made before upgrading, and run the older image. Whatever the server received after
those backups is lost from it.

## The apps

Desktop apps update themselves from **Settings → About → Check for updates**; phones and Linux
packages are updated as [Check for Updates](../using/updates.md) describes. The web app updates
with the server.

## Releases that need the server first

- **0.9**: the server's email library is past five security advisories, and agents can't change a
  locked page once the server is on 0.9. Apps before 0.9 don't know a page is locked, and can
  still change it, so update every device too.
- **0.8**: apps before 0.8 still ask for and approve new devices, but don't list a request another
  device is checking, or pick a request up again after a restart.
- **0.7.4**: apps before 0.7.4 still transcribe and summarize a meeting at once. Once an updated
  app has opened a meetings database, older apps don't show its Duration and can't set its
  Attendees or Status.
- **0.7.2**: update the server, then every device, so a device approved after your keys were
  replaced reads everything again.

## Upgrading to 0.1 from a 0.1 pre-release

Encrypted workspaces need a 0.1 server and 0.1 apps, so upgrade the server first. Standard
workspaces keep working with older apps on sync protocol 1, so people can update their apps at
their own pace; a release that stops accepting protocol 1 will say so in its notes first.
