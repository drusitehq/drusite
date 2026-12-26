## 0.14.1

**The rest of the security fixes, in the server and every app. Update both: the server first, then
your devices.**

- **Files:** in a standard workspace, a file opens only for those who can read a page it's on. Knowing
  its ID, or putting that in a page of one's own, isn't enough any more, for downloads, transcripts,
  agents and published pages alike.
- **Adding a device:** say on the new device, too, that both show the same code. It then checks whose
  keys it was given. This needs 0.14.1 on both devices and the server.
  [Adding a device](https://docs.drusite.dev/using/encryption.html#adding-a-device).
- **Turning encryption on** gives a file's key only to the pages the file is really on. The app that
  turns it on, and those that encrypt the pages, need 0.14.1.
- **Agents in encrypted workspaces:** a token gets the keys of the workspaces you picked and no others,
  whatever the server says, and undoing what an agent changed undoes exactly that.
- **Conflicts:** the name beside an answer is shown only if the page's history proves that person wrote
  it. Otherwise it says **Someone**.
- **Version history** opens at once on any page, however long its history. It lists 50 versions, and
  **Show more** brings earlier ones.
- **Meetings:** a provider that never answers no longer holds up other people's transcripts and
  summaries.
- **Fixed: the web app stayed blank after signing in,** when it came from the server's image. It opens
  with no network again, too.
- **Fixed: turning encryption on or off could get stuck** while people were writing, or leave a device
  that stopped sending its changes, or say wrongly that the server had turned encryption off.
- **Fixed: files could be missing for others after encryption was turned on or off,** when they were
  still being sent as it began or ended. The device they were added on still had them.
- **Fixed: page icons, covers and the icon library were lost to new devices** once a workspace's
  encryption was turned on.
- **Fixed: why an agent's change couldn't be undone** showed on the page behind Settings, where nobody
  saw it.

**Upgrading:** back up first. Update the server (`ghcr.io/drusitehq/drusite-server:0.14.1`, or
`0.14`, `0` or `latest`), which applies two database migrations when it starts, then every device.
Then check these:

- **Agent tokens for encrypted workspaces, made before this,** stop working when a workspace's key is
  next replaced. Settings → Agents marks them: **Rotate** each, and give the agent the new one.
- **What an agent changed in an encrypted workspace before this** can't be undone from the list any
  more. The page's version history can still restore it.
- **Files right after the update:** the server looks through every page once, so a file that isn't on a
  device yet can take a little longer to open until that's done.
- **Memory:** a server can hold up to four recordings at once while it transcribes, where it held one.

## 0.14.0

**Security fixes, in the server and every app. Update both: the server first, then your devices.**

- **Encrypted workspaces:** your devices no longer take the server's word for what's sealed, with
  which key, or that encryption was turned off. An owner's device has to show it.
  [Encryption](https://docs.drusite.dev/using/encryption.html).
- **Safety codes are new,** and cover all of a person's keys. Compare them again, both with 0.14 or
  later: they don't match older apps' codes, and nobody shows as verified until you do.
- **Access:** publishing, moving, sharing and inviting check every page they touch. Moving a page to
  Private ends the invitations to it that nobody used.
- **Signing in:** the first magic link opened for an address nobody has proven also ends the sign-ins the
  account had before. An invite link limited to email domains needs a verified address.
- **Android:** other apps can't act as a reminder from Drusite any more.
- **Limits:** a formula can be 64 KB long and 200 levels deep, and one that would never end shows an
  error in its cells.
- **Fixed: turning encryption off never finished** in a workspace where two people had written in the
  same page.
- **Fixed: why encryption couldn't be turned on** showed on the page behind Settings, where nobody saw it.

**Upgrading:** back up first. Update the server (`ghcr.io/drusitehq/drusite-server:0.14.0`, or
`0.14`, `0` or `latest`), which applies four database migrations when it starts, then every device.
An older app can't open the notes on a device once 0.14 has. Then check these:

- **Calendars and people's own AI providers at a private address** are now refused every time unless the
  config allows them, also where a public name leads to one (split DNS). Allow them with `reach = "any"`,
  under [`[calendars]`](https://docs.drusite.dev/reference/config.html#calendars-reach) or
  [`[ai.accounts]`](https://docs.drusite.dev/reference/config.html#ai-accounts-reach).
- **A device says an encrypted workspace isn't encrypted on your server, and stops syncing it:** if you
  turned encryption off before 0.14, remove the workspace from that device and open it again.
- **SCIM:** an account your provider deactivated loses the roles its groups gave it.
- **The Markdown folder** no longer follows symbolic links inside it.
- **Android:** reminders set by an older version only open the app.

## 0.13.1

**Fixed: a search field squeezed to half its height over a long list.**

- **Fixed: in the Mac, iPhone and iPad apps, and in Safari, the search field over a long list of
  people was half as tall as it should be,** its text tight against its outline, as over a meeting's
  attendees. The same happened to the field over a relation's pages and under a cell's files, most of
  all on a phone. Now the field keeps its height and the list scrolls.

**Upgrading:** update the apps, and the server (`ghcr.io/drusitehq/drusite-server:0.13.1`, or
`0.13`, `0` or `latest`) for the web app it serves. There are no migrations.

## 0.13.0

**Tags on any page, and properties of every type, with options that are the same on every page that
has them.**

- **Any page can have tags:** pages, databases, their rows, canvases and journal days, as many as you
  like. **Tags**, in the sidebar, lists them all and narrows the pages by as many as you pick; there you
  can rename one, give it a colour, make two into one, or take it off every page. Search takes them
  too, with `#`. In the Markdown folder they're Obsidian's `tags`, and those from an earlier Obsidian
  import become tags by themselves.
  [Tags](https://docs.drusite.dev/using/pages.html#tags).
- **A page's own properties can be of a database's types:** select, multi-select, status, person, files,
  URL, email, phone, and when and by whom the page was made and last edited, beside text, number,
  checkbox and date, which can have a time and an end now.
  [Properties](https://docs.drusite.dev/using/pages.html#properties).
- **A property's options are the same on every page that has it.** Rename an option of "Status" on one
  page and it's renamed on them all. As you name a new property, the ones on other pages that match are
  listed, to take their type and options. Options used only on private pages stay private.
- **Fixed: a page's own property couldn't be changed** once it was there, only removed. Click its value
  to change it, or its name to rename it or change its type.
- **Fixed: adding a property by a name the page already had** wrote over the one that was there.
- **Fixed: scrolling with a menu or a list open left it behind,** away from its button. It follows now,
  and closes when its button is out of sight.
- **Agents** can list and set tags, search by them, and set a page's properties of every type.

**Upgrading:** update the server and the apps, in any order: there are no migrations
(`ghcr.io/drusitehq/drusite-server:0.13.0`, or `0.13`, `0` or `latest`), and nothing in the config has
to change. An app that isn't updated doesn't show tags or the new types of property. **Created by** is
empty on pages made before this release: who made them wasn't noted.

## 0.12.5

**Your devices can bring everything back if the server is lost, and what you change on two devices
while they're apart comes out right, with a side-by-side review where they differ.**

- **A lost server is filled again from your devices.** Sign in to a new, empty or restored server,
  and the workspaces on the device go up: pages, private pages, databases, canvases, the journal and
  the files it has. **Fixed: a device could delete its notes** when the server it connected to didn't
  know them, or when you signed in with an account that isn't in the workspace. **Fixed: an encrypted
  workspace went up readable to a new server;** now it goes up encrypted, or waits for its keys.
  Members, roles and sharing were only on the server, so they don't come back:
  [If your server is lost](https://docs.drusite.dev/using/sign-in.html#if-your-server-is-lost).
- **Signing out of a browser says so first if it has notes the server doesn't,** or can't reach the
  server to check, as signing out deletes the browser's copy.
- **A day of the journal is one entry, whichever devices you write on offline.** There were two, and
  Today showed only one of them. A day that already has two says so: **Compare** shows them side by
  side, and **Bring them together** makes one of them.
- **Two answers to one line are both kept, each on a line of its own,** and the page says so.
  **Review** shows them side by side, with who wrote each, on which device and when: keep one, or
  both. It works in end-to-end encrypted workspaces too. What was typed at the same place used to run
  together ("Energy: 43").
- **A page deleted on one device while another was writing in it comes back,** with what was written,
  and the app says so. It went to the trash without a word. A page deleted forever stays deleted.
- **The Markdown folder can be turned off and on without old text going over newer edits,** refuses
  another workspace's folder unless you say **Use it anyway**, and brings databases back with their
  properties and views. A file with Git's conflict markers is left alone until the merge is finished.
- **Fixed: the cursor jumped to the end of the page** each time a change from another device arrived.
- **Fixed: a page made private while a device was away** stayed stored on that device.
- **Fixed: a page that opened slowly took the focus from Search,** so what you typed went into it.
- **Fixed: in a browser,** version history showed your own devices as someone else's, and new rows had
  no **Created by**. Rows made before this stay without one.
- **Fixed: a new page from a template** lost its formulas and its blocks' colours.

**Upgrading:** update the server first: it applies two database migrations when it starts
(`ghcr.io/drusitehq/drusite-server:0.12.5`, or `0.12`, `0` or `latest`), then every device. Nothing
in the config has to change. Until all your devices are updated, one that isn't can still make an
entry of its own for a day, and doesn't show the note about a line with two answers.

## 0.12.4

**Fixed: links to blocks, and links to pages that were deleted.**

- **Fixed: hovering a link to one block of a page (Copy link to block, ⌘⇧L) showed "Deleted
  page"** even though the page and the block were there: the preview read the block's part of
  the link as part of the page's. Now it shows the page, where it is and its title, and its lines
  from the linked block on. A link to a block that was deleted shows the page's first lines and
  says the block no longer exists.
- **Fixed: after following a link to a block, a search result or an Ask citation, every page
  opened next said "This block no longer exists, so the page opened at its top."** The block
  stayed behind and each page looked for it. Now only the page it's in shows it, once.
- **Fixed: a link to a block of a page in the Trash, or deleted for good, opened the page anyway**:
  a trashed one as an editable "Untitled" page, a deleted one as a blank page "still on its way
  from the server", and a mention of such a page did nothing at all. Now no link or mention opens
  it, and a click says *This page is in the Trash* or *This page was deleted*, as the preview does.

**Upgrading:** update the apps, and the server (`ghcr.io/drusitehq/drusite-server:0.12.4`, or
`0.12`, `0` or `latest`) for the web app it serves. There are no migrations.

## 0.12.3

**Fixed: the meetings database's row under Pages couldn't be lit.**

- **Fixed: clicking the meetings database's row under Pages lit the Meetings row above instead,**
  so that row looked as if it couldn't be selected (0.12.2's fix for two lit rows went too far).
  Now the row you open it from is lit, and only that one: the Meetings row above, or its row under
  Pages. Opened from a search or a link, its row under Pages is lit.

**Upgrading:** update the apps, and the server (`ghcr.io/drusitehq/drusite-server:0.12.3`, or
`0.12`, `0` or `latest`) for the web app it serves. There are no migrations.

## 0.12.2

**A Mac's HDR screenshots show and paste, what's inside a callout or a quote is drawn inside it,
and Markdown an agent writes reads as GitHub shows it.**

- **Fixed: a Mac's HDR screenshots showed as green stripes,** on a page and to an agent's
  `read_file`. With HDR screenshots on, a Mac saves them as 10-bit HEIC, which the decoder read as
  8-bit. The Mac and iPhone apps now show the picture as it is, HDR included; on a Mac or an iPhone
  the JPEG made for other screens and agents comes from the system. On Android and in browsers
  other than Safari such a picture can't be shown yet: it reads "This file isn't available"
  instead of showing stripes.
- **Fixed: pasting a Mac screenshot did nothing** when the Mac takes HDR screenshots, since the
  clipboard then holds only HEIC, which WebKit leaves out of a paste. The Mac app now reads it
  from the clipboard, and it's kept as PNG like any pasted screenshot.
- **What's in a callout is inside its box,** as in Notion and as GitHub shows an alert: blocks
  nested under a callout sit on its background with its text lined up, and a list in it counts
  1, 2, 3 (it was lettered a, b, c, outside the box). A quote's paragraphs and lists are inside its
  bar the same way. A Note, Tip or other kind of callout whose own text is empty goes straight from
  its title to what's in it.
- **Markdown written by hand reads as GitHub shows it,** through the MCP and the Markdown folder:
  an alert with its marker alone on the first line takes the next paragraph as its text (it was an
  empty box over the text), a `> [!toggle]-` alone takes the next line as its title, and a formula
  or picture first stays one. **Fixed: a column's text after `> [!column]` was lost;** it's the
  column's first block now. The MCP's instructions say how quotes, callouts and toggles hold what
  follows them.
- **Fixed: opening Meetings lit two rows in the sidebar,** the Meetings row and the database's own
  row under Pages. Only the Meetings row is lit now, as Journals is.

**Upgrading:** update the server (`ghcr.io/drusitehq/drusite-server:0.12.2`, or `0.12`, `0` or
`latest`) for agents' pictures and Markdown, and the apps for the rest. There are no migrations.

## 0.12.1

**The server image is rebuilt on a newer base, for fixes to the C library (glibc) in it. Nothing
else changes.**

- **The server image takes Debian's glibc 2.41-12+deb13u6,** through a newer distroless base. It
  fixes CVE-2026-136270 (privilege escalation in programs run with elevated rights), and
  CVE-2026-84243, CVE-2026-115819, CVE-2026-121757, CVE-2026-121758, CVE-2026-124024,
  CVE-2026-100290 and CVE-2026-126765 (crashes and memory corruption in character conversion,
  regular expressions, `glob` and `scanf`, and a path read from the `LANGUAGE` variable). The
  server's own code and the web app it serves are unchanged.
- The apps are the same as 0.12.0; they're rebuilt only to carry the new version.

**Upgrading:** pull `ghcr.io/drusitehq/drusite-server:0.12.1` (or `0.12`, `0` or `latest`) and
restart. There are no migrations, and updating the apps is optional.

## 0.12.0

**Every app opens on a splash where the crystals grow out of the rock, pictures paste straight
from the clipboard, HEIC pictures show everywhere, and Settings → Agents is a log you can page
through, search and filter.**

- **A splash screen.** Every app, the web app included, opens on the mark: its rock comes up and
  the five crystals grow out of it, the small ones in front first and the tall one behind them
  last. It lasts about a second and goes once the app has drawn, never cutting the animation
  off. With reduced motion on, the mark stays still.
- **Paste a picture onto a page.** A screenshot or a picture copied in a browser pastes onto a
  page or a canvas as a picture, kept on the device and synced, as in Notion. A picture with no
  name of its own is named for when you pasted it ("Pasted image 2026-12-15 at 15.44.png"), and a
  Mac's TIFF is kept as PNG, so every device can show it.
- **HEIC pictures show everywhere.** A Mac's screenshots and an iPhone's photos are HEIC, which
  only the Mac and iOS apps could show: Android, Windows, Linux and most browsers drew an empty
  block. Every app now shows them, in pages, covers, icons, canvases and gallery cards. The file
  you stored is unchanged, and a download is still the original.
- **Agents can open your pictures.** Through the MCP, `read_file` gives an agent a page's picture
  to look at, HEIC included (as a JPEG), with no need to take over the screen.
- **What agents changed, a page at a time.** Settings → Agents shows 20 changes to a page, newest
  first, under a heading for each day, with **Older** and **Newer**. Search by the words in a
  change or its page's title, and filter by agent, by when (today, the past 7 or 30 days) and by
  whether it can still be undone. Before, it showed only the newest few hundred, all at once.
- **Search and Ask come first in the sidebar,** above Home, since they're reached for from
  anywhere. A phone's tab bar keeps Home first.
- **Fixed: on a phone, a page with pages inside showed its fold arrow instead of its icon** in
  the sidebar. The arrow now sits beside the icon, and icons and titles line up on every row.
- **Fixed: a meeting's page listed every attendee** (since 0.10.0), filling lines with them. It
  shows the first three and "+N" again; click them for all.
- **Fixed: a meeting's summary sometimes came out as the model's raw JSON.** Drusite now reads a
  summary in any of the shapes models give. When the answer has no summary in it, it asks once
  more, and if that fails too, the meeting says so instead of writing the raw answer on the page.
- **Fixed: the meeting reminder's back arrow sat low and to the left in its circle,** and in the
  Mac's font its choices could run past the card's edge.
- **Fixed: "Open to someone…" in Settings → Groups looked like loose text.** It's a bordered
  button now, like the buttons beside it.

**Upgrading:** update the server first (`ghcr.io/drusitehq/drusite-server:0.12.0`, or `0.12`, `0`
or `latest`), then the apps. When it starts, the server adds a column and an index to its record of
agent changes, which takes a moment on a server with a long history. Apps on 0.12 still work
with a 0.11 server: Settings → Agents then pages through the server's newest 200 changes.

## 0.11.3

**A database follows your page font again, blocks move up and down without turning into
columns, the Mac menu bar's Undo works, and the block handle's hint fits in its box.**

- **Fixed: dragging a block up or down by its handle put it in columns.** Since 0.11.0 a block
  dragged straight up or down from its ⋮⋮ landed beside the block it passed, in two columns,
  because the side drop started out in the margin where the handle is. The margin, the bullet or
  checkbox, and the first letters now only move a block between others, even if your hand
  wanders a little. To put two side by side, drop on a block's right edge or a little way into its
  text; an upright line shows when it will.
- **Fixed: a block moved out of a column left an empty column behind,** a thin line beside the
  others with a blank line in it. Moving or deleting the last block in a column now takes the
  column away, and a row left with one column becomes ordinary blocks again, as in Notion.
- **Fixed: Edit → Undo and Redo in the Mac app's menu bar did nothing in a page.** ⌘Z and ⇧⌘Z
  worked; the menu's items didn't. They now do what the keys do wherever you are: a page, a
  canvas, or a text box.
- **Fixed: a database ignored the page font.** Since 0.10.0 a database was drawn wholly in the
  interface's font, so with **Pages** set to Serif (or any font of yours) its title, cells and
  cards stayed sans-serif. They follow the page's font again; its view tabs, tools, column headers
  and **New** buttons stay in the interface's font, as its menus are.
- **Fixed: the hint on a block's + ran out of its box.** Its second line (⌥-click, or Alt-click,
  to add a block above) was drawn past the hint's edge, cut off. Hints now keep to their box: a
  label's lines are the hint's lines, and a long one, such as a button naming a person's email,
  wraps inside it.

**Upgrading:** update the apps. The server is unchanged; its image is
`ghcr.io/drusitehq/drusite-server:0.11.3` (or `0.11`, `0` or `latest`).

## 0.11.2

**Cards move visibly again on a board, and group lists show the groups Drusite uses, not every
group your sign-in provider knows.**

- **Fixed: a board's card being dragged was invisible.** Since 0.11.0 the card that follows the
  pointer was drawn below the window, so a card seemed to vanish and reappear in its new column;
  dragging a property's options had the same fault. It follows the pointer again, held where you
  picked it up. Dragging a card, or drawing a box to tick cards, no longer selects the board's
  text.
- **Fixed: on a phone, a board opened with its first column faded at the left** (its cards' first
  letters cut), a little left of the title. It now opens on that column, whole and in line.
- **Fixed: Settings → Groups listed every group anyone had signed in with.** A directory such as
  Authentik or Entra ID sends each person's groups for every app, so the page filled with groups
  that mean nothing to Drusite. It now lists the groups in use: opened to someone, mapped in a
  workspace, shared with, or named in `admin_groups` or `allowed_groups`. Search by name for any
  other.
- **The same in a page's Share sheet and in Members → Groups.** **Share with a group…** offers the
  groups mapped in the workspace and those of yours in use on the server; **Add group** suggests
  groups as you type instead of opening on the whole list.

**Upgrading:** update the server (`ghcr.io/drusitehq/drusite-server:0.11.2`, or `0.11`, `0` or
`latest`) and the apps.

## 0.11.1

**Approving a device works after the approving device signed in again.**

- **Fixed: a device that had signed out and back in couldn't approve another one.** The dialog
  said the request was "Being checked on" a device with its own name and offered **Check it here
  instead**, which started the request over, round and round, never reaching **The codes match:
  approve**. The app remembered its sign-in from before; it now reads it again after signing in.
  On 0.11.0, quitting and reopening the approving app gets past it.

**Upgrading:** update the apps on the devices that approve others; the server is unchanged
(`ghcr.io/drusitehq/drusite-server:0.11.1`, or `0.11`, `0` or `latest`).

## 0.11.0

**Blocks you can grab, move and style as in Notion, with callouts, formulas and columns; and
roles, members and shared pages that follow your sign-in provider's groups.**

- **A handle and a menu on every block.** Hover a block for **⋮⋮** and **+**: drag ⋮⋮ to move it
  with what's nested under it, or onto another block's side to put the two in columns; click it
  for a searchable menu (Turn into, Colour, Move, Duplicate, Copy link to block, and more for
  to-dos, callouts, formulas, images and columns). Select several blocks with Escape, ⇧↑/⇧↓, ⌘A
  or a box dragged from the margin, then move, indent, copy or delete them together. On a phone,
  **⋮⋮** in the bar above the keyboard opens the menu.
- **Callout kinds:** Note, Tip, Important, Warning and Caution, each coloured and titled
  (`/note` … `/caution`; GitHub's `> [!NOTE]` in Markdown).
- **Formulas** typeset with KaTeX: inline (`$x^2$`, ⌘⇧E) and as a block (`$$`), with an editor
  and a live preview. Published pages show them as MathML.
- **Columns:** two to five side by side, resizable, stacked when the page is too narrow.
- **Text and background colours and text direction** for any block, and **links to a block**
  (⌘⇧L) that open the page at it.
- **Captions** on code blocks and tables.
- **Databases:** a row's handle or right-click opens a menu (Open, Duplicate, **Move…** to the top,
  the end, or before or after a chosen row, Delete). Tick rows with a checkbox, Shift-click or a
  box, then edit a property on all of them, duplicate, move or delete them at once. A property's
  options can be put in any order, and a board's columns follow it.
- **Home** shows Recently edited and Recently viewed in place of Recently visited.
- **Roles from your sign-in provider's groups** (Authentik, Keycloak, Entra ID or any OIDC
  provider): a workspace owner maps a group to a role under Members › Groups, and everyone in it
  has that role, now and as people join or leave. Server admins come from the provider's
  `admin_groups` and choose which groups each owner may map, under Settings › Groups.
  ([Roles from groups](https://docs.drusite.dev/self-hosting/groups.html))
- **SCIM provisioning and back-channel logout.** A provider with `scim = true` pushes accounts and
  groups to Drusite, so a change there reaches every workspace in seconds; deactivating someone
  signs them out everywhere. A provider's back-channel logout signs someone out of every device.
  ([SCIM](https://docs.drusite.dev/self-hosting/scim.html))
- **In an encrypted workspace, a group's new members wait for an owner's approval** before they
  join and get the workspace's key; leaving the group still removes them straight away.
- **Share a page with a group:** a provider's group, or a group the workspace's owners keep
  under Members. Joining or leaving the group gives or takes the page. Guests never get a page
  through a group.
- **Fixed:** sharing a page now checks that it belongs to the workspace the request names.

**Upgrading:** update the server first: it applies new database migrations when it starts
(`ghcr.io/drusitehq/drusite-server:0.11.0`, or `0.11`, `0` or `latest`), then every device.
Nothing in the config has to change. To use groups, add `offline_access` to a provider's `scopes`
and set its `admin_groups` ([Roles from groups](https://docs.drusite.dev/self-hosting/groups.html)).
Apps before 0.11.0 show a page's columns one under another.

## 0.10.0

**Drusite is numbered 0.x until it's stable, and this release brings Home, database views that
work as Notion's, and filters and sorts on a locked database.**

- **Renumbered: every earlier release is now 0.x.** Each 1.M.P release became 0.(M+1).P on its
  same commit: 1.0.0 is 0.1.0, 1.8.3 is 0.9.3, and so on; the 0.1.0 alphas keep their numbers. The
  releases, their files and their notes now say the new numbers, though the apps in them still
  call themselves by the old ones. The promise stays the same: within 0.x, update the server
  first, and every 0.x app reads what any 0.x app wrote.
- **Home.** Drusite opens on a Home screen: recently visited pages, a row to start a page,
  database, task board, canvas, journal entry or meeting, upcoming events once a calendar is
  connected, and the workspace's top-level pages. **Customize** hides and reorders its sections.
  It's the sidebar's first row and the phone's first tab.
- **A New page dialog** in place of the sidebar's create rows: every + that makes a page asks for
  its name, its type and where it goes, so a stray click makes nothing.
- **Database views as Notion's.** Every filter fits its property's type (a person picker with
  "Me" first, a calendar with relative days, a status's groups), with date ranges (*is between*,
  *is within* the past or next week, month or year) and And/Or groups. Text sorts naturally and
  empty values sort last. Rows group by any property, groups hide and collapse, table rows drag
  into order and have a menu to open, duplicate or delete them. Every popover lines up the same
  way and never covers the cell it was opened from.
- **A locked database is still filtered, sorted and searched**, on this screen only: the pills say
  "Only for you", Reset clears them, and the saved view never changes.
- **Phones:** Android's status bar icons and iOS's edges follow Drusite's theme, a sheet no longer
  sits under the Android keyboard, iOS brings the keyboard up for a new text filter, and a locked
  database's Reset stays in sight.

**Upgrading:** this one is done by hand, once, because of the renumbering.
- **Server:** if it runs the `1` or `1.8` image tag, those stay at the old 1.8.3 for good. Move
  it to `0` (or `latest`, or `0.10.0`), as in `DRUSITE_VERSION=0` for Docker Compose, then pull
  and restart (`ghcr.io/drusitehq/drusite-server:0.10.0`, or `0.10`, `0` or `latest`).
- **Every device:** an app that calls itself 1.x sees 0.10.0 as older and won't offer it. Install
  0.10.0 over it from this release (on a Mac, drag it into Applications and replace the old one).
  Your notes and settings stay. From 0.10.0, Check for Updates works as before.
- Apps before 0.10.0 still read a view that uses "this month" or "this year", shown as "is not
  empty".

## 0.9.3

**A database in a page looks as it does on its own page again, and every button that's only an
icon says what it does.**

- **Fixed: a database inside a page had rows and headers twice as tall** as the same database on
  its own page, from 0.9.2. The page's way of laying out text reached into the database, and drew
  the gaps between a cell's parts as line breaks. Every view in a page now matches its own page.
- **Hints on every icon button, as in Notion.** Resting the pointer on a button that's only an
  icon, anywhere in the app, shows what it does in a small dark label, with its shortcut when it
  has one: a database's search, filter, sort and view settings, a cell's **Copy to clipboard**
  (then **Copied**) and **Edit**, the canvas's tools, the sidebar and the top bar. Tabbing to one
  shows it too; a tap on a touch screen doesn't.

**Upgrading:** update every device; the server is unchanged
(`ghcr.io/drusitehq/drusite-server:0.9.3`, or `0.9`, `0` or `latest`).

## 0.9.2

**Database values that are easy to read and edit, columns you can resize, and connecting shapes
on a canvas as in draw.io.**

- **Editing a value opens over its cell,** wherever the table is scrolled, and shows all of what's
  typed as it grows. Escape, Tab or a click elsewhere keeps the change. Select, multi-select and
  status open a list you can search, with the chosen ones as chips (× or Backspace removes one),
  arrow keys and Enter; a status's options are grouped under To-do, In progress and Complete.
  Dates pick a day or a range on a calendar; files upload from the cell; relations list what's
  linked first; worked-out values (formulas, rollups) open to be read in full.
- **Resize columns** by dragging their edge, in databases and in a page's tables; each keeps its
  width. Long values end in "…" at the column's edge, or wrap with **Wrap content** in a column's
  menu. Links, emails and phone numbers in a cell open, with **Copy** and **Edit** beside them.
- **Every property looks right:** chips keep their size, numbers line up on the right, people show
  their names with **+N**, files are links, and the board, list and gallery keep long text to a
  few lines. On phones every view's tab shows.
- **Created by and Last edited by** are people, with the member's name, and show when an agent made
  the change, with an agent's mark. Agents are only there, never in the list of people to pick.
- **Agents read pictures and files** on the pages they can see (`read_file`), without anyone
  sharing their screen.
- **Connecting shapes on a canvas.** A connector dropped on a shape meets it on the side facing the
  other end, and follows as either moves. While you aim, a shape's connection points show on its
  outline, the one in reach lit; an end dropped there stays there. Drag an end's handle to move
  it, or the line to move the connector.
- **The arrows round a selected shape** add the next one: click for a connected copy that way,
  rest on one (or hold it on a touch screen) to pick another shape, drag one to another shape to
  connect them, or to empty space to put a shape there. Alt and an arrow key does it too.
- **Fixed on phones:** the canvas's tools were under the tab bar on iPhone; typing a shape's label
  zoomed the whole app in on iOS; the iPhone's own date wheel covered the date editor's calendar.

**Upgrading:** update the server (`ghcr.io/drusitehq/drusite-server:0.9.2`, or `0.9`, `0` or
`latest`) for agents to read files and be named in Last edited by, and for published canvases to
draw connectors as the app does. Then every device: apps before 0.9.2 draw the new connectors to
the middle of their shapes, and don't show a column's width.

## 0.9.1

**A locked page stays locked in the Markdown folder too.**

- **Fixed: the Markdown folder could change a locked page.** Editing, renaming, moving or deleting
  a locked page's file changed the page, and new files made pages inside it, though the app and
  agents couldn't. Now a locked page takes nothing from its file: the file stays as you left it,
  Settings → Markdown folder says why, and the change comes in once you unlock the page. A deleted
  file is put back. A locked database still takes new rows.
- **Fixed: the wrong button named for agent tokens.** The server's message to an agent without an
  encrypted workspace's key, and the account page, said Settings → Agents → **Make a token**; the
  app's button is **Create token**.

**Upgrading:** update every computer that keeps a Markdown folder. The server only changes the
wording of those messages (`ghcr.io/drusitehq/drusite-server:0.9.1`, or `0.9`, `0` or `latest`),
so update it when it suits you.

## 0.9.0

**Lock a page, choose what opens in the sidebar, Drusite in 18 languages, your own time zone, end
times on dates, and a new form for properties.**

- **Lock a page, database or canvas,** as in Notion: ⋯ → Lock page. A locked page can't be edited
  (its text, title, properties, icon and cover) until it's unlocked, from the **Locked** button in
  the top bar. A locked database keeps its properties and views but still takes new rows. Agents
  can't change a locked page either.
- **Expand in sidebar,** in a page's ⋯ menu: whether opening a page inside it unfolds it in the
  sidebar. Pages inside follow it, new ones too, unless one chooses otherwise.
- **Languages.** Drusite speaks English, Hindi, Bengali, Marathi, Telugu, Tamil, Gujarati, Kannada,
  Malayalam, Punjabi, Odia, Spanish, French, German, Portuguese (Brazil), Japanese, Korean and
  Chinese (Simplified). It starts in your device's language when it has it; choose another under
  Settings → Language & region, which asks before switching. Dates and numbers follow your
  region. What you write is never translated.
- **Time zones.** Drusite follows your device's time zone as you travel, or one you choose under
  Settings → Language & region.
- **Dates have an end time.** The date editor sets a start and an end, each with a date and a time.
- **A new form for properties:** the type list is grouped and searchable, and each type's settings
  have their own sections. Pages can have number properties too.
- **Journal entries keep their day's name.** Changing an entry's Date renames it; it can't be
  renamed by hand.
- **ID properties number the rows that were already there,** oldest first, and fill in rows that
  were missing a number, without renumbering any.
- **Fixed: People properties** list everyone who can open the database, and only them.
- **Fixed: Summarize needed several clicks** after a meeting. It now starts on the first.
- **Fixed: the update notice's ×** stays on the line with its buttons, and a page's icon in the top
  bar sits as far from its title as in the sidebar.
- **Security:** the server's email library (lettre) is past five advisories, among them header and
  SMTP command injection, and a signing library (p521) past a key leak.

**Upgrading:** update the server (`ghcr.io/drusitehq/drusite-server:0.9.0`, or `0.9`, `0` or
`latest`) for the email fixes and so agents respect locks, then every device: an older app doesn't
know a page is locked, and can still change it.

## 0.8.1

**Security fixes in the server image, and page icons that sit level with their titles in the top
bar.**

- **The server image is on a newer base.** The image's operating system had an older OpenSSL with
  13 known vulnerabilities (two rated high), all fixed in this release's base. The server itself
  uses its own TLS (rustls), not the image's OpenSSL, but update the server anyway. From this
  release, an image with a high or critical vulnerability that has a fix isn't published.
- **Fixed: a page's icon sat low in the top bar's path.** An emoji beside a page's name in the
  breadcrumb was a few pixels below the text; it's now centred on it.

**Upgrading:** pull the new server image (`ghcr.io/drusitehq/drusite-server:0.8.1`, or `0.8`, `1`
or `latest`). Nothing changes for the apps beyond the top bar.

## 0.8.0

**Approving a new device can't get lost any more, and Drusite tells you about it: system
notifications, a menu bar and tray, and a reminder before each meeting with Join and
transcribe.**

- **Requests from new devices stay until they're answered.** A request shows on every device that
  can approve it, until it's approved, rejected, cancelled or runs out (now after 30 minutes, not
  10). **Not now** only hides the popup: the request stays under Settings → Security → Requests,
  and a row in the sidebar leads there. Approve and Reject show the device's name, its platform
  and when it asked. A request another device is checking says so, with **Check it here
  instead**.
- **The device asking keeps waiting wherever you are in the app,** with its code in a bar, and
  says how it ended: approved, rejected, cancelled or ran out. After a restart it picks the
  request up again.
- **Notifications.** A new request, and each meeting, comes as a system notification on macOS,
  Windows, Linux, iPhone, iPad and Android; clicking one opens it. In the browser they come while
  the tab is open. Settings → Notifications says what each platform can do: phones get approval
  notifications only while Drusite is open or was just used, since Drusite uses no push service.
- **Meeting reminders, as Notion's.** A few minutes before each meeting (2 by default; change it
  or turn it off in Settings → Notifications), **Join and transcribe** opens the call, opens the
  meeting's notes and starts transcribing. Beside it: **Transcribe only**, **Join only**,
  **Snooze 5 minutes** and **Dismiss**. On a computer it's also a panel at the top of the screen.
  Phones schedule reminders ahead, so they come with Drusite closed.
- **The menu bar and tray.** On a Mac, Windows or Linux computer Drusite can keep running when its
  window is closed, with pending requests and upcoming meetings in its menu, and can open at
  login. Both are in Settings → Notifications.
- **Fixed: a Mac that slept at the wrong moment could be signed out.** A device no longer gets
  signed out when a Mac sleeps between preparing and sending a sign-in refresh. Only a sign-in the
  server has really ended signs a device out.

**Upgrading:** update the server first. Apps before 0.8.0 still ask for and approve requests on a
0.8.0 server, but they don't list a request another device is checking, and don't pick a request
up again after a restart: update every device.

## 0.7.4

**Meetings, redone: Start transcribing on every meeting page, and a summary when you ask for
one.** Also: long names in a table no longer run under the Open button, and the apps now tell
you when there's an update.

- **Start transcribing, on the meeting itself.** Every meeting page, including ones made from a
  calendar event, has **Start transcribing** beside its Summary, Notes and Transcript tabs. It
  records into that page: the page's "…" → **Start transcribing** does too, and only a page that
  isn't a meeting makes a new one. While it records, the tab bar shows the time and a level
  meter, with **Pause**, **Resume** and **Stop**. Each recording goes into the Transcript tab with
  its transcript under it; recording again adds another. **Upload a recording…** (the sliders
  beside the button) transcribes a file into the meeting.
- **Summarize is a button.** Nothing is summarized by itself any more: on the Summary tab,
  **Summarize** writes the summary, decisions and action items from the transcript and your
  notes, and **Regenerate** writes it again (it asks first, since it replaces your edits).
- **Attendees are people now,** with their names and emails from the calendar: the first few and
  **+N** on the page, and all of them, with **Copy all**, in a click. **Duration** is a duration,
  **Status** a status (Not started, Recording, Transcribing, Transcribed, Summarizing, Done,
  Failed), and **Event** a link to the calendar event, with the **Video call** beside it.
  Meetings databases made before 0.7.4 change to these types the first time an updated app opens
  one, values and all.
- **Fixed: a long name in a table ran under the row's Open button.** The name now fades out
  before it, as in Notion, and nothing moves when the button shows.
- **Fixed: the apps never said a new version was out.** They checked once a day, only when they
  started, so an app left open never heard of a release. They now check a few seconds after they
  start, every four hours while open, and when you come back to them; an **Update available**
  notice offers **Install and restart** (or **Download** on Android), and the sidebar keeps saying
  so until it's installed. iPhone and iPad update from the App Store or TestFlight, and no longer
  check GitHub at all.

**Upgrading:** update the server first. Apps before 0.7.4 still transcribe and summarize at once
on a 0.7.4 server. Once an updated app has opened a meetings database, apps before 0.7.4 don't
show its Duration, and can't set its Attendees or Status: update every device.

## 0.7.3

**Nothing hides behind Android's navigation bar any more.** On tablets with a taskbar or the
three-button bar, and on phones in landscape, the app now keeps clear of the system's bars.

- **Fixed: the account button was under the navigation bar on Android tablets.** With three-button
  navigation, or a tablet's taskbar showing, the sidebar's last row (who you're signed in as, and
  whether you're synced) was faded out behind the bar or hidden by it. The sidebar now ends above
  the bar, and its colour runs on underneath it.
- **The same for everything else at the screen's edges:** the end of a page, a canvas's toolbar,
  the Ask panel's question box, Updates, dialogs, menus and messages near the bottom. The Ask panel
  beside a page no longer puts its header under the status bar.
- **Phones in landscape** keep the sidebar, the top bar's buttons and a canvas's controls clear of
  the camera cutout on one side and the navigation bar on the other.
- **It follows the device as it changes:** turning it, switching between gesture and three-button
  navigation, a taskbar shown or hidden, the keyboard opening. With the keyboard up, the formatting
  bar sits right on it.

Android's WebView doesn't always tell a page where its bars are, so the app now passes their sizes
in itself. On iPad the sidebar's last row also keeps clear of the home indicator now; iPhone is
unchanged.
