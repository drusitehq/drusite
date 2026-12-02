# Trademarks

The code is free under the [AGPL](LICENSE); the name is not. "Drusite" and the Drusite logo
([`design/icon`](design/icon)) are trademarks of Pranava, Drusite's maintainer. This policy says
how they may be used, so that anyone who installs something called Drusite gets this project's
code and not someone else's.

It doesn't limit the licence in any way. You may copy, change and share the code as the AGPL
allows; this only covers what you call the result. (Section 7(e) of the AGPL leaves trademarks
out of the licence.)

## Without asking

- **Run it.** Use, self-host and recommend unmodified Drusite under its name, from the official
  releases, images and charts or built from this repository without changes.
- **Redistribute it unmodified**, such as in a Linux distribution or a package manager, under
  its name. Packaging changes needed to build or install it there are fine.
- **Talk about it.** Write, teach or post about Drusite, and link to it.
- **Say where your work comes from.** A fork or a related project may say it is "based on
  Drusite", "a fork of Drusite" or "works with Drusite".

## Not without permission

- **A modified version needs its own name and logo.** That covers forks, rebuilt apps with
  changes, and hosted services running changed code. The name must not be "Drusite" or easily
  confused with it, such as "Drusite Plus" or "Drusyte".
- **No listings under the name.** Don't publish a fork in an app store, or as a container image
  or package, named Drusite.
- **No suggestion of endorsement.** Don't imply this project made, supports or approves
  something it didn't.
- **No domains or accounts** whose name suggests they are this project's.

## For forks

Besides the name and logo, change the app identifier (`app.drusite` in
`crates/drusite-app/tauri.conf.json`), so your app installs beside Drusite instead of over it,
and build with `DRUSITE_RELEASES_REPO` set to your repository, so it checks your releases for
updates. Keep the copyright and licence notices: the AGPL requires them.

## Asking

If you're not sure, or want to use the name in a way this doesn't cover, open an issue. Most
reasonable uses will get a yes.
