# Drusite design standard

This is how Drusite looks and behaves, on every platform: macOS, Windows, Linux, iOS, Android and the
browser build. New screens follow it. When a change needs something this document doesn't cover, add it
here in the same change.

The code is the other half of the standard:

| What | Where |
|---|---|
| Tokens (every raw value) | `ui/src/styles/tokens.css` |
| Element defaults | `ui/src/styles/base.css` |
| Controls | `ui/src/styles/controls.css`, `ui/src/lib/ui/` |
| App frame | `ui/src/styles/shell.css` |
| Page, editor, journal | `ui/src/styles/page.css`, `editor.css`, `journal.css` |
| Modals, search, toasts, menus | `ui/src/styles/overlays.css` |
| Settings | `ui/src/styles/settings.css` |
| Ask your notes | `ui/src/styles/ask.css` |
| Meeting notes | `ui/src/styles/meeting.css` |
| Share to web | `ui/src/styles/share.css` |
| Published pages (served by the server) | `crates/drusite-server/assets/publish.css` |
| Databases (views, cells, their editors) | `ui/src/styles/database.css` |
| Version history | `ui/src/styles/history.css` |
| Updates & analytics, the views chart | `ui/src/styles/updates.css` |
| Icons | `ui/src/lib/icons/icons.ts` (Lucide, ISC) |
| Server pages (sign-in, consent) | `crates/drusite-server/assets/signin.css` |

## 1. Principles

Drusite takes **Notion's design language**: a quiet, near-monochrome tool that gets out of the way
of the writing.

1. **Content first.** The page is plain: black-on-white text in a centred column. Chrome is grey and
   small, and much of it appears only on hover.
2. **One accent, used sparingly.** Amethyst violet marks the primary action, the current selection,
   focus and links between pages. Nothing else is coloured, apart from mood and status.
3. **Hover reveals, touch shows.** On a desktop, row actions, chevrons and remove buttons appear on
   hover. On a touch screen, where there is no hover, they're always visible and at least 36 px.
4. **Custom controls, native behaviour.** Selects, switches, checkboxes and menus are drawn by the app,
   but they keep the keyboard behaviour of the native ones.
5. **One app, three shapes.** Desktop, tablet and phone use the same components. Phones follow the
   Notion iOS and Android apps (top bar, bottom tab bar, sheets, full-screen settings), rather than
   squeezing the desktop layout.

### What we take from Notion, and what we don't

We take the **language**: the proportions, the spacing rhythm, the hover-reveal pattern, the left-nav
settings modal, the slash menu, ⌘K search, the dark toast with Undo, and the bottom tab bar on phones.

We **don't take Notion's assets**. The repository is public, so there are no Notion fonts, icons,
illustrations, colours copied by value, or CSS. The type is the system font stack, the icons are
Lucide, and every token in `tokens.css` was chosen for Drusite. The neutrals carry a faint violet
tint where Notion's are warm.

### Where Drusite departs from Notion

| Notion | Drusite | Why |
|---|---|---|
| Blue accent (`#2383e2`-ish) | **Amethyst** `#6d45e0` (light), `#7a56ea` (dark) | From the app icon's crystal bed (`design/icon/`). A note app's accent should be its own. |
| Warm grey neutrals | Neutrals with a faint violet tint (`#f8f7fa` sidebar) | They sit next to the amethyst without clashing. |
| Inter-like custom font on some surfaces | **System font stack only** | Zero bundle cost, native rendering on every OS, and no font licence to track. |
| Page icons and covers | No covers. User emoji stay only where they're content: the callout's icon. | Covers are a feature Drusite doesn't have. Don't add UI for them. |
| Workspace switcher with account items | The **workspace switcher** at the top of the sidebar lists workspaces, New workspace and Workspace settings only. The foot of the sidebar is the **account menu**: who and where, Settings, Trash, sign in or out. | Notion mixes account items into its switcher, which makes them easy to miss; Drusite keeps the account's in one menu and the workspaces' in another. |
| Grey mood-less journal | **Mood colours** (`--mood-1`…`--mood-5`) and Lucide faces | The journal is a Drusite feature. Mood is the only other colour scale. |
| Sync is invisible | **Sync status** is always on screen: a dot in the top bar and at the foot of the sidebar | Drusite is local-first and self-hosted, so whether a device is synced matters. |
| Settings mixes workspace and account | Settings groups: Account, Notes, Connections | Drusite's settings are mostly this device's and the account's. |

## 2. Colour

Every colour is a token. **Never write a hex value in a component or a stylesheet other than
`tokens.css`.** The exceptions are the toast (always dark) and the Markdown-select chevron (a data URL
can't read a variable).

| Token | Light | Dark | Use |
|---|---|---|---|
| `--bg` | `#ffffff` | `#1b1a1f` | Page background |
| `--bg-sidebar` | `#f8f7fa` | `#212026` | Sidebar, settings nav |
| `--bg-elevated` | `#ffffff` | `#26252c` | Popovers, modals, sheets |
| `--bg-subtle` | `#f4f3f6` | `#27262d` | Code, callouts, input fills |
| `--bg-hover` | violet-black at 5.5% | white at 6% | Hover on any row or button |
| `--bg-active` | violet-black at 9% | white at 10% | Pressed; the current row |
| `--text` | `#2b2930` | `#e8e6ed` | Body text, titles |
| `--text-2` | `#6f6c78` | `#a19eaa` | Secondary text: sidebar rows, descriptions, meta |
| `--text-3` | `#a29fab` | `#6f6c78` | Tertiary: placeholders, section labels, icons at rest |
| `--border` / `--border-strong` / `--divider` | | | Hairlines. Prefer `box-shadow: inset 0 0 0 1px` to `border`, so nothing shifts. |
| `--accent` | `#6d45e0` | `#7a56ea` | Primary buttons, switches, checked boxes, today in the calendar |
| `--accent-text` | `#6339d6` | `#b39cfa` | Accent as text: links to pages, the selected option's tick |
| `--accent-soft`, `--accent-soft-2` | | | Search highlights, the revealed-block flash, the avatar |
| `--focus` | accent at 45% | accent at 55% | The focus ring |
| `--danger`, `--danger-soft` | | | Delete forever, Sign out, errors |
| `--success`, `--warning` | | | The sync dot (online / connecting, offline) |
| `--mood-1` … `--mood-5` | red → green | muted | Mood only |

**Contrast** (WCAG 2.2, against `--bg` unless noted):

| Pair | Light | Dark |
|---|---|---|
| `--text` | 14.4:1 | 14.0:1 |
| `--text-2` | 5.1:1 (4.8:1 on `--bg-sidebar`) | 6.6:1 |
| `--accent-text` | 6.8:1 | 7.5:1 |
| White on `--accent` (primary buttons) | 5.9:1 | 4.8:1 |
| `--accent` against `--bg` (switches, checked boxes) | 5.9:1 | 3.6:1 |
| `--text-3` | 2.6:1 | 3.4:1 |

`--text-2` passes AA for body text. `--text-3` doesn't, so it's only for placeholders, decorative
icons and section labels that something else also conveys. Don't use it for sentences. The dark accent
is darker than the light-on-dark violet you might expect, so white button labels keep 4.5:1.

**Theme.** Light by default, dark when the system is dark. Settings → Appearance can override that per
device: "Use system setting", "Light" or "Dark", stored in `localStorage["drusite.theme"]` and applied as
`<html data-theme>` before the first paint (`ui/src/core/theme.ts`). `<meta name="theme-color">` follows
it, so the phone's status bar matches.

## 3. Type

The system stack: `ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI Variable Text", "Segoe
UI", system-ui, Roboto, …`, and `ui-monospace, "SF Mono", Menlo, Consolas, …` for code. That gives SF
Pro on Apple, Segoe UI Variable on Windows 11, Roboto on Android, and Cantarell or Noto on Linux. No web
fonts are shipped.

| Token | Size | Use |
|---|---|---|
| `--text-title` | 40 px, 700, line height 1.2, −0.01em | Page title (30 px on phones) |
| `--text-h1/h2/h3` | 1.875 / 1.5 / 1.25 em, 600 | Headings in the page |
| `--text-base` | 16 px, line height 1.6 | Page body |
| `--text-xl` | 22 px, 600 | Settings section titles |
| `--text-lg` | 18 px | Modal titles, the search input |
| `--text-md` | 14 px (16 on touch) | All UI: sidebar, menus, buttons, settings rows |
| `--text-sm` | 13 px (14 on touch) | Descriptions, meta lines |
| `--text-xs` | 12 px, 500 | Section labels ("Pages", "Basic blocks"), shortcuts |

Weights are 400, 500 (UI labels, sidebar rows), 600 (headings, titles in UI) and 700 (page title only).
On touch screens every input is at least 16 px, or iOS zooms in when it gets the focus.

## 4. Space, size and radius

A **4 px scale**: `--space-1` 4, `-2` 8, `-3` 12, `-4` 16, `-5` 20, `-6` 24, `-8` 32, `-10` 40, `-12`
48, `-16` 64, `-24` 96, plus `--space-0` 2 for hairline gaps.

| Token | Value | Use |
|---|---|---|
| `--row` | 28 px (40 on touch) | Sidebar rows, menu items, small buttons, inline selects |
| `--control` | 32 px (44 on touch) | Inputs and buttons |
| `--sidebar-width` | 248 px | Desktop sidebar, by default; it can be dragged from 200 to 480 px |
| `--ask-width` | 400 px | The Ask panel beside the page |
| `--page-width` | 720 px | The text column |
| `--page-pad` | 96 px (16 on phones) | Side padding around the column |
| `--topbar` | 44 px | Top bar |
| `--inset-top` / `-right` / `-bottom` / `-left` | the system's room at each edge | Status bar, navigation bar or taskbar, cutout, home indicator: the larger of `env(safe-area-inset-*)` and what the Android app passes in (`core/insets.ts`) |
| `--safe-top` | top inset, + 12 px when there is one | Room above the wide layout's top bar and sidebar |
| `--tabbar` | 56 px + safe area | Phone tab bar |

**Radius:** `--radius-xs` 3 (inline code), `-sm` 6 (rows, buttons, inputs), `-md` 8 (cards, callouts,
code blocks), `-lg` 12 (popovers, modals), `-xl` 16 (phone sheets), `-full` (pills, dots, the switch).

**Icons:** 16 px in UI rows, 14 px in tight hover buttons, 18 to 20 px in the phone top bar and toolbar,
22 px in the tab bar, 28 px in empty states.

## 5. Elevation, motion, layers

| Token | Use |
|---|---|
| `--shadow-sm` | Phone settings groups, a property form: one step above the page |
| `--shadow-md` | Popovers and menus |
| `--shadow-lg` | Modals, sheets, the toast, the open phone drawer |

In dark mode shadows barely show, so each one carries a 1 px white-alpha ring.

**Motion** is short and only confirms what happened:

| Token | Value | Use |
|---|---|---|
| `--dur-fast` | 90 ms | Hover and press colour |
| `--dur` | 150 ms | Popovers in (scale 0.97 → 1, fade), the chevron rotating, the switch |
| `--dur-slow` | 240 ms | Modals, sheets from the bottom, the drawer, the toast |
| `--ease-out` | `cubic-bezier(0.2, 0.8, 0.2, 1)` | Anything entering |

`prefers-reduced-motion: reduce` sets all three durations to 0.

**Layers** (`--z-*`): sticky top bar 10, tab bar 20, drawer 30, phone toolbar 35, modal 40, popover 50,
toast 60. Popovers are portalled to `<body>` (`ui/src/lib/ui/floating.ts`), so no transformed or
scrolling parent clips them.

## 6. Icons

**Lucide** (ISC licence, compatible with AGPL-3.0-or-later; the notice is in
`ui/src/lib/icons/LICENSE-lucide`). Only the icons we use are inlined, as path data in
`ui/src/lib/icons/icons.ts`. That's about 70 icons, 12 kB before gzip, and no runtime dependency. To add
an icon, add its name to the list in that file (regenerate it from `lucide-static`, or copy the
`<svg>` body from lucide.dev), then use `<Icon name="…" />` in Svelte or `iconSvg("…")` in plain DOM
code (the editor's node views).

All icons are drawn with a 1.75 stroke, round caps and `currentColor`. They're always `aria-hidden`:
the button that holds one carries the label.

**No emoji in the UI.** Emoji are content: a callout's icon (💡 by default) is the user's, and it stays.
Moods use Lucide faces (angry, frown, meh, smile, laugh) in the mood colours.

| Where | Icon |
|---|---|
| Search | `search` |
| Today | `calendar-days` |
| Journals (the sidebar's row: the journal's calendar and views) | `notebook-tabs` |
| The Journal page in the tree, where entries are saved | `book-open` |
| A journal entry | `calendar-days` |
| A page / a page with subpages | `file` / `file-text` |
| Settings / Trash | `settings` / `trash-2` |
| Language & region (Settings) | `languages` |
| New page (tab bar) / add | `square-pen` / `plus` |
| Row menu / page actions | `ellipsis` |
| Fold, expand | `chevron-right`, turned 90° when open |
| Sidebar | `panel-left` (phone: `menu`) |
| Restore | `rotate-ccw` |
| Ask your notes | `sparkles` |
| Saved chats / a chat | `history` / `message-square-text` |
| Version history / a named version | `file-clock` / `bookmark` |
| Updates & analytics / the views chart | `activity` / `chart-column` |
| Page outline | `table-of-contents` |
| A workspace / members / a private page | `building-2` / `users` / `lock` |
| Ask (send) / stop | `arrow-up` / `square` |
| Meetings, record a meeting | `mic` |
| Record / upload a recording | `circle-dot` / `upload` |
| A meeting's tabs: Summary, Notes, Transcript | `list`, `square-pen`, `text-quote` |
| Sync off | `cloud-off` |
| Published to web, Share | `globe` |
| A page's password | `lock` |

## 7. Components and surfaces

### 7.1 Controls (`ui/src/lib/ui/`, `controls.css`)

| Component | Variants and states |
|---|---|
| `.btn` | default (hairline), `.primary` (accent fill), `.ghost` (no fill), `.danger`, `.danger.solid`, `.small`. Hover is `--bg-hover`, pressed is `--bg-active`, disabled is 45% opacity. |
| `.icon-btn` | Square, `--row` sized, `--text-3` at rest. On hover, `--bg-hover` and `--text-2`. Always has `aria-label`. |
| `.input` | Filled `--bg-subtle` with a hairline. On focus: `--bg`, an accent hairline and a 3 px `--focus` ring. |
| `Select.svelte` | A button and a listbox popover. Inline (quiet, in rows) or `boxed` (in forms). Keys: ↑ ↓ Home End, Enter or Space to pick, Esc (back to the button), and type a letter to jump. The selected option shows a tick. An option can carry a colour's swatch: a 14 px square of its `--tag-*`, radius 3, with a hairline. Disabled, its value stays readable and the chevron goes. For a long list, `search` puts a search field over it (as the model menu's): typing filters by every word, ↑ ↓ Enter pick, the list is 360 px with its right edge on the button's, the chosen one centred when it opens, and a bottom sheet on phones. |
| `PickList.svelte` | A listbox opened from a button that's already there (a property's type): 260 px, rows of a 16 px `--text-2` icon and the name, under groups' names (`.menu-label`), the current one ticked. Over 8 rows it has a search box at the top that takes the focus and filters as it's typed into. Keys as a select's; Esc closes it alone and puts the focus back. On phones it's a sheet from the bottom (radius 16, at most 70 vh) over a dimmed backdrop, the list focused rather than the box, so no keyboard comes up over it. |
| `Switch.svelte` | `role="switch"`, 32×18 (44×26 on touch). The accent means on. |
| `.checkbox` | 16 px, 3 px radius. Checked: an accent fill with a white tick. |
| `Menu.svelte` | A popover of `menuitem`s with an icon, label and optional shortcut, and `.danger` for destructive items. A switch row (`checked`: Lock page, Expand in sidebar) is a `menuitemcheckbox` with the switch drawn at its end; choosing it keeps the menu open so the switch is seen to move. It opens with nothing lit, as native menus do; the pointer lights an item, Down lights the first and Up the last. Arrow keys move, Enter runs the lit item, Esc closes and returns focus to the button. |
| `Modal.svelte` | On desktop, a centred card (`sm` 400, `md` 480, `lg` 1040×760, `palette` 640). On phones, a bottom sheet with a grabber (`phone="sheet"`) or the full screen (`phone="full"`). Esc or the backdrop closes it, and focus goes back to where it was. |
| Toast | Dark pill at the bottom centre (above the tab bar on phones). Icon, message, one action. 6 s. |
| Empty state | `.empty`: a 28 px `--text-3` icon and one line of `--text-2`. |

### 7.2 Frame (`App.svelte`, `shell.css`)

- **Sidebar**, 248 px, `--bg-sidebar`, hairline on the right. From top to bottom:
  - the **workspace switcher** (`lib/workspaces/Switcher.svelte`): the workspace's mark (its emoji, or
    its initial on `--accent-soft-2`, radius 5) and name with `chevrons-up-down`, a 28 px quiet
    button; it opens a menu of the workspaces (the open one ticked, a role after one you don't own,
    ⌘⇧1 to 9 as hints), then New workspace and Workspace settings. Beside it, a "close sidebar" button
    (⌘\\ toggles it);
  - Search (⌘K), Ask (⌘J), Today, and Journals once there is a journal;
  - one row is lit at a time, the most specific place: Journals on its screen, Today on today's
    entry, and otherwise the open page in the tree;
  - a "Pages" label, with + on hover;
  - the page tree and "New page";
  - the **account button**, pinned to the foot above a hairline: avatar (the email's initial on
    `--accent-soft-2`, or a person icon when signed out), the email (or "Not signed in"), the sync
    dot and a chevrons-up-down. It opens the **account menu** above it, at least as wide: a header
    with a 32 px avatar, the email, the sync dot and status, and the server, a line, then Settings (⌘,) and
    Trash, a line, and Sign out (or "Sign in to sync", which opens Settings at Account). The same
    button and menu are at the foot of the phone drawer.
- **Resizing**: the sidebar's right edge (6 px, `col-resize`) shows a 2 px `--border-strong` line on
  hover. Dragging it sets the width (200 to 480 px, kept per device); a drag stops at the narrowest and
  never closes the sidebar. A click without a drag closes it, as in Notion. With the focus on the edge, ← and →
  step 16 px. Closing and opening animate the column unless reduced motion is on. When closed, the
  top bar shows an "open sidebar" button.
- **Tree rows** are 28 px. Indent is 16 px per level. The page icon becomes a chevron on hover when the
  page has subpages. "…" (Page options: Add a page inside, Move to Trash) and + appear on hover. The
  current page is `--bg-active` with `--text`. While dragging, a drop shows an accent line before or
  after a row, or an accent outline inside it.
- **Top bar**, 44 px, sticky. It holds the breadcrumb (ancestors, then the current page, each one a
  button; a page's icon is the sidebar's 16 px, 8 px before its title), the sync status (dot and
  label), and "…" (Page actions). A locked page has a quiet "Locked" button (`lock`) after its
  title, which unlocks it (the icon alone on phones).
- **Expand in sidebar**: opening a page unfolds its ancestors' rows, except under a page whose
  "Expand in sidebar" is off (its own choice, else the nearest above it, else on). Then the
  outermost folded ancestor's row is the one lit. The switch is in the page's "…" and the row's
  "…", on pages with pages inside.
- **Lock page / database / canvas**: a switch in the page's "…" (not for viewers). A locked page's
  title is read-only, the editor isn't editable (folding still works), properties show without
  their editors, and the icon, cover and description offers go. A locked database hides Add a
  view and the property +, and disables Filter, Sort, View settings and its column headers; rows
  still come. A locked canvas is the read-only board.
- **No pages**: when the last page goes to the trash, nothing is open. The page area shows the empty
  state ("No pages yet", a `file-text` icon) with New page (primary) and Today, centred between the
  bars; the top bar keeps only the sync status and Ask. Only a new install opens on a page: the Welcome page, made once, in its first workspace.

### 7.3 Page (`PageEditor.svelte`, `Properties.svelte`, `page.css`)

- The column is 720 px, with 64 px above the title (24 on phones).
- The title is 40/700, its placeholder "Untitled" in `--text-3`.
- **Properties** are rows 34 px tall: a 160 px name column (type icon and name in `--text-2`), then the
  value, with remove (×) on hover. The icons are a database's for the same types (`type`, `hash`,
  `square-check`, `calendar`). "Add a property" is a quiet `--text-3` row, lit while its form is
  open. The form is a database property's (§7.11), as a popover under the row (a sheet on phones):
  the type's icon and the name, the Type row (Text, Number, Checkbox, Date: a type list without
  groups or search), a **Value** section (a field, or a checkbox for Checkbox), then Cancel and
  Add. Esc or a click outside cancels; Enter adds.
- **Journal entries** show the full date (when the title isn't the date) and the mood picker: five
  36 px round buttons, grey at rest, filled with the mood colour when picked.

### 7.4 Editor (`editor/`, `editor.css`)

- Blocks have 3 px vertical padding and a 26 px indent step. Headings are 600.
- Bullets are 6 px dots: filled, then hollow, then square as the indent goes in. Numbers are tabular,
  right-aligned, with the period.
- To-dos use `.checkbox`. Done items are `--text-3` and struck through.
- Toggles use a `chevron-right` that rotates. Callouts are `--bg-subtle`, radius 8, with the user's
  emoji. Quotes have a 3 px bar in `--text`. Code is mono 13.5 on `--bg-subtle`, radius 8.
- Inline code has a hairline box and `--code-text`. Links to other pages are `--accent-text` with a
  tinted underline.
- **Slash menu** (`editor/slash.ts`): `/` at the start of a block or after a space opens it. It's a
  280 px popover of 30 px rows (a plain 18 px icon, the label, and the Markdown shortcut on the
  right), at most 340 px tall so most of the page stays in view, with a pinned "Close menu · esc"
  row. It opens below the line being typed, or above it when there's no room, and never covers that
  line: if neither side fits, the list gets shorter and scrolls. It follows the line as the page
  scrolls or the keyboard moves. Until something is typed, "Type to filter" shows in `--text-3`
  after the `/`. Typing filters it; ↑ ↓ Enter Tab Esc work. On a block with text, the choice goes in
  a new block below.
- **Placeholders**: "Write something, or press / for blocks" on an empty page. The empty block the
  cursor is in shows "Press / for blocks", or "Heading", "List", "To-do", "Toggle" or "Quote" for
  its kind.
- **Filter block**: a hairline card. The head shows a filter icon and a summary, with "Edit filter".
  The form is a `--bg-subtle` panel of `.input`s and styled native selects (`.select-native`), since
  the editor's node views are plain DOM.
- **Attachments**: images at radius 6. Files are a hairline card with a paperclip, the name and size.
- **Page outline** (`lib/Outline.svelte`, `editor/outline.ts`): on a page with three or more
  headings, a column of 2 px dashes by the right edge of the page area, 24 px under the top bar:
  16, 12 and 8 px wide for H1 to H3, `--text-3`, the heading you're reading `--text` and 2 px longer,
  headings in a folded toggle or a hidden meeting tab at half opacity. Hover or focus opens a
  240 px card (`--bg-elevated`, `--shadow-md`, radius 12, at most 70 vh) of the headings, indented
  12 px a level, the current one `--accent-text`, folded ones `--text-3` with a `chevron-right`,
  a hidden meeting tab's under its name. A click scrolls there and flashes the heading, unfolding
  or switching tabs first. It needs 48 px clear beside the column; without it (and on phones) the
  page's "…" has Outline (`table-of-contents`), a sheet of the same list. Settings → Appearance →
  Show page outline turns it off on the device.
- **Block handles** (drag to reorder, the ⋮⋮ menu) aren't drawn, because Drusite has no block
  reordering yet. When it does, they go 24 px left of the block, appear on hover, and are `--text-3`.

### 7.5 Journals (`JournalViews.svelte`, `journal.css`)

- **Journals** is a screen of its own, not a page: the title "Journals", then the calendar, On this
  day and Mood over time. The breadcrumb reads "Journals"; there's no Share or page menu. Back
  returns to what was open before. The **Journal** in the tree, where entries are saved, is a
  database (a calendar and an "All entries" table) and opens as one.
- **The Journal database**: Date and Mood columns, which the journal finds by their fixed IDs
  (`date`, `mood`) and which can't be deleted; any other column can be added. An entry's title is its
  day's ("Tuesday, 8 December 2026"), kept by the core: the title field is read-only (its tooltip
  says why), the table's title cell opens the entry instead of editing it, and a new Date renames
  it. A template in the journal takes any name. Unlike other
  databases, its rows are listed under it in the tree. An entry's page shows its date and the mood
  picker, then the database's other columns.
- **Calendar**: round day cells up to 40 px. Today is filled with the accent. A day with an entry is
  600 weight with a hairline ring. Mood days are tinted with their mood at 28%. Above it: the month, then Today
  (back to this month), previous and next.
- **On this day**: rows with the entry's title, "n years ago" below it, and its mood face.
- **Mood over time**: an accent line at 60%, dots in mood colours, and mood faces on the axis. The
  range is a Select.

### 7.6 Search, trash, toasts

- **Search (⌘K)**: a 640 px palette, 12 vh from the top. It has an 18 px input with a search icon,
  then results: icon, title, "· Parent", and a snippet with highlights in `--accent-soft-2`. A footer
  shows the keys. On phones it fills the screen, with a Cancel button.
- **Trash**: a modal. Rows have an icon, title and meta, and restore and delete-forever icon buttons.
  The footer holds a count and "Empty trash", and confirms inline.

### 7.7 Settings (`Settings.svelte`, `settings.css`)

- **Desktop**: a 1040×760 modal. On the left, a 232 px nav on `--bg-sidebar`, with groups **Account**
  (Account & sync, Security, Notifications, Appearance, Language & region), **Workspace** (General, Members), **Notes** (Journal, Markdown folder,
  Import) and **Connections** (AI, Agents). Members needs the server; signed out it's the empty state
  "Sign in to a Drusite server to share … with other people." The section page is on the right: a 22/600 title, a one-line description, then **groups**.
  - A group has a 16/500 title over a hairline.
  - A **row** is a label (14/500) and description (13, `--text-2`) on the left, with the control on
    the right: a quiet Select, a Switch or a button.
  - Forms that open inside a section (a provider, an agent) are a `.form-card`.
- **Language & region** (`languages` icon), after Appearance: groups by subject. **Language**
  first: a quiet Select with a search field, "Use system setting (हिन्दी)" then each language in
  its own name with English's after it ("தமிழ் (Tamil)"); choosing one opens the app again in it
  (`ui/src/lib/i18n/`, kept per device in `localStorage["drusite.language"]`). Then **Time zone**. "Set time zone automatically" (a Switch, on by default:
  the device's zone, followed as it moves), then "Time zone", a quiet Select with a search field
  over ~400 zones, each "(UTC+05:30) Kolkata, Asia", west to east, up to 340 px wide (a line of
  its own on phones). While automatic it's disabled and shows the device's zone: the value stays
  `--text-2`, only the chevron goes. Turning automatic off keeps the zone in use until another is
  picked. Kept per device in `localStorage["drusite.timeZone"]` (`ui/src/core/time.ts`):
  absent for automatic, or an IANA name. Every time shown from an instant goes through that
  module; calendar dates (`YYYY-MM-DD`) and date-times typed without a zone are never shifted.
- **AI** (`Ai.svelte`): Default models (Chat, Summaries, Transcription, each a boxed model menu;
  Extra instructions for summaries; Search by meaning, read-only), Your server (its providers and
  models, "Set in the server's config"), and Your providers: each row names where it's kept
  (Account or This device) and "N models shown", which opens its models: a checkbox to show each in
  Ask, a select for what it's for, a search over 10, Refresh list and Add a model by ID. The form
  checks the address as it's typed, says what's wrong in `--danger` with the fix as a link, and
  warns about plain http over the internet.
- **Phones**: full screen, as a list of sections in iOS-style inset groups (uppercase 12 px labels,
  48 px rows, chevrons). Each section opens as a page with a back chevron and a centred title.
- Settings opens from ⌘, or the account menu (at the list on phones), and at Account & sync from the
  top bar's sync status or "Sign in to sync".
- Markdown folder and Import appear only where the core supports them (desktops).
- **About** (`About.svelte`, group **Drusite**): the app's version and channel, the server's
  address and version (and, in `--warning`, when it's older or newer than the app), **Check for
  updates** with the result under it, the release's first lines of notes in a `--bg-subtle` box,
  then **Install and restart** (desktops), **Download** (Android, a `.deb`) or the release page
  (iOS). Two switches: Check automatically and Get pre-releases. On the web, only the versions.
  An update found by the daily check is a toast, "Drusite 1.0.1 is available", with View.

### 7.9 Ask your notes (`Ask.svelte`, `ask.css`)

- **Where**: it depends on where it was opened, and desktops and the browser behave the same.
  - From the page's own top-bar button (`sparkles`, "Ask about this page"), as in AFFiNE: a right
    panel beside the page (`RightPanel.svelte`, the container for any later panel), 400 px to start,
    `--bg` with a hairline on its left, the full height of the window. Its left edge drags (or takes
    ←/→) to resize it, 300 to 720 px, never leaving the page under 360 px, and the width is kept. It
    stays open per device, and asks about the open page.
  - From the sidebar's "Ask" row or ⌘J: over the page at the right (`--bg-elevated`, `--shadow-lg`),
    asking all the notes. Its `maximize-2` button fills the page beside the sidebar for long chats
    (the chat keeps to 760 px), and `minimize-2` shrinks it back. A citation shrinks it so the page shows.
  - On phones, both fill the screen, from the top bar's button or the tab bar's "Ask" tab, with no
    resizing or expanding.
- **Head**: 44 px: the chat's title (or "Ask your notes"), then Chats (`history`, pressed while the list
  shows), New chat, expand or shrink (floating only) and Close. Esc closes the panel when it has the
  focus, or nothing does.
- **About this page**: opened beside a page, a chip in the question box names it (`file-text`, the
  title, an × that asks all the notes instead; "Ask this page" puts it back). Questions then keep to
  that page and the pages inside it; journal entries stay out unless Settings lets them in. Moving
  to another page moves the chip with it. Servers too old for this show no chip.
- **Messages**: questions are `--bg-subtle` bubbles at the right, radius 12. Answers are plain text at
  the left, line height 1.6, in a safe Markdown subset (paragraphs, lists, bold, italic, code): never
  HTML, images or live links, since an answer can quote any page. Until the first words, a spinning
  `loader-circle` says "Searching your notes…", then "Writing…".
- **Citations**: `[n]` becomes an 18 px accent-soft pill with the number (22 px on touch). Under a
  finished answer, the cited sources are hairline chips: the number, a `file-text` icon and the page
  title. Either opens the page at that block, which flashes as a search hit does. On phones the panel
  gives way to the page. A source whose page is gone is grey and does nothing.
- **Question box**: a raised card pinned at the bottom (`--bg-elevated`, `--shadow-sm`, radius 12): a
  growing textarea (16 px on phones) on its own row, a line plus equal padding tall so the placeholder
  sits centred; under it a bar with the page chip, the **model menu**, and a round accent send
  button, which becomes Stop while an answer streams. Enter asks, Shift+Enter adds a line.
- **Model menu** (`lib/ai/ModelMenu.svelte`): a quiet 28 px pill naming the model, with a chevron.
  It opens a 320 px list above it (a bottom sheet on phones): every chat model this person can use,
  grouped by provider, each group's head saying where it runs (Server, Account, This device), the
  default marked "Default", the one in use checked. A search box once there are more than 8. At
  the foot, Make “…” the default and Manage models…. A chat keeps its model; a new one starts with
  the default. When the model asked for can't answer, a `--text-2` line with `info` above the
  answer says which one did. Under each answer, its model in `--text-3` (on hover on desktops,
  always on touch screens).
- **No models**: "No AI models yet", what's missing, and Add a provider (opens Settings › AI).
- **Empty and unavailable**: a 28 px `sparkles`, a 600-weight line and `--text-2` lines below: where
  answers come from ("Answers come from your pages."), whether journal entries are in ("Change" opens
  Settings › Journal), and whether the server searches only words. When Ask can't work (not signed
  in, no chat model on the server, search off) it says why and what to do.
- **Saved chats**: rows like the sidebar's (`message-square-text`, title, a short time on the right,
  "…" on hover with Rename and Delete). Rename edits in place; Delete confirms inline.
- **Settings › Journal** has the switch "Ask your notes reads the journal", off by default, which
  syncs with the account.

### 7.10 Share to web (`Share.svelte`, `share.css`)

- **Where**: a quiet "Share" text button in the top bar, left of Ask, as in Notion. It turns
  `--accent-text` with a `globe` when the page is published. It opens a 380 px popover under the
  button, right edges lined up. On phones the button is hidden: "Share to web" in the page actions
  ("…") opens the same content as a bottom sheet. Esc, or a click outside, closes the popover and
  puts the focus back on the button.
- **Head row**: a 32 px round `globe` (`--bg-subtle`, `--accent-soft` with `--accent-text` when on),
  "Publish to web" with one line below it, and the Switch. Only editors and owners get a working
  switch; a viewer sees why not.
- **Published**: the link in a read-only mono `.input` (focus selects it) beside a primary small
  "Copy link", which says "Copied" with a tick for 2 s. Then the options, each a 44 px row with a
  label, a `--text-2` line and a Switch, all off until turned on: Include subpages, Search engines,
  Link expires (a date input appears: the last day the link works), Password (a password input
  and Save; once set, "Password set" with a `lock` and Change).
- **Foot**: "New link" (ghost, `refresh-cw`), which confirms inline ("The current link will stop
  working"), and "Unpublish" (ghost, danger).
- **Problems** (offline, not signed in, a refusal from the server) show as one `--bg-subtle` line
  with an `info` icon; the last known state stays visible beneath.
- **The tree** marks a published page with a 12 px `globe` in `--text-3` after its title.

### Published pages (`publish.css`, served by `drusite-server`)

The reader's side follows §7.3 and §7.4 with no JavaScript: the same 720 px column, title, block
styles, light and dark from the system, 16 px side padding on phones. A shared page with subpages
gets a sticky 44 px bar with the breadcrumb, and a "Pages inside" list under the page. Toggles are
`<details>`, to-dos are disabled checkboxes, code is highlighted with token colours that keep 4.5:1
on `--bg-subtle`. The password form and "Page not found" are the server-page card of §7.8.
### 7.11 Databases (`lib/database/`, `database.css`)

- **Where**: a full-page database shows its views under its title, using the window's width, with no
  document of its own. An inline one sits in a page as a block (slash menu: Database, Task board),
  under its title as a button that opens it. A row's page shows its properties under its title.
- **Bar**: the views as tabs (layout icon and name; the current one underlined in `--text`), + to add
  one; then Filter, Sort (accent when set), view settings, and a small primary **New**.
- **Table**: 34 px rows of hairline cells; headers are `--text-2` with the type icon, and open the
  property's form. The title cell shows **Open** on hover (always on touch). Numbers are tabular and
  right-aligned. Groups are sections with the group's chip and count.
- **Board**: columns 260 px on `--bg-subtle`, radius 8, headed by the group's chip and count; cards
  are `--bg` with `--shadow-sm`, the title 500 and the shown properties below. Cards drag by pointer
  (a press and hold on touch, so a swipe still scrolls): a ghost follows, the column under it gets an
  accent outline, and the card lands before the card under the pointer.
- **Calendar**: a month of days, Monday first, other months' days on `--bg-sidebar`, today's number
  on the accent; rows are small cards that drag between days (keeping their time and length). A
  row with a time has it under its title in `--text-xs` `--text-2`: `10:30 → 11:05 AM` on a day it
  starts and ends, the start alone on the first of several days, `→ 11:05 AM` on the last.
- **List and gallery**: rows with the shown properties at the right; cards in a grid, 220 px wide.
- **Chips**: options are 20 px chips on `--tag-<colour>` (ten colours, chosen for Drusite); status chips
  are pills with a dot. People are an initial on `--accent-soft-2` and the name.
- **Editing**: a cell edits in a popover by it (a sheet on phones): a field; a searchable list of
  options where Enter makes a new one; a date with an optional end and time; people; the related
  database's rows. A property's form has its name, type, and what the type needs; a formula is
  checked as it's typed ("Gives a number", or the error in `--danger`).
- **People** (`PeopleList.svelte`, `people.ts`), as Notion's person picker: the property's name and
  count with Copy, a search field, the people chosen (24 px initial, name, email in `--text-3`,
  × on hover), then "People with access" (`--text-xs`, `--text-3`): everyone who can open the
  database, listed before anything is typed, you first marked "(you)", guests "· Guest", the rest
  by name. Typing filters by name or email; ↑ ↓ light a row (`--bg-hover`, the pointer lights
  the same one), Enter or a click picks it. The list is the server's: the workspace's members when
  every member has the database, otherwise the people it's shared with, viewers included; nobody
  can be made up, and "No one with access matches “…”" says so. People already in a cell who
  have lost access stay there and can be removed, but aren't offered. Without a server to ask
  (signed out, a workspace only on this device, offline before the first answer) it offers you
  and the people already in the database, and an email typed in becomes "Add ada@…". The answer
  is kept for the session, so the list opens at once and offline. Rows are 40 px, 44 px in the
  phone sheet, whose field is 16 px.
- **A date** (`CellEditor.svelte`, `dates.ts`): a grid of a Start row and, with an end, an End
  row, each a `--text-2` label, the day and (with a time) the time, so the end's fields sit under
  the start's; then a hairline and two Switch rows, End date and Include time; then Clear and
  Done. 280 px, 340 with a time; on phones a sheet whose fields are 16 px and 44 px tall. Include
  time gives a date 9:00 AM; a new end is an hour after a timed start, or the start's day. Moving
  the start moves the end with it, keeping the length; an end typed before the start turns the
  fields' hairlines `--danger`, says "The end is before the start." and isn't saved. Turning the
  time off drops both times; turning the end off drops the end.
- **Dates show** as the core writes them: `December 9, 2026`, `December 9, 2026 10:30 AM`, a range
  with ` → ` between its ends, and a range within one day naming the day once:
  `December 9, 2026 10:30 AM → 11:05 AM`. The same text in a cell, on cards and on the row's page.
- **A property's form** (`PropertyForm.svelte`, its top in `PropertyHead.svelte`) opens from a
  column's header or "Add a property", as a popover (320 px; 360 for a status, 380 for a formula)
  or, on phones, a sheet. From the top, all on the 8 px padding, texts at 8 px in from the edges:
  - **Head**: the type's icon in a `--control` square (hairline, `--text-2`, `--bg-hover` when
    hovered or open) beside the name's field, which has the focus. The square opens the type list;
    a database's title, whose type is fixed, shows the icon alone.
  - **Type**: a `--row` setting row: "Type" in `--text-2` in a 112 px column, then a quiet select
    filling the rest (the type's icon, its name, a chevron at the edge). It opens the **type list**
    (`PickList.svelte`): Basic (Text … Phone), Advanced (Formula, Relation, Rollup) and Automatic
    (Created time … ID), in `util.ts` `KINDS`' order, each with its icon, the current one ticked.
  - **The type's settings**, a section under a hairline running to the card's edges, named in
    `.menu-label` type: **Format** (Show as), **Options** (a row each: the colour as a swatch
    select, the name's field, a status's group in a 120 px column, remove; then "Add an option" as a
    quiet row with `plus`), **Relation** (Related to, Limit, "Show on the other database too" with a
    Switch, and its name there), **Rollup** (Relation, Property, Calculate, or why it can't yet),
    **Formula** (a four-line mono field, checked as it's typed, "Gives a number" or the error in
    `--danger`, then the properties as chips that go in where the cursor is), **ID** (Prefix). Other
    types have none. Every setting is a row of the same shape: its name in the 112 px column, its
    control filling the rest.
  - **Delete property**, for a property that's there: a `.menu-item.danger` row with `trash-2`,
    under a hairline. It confirms inline: "Its values go from every row too." and a solid danger
    "Delete property".
  - **Foot**, under a hairline, pinned while the rest scrolls: Cancel (ghost) and Add or Save
    (primary), at the right. Enter in a field adds or saves; Esc or a click outside cancels. Esc
    with the type list or a setting's select open closes only that.
- **View settings**: tabs for Layout, Properties (shown ones in order, hidden ones greyed), Filter
  (conditions joined by "and"), Sort and Group.
- **Phones** (Notion mobile's shapes): the board shows one column at a time (82 vw) and snaps between
  them; the table scrolls sideways with the title column held; popovers are sheets.

### 7.12 Meeting notes (`lib/meeting/`, `meeting.css`)

- **Where**: the sidebar's Meetings row (`mic`, with a + on hover for a new one), a page's "…" ›
  Record a meeting, and the slash menu's Meeting notes, which links the new meeting where it was
  typed. Meetings are rows of a Meetings database, with Date, Attendees, Duration and Status.
- **Starting**: a small sheet (a bottom sheet on phones). The first time on a device, "Before you
  record" says to tell everyone and where the audio goes, with Got it. Then Record (primary) and
  Upload a file side by side, Transcribe with and Summarise with (boxed model menus: both from this
  device, or both from the server and account), Language (Detect or one), and one `--text-2` line
  naming where the audio and the transcript are sent. In the desktop apps, a row "Also record the
  computer's sound" with a switch, and a `--text-2` line under it ("For calls on headphones…"). In
  a phone's browser, a `--text-2` line says recording stops if you switch apps.
- **The bar** over a meeting's page, the page's width, `--bg-subtle` with a hairline, radius 12:
  while recording, a pulsing red dot, the time (tabular figures), an 80 px level meter in
  `--accent`, Pause or Resume, Stop (primary) and a discard button; after 30 s of silence, "No
  sound from (microphone). Check it isn't muted." After a phone call on iOS, "Paused for a call."
  beside Resume. A problem that didn't stop the recording (the computer's sound not allowed) shows
  in the same `--text-2` place. Otherwise the row's Status with a spinner and
  Stop, or, failed, the reason on `--danger-soft` with Try again and Choose another model. Nothing
  once it's done.
- **Recording elsewhere**: a quiet pill in the top bar, "● Recording 12:04", back to the meeting.
  The apps record natively (the screen can lock, the window can hide); on Android the system
  notification reads "Recording meeting · 12:04" with Stop.
- **A recording left unfinished** (the app stopped while recording): when the app opens, a toast
  at the bottom, "A recording from 14:05 (32 min) wasn't finished." with Transcribe it and Delete
  as toast actions. It wraps rather than cutting the sentence off, and waits until it's answered.
- **The page**: three tabs as 32 px pills (40 px on touch), the one shown `--bg-subtle` with a
  hairline. Each tab's blocks sit flush under it; the others are hidden. A time in the transcript
  (`code`) plays the recording from there; recordings show as an audio player with the file's name.

### 7.13 Version history (`lib/history/`, `history.css`)

- **Where**: the page's "…" › Version history (not for viewers). A `lg` modal; full screen on
  phones, where the list comes first and a version opens over it with a back chevron.
- **List** (280 px, `--bg-sidebar`): "Version history" in `--text-xs` `--text-3` over the page's
  title, then Group by (a quiet Select: Every change, 1 minute, 10 minutes (default), 1 hour,
  1 day, kept per device) and Only named (a Switch). Rows: a named version's name at 500, the
  time ("Today at 09:14", "19 Sep at 12:02"), a "Current version" chip on the newest, and who
  (a 16 px initial on `--accent-soft-2` and a `--text-sm` line: "Created by You", "Sam · MacBook,
  iPhone", "You restored the version from …"). The selected row is `--bg-active`; a `bookmark`
  shows on hover (always on touch) to name it, accent when named.
- **The version**: a 44 px head (its time and chip, Compare with current, Restore this version
  as a small primary button, disabled with a reason on the current one), then the page as it
  was: title, changed fields as old (struck, `--danger-soft`) then new (`--accent-soft`), and
  blocks with inserted text on `--accent-soft` and deleted text struck in `--text-2` on
  `--danger-soft`. A changed block has a 2 px `--accent` bar in the left margin (`--danger` for
  a removed one). A pill at the bottom centre: "3 / 14 changes" with previous and next (⌥↑ ⌥↓).
- **Restore** confirms in a raised card in the version pane, then closes and toasts "Restored
  the version from …" with Undo.

### 7.14 Updates & analytics (`lib/updates/`, `updates.css`)

- **Where**: the page's "…" › Updates & analytics. The right panel (Ask's place, its width), full
  screen on phones. Two tabs, Updates and Analytics, the last chosen kept per device.
- **Updates**: This page (from its history at the 10-minute window) or All pages (the server's
  feed). An entry: a 24 px initial, "**You** edited **Title**", a `--text-xs` time and who, and
  up to three changes on `--bg-subtle` (inserted text on `--accent-soft`), "View n more" and a
  `file-clock` button to Version history.
- **Analytics**: "Views (n total)" with a range Select (7, 28, 90 days, 12 months); a bar chart,
  one bar per day (per week over a year), bars at most 24 px, 4 px rounded tops, square at the
  baseline, a hairline axis, ticks in `--text-3`; members' views in `--chart-1`, the public link's
  stacked above with a 2 px gap in `--chart-2`, a legend when there are both, a tooltip on hover
  or tap, and a hidden table with the numbers. Then Viewers (owners and editors only), with
  Show your view history as a row and Select, and Editors: Created by, Recently edited by. A page
  only the person can reach says "these are your own views".
- **Chart colours** (`--chart-1`, `--chart-2` in `tokens.css`): the accent and an aqua, each mode
  its own steps, checked with the dataviz validator (colour-blind separation, lightness band,
  normal-vision floor). They're for charts only.

### 7.15 Private pages and sharing a page

- **Sidebar**: once any page isn't for everyone (or in a guest's workspace), "Pages" becomes
  three sections: **Workspace** (with +), **Private** and **Shared with me**, each only when it
  has pages. A restricted page's top row shows a 12 px `lock` in `--text-3` after its title.
- **On the page**: above the title, a `--text-sm` `--text-2` line with a `lock`: "Only you can
  see this page" or "Shared with some people", and a ghost Share.
- **Share**: signed in to a server, the popover has two tabs, **Invite** (first) and **Publish**
  (as §7.10). Invite: an email field, a boxed Can edit / Can view Select and a small primary
  Invite; "Everyone in Work" as a row with a `users` circle and a Select (Can edit, Can view, No
  access); then each person (initial, name, "· Guest", email, their access as a Select, a
  `user-x` remove). A guest's link shows once, in a mono field with Copy.
- **The page menu**: Move to Private (`lock`) on a workspace page, Move to Workspace (`users`) on
  a restricted one, for members who can edit, signed in.

### 7.16 Canvas (`lib/canvas/`, `canvas.css`)

- **The board** fills the page area under the title (22/600), on `--bg` with a 24 px dot grid in
  `--border-strong`. Shapes are drawn on a `<canvas>`; their text is DOM over it, in `--font`.
- **Colours are palette names**: strokes and text in `--ink-<name>`, notes and light fills in
  `--tag-<name>` (the option colours). Nine: default, gray, red, orange, yellow, green, blue,
  purple, pink. Notes start yellow. Never a hex value in a document.
- **Toolbar**: bottom centre, `--bg-elevated`, `--shadow-md`, radius 12, 36 px tools (on `--accent-soft`
  with `--accent-text` when chosen). Zoom, undo and the board's "…" sit top right in the same
  style. **Style bar**: above the selection (below it when there's no room), the same surface:
  colour swatches (22 px circles), fill, stroke width and dash, text size, connector route and
  arrowheads, "…".
- **Selection**: a 1.5 px `--accent` outline 4 px out, 9 px square handles (16 px on touch) on
  `--bg-elevated` with an `--accent` border, a round rotation handle above. Snapping guides are
  1 px pink.
- **Frames**: `--bg` with a `--border-strong` hairline, radius 6, their name above in 13/500
  `--text-2`.
- **Page cards**: `--bg-elevated`, radius 10, the page's icon and title (15/600) and its first
  lines in 13 `--text-2`, faded out at the bottom. "No access" in `--text-3` with a lock.
- **Phones**: a bottom bar of 44 px tools padded by the safe area; the style bar sits above it.
- **A canvas in a page**: a bordered box (`--border`, radius 8) with the board fitted in it, read
  only; Open and the frame choice appear on hover (always on touch); its bottom edge drags its
  height (200 to 1200 px).
- **History** draws a version's board with added shapes outlined in `--accent`, changed ones in
  `--warning`, and deleted ones at 40% with a `--danger` outline.

### 7.8 Server pages

Sign-in, account, agent consent, joining a workspace (`/join/<token>`: the workspace, who
invited you and the role, then Join, or Sign in to join) and errors are served by
`drusite-server` without the app. They use the
same tokens, trimmed, in `assets/signin.css`. A 26 rem card sits on `--bg-sidebar`, with a gem mark on
the icon's gradient, 40 px inputs and buttons, and an accent primary. On phones the card fills the
screen.

## 8. Layout and breakpoints

| Range | Shape |
|---|---|
| > 700 px (desktop, tablet landscape, iPad) | Sidebar and page. The sidebar can be put away (⌘\\). Settings is a modal. |
| ≤ 720 px | Journal views stack into one column. |
| ≤ 700 px (phones, narrow windows) | **Top bar**: menu, page title, sync dot, "…". **Tab bar**: Pages, Today, Search, New page. The sidebar is a drawer from the left (86 vw, max 320). Modals are bottom sheets. Settings and Search are full screen. Page padding is 16 px. |
| `pointer: coarse` | Rows 40 px, controls 44 px, UI text 16 px. Hover-only controls are always visible. The formatting toolbar shows above the keyboard while editing, and the tab bar steps aside. |

Every fixed bar pads by `--inset-*`, never `env(safe-area-inset-*)` directly: Android's WebView
doesn't always report its bars as safe areas, so the app passes their sizes in from
`WindowInsetsCompat` (`MainActivity.kt`) as they change. Anything that reaches an edge of the
window keeps clear of it, in the wide layout too: the sidebar ends above a tablet's taskbar (its
colour running on underneath), the page and the Ask panel likewise, and menus are placed inside
the insets (`lib/ui/floating.ts`). A bar keeps its own margin inside a side inset rather than
reaching only up to it. The wide layout's top bar and sidebar pad by `--safe-top`,
12 px more than the top inset when there is one, so the top bar's buttons never touch the status
icons. The phone toolbar follows the keyboard through
`visualViewport` (iOS) and window resizes (Android).

**Phone toolbar** (Notion mobile's): + (types `/` and opens the block menu) | heading, bulleted list,
to-do, bold, italic, outdent, indent | undo, redo | hide keyboard. Its buttons are 44×40 and act on
`pointerdown`, so the keyboard stays up.

## 9. Accessibility

- **Focus**: one ring for everything, `:focus-visible` only, 2 px in `--focus` with a 1 px offset.
  Inputs show the ring as a 3 px glow. Never remove it without a replacement.
- **Keyboard**: everything works without a pointer.
  - ⌘K opens search, ⌘, opens Settings, ⌘\\ toggles the sidebar, and Esc closes the top layer,
    and only that: a select's list open in a popover closes, and the popover stays
    (`dismissable` in `lib/ui/floating.ts` keeps the open layers in order).
  - Tree rows are `treeitem`s and open on Enter.
  - Menus and selects use arrow keys. The slash menu uses arrow keys, Enter and Tab.
- **Roles**: dialogs are `aria-modal` with a name. Menus are `menu`/`menuitem`, selects are
  `listbox`/`option` with `aria-activedescendant`, and the switch is `role="switch"`. The mood picker is
  a `radiogroup`. Icon-only buttons always have `aria-label`, and icons are `aria-hidden`.
- **Touch targets**: at least 36×36 for secondary controls and 44×44 for primary ones on touch
  screens.
- **Contrast**: see §2. Don't use `--text-3` for anything someone has to read to use the app, other
  than placeholders.
- **Motion**: honour `prefers-reduced-motion`.

## 10. Words and languages

- Text in the code is English, and English is its key: `t("Add a property")`,
  `t("Moved “{title}” to the trash", { title })`, `plural(n, "{n} page", "{n} pages")`
  (`ui/src/lib/i18n/i18n.ts`). Never glue a sentence from pieces or build English grammar in code;
  whole sentences, with placeholders.
- After changing text, `node scripts/messages.mjs` rewrites `messages.json`, the list translators
  work from; `npm test` fails until it's current and until every catalog (`locales/<code>.json`)
  has every message with its placeholders.
- A catalog loads before the app draws and only for its language, so `t` is synchronous and
  costs English nothing. Dates and numbers go through `locale()`, never a hard-coded `"en-US"`.
- Never call `t` as a module loads: the app's code runs before its words are in, so a constant's
  labels would stay English. Read them when they're used, with a getter
  (`get label() { return t("Text"); }`) or a function. `e2e/untranslated.spec.ts` opens every
  Settings section in Korean and fails on English left on screen or words asked for too soon.
- Changing the language asks first, with Cancel focused: the app opens again in words the person
  may not read. Its label in Settings also says "(Language)" in English, as a way back.
- A language's code is a canonical BCP 47 tag, as short as says which (`ko`, `pt-BR`,
  `zh-Hans`), and its catalog is `locales/<code>.json`. A device's language matches by language
  and script (`zh-TW` never gets simplified characters); `locale()` keeps the device's region.
  Plurals have exactly the language's CLDR categories. The tests check all three.
- `<html lang>` is the app's language, so fonts pick the right glyphs and Korean breaks lines
  between words (`word-break: keep-all`, `base.css`).
- Layouts must hold longer words: German and Malayalam run a third longer than English, and Indic
  scripts are taller. Nothing that holds text has a fixed width without an ellipsis or wrapping.
- What people write, a journal entry's name, and messages from the server aren't translated.
- **No em or en dashes** (U+2014, U+2013) in anything the app shows, in any language: a sentence takes a
  comma, a colon or a full stop; a range takes "to" or `→` (`10:30 → 11:05 AM`); a name and its
  place take `·` ("Notes · Projects") or a comma ("Kolkata, Asia"); a name and its translation
  take parentheses ("தமிழ் (Tamil)"); an empty value says "Empty". The catalogs' test checks every
  translation.

## 11. Writing CSS

- New values go in `tokens.css` first. Components use only `var(--…)`.
- Put each rule in the stylesheet for its surface (see the table at the top). Shared pieces go in
  `controls.css`.
- Hairlines are `box-shadow: inset 0 0 0 1px var(--border)`, not borders, so state changes don't move
  layout.
- Hover-only UI needs a `@media (hover: none)` rule that shows it.
- The app's CSP is `style-src 'self'`: no inline `<style>` and no `style="…"` in markup. Svelte's
  `style:` directive and `element.style` are fine, because they go through CSSOM.
- Keep the bundle lean: no UI framework, no icon font, no web fonts.
