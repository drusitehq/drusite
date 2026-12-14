# Fonts

Drusite shows text in your system's own sans-serif font unless you choose another. You can pick a
font for each of three areas, the **interface**, **pages** and **code**, and install fonts of
your own. Both are kept in your account on your Drusite server, so every device you sign in on,
and the web app, shows the same.

Choosing fonts needs a Drusite server: open **Settings → Appearance → Fonts** once you're signed
in.

## Choosing fonts

Each area has its own list:

| Area | What it covers |
|---|---|
| **Interface** | Everything outside a page's content: the sidebar and page list, settings, menus (the `/` menu included, even opened in a page), dialogs, the journal's calendar, and a database's controls: its view tabs, tools, column headers and **New** buttons. |
| **Pages** | Everything in a page: its title, headings, text, lists, tables, a database's title, cells and cards, canvas text, and earlier versions in its history. |
| **Code** | Inline code and code blocks, everywhere. |

The choices for each:

| Choice | Shows |
|---|---|
| **Default** | The interface and pages: your system's sans-serif font (San Francisco on Apple devices, Segoe UI on Windows, Roboto or similar on Android and Linux). Code: your system's monospace font. |
| **System UI** | The font your operating system draws its own interface in. |
| **Serif** | Your system's serif font (New York on Apple devices, Cambria or Georgia elsewhere). |
| **Monospace** | Your system's monospace font. |
| Fonts you installed | Each family you've installed, by name. |

Headings are in the page's font: there's no separate choice for them.

A change shows at once on the device you make it on. Other devices pick it up the next time
they connect, or when you come back to the app after a minute away.

Drusite comes with no fonts of its own and never downloads any: the built-in choices are the
fonts already on your device, so they look a little different on each system.

## Installing fonts

Choose **Install a font…**, beside the **Installed fonts** heading, and pick one or more font files: `.woff2`, `.woff`, `.ttf` or `.otf`,
up to 10 MB each, as many as you like. A font's family is the name the font gives itself, so a
family's regular, bold and italic files show as one choice; install each of them for bold and
italic text to look right. Without them, the browser draws bold and italic from the regular file.

Your server checks every file before it keeps it: what it starts with, its size, and that it
unpacks and its tables can be read. A file that isn't a font, or is damaged, is refused with the
reason. Font collections (`.ttc`) can't be installed; install the fonts in them one by one.

Only install fonts you're allowed to use. Many fonts, such as those under the SIL Open Font
Licence, can be used anywhere; others are licensed per device or per person.

## Your installed fonts

**Installed fonts** says how many families and files you have, and lists each family once, A to Z.
A family of one file shows that file: its style, format and size, and its file name. A family of
several shows how many styles it has and their size together, such as *SF Pro Text · 16 styles ·
34 MB*; choose it to see its files, lightest first, each with its style, format, size and file
name. With six families or more, a filter box above the list finds a family by its name or a
file's.

## Removing a font

**Remove** beside a file deletes it from your account. To remove a whole family, open it and
choose **Remove family…**, then **Remove all *n* files** to confirm. When the last file of a
family goes, text that was shown in it goes back to *Default*.

## Where fonts are kept

- Your choices and your installed fonts are kept on your server with your account, not in a
  workspace: people you share a workspace with see their own fonts, not yours.
- Font files are kept in your server's file storage, sealed with a key of your account's, as your
  AI provider keys are. Your server has to read a font to check it, so fonts aren't end-to-end
  encrypted, even when your workspaces are. A font file says nothing about your notes.
- Each device keeps a copy of the files it uses and your last choices, so text draws in the right
  font straight away and offline. Signing out removes them from the device.
- Deleting your account deletes your fonts' records and your account's key with it, so the files
  left in storage can't be opened, as with a deleted workspace's files.

## From 0.4.3

Drusite 0.4.3 chose fonts for body text, headings and code. Since then:

- the body text's font is the font for **Pages**, now the whole page, headings included;
- the headings' own font is gone: headings follow the page;
- **Interface** starts at *Default*;
- **Code** is as it was.

An app of 0.4.3 signed in to a newer server keeps working: what it calls body text is the pages'
font, and it leaves the interface's alone.
