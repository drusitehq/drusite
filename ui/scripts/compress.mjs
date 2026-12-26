// SPDX-License-Identifier: AGPL-3.0-or-later
//
// After `vite build --mode web`: writes brotli and gzip copies of the web app's files beside
// them (drusite-server sends them to browsers that take them), and checks the download budget:
// what a first visit fetches, brotli-compressed, for the core's WebAssembly and for the app's
// JavaScript. Fails past either.
//
//   node scripts/compress.mjs [dist-web]

import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

/** Bytes, brotli-compressed: set from the first build, about a quarter above it. */
const BUDGET = {
  /** Raised from 2 150 000 for formulas, columns, kinds of callout and blocks' colours in the
   *  core (drusite-model, -crdt, -markdown), about 3 kB. Raised from 2 160 000 for HEIC pictures
   *  (a Mac's screenshots, an iPhone's photos) shown as JPEG in browsers that can't show HEIC
   *  (crates/drusite-image: an HEVC decoder and a JPEG encoder), about 95 kB; with room for about
   *  10 kB more. Raised from 2 265 000 for what two devices change apart (a day of the journal the
   *  same page on every device, names, pages kept that were written in, two answers to one line:
   *  drusite-crdt's names, twins and page/apart, drusite-core's apart), about 27 kB; with room for
   *  about 10 kB more. Raised from 2 295 000 for choosing between two answers and lining up a day's
   *  two entries (page/clash, page/join, and who parts them when), about 47 kB; with room for about
   *  10 kB more. Raised from 2 352 000 for tags (drusite-crdt's workspace/tags: put on, renamed,
   *  merged and coloured in every document; in search, Markdown and import), about 23 kB; with
   *  room for about 10 kB more. Raised from 2 377 000 for a page's properties of a database's
   *  types (drusite-crdt's workspace/own: their values, and options every page shares; in
   *  Markdown, history and the core's commands), about 24 kB; with room for about 10 kB more.
   *  Raised from 2 401 000 for what a device checks for itself before it believes its server or
   *  another person's edit (drusite-core's e2ee and sync: what may go out readable, whose keys and
   *  pages, which answers it asked for) and what a formula may cost (drusite-formula's budget),
   *  about 38 kB; with room for about 10 kB more.
   *  Raised from 2 439 000 for proving who wrote a conflicting answer (drusite-crdt's page/wrote),
   *  histories that come in parts, what an approving device signs, and where a file gets its key,
   *  about 22 kB; with room for about 10 kB more. */
  wasm: 2_471_000,
  /** Raised from 187 000 for opening links in a page (editor/links.ts), about 1.5 kB; from
   *  190 000 for every page's icon, cover and description (lib/page/) and the sidebar's Upcoming
   *  events (lib/calendar/), about 3.5 kB. Their pickers and screens load on their own. Raised
   *  from 197 000 for typing and pasting Markdown (editor/markdown.ts), about 3 kB; Settings →
   *  Fonts loads on its own. Raised from 199 000 for auto-closing Markdown and brackets, and
   *  formatting as it's typed between them (editor/pairs.ts) with its Settings → Editor switch,
   *  about 3 kB: it's the editor's, so it loads with it. Raised from 203 000 for pages in pages
   *  (editor/pages.ts, mention.ts, names.ts: page blocks, @ mentions, previews) and backlinks
   *  (lib/page/Backlinks.svelte), about 3.5 kB: what a page shows, so it loads with the editor.
   *  Raised from 208 000 for the formatting toolbar over a selection, the link form and popover,
   *  and code blocks' toolbar (editor/selection-toolbar.ts, linkedit.ts, links.ts, codeblock.ts),
   *  about 6 kB: they're the editor's, so they load with it. Raised from 214 000 for buttons'
   *  hints and menus' one highlighted row (lib/ui/hint.ts, lib/ui/menu-rows.ts) and code's Tab,
   *  about 1.5 kB, with room for about 2 kB more. Raised from 217 000 for tables (editor/table.ts:
   *  the block, its keys, handles, menus and pasting; Markdown and HTML tables in paste) and
   *  pasting into a block that keeps it (editor/paste.ts), about 4.2 kB: what a page shows, so
   *  they load with the editor; with room for about 2.5 kB more. Raised from 224 000 for errors
   *  in plain words (core/errors.ts), about 0.6 kB: the banner and every screen that can fail use
   *  it, so it loads with the app. Raised from 225 000 for keeping clear of the system's bars
   *  (core/insets.ts, and menus placed inside them in lib/ui/floating.ts), about 0.25 kB: the
   *  frame needs it from the first paint, so it loads with the app. Raised from 226 000 for
   *  requests from new devices and meeting reminders (1.7.0): the sidebar's row, Settings →
   *  Notifications' entry, the shell's interface and four icons, about 0.2 kB; the rest loads once
   *  signed in (notify). Raised from 227 000 for 1.8's page tools, about 7.3 kB: Lock page and
   *  Expand in sidebar (switch rows in menus), the structured property form and its type list
   *  (lib/database/PropertyForm, PropertyHead, lib/ui/PickList), the date editor's end time
   *  (lib/database/dates.ts), the people picker's list of who has access (lib/database/people.ts)
   *  and the time zone (core/time.ts, used wherever a time shows); and for translations, about
   *  5.4 kB: the language machinery (lib/i18n) and every text going through `t`. A language's
   *  words are a chunk of their own (`language`, below), fetched only for that language. Raised
   *  from 241 000 for working with a database's values (DRU-12), about 4.3 kB: a cell's editor
   *  over the cell that grows with what's typed and follows it as the table scrolls (lib/ui/
   *  Popover, floating.ts), resizing and wrapping columns, Copy and Edit on a cell
   *  (lib/database/CellActions), uploading to a files cell, the options editor with what's
   *  chosen at its top, the date editor's calendar (lib/database/dates.ts), agents in Created by
   *  and Last edited by, and resizing a page table's columns (editor/table.ts): a database or a
   *  table can be on the first page shown. Raised from 245 000 for database views as Notion's,
   *  about 11.5 kB: filters that fit each property's type, shown as pills under the view's bar
   *  (lib/database/filters.ts: the rule model, its summaries and relative days), the filter
   *  engine's twin for the in-memory core's people and dates, collapsible groups and board
   *  columns, a table row's handle and menu (drag into order, duplicate, delete), the calendar's
   *  bars across days, a gallery's cover and size, the add-view menu, the month grid shared by the
   *  date editor and the filter's day picker (lib/ui/MonthGrid), and one placement rule for every
   *  popover and list (lib/ui/Popover, floating.ts): what a database shows, so it loads with it.
   *  The Filter, Sort and View settings popovers themselves load on their own (`viewtools`).
   *  Raised from 259 000 for Home and New page, about 3.2 kB: Home (lib/home/) is the screen
   *  Drusite opens on, and New page (lib/NewPage.svelte) is what every + opens, so both load with
   *  the app; with room for about 2.7 kB more. Raised from 262 000 for blocks as blocks: the
   *  handle and the block menu, selecting, dragging and moving blocks (editor/handle.ts,
   *  blockops.ts, lib/page/BlockMenu.svelte), columns (editor/columns.ts, tree.ts), formulas'
   *  views (editor/formula.ts) and a database row's menu and Move record, about 17 kB: they're
   *  what every page shows, so they load with the editor; with room for about 3 kB more. KaTeX
   *  loads on its own (`math`). Raised from 296 000 for picking a database's rows (checkboxes in
   *  every view, a box drawn over them, the keys and the bar's Undo), code blocks' and tables'
   *  captions (editor/caption.ts) and Home's Recently edited and Recently viewed, about 3 kB: a
   *  database, a page and Home each open at once; with room for about 3 kB more. Raised from
   *  300 000 for what agents changed a page at a time with its search and filters (lib/Agents),
   *  the splash screen (splash/), and pictures pasted from the clipboard (editor/attachments.ts),
   *  about 2.5 kB, which all start with the app; with room for about 3.5 kB more. Raised from
   *  304 000 for the notes on a page that a day has two entries, or a line two versions
   *  (lib/page/SameDay, lib/clash/Clashes), about 1 kB: a page shows them as it opens; with room
   *  for about 2 kB more. Raised from 306 000 for a page's tags and as many as fit with "+N"
   *  (lib/tags/PageTags, lib/ui/FitRow), tags in search, changing a page's properties where they
   *  are, and lists that stay by their button (stayBy in lib/ui/floating.ts), about 3.8 kB: what
   *  every page shows; with room for about 2 kB more. The Tags screen and the list of all a page's
   *  tags load on their own (`tagtools`). Raised from 310 000 for a page's properties of a
   *  database's types (lib/Properties, lib/database/own.ts), about 2.1 kB: what a page shows as it
   *  opens; with room for about 2 kB more. */
  js: 312_500,
  /** The canvas (lib/canvas/), loaded only when a canvas or a canvas block first shows. */
  canvas: 45_000,
  /** End-to-end encryption's screens (lib/security/), loaded once signed in or when Security opens. */
  security: 14_000,
  /** Settings → Agents → Tokens (lib/security/AgentTokens.svelte), loaded only when Agents opens.
   *  Raised from 4 000 for translations: its text going through `t`, about 0.35 kB. */
  agents: 4_500,
  /** The icon and cover pickers with the emoji (lib/page/), and Settings → Icons, loaded when one opens. */
  pickers: 26_000,
  /** A database view's Filter, Sort and View settings popovers, with the filter's rules and day
   *  picker (lib/database/view-tools.ts), loaded the first time one opens. */
  viewtools: 12_000,
  /** The Tags screen, and the list of all a page's tags (lib/tags/), loaded the first time one opens. */
  tagtools: 5_000,
  /** The versions of a line side by side, and a day's two entries (lib/clash/), loaded when one opens. */
  clashes: 4_000,
  /** All upcoming events and Settings → Calendars (lib/calendar/), loaded when one opens. */
  calendars: 8_000,
  /** A meeting's controls in its tab bar, their settings, and the New meeting sheet
   *  (lib/meeting/MeetingControls, MeetingSettings, MeetingStart), loaded when a meeting page
   *  opens or one is started. */
  meetings: 8_000,
  /** What runs once signed in: notifications, meeting reminders and Settings → Notifications
   *  (lib/notify/), loaded once signed in. */
  notify: 10_000,
  /** Roles from groups (lib/workspaces/Groups, ServerGroups, ScimTokens, LocalGroups): a workspace's Groups
   *  panel, and Settings → Server → Groups with SCIM's tokens; loaded only when one opens.
   *  With the groups made in a workspace (LocalGroups) about 7 kB, with room for about 2 kB
   *  more. */
  groups: 9_000,
  /** Settings → Appearance → Fonts (lib/Fonts.svelte), loaded only when Appearance opens. */
  fonts: 4_000,
  /** Code blocks' highlighting (editor/highlight.ts, highlight.js and its languages), loaded
   *  when a page first shows a code block. */
  highlight: 33_000,
  /** Typesetting formulas (KaTeX) and the formula editor (lib/page/FormulaEditor.svelte),
   *  loaded when a page first shows a formula. */
  math: 68_000,
  /** One language's words (lib/i18n/locales/), fetched before the app draws, and only by someone
   *  using that language: the largest one counts. Raised from 40 000 for roles from groups,
   *  SCIM and sharing with groups (about 90 strings; Malayalam's are the longest, ~1.6 kB more). */
  language: 42_000,
};

/** The chunks that are the canvas's, by the module each is named after. */
const CANVAS = /^(CanvasPage|CanvasBlock|Board|Preview|shapes|geometry|draw|export|doc\.svelte)-[\w-]+\.js$/;

const root = process.argv[2] ?? new URL("../dist-web", import.meta.url).pathname;
const files = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });

/** The encryption screens' chunk, and the stubs that load each screen from it. */
const SECURITY = /^(security|Security|ApprovalDialog|ApprovalRequests|Asking|requests|NewWorkspace|SafetyCodes|ServerAi|Conversion|DeleteAccount|sealedAsk|flow)-[\w-]+\.js$/;

/** The agent tokens' screen, a chunk of its own. */
const AGENTS = /^AgentTokens-[\w-]+\.js$/;

/** Roles from groups: the owners' panel and the admins' page, each loaded when it opens. */
const GROUPS = /^(groups|Groups|ServerGroups|ScimTokens|LocalGroups)-[\w-]+\.js$/;

/** The pickers' chunk and the stubs that load each from it (Settings → Icons too). */
const PICKERS = /^(pickers|IconPicker|CoverPicker|emoji|Icons)-[\w-]+\.js$/;

/** The meeting screens' chunk and their stubs. */
const MEETINGS = /^(meetings|MeetingControls|MeetingStart)-[\w-]+\.js$/;

/** The calendar screens' chunk and their stubs. */
const CALENDARS = /^(calendars|Agenda|Calendars)-[\w-]+\.js$/;

/** Notifications, reminders and their settings, and their stubs. */
const NOTIFY = /^(notify|Background|NotifySettings)-[\w-]+\.js$/;

/** A view's Filter, Sort and View settings popovers, a chunk of their own. */
const VIEWTOOLS = /^viewtools-[\w-]+\.js$/;

/** The Tags screen and the list of a page's tags, a chunk of their own, and their stubs. */
const TAGTOOLS = /^(tagtools|Tags|TagList)-[\w-]+\.js$/;

/** Choosing between versions: the two screens, and what they share. */
const CLASHES = /^(clashes|Review|Compare)-[\w-]+\.js$/;

/** The Fonts settings screen, a chunk of its own. */
const FONTS = /^Fonts-[\w-]+\.js$/;

/** Code blocks' highlighting, a chunk of its own. */
const HIGHLIGHT = /^highlight-[\w-]+\.js$/;

/** Formulas' typesetting and editor, a chunk of their own. */
const MATH = /^(math|FormulaEditor)-[\w-]+\.js$/;

/** A language's catalog: Vite names each chunk after its file, the language's code (`ko`, `pt-BR`). */
const codes = readdirSync(new URL("../src/lib/i18n/locales/", import.meta.url)).map((f) => f.replace(/\.json$/, ""));
const LANGUAGE = new RegExp(`^(${codes.join("|")})-[\\w-]+\\.js$`);

const sizes = { wasm: 0, js: 0, canvas: 0, security: 0, agents: 0, groups: 0, pickers: 0, calendars: 0, viewtools: 0, tagtools: 0, clashes: 0, meetings: 0, notify: 0, fonts: 0, highlight: 0, math: 0, language: 0 };
for (const path of files(root)) {
  if (/\.(br|gz)$/.test(path)) continue;
  if (!/\.(js|css|wasm|html|svg|json)$/.test(path)) continue;
  const body = readFileSync(path);
  const br = brotliCompressSync(body, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: body.length } });
  writeFileSync(`${path}.br`, br);
  writeFileSync(`${path}.gz`, gzipSync(body, { level: 9 }));
  if (path.endsWith(".wasm")) sizes.wasm += br.length;
  else if (CANVAS.test(path.split("/").pop())) sizes.canvas += br.length;
  else if (SECURITY.test(path.split("/").pop())) sizes.security += br.length;
  else if (AGENTS.test(path.split("/").pop())) sizes.agents += br.length;
  else if (GROUPS.test(path.split("/").pop())) sizes.groups += br.length;
  else if (PICKERS.test(path.split("/").pop())) sizes.pickers += br.length;
  else if (CALENDARS.test(path.split("/").pop())) sizes.calendars += br.length;
  else if (VIEWTOOLS.test(path.split("/").pop())) sizes.viewtools += br.length;
  else if (TAGTOOLS.test(path.split("/").pop())) sizes.tagtools += br.length;
  else if (CLASHES.test(path.split("/").pop())) sizes.clashes += br.length;
  else if (MEETINGS.test(path.split("/").pop())) sizes.meetings += br.length;
  else if (NOTIFY.test(path.split("/").pop())) sizes.notify += br.length;
  else if (FONTS.test(path.split("/").pop())) sizes.fonts += br.length;
  else if (HIGHLIGHT.test(path.split("/").pop())) sizes.highlight += br.length;
  else if (MATH.test(path.split("/").pop())) sizes.math += br.length;
  else if (LANGUAGE.test(path.split("/").pop())) sizes.language = Math.max(sizes.language, br.length);
  else if (path.endsWith(".js")) sizes.js += br.length;
}

// The page's script waits for the app's chunks, so none of them may import it: each would wait for the
// other, and the page stays blank with nothing to say why. And what the service worker is to keep has
// to be there, or it never installs.
const text = (name) => readFileSync(join(root, name), "utf8");
const entry = /<script type="module"[^>]* src="\/([^"]+)"/.exec(text("index.html"))?.[1];
const waiting = files(root).filter((p) => p.endsWith(".js") && !p.endsWith(entry) && !p.endsWith("sw.js") && readFileSync(p, "utf8").includes(entry.split("/").pop()));
const kept = JSON.parse(/const FILES = (\[[^\]]*\])/.exec(text("sw.js"))[1]);
const missing = kept.filter((f) => f !== "/" && !existsSync(join(root, f)));
if (!entry || waiting.length || missing.length) {
  console.error(`The web app wouldn't start: ${entry ?? "its page has no script"}${waiting.length ? `, which it waits for, is imported by ${waiting.join(", ")}` : ""}${missing.length ? `; missing: ${missing.join(", ")}` : ""}.`);
  process.exit(1);
}

let over = false;
for (const [kind, size] of Object.entries(sizes)) {
  const limit = BUDGET[kind];
  const ok = size <= limit;
  over ||= !ok;
  console.log(`${ok ? "ok  " : "OVER"} ${kind.padEnd(8)} ${(size / 1024).toFixed(0).padStart(6)} KiB brotli (budget ${(limit / 1024).toFixed(0)} KiB)`);
}
if (over) {
  console.error("The web app's download is over budget (ui/scripts/compress.mjs).");
  process.exit(1);
}
