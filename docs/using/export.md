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

## Which copy is which

Your notes can be in up to four places. Each is good for something else:

| | What it is | What it's for | What it isn't |
|---|---|---|---|
| **The copy on each device** | Everything in your workspaces, encrypted, in the app's own store | Working offline, and [bringing everything back](sign-in.md#if-your-server-is-lost) if the server is lost | A backup: what you delete on one device is deleted on all |
| **The [Markdown folder](markdown-folder.md)** | One workspace as plain files on a computer, both ways | Other editors, tools and agents; reading your notes without Drusite | Everything: history, colours, who a page is shared with and canvases' drawings aren't in it |
| **An export** | A zip of one workspace, as it was when you made it | Moving to another app, or keeping a dated copy | Up to date |
| **The server's backups** | The whole server | Undoing a disaster, for everyone | In your hands, unless you run the server |

A picture or file is on a device once it has been shown or added there; one a device never opened is
only on the server and on the devices that did.

**Git** goes well with the Markdown folder: put the folder in a repository and commit when you like,
and you have dated copies you can go back to and keep anywhere.
[How to](markdown-folder.md#keeping-the-folder-in-git).

## Other ways out

- The [Markdown folder](markdown-folder.md) keeps a plain-text copy of a workspace on your
  computer all the time.
- Agents can read everything you can, as Markdown.
- Whoever runs your server can back up and restore everything; see
  [backups](../self-hosting/keys-and-backups.md).

To leave a workspace, **Settings → General → Leave workspace**. To delete your account, see
[Signing in and devices](sign-in.md#deleting-your-account).
