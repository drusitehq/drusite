# Exporting and leaving

**Settings → General → Export** makes a zip, on your device, of every page you can read in the
workspace:

- pages as Markdown;
- databases as CSV, each row also a page;
- files beside the pages that hold them;

laid out as Notion's own *Markdown & CSV* export, so Notion, Drusite and many other tools import
it. A line linking to a page is a link to its file, as Notion writes one, and a mention is a link with
the page's title. It works the same for an [encrypted workspace](encryption.md), since your device makes it.

What isn't exported: version history, and a database's views (Notion's CSV layout has no place
for them either).

## Other ways out

- The [Markdown folder](markdown-folder.md) keeps a plain-text copy of a workspace on your
  computer all the time.
- Agents can read everything you can, as Markdown.
- Whoever runs your server can back up and restore everything; see
  [backups](../self-hosting/keys-and-backups.md).

To leave a workspace, **Settings → General → Leave workspace**. To delete your account, see
[Signing in and devices](sign-in.md#deleting-your-account).
