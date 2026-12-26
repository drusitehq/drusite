// SPDX-License-Identifier: AGPL-3.0-or-later

// An in-memory stand-in for the core, with the same commands and the same edit semantics, for
// tests and for working on the UI in a plain browser (`npm run dev`). Nothing is saved.

import { Clashes, compared, rows } from "./memory-clash";
import { newer, passes } from "./agent-activity";
import { DATE, MOOD } from "../journal/mood";
import { runQuery } from "../journal/query";
import { dayTitle } from "../journal/dates";
import { MemoryAi } from "./memory-ai";
import { MemDatabases, meetingStatusOf } from "./memory-db";
import { formulaType } from "./memory-formula";
import type { Transport } from "./client";
import type {
  Shape,
  ShapeId,
  AgentCall,
  AgentToken,
  AiChoice,
  AiFeature,
  AiKindInfo,
  AiProvider,
  ApiError,
  AccountStatus,
  AskMessage,
  AskSource,
  AskUpdate,
  Backlink,
  Block,
  BlockId,
  BlockKind,
  BlockStyle,
  Color,
  Command,
  Conversation,
  Edit,
  Event,
  Marks,
  PageCover,
  PageIcon,
  PageId,
  PageInfo,
  PageKind,
  PagePatch,
  Property,
  Response,
  SearchHit,
  Settings,
  ShareInfo,
  Span,
  Tag,
  TrashItem,
  WorkspaceInfo,
  JournalDraft,
  Section,
  WorkspaceIcon,
  PageProperty,
  SelectOption,
} from "./types";
import { kindOf, propertyKey } from "../lib/database/own";
import { cleanTag, hasTags, newest, tagKey } from "../lib/tags/tags";
import { MemoryHistory } from "./memory-history";
import { MemoryE2ee } from "./memory-e2ee";
import { MemoryServer } from "./memory-server";
import { WELCOME_TITLE, welcomeBlocks } from "./memory-welcome";

type MarkKey = "bold" | "italic" | "underline" | "strikethrough" | "code" | "link" | "math";
type MarkSet = Partial<Record<MarkKey, string | true>>;
const KEYS: MarkKey[] = ["bold", "italic", "underline", "strikethrough", "code", "link", "math"];
const GROWS = new Set<MarkKey>(["bold", "italic", "underline", "strikethrough"]);

/** The page a link goes to, if it's a link to a page or to one of its blocks (`…#<block>`). */
function linkedPage(href: string): PageId | null {
  if (!href.startsWith("drusite:page/")) return null;
  const page = href.slice("drusite:page/".length).split("#")[0]!;
  return page ? (page as PageId) : null;
}

/** How long the server's word about a meeting takes to sync back to this device: long enough
 *  that a UI waiting for it, rather than saying so itself, is seen to wait. */
const MEETING_SYNC_MS = 2000;

interface MemBlock {
  id: BlockId;
  kind: BlockKind;
  /** The indent asked for; the shown one is never more than one deeper than the block before. */
  indent: number;
  text: string;
  marks: MarkSet[];
  /** Its colours and direction, as the core keeps them. */
  style?: BlockStyle;
}

interface MemPage {
  id: PageId;
  parent: PageId | null;
  title: string;
  children: PageId[];
  blocks: MemBlock[];
  kind: PageKind;
  properties: Property[];
  /** When it went in the trash (Unix ms), if it did. */
  trashedAt?: number;
  /** Where it shows: everyone's, private, or shared with some people (the server says). */
  section?: Section;
  /** A canvas's shapes, by ID. */
  shapes?: Map<ShapeId, Shape>;
  icon?: PageIcon | null;
  cover?: PageCover | null;
  description?: string;
  /** Marked "Use as template"; whether it counts is `isTemplate`'s call. */
  template?: boolean;
  /** Locked against changes (⋯ → Lock page). */
  locked?: boolean;
  /** Its own "Expand in sidebar" choice; absent takes its parent's. */
  expand?: boolean;
  /** Its tags' names, as this page has them. */
  tags?: string[];
  /** When it was made, and its properties last changed (Unix ms). */
  madeAt?: number;
  editedAt?: number;
}
const started = Date.now();

/** How long the trash keeps a page, as in the core. */
const KEEP_MS = 30 * 24 * 60 * 60 * 1000;

let counter = 0;
function newId(): string {
  counter += 1;
  return `00000000-0000-7000-8000-${counter.toString(16).padStart(12, "0")}`;
}

function fail(code: ApiError["code"], message: string): never {
  throw { code, message } satisfies ApiError;
}

/** Whether a block has any colour or direction (the core leaves `style` out when it has none). */
function styled(style: BlockStyle | undefined): style is BlockStyle {
  return !!style && Object.values(style).some((v) => v !== undefined && v !== null);
}

function sameSet(a: MarkSet, b: MarkSet): boolean {
  return KEYS.every((k) => a[k] === b[k]);
}

function toMarks(set: MarkSet): Marks {
  return {
    bold: set.bold === true,
    italic: set.italic === true,
    underline: set.underline === true,
    strikethrough: set.strikethrough === true,
    code: set.code === true,
    link: typeof set.link === "string" ? set.link : null,
    ...(set.math === true ? { math: true } : {}),
  };
}

function spans(b: MemBlock): Span[] {
  const out: Span[] = [];
  for (let i = 0; i < b.text.length; ) {
    let j = i + 1;
    while (j < b.text.length && sameSet(b.marks[j]!, b.marks[i]!)) j++;
    out.push({ text: b.text.slice(i, j), marks: toMarks(b.marks[i]!) });
    i = j;
  }
  return out;
}

function checkPos(b: MemBlock, pos: number): void {
  if (pos > b.text.length) fail("invalidPosition", `position ${pos} is past the end of the block`);
  const c = b.text.charCodeAt(pos - 1);
  if (pos > 0 && pos < b.text.length && c >= 0xd800 && c <= 0xdbff) fail("invalidPosition", `position ${pos} is inside a character`);
}

/**
 * What a new store's first workspace starts with when the app asks (`welcome`): the Welcome page,
 * as the real core makes; an empty untitled page, which most of the UI's tests start from; or
 * nothing.
 */
export type FirstStart = "welcome" | "blank" | "none";

export class MemoryCore {
  constructor(private readonly firstStart: FirstStart = "welcome") {}

  private pages: MemPage[] = [];
  /** How many views have each page open, as the core counts them. */
  private readonly open = new Map<PageId, number>();
  /** Attachments, in base64, by ID (here a counter, not a hash: nothing checks it). */
  private readonly files = new Map<string, string>();
  /** Lines with more than one answer, by page, and what takes back a choice. */
  private readonly clashes = new Map<PageId, Clashes>();
  private readonly settled = new Map<string, () => void>();
  /** Files "on this device", in base64 by path: what a native recorder would have written. The
   *  browser tests' stand-in recorder puts its recordings here. */
  readonly recordingFiles = new Map<string, string>();
  private readonly listeners = new Set<(e: Event) => void>();
  /** Agents on "this computer": a stand-in, since nothing here can listen on a port. */
  private localAgents = { enabled: false, port: 47321 };
  private agentTokens: AgentToken[] = [];
  /** What agents did through the server. The server tells devices nothing of it, so the tests
   * add to it with no event, as an agent's call arrives. */
  serverAgentCalls: AgentCall[] = [];
  /** AI providers and models: kept, but never reached (nothing here makes requests). */
  private readonly ai = new MemoryAi(() => this.emit({ type: "aiChanged" }));
  private readonly dbs = new MemDatabases({
    title: (id) => this.page(id).title,
    rows: (db) => this.page(db).children.filter((c) => !this.trashed(c)),
    allRows: (db) => this.page(db).children,
    // As the core: the journal database's views leave its templates out.
    inViews: (row) => !(this.isTemplate(row) && this.page(row).parent === this.settings.journalParent),
    // As the core's `me`: the account's email, named by what comes before its @.
    me: () => {
      const email = this.account.email;
      return email ? { id: email, name: email.split("@")[0] ?? email, email } : null;
    },
    weekStart: () => this.settings.weekStart,
  });

  readonly transport: Transport = {
    call: async (command) => this.handle(command),
    subscribe: (handler) => {
      this.listeners.add(handler);
      return () => this.listeners.delete(handler);
    },
  };

  /** Pages shared to the web, as the server would keep them. */
  private readonly shares = new Map<
    PageId,
    { token: string; includeSubpages: boolean; allowIndexing: boolean; expiresAt: number | null; password: string | null }
  >();

  private shareInfo(id: PageId): ShareInfo {
    const s = this.shares.get(id);
    return {
      published: !!s,
      url: s ? `https://pages.example.test/p/${s.token}` : null,
      includeSubpages: s?.includeSubpages ?? false,
      allowIndexing: s?.allowIndexing ?? false,
      expiresAt: s?.expiresAt ?? null,
      expired: !!s?.expiresAt && s.expiresAt <= Date.now(),
      hasPassword: !!s?.password,
      canPublish: true,
      available: true,
      message: null,
    };
  }

  private newToken(): string {
    const abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    return Array.from({ length: 43 }, () => abc[Math.floor(Math.random() * abc.length)]).join("");
  }

  private page(id: PageId): MemPage {
    return this.pages.find((p) => p.id === id) ?? fail("unknownPage", `no page ${id}`);
  }

  /** A page's section: its own, or its parent's (subpages go with their page). */
  private sectionOf(p: MemPage): Section {
    for (let at: MemPage | undefined = p; at; at = at.parent ? this.pages.find((x) => x.id === at!.parent) : undefined) {
      if (at.section) return at.section;
    }
    return "workspace";
  }

  /** The test server moved a page between sections. */
  setSection(page: PageId, section: Section): void {
    this.page(page).section = section;
    this.emit({ type: "pagesChanged", pages: this.info() });
  }

  private info(): PageInfo[] {
    const out: PageInfo[] = [];
    const shown = (id: PageId) => this.page(id).trashedAt === undefined;
    const walk = (p: MemPage) => {
      const properties = this.propertiesOf(p).sort((a, b) => (a.name < b.name ? -1 : 1));
      // As the core: an entry's day is its Date; a template in the journal's database is no entry.
      const template = this.isTemplate(p.id);
      const date = p.kind === "journal" && !template ? properties.find((x) => x.name === DATE)?.value : undefined;
      out.push({
        id: p.id,
        parent: p.parent,
        title: p.title,
        children: p.children.filter(shown),
        kind: p.kind,
        properties,
        published: this.shares.has(p.id),
        section: this.sectionOf(p),
        icon: p.icon ?? null,
        cover: p.cover ?? null,
        description: p.description ?? "",
        day: date?.type === "date" ? date.value : null,
        template,
        locked: !!p.locked,
        expand: p.expand ?? null,
        tags: this.tagsOf(p),
      });
      for (const c of p.children.filter(shown)) walk(this.page(c));
    };
    for (const p of this.pages.filter((p) => p.parent === null && shown(p.id))) walk(p);
    return out;
  }

  /** A page's own property as it's shown: the options chosen as they are now, and what the core
   *  fills in (when it was made and edited; nobody is signed in, so by nobody). */
  private shownProperty(page: MemPage, p: Property): Property {
    if (p.value.type !== "typed") return p;
    const { kind } = p.value.value;
    let { value } = p.value.value;
    let options = this.ownOptions.get(propertyKey(p.name)) ?? [];
    const known = (id: string) => options.some((o) => o.id === id);
    if ((value?.type === "select" || value?.type === "status") && !known(value.value)) value = null;
    if (value?.type === "multiSelect") value = { ...value, value: value.value.filter(known) };
    const ids = value?.type === "multiSelect" ? value.value : value?.type === "select" || value?.type === "status" ? [value.value] : [];
    options = options.filter((o) => ids.includes(o.id));
    if (kind.type === "createdTime") value = { type: "number", value: page.madeAt ?? started };
    if (kind.type === "editedTime") value = { type: "number", value: page.editedAt ?? page.madeAt ?? started };
    return { name: p.name, value: { type: "typed", value: { kind, value, options } } };
  }

  /** The properties pages have of their own, by name, as the core lists them. */
  private ownProperties(): PageProperty[] {
    const out = new Map<string, PageProperty>();
    for (const page of this.pages) {
      if (this.trashed(page.id) || (page.parent !== null && this.dbs.isDatabase(page.parent))) continue;
      for (const p of page.properties) {
        const key = propertyKey(p.name);
        const had = out.get(key);
        if (had) had.pages += 1;
        else out.set(key, { name: p.name, kind: kindOf(p.value), options: structuredClone(this.ownOptions.get(key) ?? []), pages: 1 });
      }
    }
    return [...out.values()].sort((a, b) => (a.name < b.name ? -1 : 1));
  }

  /** As the core: an entry that's a row of a database has its Date and Mood in its columns. */
  private propertiesOf(p: MemPage): Property[] {
    if (!this.isEntryRow(p.id)) return p.properties.map((x) => this.shownProperty(p, x));
    const out = p.properties.filter((x) => x.name !== DATE && x.name !== MOOD);
    const date = this.dbs.value(p.id, "date");
    if (date?.type === "date") out.push({ name: DATE, value: { type: "date", value: date.value.start.slice(0, 10) } });
    const mood = this.dbs.value(p.id, "mood");
    if (mood?.type === "number") out.push({ name: MOOD, value: { type: "number", value: mood.value } });
    return out;
  }

  private isEntryRow(id: PageId): boolean {
    const p = this.page(id);
    return p.kind === "journal" && p.parent !== null && this.dbs.isDatabase(p.parent);
  }

  /** Whether a page is in the trash, itself or under one that is. */
  private trashed(id: PageId): boolean {
    for (let at: PageId | null = id; at !== null; at = this.page(at).parent) {
      if (this.page(at).trashedAt !== undefined) return true;
    }
    return false;
  }

  private subtree(id: PageId): PageId[] {
    return [id, ...this.page(id).children.flatMap((c) => this.subtree(c))];
  }

  private trash(): TrashItem[] {
    return this.pages
      .filter((p) => p.trashedAt !== undefined)
      .map((p) => ({
        id: p.id,
        title: p.title,
        parent: p.parent,
        trashedAt: p.trashedAt!,
        deletedAt: p.trashedAt! + KEEP_MS,
        subpages: this.subtree(p.id).length - 1,
      }))
      .sort((a, b) => b.trashedAt - a.trashedAt);
  }

  private deleteForever(ids: PageId[]): void {
    const gone = new Set(ids.flatMap((id) => this.subtree(id)));
    for (const p of this.pages) p.children = p.children.filter((c) => !gone.has(c));
    this.pages = this.pages.filter((p) => !gone.has(p.id));
    for (const id of gone) this.open.delete(id);
    this.workspaceChanged();
  }

  /** The workspace's icon library, by ID (`drusite_crdt::Workspace::icons`). */
  private icons = new Map<string, WorkspaceIcon>();
  private iconCount = 0;

  private settings: Settings = {
    journalParent: null,
    journalTemplate: null,
    weekStart: 1,
    askJournal: false,
    meetingsParent: null,
    meetingInstructions: null,
  };
  /** Meetings being "transcribed": their timers, to stop them. */
  private transcribing = new Map<PageId, ReturnType<typeof setTimeout>>();

  /**
   * Ask your notes, faked: the blocks sharing the most words with the question, quoted and
   * cited, streamed in pieces. No model is reached. Conversations live as long as the page.
   */
  private conversations: Conversation[] = [];
  private conversationTimes = new Map<string, number>();
  private asking = new Map<string, () => void>();

  /** Whether `id` is `page` or inside it. */
  private within(id: PageId, page: PageId): boolean {
    for (let at: PageId | null = id, n = 0; at !== null && n <= this.pages.length; at = this.page(at).parent, n++)
      if (at === page) return true;
    return false;
  }

  private askAnswer(question: string, page: PageId | null): { sources: AskSource[]; text: string } {
    const words = (t: string) =>
      t
        .normalize("NFD")
        .replace(/\p{M}/gu, "")
        .toLowerCase()
        .split(/[^\p{L}\p{N}]+/u)
        .filter((w) => w.length > 3);
    const want = new Set(words(question));
    const scored: { page: MemPage; block: MemBlock; score: number }[] = [];
    for (const p of this.pages) {
      if (this.trashed(p.id) || (p.kind === "journal" && !this.settings.askJournal)) continue;
      if (page !== null && !this.within(p.id, page)) continue;
      for (const b of p.blocks) {
        const score = words(b.text).filter((w) => want.has(w)).length;
        if (score > 0) scored.push({ page: p, block: b, score });
      }
    }
    scored.sort((a, b) => b.score - a.score);
    const sources = scored.slice(0, 6).map((s, i) => ({
      n: i + 1,
      page: s.page.id,
      block: s.block.id,
      title: s.page.title,
      missing: false,
    }));
    const best = scored[0];
    const text = best ? `From your notes: ${best.block.text} [1]` : "I couldn't find that in your notes.";
    return { sources, text };
  }

  private ask(request: string, conversationId: string | null, question: string, page: PageId | null, model: string | null): void {
    let conversation = conversationId ? this.conversations.find((c) => c.id === conversationId) : undefined;
    if (conversationId && !conversation) fail("account", "not found");
    const wanted = model ?? conversation?.model ?? null;
    const wantedName = conversation?.messages.findLast((m) => m.modelRef === wanted)?.model ?? null;
    const { model: answering, notice } = this.ai.pick(wanted, wantedName);
    if (!conversation) {
      conversation = { id: newId(), title: question.trim().slice(0, 60), model: null, messages: [] };
      this.conversations.push(conversation);
    }
    const c = conversation;
    c.model = answering.ref;
    const asked: AskMessage = {
      id: newId(),
      role: "user",
      text: question.trim(),
      sources: [],
      model: null,
      modelRef: null,
      error: null,
      at: Date.now(),
    };
    c.messages.push(asked);
    this.conversationTimes.set(c.id, Date.now());
    const { sources, text } = this.askAnswer(question, page);
    const send = (update: AskUpdate) => this.emit({ type: "ask", request, update });
    const pieces = text.match(/.{1,12}/gsu) ?? [];
    let i = 0;
    const keep = (written: string): { answer: AskMessage; cited: number[] } => {
      const cited = written.includes("[1]") && sources.length > 0 ? [1] : [];
      const answer: AskMessage = {
        id: newId(),
        role: "assistant",
        text: written,
        sources: sources.filter((s) => cited.includes(s.n)),
        model: answering.name,
        modelRef: answering.ref,
        error: null,
        at: Date.now(),
      };
      c.messages.push(answer);
      this.conversationTimes.set(c.id, Date.now());
      return { answer, cited };
    };
    this.asking.set(request, () => i > 0 && void keep(pieces.slice(0, i).join("")));
    const step = () => {
      if (!this.asking.has(request)) return;
      if (i === 0) {
        send({ type: "started", conversation: c.id, title: c.title, message: asked.id, model: answering.ref, modelName: answering.name });
        if (notice) send({ type: "notice", text: notice });
        send({ type: "sources", sources });
      }
      if (i < pieces.length) {
        // Written before it's told: stopped on hearing it, it's kept.
        i += 1;
        send({ type: "text", text: pieces[i - 1]! });
        setTimeout(step, 30);
        return;
      }
      const { answer, cited } = keep(text);
      this.asking.delete(request);
      send({ type: "done", message: answer.id, cited, model: answering.name, modelRef: answering.ref });
    };
    setTimeout(step, 30);
  }

  /** As the core (`drusite_crdt`'s templates): a page or a database's row, the journal's too; not a database, a canvas, the journal or an entry that isn't a row. */
  private mayBeTemplate(id: PageId): boolean {
    const p = this.page(id);
    if (id === this.settings.journalParent) return false;
    if (p.kind === "page") return true;
    return p.kind === "journal" && p.parent !== null && this.dbs.isDatabase(p.parent);
  }

  private isTemplate(id: PageId): boolean {
    return !!this.page(id).template && this.mayBeTemplate(id);
  }

  private currentSettings(): Settings {
    const exists = (id: PageId | null) =>
      id !== null && this.pages.some((p) => p.id === id) && !this.trashed(id) ? id : null;
    return {
      ...this.settings,
      journalParent: exists(this.settings.journalParent),
      journalTemplate: ((id) => (id !== null && this.isTemplate(id) ? id : null))(exists(this.settings.journalTemplate)),
      meetingsParent: exists(this.settings.meetingsParent),
    };
  }

  private iconList(): WorkspaceIcon[] {
    return [...this.icons.values()].sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
  }

  /** A workspace icon's name, tidied as the core does (`drusite_model::icon_name`), if no other icon has it. */
  private freeIconName(raw: string, except: string | null): string {
    const name = raw.trim().replace(/^:+|:+$/g, "").replace(/\s/g, "_").toLowerCase();
    if (name === "") fail("invalid", "an icon needs a name");
    if ([...name].length > 40) fail("invalid", "an icon's name has at most 40 characters");
    if (!/^[a-z0-9_-]+$/.test(name)) fail("invalid", "an icon's name has only letters, digits, _ and -");
    if ([...this.icons.values()].some((i) => i.name === name && i.id !== except)) fail("invalid", `the workspace has an icon called :${name}: already`);
    return name;
  }

  /** As the core (`drusite_crdt`'s entries): a journal entry's title is its day's, never typed. */
  private fixedTitle(id: PageId): string | null {
    const p = this.info().find((x) => x.id === id);
    return p && p.kind === "journal" && p.day ? dayTitle(p.day) : null;
  }

  private mayRename(id: PageId, title: string): void {
    const fixed = this.fixedTitle(id);
    if (fixed !== null && fixed !== title.trim())
      fail("invalid", `a journal entry is named after its day ("${fixed}"): change its Date to move it to another day`);
  }

  /** A new Date renames the entry, as the core does. */
  private keepEntryTitle(id: PageId): void {
    const fixed = this.fixedTitle(id);
    if (fixed !== null) this.page(id).title = fixed;
  }

  private workspaceChanged(): void {
    this.emit({ type: "pagesChanged", pages: this.info() });
    this.emit({ type: "settingsChanged", settings: this.currentSettings() });
    this.emit({ type: "workspaceIconsChanged", icons: this.iconList() });
    this.emit({ type: "trashChanged", pages: this.trash() });
  }

  // ---- Subpages in their parents' text, as the core (`drusite_core::children`) ----

  /** The page a block shows: a link to a page, an inline database, a canvas. */
  private shownPage(kind: BlockKind): PageId | null {
    if (kind.type === "page") return kind.page;
    if (kind.type === "database") return kind.database;
    if (kind.type === "canvas") return kind.canvas;
    return null;
  }

  /** Whether a page's text shows its subpages: a page or an entry, not the journal's or meetings' parent. */
  private showsSubpages(id: PageId): boolean {
    const p = this.page(id);
    if (p.kind !== "page" && p.kind !== "journal") return false;
    const s = this.currentSettings();
    return s.journalParent !== id && s.meetingsParent !== id;
  }

  /** The block of `child` in its parent's text: an inline database's. Anything else gets no line. */
  private subpageBlock(child: PageId): BlockKind | null {
    const c = this.page(child);
    if (c.kind === "database" && this.dbs.isDatabase(child) && this.dbs.schema(child).inline) return { type: "database", database: child, view: null };
    return null;
  }

  /** An editor showing `page` reads it again. */
  private clashesOf(page: PageId): Clashes {
    let c = this.clashes.get(page);
    if (!c) this.clashes.set(page, (c = new Clashes()));
    return c;
  }

  /** A page whose blocks were changed other than by its editor. */
  private pageRedrawn(page: MemPage): void {
    if (this.open.has(page.id)) this.emit({ type: "pageReloaded", view: { id: page.id, title: page.title, blocks: this.blocks(page.id), shapes: this.shapes(page.id) }, reason: "restored" });
    this.emit({ type: "clashesChanged", page: page.id });
  }

  /** `from`'s blocks go into `into` line by line, as drusite-crdt's page/join does it. */
  private joinBlocks(into: MemPage, from: MemPage): void {
    const own = new Map(into.blocks.map((b) => [b.id, b]));
    const other = new Map(from.blocks.map((b) => [b.id, b]));
    const out: MemBlock[] = [];
    for (const { a, b, same } of rows(this.blocks(into.id), this.blocks(from.id))) {
      const [mine, theirs] = [a && own.get(a.id)!, b && other.get(b.id)!];
      if (mine) out.push(mine);
      if (!theirs || !b) continue;
      const copy = { ...theirs, id: newId() };
      if (!mine || !a) {
        if (theirs.text.trim() !== "" || b.kind.type !== "paragraph") out.push(copy);
        continue;
      }
      if (a.kind.type === "todo" && b.kind.type === "todo" && b.kind.checked) mine.kind = b.kind;
      if (same || mine.text.trim().startsWith(theirs.text.trim())) continue;
      if (theirs.text.trim().startsWith(mine.text.trim())) {
        mine.text = theirs.text;
        mine.marks = theirs.marks;
        continue;
      }
      out.push(copy);
      this.clashesOf(into.id).add([mine.id, copy.id]);
    }
    into.blocks = out;
  }

  private pageChanged(page: PageId): void {
    if (this.open.has(page)) this.emit({ type: "pageChanged", page, patch: { upserted: [], removed: [], order: null, shapes: [], shapesRemoved: [] } });
  }

  /** Adds `kind` at the end of `parent`'s text (before a last empty line), unless a block shows that page. */
  private showSubpage(parent: PageId, kind: BlockKind): boolean {
    const p = this.page(parent);
    const target = this.shownPage(kind);
    if (p.blocks.some((b) => this.shownPage(b.kind) === target)) return false;
    const last = p.blocks[p.blocks.length - 1];
    const at = last && last.kind.type === "paragraph" && last.indent === 0 && last.text === "" ? p.blocks.length - 1 : p.blocks.length;
    p.blocks.splice(at, 0, { id: newId(), kind, indent: 0, text: "", marks: [] });
    return true;
  }

  private placeSubpage(parent: PageId | null, child: PageId): void {
    if (parent === null || !this.showsSubpages(parent)) return;
    const kind = this.subpageBlock(child);
    if (kind && this.showSubpage(parent, kind)) this.pageChanged(parent);
  }

  private unplaceSubpage(parent: PageId, child: PageId): void {
    if (!this.showsSubpages(parent)) return;
    const p = this.page(parent);
    const before = p.blocks.length;
    // Only an inline database's block goes; lines linking to the page stay.
    p.blocks = p.blocks.filter((b) => !(b.kind.type === "database" && b.kind.database === child));
    if (p.blocks.length === 0) p.blocks.push({ id: newId(), kind: { type: "paragraph" }, indent: 0, text: "", marks: [] });
    if (p.blocks.length !== before) this.pageChanged(parent);
  }

  /** A block's text with each mention as its page's title. */
  private textWith(b: MemBlock): string {
    let out = "";
    for (let i = 0; i < b.text.length; i++) {
      const link = b.marks[i]?.link;
      const page = typeof link === "string" ? linkedPage(link) : null;
      if (b.text[i] === "\uFFFC" && page !== null) out += this.pages.find((p) => p.id === page)?.title || "Untitled";
      else out += b.text[i];
    }
    return out;
  }

  /** The pages a block links to, by its text or by showing them. */
  private linksOf(b: MemBlock): PageId[] {
    const out = new Set<PageId>();
    const shown = this.shownPage(b.kind);
    if (shown) out.add(shown);
    for (const m of b.marks) {
      const page = typeof m.link === "string" ? linkedPage(m.link) : null;
      if (page) out.add(page);
    }
    return [...out];
  }

  private backlinks(target: PageId): Backlink[] {
    this.page(target);
    const parent = this.page(target).parent;
    const out: Backlink[] = [];
    for (const info of this.info()) {
      if (info.id === target) continue;
      const p = this.page(info.id);
      const hit = p.blocks.find(
        (b) =>
          this.linksOf(b).includes(target) &&
          !(p.id === parent && this.shownPage(b.kind) === target && !b.marks.some((m) => m.link === `drusite:page/${target}`)),
      );
      if (!hit) continue;
      const full = this.shownPage(hit.kind) === target ? "" : this.textWith(hit).replace(/[\r\n]/g, " ");
      out.push({ page: p.id, block: hit.id, text: full.length > 160 ? `${full.slice(0, 160)}…` : full });
    }
    return out;
  }

  private turnIntoPage(pageId: PageId, block: BlockId): PageInfo {
    if (!this.open.has(pageId)) fail("pageNotOpen", `page ${pageId} isn't open`);
    const p = this.page(pageId);
    const shown = this.shownIndents(p);
    const at = p.blocks.findIndex((b) => b.id === block);
    if (at < 0) fail("invalid", "that block isn't on the page");
    const head = p.blocks[at]!;
    if (["divider", "query", "database", "canvas", "meetingSection", "page", "attachment", "canvasText", "table"].includes(head.kind.type))
      fail("invalid", "Only a block of text can become a page.");
    let end = at + 1;
    while (end < p.blocks.length && shown[end]! > shown[at]!) end++;
    const nested = p.blocks.slice(at + 1, end);
    const made = this.addPage(pageId, this.textWith(head).replace(/[\r\n]/g, " ").trim(), "page", []);
    if (nested.length) made.blocks = nested.map((b, i) => ({ ...b, id: newId(), indent: shown[at + 1 + i]! - shown[at]! - 1, marks: [...b.marks] }));
    for (const b of nested) {
      const sub = this.shownPage(b.kind);
      if (sub && p.children.includes(sub)) {
        p.children = p.children.filter((c) => c !== sub);
        this.page(sub).parent = made.id;
        made.children.push(sub);
      }
    }
    p.blocks.splice(at + 1, nested.length);
    // What's left is a mention of the new page; a code block shows none, so it becomes text.
    if (head.kind.type === "code") head.kind = { type: "paragraph" };
    head.text = "\ufffc";
    head.marks = [{ link: `drusite:page/${made.id}` }];
    this.snapshot(made.id);
    this.workspaceChanged();
    this.pageChanged(pageId);
    return this.info().find((x) => x.id === made.id)!;
  }

  private addPage(parent: PageId | null, title: string, kind: PageKind, properties: Property[]): MemPage {
    const page: MemPage = {
      id: newId(),
      parent,
      title,
      children: [],
      blocks: [{ id: newId(), kind: { type: "paragraph" }, indent: 0, text: "", marks: [] }],
      kind,
      properties,
    };
    if (parent !== null) this.page(parent).children.push(page.id);
    this.pages.push(page);
    return page;
  }

  /** The entry for `date`, if there is one. */
  private journalEntry(date: string): PageInfo | null {
    return (
      this.info().find(
        (p) => p.kind === "journal" && !p.template && p.properties.some((x) => x.name === DATE && x.value.type === "date" && x.value.value === date),
      ) ?? null
    );
  }

  /** A new entry's blocks: the template's, filled in for `date`, or one empty paragraph. */
  private entryBlocks(date: string): MemPage["blocks"] {
    const template = this.currentSettings().journalTemplate;
    if (template === null) return [{ id: newId(), kind: { type: "paragraph" }, indent: 0, text: "", marks: [] }];
    const fill = (t: string) =>
      t.replaceAll("{{date}}", date).replaceAll("{{title}}", dayTitle(date)).replaceAll("{{weekday}}", dayTitle(date).split(",")[0]!);
    return this.page(template).blocks.map((b) => {
      const text = fill(b.text);
      return { id: newId(), kind: b.kind, indent: b.indent, text, marks: text.split("").map((_, i) => b.marks[Math.min(i, b.marks.length - 1)] ?? {}) };
    });
  }

  /** As the core: the entry, or how a new one would start, with nothing stored. */
  private peekJournalDay(date: string): { page: PageInfo | null; draft: JournalDraft | null } {
    const page = this.journalEntry(date);
    if (page) return { page, draft: null };
    const draft: MemPage = {
      id: newId(),
      parent: null,
      title: dayTitle(date),
      children: [],
      blocks: this.entryBlocks(date),
      kind: "journal",
      properties: [],
    };
    const shown = this.shownIndents(draft);
    const template = this.currentSettings().journalTemplate;
    const look = template === null ? null : this.page(template);
    return {
      page: null,
      draft: {
        title: draft.title,
        icon: look?.icon ?? null,
        cover: look?.cover ?? null,
        tags: look ? this.tagsOf(look) : [],
        blocks: draft.blocks.map((b, i) => ({ id: b.id, kind: b.kind, indent: shown[i]!, spans: spans(b) })),
      },
    };
  }

  private journalDay(date: string): { page: PageInfo; created: boolean } {
    const existing = this.journalEntry(date);
    if (existing) return { page: existing, created: false };
    let parent = this.currentSettings().journalParent;
    if (parent === null) {
      // As the core: a database, an entry per row.
      parent = this.addPage(null, "Journal", "database", []).id;
      this.dbs.create(parent, false, "journal");
      this.settings.journalParent = parent;
    }
    const template = this.currentSettings().journalTemplate;
    let page: MemPage;
    if (this.dbs.isDatabase(parent)) {
      page = this.addPage(parent, dayTitle(date), "journal", []);
      // As the core: a template that's a row of the journal's database gives its values, not its day.
      if (template !== null && this.page(template).parent === parent)
        for (const [prop, value] of this.dbs.rowValues(template)) if (prop !== "date") this.dbs.setCell(page.id, prop, value);
      this.dbs.setCell(page.id, "date", { type: "date", value: { start: date, end: null } });
    } else {
      page = this.addPage(parent, dayTitle(date), "journal", [{ name: DATE, value: { type: "date", value: date } }]);
    }
    page.blocks = this.entryBlocks(date);
    if (template !== null) {
      page.icon = this.page(template).icon ?? null;
      page.cover = this.page(template).cover ?? null;
    }
    this.workspaceChanged();
    return { page: this.info().find((p) => p.id === page.id)!, created: true };
  }

  /** A meeting's Status (the choice its words say) and its page's progress (the words, while
   *  it runs or when it failed), as the core writes them. */
  private meetingStatus(page: PageId, status: string | null): void {
    const p = this.page(page);
    const parent = p.parent;
    if (parent === null || !this.dbs.isDatabase(parent)) return;
    const choice = meetingStatusOf(status);
    this.dbs.setCell(page, "status", { type: "status", value: choice });
    p.properties = p.properties.filter((x) => x.name !== "Meeting progress");
    if (status && ["transcribing", "summarizing", "recording", "failed"].includes(choice))
      p.properties.push({ name: "Meeting progress", value: { type: "text", value: status } });
    this.workspaceChanged();
  }

  /** A meeting tab's blocks: `[header index, end]`. */
  private tab(p: MemPage, part: "summary" | "notes" | "transcript"): [number, number] | null {
    const at = p.blocks.findIndex((b) => b.kind.type === "meetingSection" && b.kind.part === part);
    if (at < 0) return null;
    let end = at + 1;
    while (end < p.blocks.length && p.blocks[end]!.indent > 0) end += 1;
    return [at, end];
  }

  private tabText(p: MemPage, part: "summary" | "notes" | "transcript"): string[] {
    const t = this.tab(p, part);
    if (!t) return [];
    return p.blocks
      .slice(t[0] + 1, t[1])
      .filter((b) => b.kind.type !== "attachment" && !b.text.startsWith("Transcribed by "))
      .map((b) => b.text)
      .filter(Boolean);
  }

  /** An open page's blocks changed here: the editor takes them as they are now. */
  private reloaded(page: PageId): void {
    const p = this.page(page);
    if (this.open.has(page)) this.emit({ type: "pageReloaded", view: { id: p.id, title: p.title, blocks: this.blocks(p.id), shapes: this.shapes(p.id) }, reason: "meeting" });
  }

  /** A made-up transcript of one recording, under it, as a model might write it. */
  private fakeTranscript(page: PageId, blob: string, transcription: string): void {
    this.transcribing.delete(page);
    const p = this.page(page);
    const name = (ref: string) => ref.slice(ref.indexOf("/") + 1);
    const line = (text: string, marks: MarkSet = {}): MemBlock => ({
      id: newId(),
      kind: { type: "paragraph" },
      indent: 1,
      text,
      marks: text.split("").map(() => marks),
    });
    const lines = [
      line("00:00 Speaker 1: Shall we start?"),
      line("00:04 Speaker 2: Yes, the budget first."),
      line(`Transcribed by ${name(transcription)}`, { italic: true }),
    ];
    const t = this.tab(p, "transcript");
    const at = t ? p.blocks.findIndex((b, i) => i > t[0] && i < t[1] && b.kind.type === "attachment" && b.kind.blob === blob) : -1;
    let again = false;
    if (t && at >= 0) {
      let end = at + 1;
      while (end < t[1] && p.blocks[end]!.kind.type !== "attachment") end += 1;
      again = end > at + 1;
      p.blocks.splice(at + 1, end - at - 1, ...lines);
    } else if (t) p.blocks.splice(t[1], 0, ...lines);
    else p.blocks.push({ id: newId(), kind: { type: "meetingSection", part: "transcript" }, indent: 0, text: "", marks: [] }, ...lines);
    const parent = p.parent;
    if (parent !== null && this.dbs.isDatabase(parent) && !again) {
      const was = this.dbs.value(page, "duration");
      this.dbs.setCell(page, "duration", { type: "number", value: (was?.type === "number" ? was.value : 0) + 64 });
    }
    this.reloaded(page);
    this.meetingStatus(page, this.tabText(p, "summary").length ? "Done" : "Transcribed");
  }

  /** A made-up summary of the notes and transcript, in place of the Summary tab's. */
  private fakeSummary(page: PageId, summaries: string): void {
    this.transcribing.delete(page);
    const p = this.page(page);
    const name = (ref: string) => ref.slice(ref.indexOf("/") + 1);
    const notes = this.tabText(p, "notes");
    const line = (kind: BlockKind, text: string, marks: MarkSet = {}): MemBlock => ({
      id: newId(),
      kind,
      indent: 1,
      text,
      marks: text.split("").map(() => marks),
    });
    const summary = [
      line({ type: "paragraph" }, `The meeting went over what was planned${notes.length ? `, starting from your notes: ${notes.join("; ")}` : ""}.`),
      line({ type: "heading", level: "h3" }, "Action items"),
      line({ type: "todo", checked: false }, "Sam: send the draft by Friday"),
      line({ type: "paragraph" }, `Summarized by ${name(summaries)}`, { italic: true }),
    ];
    const t = this.tab(p, "summary");
    if (t) p.blocks.splice(t[0] + 1, t[1] - t[0] - 1, ...summary);
    else p.blocks.unshift({ id: newId(), kind: { type: "meetingSection", part: "summary" }, indent: 0, text: "", marks: [] }, ...summary);
    if (p.title.startsWith("Meeting, ")) p.title = "Budget review";
    const parent = p.parent;
    if (parent !== null && this.dbs.isDatabase(parent)) {
      const had = this.dbs.value(page, "attendees");
      if (!had || (had.type === "people" && had.value.length === 0))
        this.dbs.setCell(page, "attendees", { type: "people", value: [{ id: "Sam", name: "Sam", email: null }] });
    }
    this.reloaded(page);
    this.meetingStatus(page, "Done");
  }

  /** The options of pages' own properties, by property key: every page's are the same. */
  private readonly ownOptions = new Map<string, SelectOption[]>();

  /** Colours chosen for tags, by key. */
  private readonly tagColors = new Map<string, Color>();

  /** As the core's `auto_color`: from the name alone. */
  private tagColor(key: string): Color {
    const chosen = this.tagColors.get(key);
    if (chosen) return chosen;
    let h = 0x811c9dc5;
    for (const b of new TextEncoder().encode(key)) h = Math.imul(h ^ b, 0x01000193) >>> 0;
    return (["brown", "orange", "yellow", "green", "blue", "purple", "pink", "red"] as const)[((h ^ (h >>> 15)) >>> 0) % 8]!;
  }

  private tagsOf(p: MemPage): Tag[] {
    return [...(p.tags ?? [])]
      .map((name) => ({ name, color: this.tagColor(tagKey(name)) }))
      .sort((a, b) => (tagKey(a.name) < tagKey(b.name) ? -1 : 1));
  }

  /** Takes tag `key` off every page, putting `name` in its place if given. */
  private replaceTag(key: string, name: string | null): void {
    let found = false;
    for (const p of this.pages) {
      if (!p.tags?.some((x) => tagKey(x) === key)) continue;
      found = true;
      p.tags = p.tags.filter((x) => tagKey(x) !== key && (name === null || tagKey(x) !== tagKey(name)));
      if (name !== null) p.tags.push(name);
    }
    if (!found) fail("invalid", "no page has that tag");
  }

  /** A plain stand-in for the core's index: every word must start a word in the text. */
  private search(query: string, tags: string[], limit: number): SearchHit[] {
    const fold = (t: string) => t.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
    const words = fold(query).split(/[^\p{L}\p{N}]+/u).filter(Boolean);
    const listed = this.info().filter((p) => hasTags(p, tags));
    if (words.length === 0) {
      if (tags.length === 0) return [];
      return newest(listed)
        .slice(0, limit)
        .map((p) => ({ page: p.id, title: p.title, block: null, snippet: [] }));
    }
    const matches = (text: string) => {
      const have = fold(text).split(/[^\p{L}\p{N}]+/u);
      return words.every((w, i) => have.some((h) => (i === words.length - 1 ? h.startsWith(w) : h === w)));
    };
    const hits: SearchHit[] = [];
    for (const p of listed) {
      const block = this.page(p.id).blocks.find((b) => matches(this.textWith(b)));
      if (block) hits.push({ page: p.id, title: p.title, block: block.id, snippet: [{ text: this.textWith(block), highlight: false }] });
      else if (matches(p.title)) hits.push({ page: p.id, title: p.title, block: null, snippet: [{ text: p.title, highlight: false }] });
      if (hits.length === limit) break;
    }
    return hits;
  }

  private emit(event: Event): void {
    for (const l of this.listeners) l(event);
  }

  /** How the account stands; always signed out, unless a test says otherwise. */
  private account: AccountStatus = { server: null, email: null, phase: "signedOut", message: null, serverVersion: null };

  /** For tests: the account as a signed-in app would report it, told to the UI as a change. */
  setAccount(status: AccountStatus): void {
    this.account = status;
    this.emit({ type: "accountChanged", status });
  }

  /** The blocks of a page as the core would show them. */
  blocks(page: PageId): Block[] {
    const p = this.page(page);
    const shown = this.shownIndents(p);
    return p.blocks.map((b, i) => ({ id: b.id, kind: b.kind, indent: shown[i]!, spans: spans(b), ...(styled(b.style) ? { style: { ...b.style } } : {}) }));
  }

  /** The pages some view has open. */
  openPages(): PageId[] {
    return [...this.open.keys()];
  }

  private shownIndents(p: MemPage): number[] {
    const out: number[] = [];
    p.blocks.forEach((b, i) => out.push(i === 0 ? 0 : Math.min(b.indent, out[i - 1]! + 1)));
    return out;
  }

  /** Version history: a snapshot of each page after each change. */
  readonly history = new MemoryHistory();
  /** Views noted for analytics, as the store keeps them. */
  private readonly views: { id: number; page: PageId; at: number; sent: boolean }[] = [];
  /** The server's API, as far as the UI's tests need it. */
  /** End-to-end encryption's stand-in (see `memory-e2ee.ts`). */
  readonly e2ee = new MemoryE2ee();
  readonly server = new MemoryServer({
    section: (page) => this.sectionOf(this.page(page)),
    setSection: (page, s) => this.setSection(page, s),
  });
  /** Workspaces: the open one's pages and settings are `pages` and `settings`; the others are kept here. */
  private workspaceId = "00000000-0000-7000-a000-000000000001";
  /** The workspace this new store made, until the app asks for its Welcome page (once). */
  private welcomeDue: string | null = this.workspaceId;
  /** Workspaces that have had their Welcome page: the real core's `welcomePage` setting. */
  private readonly welcomed = new Set<string>();
  private workspaceName = "";
  private workspaceIcon = "";
  private readonly otherWorkspaces = new Map<string, { name: string; icon: string; pages: MemPage[]; settings: Settings }>();

  private workspaceList(): WorkspaceInfo[] {
    const signedIn = this.account.phase !== "signedOut";
    const mine = { id: this.workspaceId, name: this.workspaceName || "Personal", icon: this.workspaceIcon, role: signedIn ? "owner" : null, here: true, current: true, encrypted: false, serverAi: false };
    const others = [...this.otherWorkspaces.entries()].map(([id, w]) => ({
      id,
      name: w.name || "Personal",
      icon: w.icon,
      role: signedIn ? "owner" : null,
      here: true,
      current: false,
      encrypted: false,
      serverAi: false,
    }));
    return [mine, ...others].sort((a, b) => (a.id < b.id ? -1 : 1));
  }

  private openWorkspace(id: string): void {
    const next = this.otherWorkspaces.get(id) ?? fail("invalid", "That workspace isn't on this device or in your account.");
    this.otherWorkspaces.delete(id);
    this.otherWorkspaces.set(this.workspaceId, { name: this.workspaceName, icon: this.workspaceIcon, pages: this.pages, settings: this.settings });
    this.workspaceId = id;
    this.workspaceName = next.name;
    this.workspaceIcon = next.icon;
    this.pages = next.pages;
    this.settings = next.settings;
    this.open.clear();
    this.emit({ type: "workspaceChanged", workspace: id });
    this.workspaceChanged();
    this.emit({ type: "workspacesChanged", workspaces: this.workspaceList() });
  }

  private snapshot(id: PageId, kind?: { from: number }): void {
    const p = this.pages.find((x) => x.id === id);
    if (!p) return;
    this.history.record(id, {
      title: p.title,
      blocks: p.blocks.map((b) => ({ id: b.id, kind: b.kind, indent: b.indent, text: b.text })),
      properties: p.properties,
      ...(kind ? { kind: "restore" as const, from: kind.from } : {}),
    });
  }

  async handle(command: Command): Promise<Response> {
    const out = await this.run(command);
    if (command.type === "createPage" && out.type === "pageCreated") this.snapshot(out.page.id);
    if (
      (command.type === "edit" || command.type === "renamePage" || command.type === "setProperty" || command.type === "openPage") &&
      "page" in command
    ) {
      this.snapshot(command.page);
    }
    return out;
  }

  private async run(command: Command): Promise<Response> {
    const ai = this.ai.handle(command);
    if (ai) return ai;
    switch (command.type) {
      case "listPages":
        return { type: "pages", pages: this.info() };
      case "welcome": {
        const due = this.welcomeDue === this.workspaceId;
        this.welcomeDue = null;
        const empty = this.pages.length === 0;
        if (!due || this.welcomed.has(this.workspaceId) || !empty || this.firstStart === "none") return { type: "pages", pages: this.info() };
        this.welcomed.add(this.workspaceId);
        const blank = this.firstStart === "blank";
        const id = newId();
        this.pages.push({
          id,
          parent: null,
          title: blank ? "" : WELCOME_TITLE,
          children: [],
          blocks: blank
            ? [{ id: newId(), kind: { type: "paragraph" }, indent: 0, text: "", marks: [] }]
            : welcomeBlocks().map((b) => ({ id: newId(), kind: b.kind, indent: 0, text: b.text, marks: b.marks.map((m) => ({ ...m })) })),
          kind: "page",
          properties: [],
        });
        this.snapshot(id);
        this.emit({ type: "pagesChanged", pages: this.info() });
        return { type: "pages", pages: this.info() };
      }
      case "createPage": {
        const id = newId();
        const page: MemPage = {
          id,
          parent: command.parent,
          title: command.title,
          children: [],
          blocks: [{ id: newId(), kind: { type: "paragraph" }, indent: 0, text: "", marks: [] }],
          kind: "page",
          properties: [],
        };
        if (command.parent !== null) this.page(command.parent).children.push(id);
        this.pages.push(page);
        this.emit({ type: "pagesChanged", pages: this.info() });
        if (!command.placed) this.placeSubpage(command.parent, id);
        return { type: "pageCreated", page: this.info().find((p) => p.id === id)! };
      }
      case "setPageIcon": {
        const icon = command.icon;
        if (icon?.type === "emoji" && (icon.emoji.trim() !== icon.emoji || [...icon.emoji].length === 0 || [...icon.emoji].length > 16))
          fail("invalid", "an icon is one emoji");
        if (icon?.type === "image" && !icon.file.mime.startsWith("image/")) fail("invalid", "an icon or a cover must be an image");
        this.page(command.page).icon = icon;
        this.workspaceChanged();
        return { type: "done" };
      }
      case "workspaceIcons":
        return { type: "workspaceIcons", icons: this.iconList() };
      case "addWorkspaceIcon": {
        if (!command.file.mime.startsWith("image/")) fail("invalid", "an icon or a cover must be an image");
        const name = this.freeIconName(command.name, null);
        const id = `icon-${++this.iconCount}`;
        this.icons.set(id, { id, name, file: command.file });
        this.workspaceChanged();
        return { type: "workspaceIcons", icons: this.iconList() };
      }
      case "renameWorkspaceIcon": {
        const icon = this.icons.get(command.id) ?? fail("invalid", "that icon isn't in the library");
        this.icons.set(command.id, { ...icon, name: this.freeIconName(command.name, command.id) });
        this.workspaceChanged();
        return { type: "workspaceIcons", icons: this.iconList() };
      }
      case "removeWorkspaceIcon":
        this.icons.delete(command.id);
        this.workspaceChanged();
        return { type: "workspaceIcons", icons: this.iconList() };
      case "setPageCover": {
        const cover = command.cover;
        if (cover?.image.type === "image" && !cover.image.file.mime.startsWith("image/")) fail("invalid", "an icon or a cover must be an image");
        this.page(command.page).cover = cover && { ...cover, position: Math.min(100, Math.max(0, Math.round(cover.position))) };
        this.workspaceChanged();
        return { type: "done" };
      }
      case "setPageTemplate": {
        const p = this.page(command.page);
        if (command.template && !this.mayBeTemplate(p.id))
          fail("invalid", "a template is a page or a database's row: not a database, a canvas, the journal or a journal entry");
        p.template = command.template;
        if (!command.template && this.settings.journalTemplate === p.id) this.settings.journalTemplate = null;
        this.workspaceChanged();
        return { type: "done" };
      }
      case "setPageLocked":
        this.page(command.page).locked = command.locked;
        this.workspaceChanged();
        return { type: "done" };
      case "setPageExpand": {
        // As the core: the page's choice holds for everything inside it, so theirs go.
        const p = this.page(command.page);
        p.expand = command.expand;
        const clear = (id: PageId) => {
          for (const c of this.page(id).children) {
            delete this.page(c).expand;
            clear(c);
          }
        };
        clear(p.id);
        this.workspaceChanged();
        return { type: "done" };
      }
      case "setPageTag": {
        const p = this.page(command.page);
        const key = tagKey(command.tag);
        if (!key) fail("invalid", "a tag needs a name");
        const has = p.tags?.some((x) => tagKey(x) === key);
        if (command.on && !has) {
          const used = this.pages.flatMap((x) => x.tags ?? []).find((x) => tagKey(x) === key);
          p.tags = [...(p.tags ?? []), used ?? cleanTag(command.tag)];
        } else if (!command.on) p.tags = p.tags?.filter((x) => tagKey(x) !== key);
        this.workspaceChanged();
        return { type: "done" };
      }
      case "renameTag": {
        const [old, now] = [tagKey(command.tag), tagKey(command.name)];
        if (!now) fail("invalid", "a tag needs a name");
        const other = old === now ? undefined : this.pages.flatMap((x) => x.tags ?? []).find((x) => tagKey(x) === now);
        const color = this.tagColor(old);
        this.replaceTag(old, other ?? cleanTag(command.name));
        if (!other) this.tagColors.set(now, color);
        this.workspaceChanged();
        return { type: "done" };
      }
      case "setTagColor":
        this.tagColors.set(tagKey(command.tag), command.color);
        this.workspaceChanged();
        return { type: "done" };
      case "removeTag":
        this.replaceTag(tagKey(command.tag), null);
        this.tagColors.delete(tagKey(command.tag));
        this.workspaceChanged();
        return { type: "done" };
      case "setPageDescription":
        this.page(command.page).description = command.description
          .replace(/[\u0000-\u0009\u000b-\u001f]/g, "")
          .slice(0, 2000)
          .trim();
        this.workspaceChanged();
        return { type: "done" };
      case "renamePage":
        this.mayRename(command.page, command.title);
        this.page(command.page).title = command.title;
        this.emit({ type: "pagesChanged", pages: this.info() });
        return { type: "done" };
      case "movePage": {
        const p = this.page(command.page);
        const old = p.parent;
        for (let a: PageId | null = command.parent; a !== null; a = this.page(a).parent) {
          if (a === p.id) fail("cycle", "a page can't move under itself");
        }
        const siblings = (parent: PageId | null) =>
          parent === null ? this.pages.filter((x) => x.parent === null).map((x) => x.id) : this.page(parent).children;
        if (p.parent !== null) this.page(p.parent).children = this.page(p.parent).children.filter((c) => c !== p.id);
        p.parent = command.parent;
        if (command.parent !== null) {
          // The index counts the pages shown (as the Rust core does): it goes right after the
          // shown page before it, or first, so pages in the trash don't shift it.
          const kids = this.page(command.parent).children;
          const shown = kids.filter((c) => this.page(c).trashedAt === undefined);
          const before = shown[Math.min(command.index, shown.length) - 1];
          kids.splice(before === undefined ? 0 : kids.indexOf(before) + 1, 0, p.id);
        } else {
          const roots = siblings(null).filter((r) => r !== p.id);
          const others = this.pages.filter((x) => x.id !== p.id);
          const anchor = roots[command.index];
          const at = anchor === undefined ? others.length : others.findIndex((x) => x.id === anchor);
          others.splice(at, 0, p);
          this.pages = others;
        }
        this.emit({ type: "pagesChanged", pages: this.info() });
        if (old !== command.parent) {
          if (old !== null) this.unplaceSubpage(old, p.id);
          this.placeSubpage(command.parent, p.id);
        }
        return { type: "done" };
      }
      case "deletePage": {
        const p = this.page(command.page);
        p.trashedAt ??= Date.now();
        this.workspaceChanged();
        return { type: "done" };
      }
      case "trash":
        return { type: "trash", pages: this.trash() };
      case "recordView": {
        this.page(command.page);
        const now = this.history.now() * 1000;
        if (!this.views.some((v) => v.page === command.page && v.at > now - 30 * 60_000)) {
          this.views.push({ id: this.views.length + 1, page: command.page, at: now, sent: false });
        }
        return { type: "done" };
      }
      case "pendingViews":
        return { type: "views", views: this.views.filter((v) => !v.sent).map(({ id, page, at }) => ({ id, page, at })) };
      case "viewsSent":
        for (const v of this.views) if (command.ids.includes(v.id)) v.sent = true;
        return { type: "done" };
      case "listWorkspaces":
        return { type: "workspaces", workspaces: this.workspaceList() };
      case "createWorkspace": {
        if (!command.name.trim()) fail("invalid", "A workspace needs a name.");
        const ws = `00000000-0000-7000-a000-${newId().slice(-12)}`;
        this.otherWorkspaces.set(ws, { name: command.name.trim(), icon: command.icon.trim(), pages: [], settings: { ...this.settings, journalParent: null, meetingsParent: null } });
        this.openWorkspace(ws);
        return { type: "workspaces", workspaces: this.workspaceList() };
      }
      case "switchWorkspace":
        if (command.workspace !== this.workspaceId) this.openWorkspace(command.workspace);
        return { type: "done" };
      case "updateWorkspace":
        if (command.name !== null) {
          if (!command.name.trim()) fail("invalid", "A workspace needs a name.");
          this.workspaceName = command.name.trim();
        }
        if (command.icon !== null) this.workspaceIcon = command.icon.trim();
        this.emit({ type: "workspacesChanged", workspaces: this.workspaceList() });
        return { type: "done" };
      case "removeWorkspace":
        if (command.workspace === this.workspaceId) fail("invalid", "Open another workspace first: the open one can't be removed.");
        if (!command.force && this.account.phase === "signedOut") fail("invalid", "1 page's changes haven't synced yet. Connect to your server first, or remove anyway and lose them.");
        this.otherWorkspaces.delete(command.workspace);
        this.emit({ type: "workspacesChanged", workspaces: this.workspaceList() });
        return { type: "done" };
      case "api": {
        if (this.account.phase === "signedOut") fail("unsupported", "Sign in to a Drusite server for this.");
        const keys = this.e2ee.api(command.method, command.path);
        if (keys !== undefined) return { type: "api", body: JSON.stringify(keys) };
        return { type: "api", body: JSON.stringify(this.server.call(this.workspaceId, command.method, command.path, command.body ? JSON.parse(command.body) : null) ?? null) };
      }
      case "e2eeLocal":
        return { type: "e2ee", ...this.e2ee.local() };
      case "e2eeSync":
        return { type: "e2ee", ...this.e2ee.sync() };
      case "e2eeEarlierKeys":
        return { type: "e2eeUpload", body: null };
      case "e2eeSetUp":
        return { type: "e2eeSetUp", ...this.e2ee.setUp() };
      case "e2eeNewRecoveryKey":
        return { type: "e2eeSetUp", ...this.e2ee.newRecoveryKey() };
      case "e2eeForget":
        this.e2ee.forget();
        return { type: "done" };
      case "e2eePeople":
        return { type: "e2eePeople", people: [] };
      case "e2eeCheckWord":
        return { type: "e2eeWord", known: this.e2ee.isWord(command.word) };
      case "e2eeRequestApproval":
        return { type: "e2eeBody", ...this.e2ee.requestBody() };
      case "e2eeReveal":
        return { type: "e2eeCode", ...this.e2ee.revealBody() };
      case "e2eeConfirmCode":
        this.e2ee.confirmCode(command.code);
        return { type: "done" };
      case "e2eeAnswer":
        return { type: "e2eeBody", ...this.e2ee.answerBody(command.approval) };
      case "e2eeApproverCode":
        return { type: "e2eeCode", ...this.e2ee.approverCode(command.approval) };
      case "e2eeApprove":
        return { type: "e2eeBody", ...this.e2ee.approveBody() };
      case "pageHistory":
        this.page(command.page);
        return { type: "history", history: this.history.history(command.page, command.window, command) };
      case "pageVersion":
        this.page(command.page);
        return { type: "version", version: this.history.version(command.page, command.version, command.compare, command.window ?? null) };
      case "restoreVersion": {
        const p = this.page(command.page);
        const snap = this.history.restoring(command.page, command.version);
        p.title = snap.title;
        p.properties = snap.properties.map((x) => ({ ...x }));
        p.blocks = snap.blocks.map((b) => ({ ...b, marks: Array.from({ length: b.text.length }, () => ({})) }));
        this.snapshot(p.id, { from: snap.at });
        if (this.open.has(p.id)) this.emit({ type: "pageReloaded", view: { id: p.id, title: p.title, blocks: this.blocks(p.id), shapes: this.shapes(p.id) }, reason: "restored" });
        this.emit({ type: "pagesChanged", pages: this.info() });
        return { type: "done" };
      }
      case "nameVersion":
        this.page(command.page);
        this.history.name(command.page, command.version, command.name);
        return { type: "done" };
      case "restorePage": {
        const p = this.page(command.page);
        delete p.trashedAt;
        if (p.parent !== null && this.trashed(p.parent)) {
          this.page(p.parent).children = this.page(p.parent).children.filter((c) => c !== p.id);
          p.parent = null;
          this.pages = [...this.pages.filter((x) => x.id !== p.id), p];
        }
        this.workspaceChanged();
        return { type: "done" };
      }
      case "deleteForever":
        if (this.page(command.page).trashedAt === undefined) {
          fail("invalid", "only a page in the trash can be deleted for good");
        }
        this.deleteForever([command.page]);
        return { type: "done" };
      case "addAttachment": {
        const blob = newId().replaceAll("-", "").padStart(64, "0");
        this.files.set(blob, command.data);
        const name = command.name.split(/[\\/]/).pop() || "file";
        const mime = command.mime || "application/octet-stream";
        return { type: "attachment", kind: { type: "attachment", blob, name, mime, size: atob(command.data).length } };
      }
      case "startMeeting": {
        let db = this.currentSettings().meetingsParent;
        if (db === null || !this.dbs.isDatabase(db)) {
          db = this.addPage(null, "Meetings", "database", []).id;
          this.dbs.create(db, false, "meetings");
          this.settings.meetingsParent = db;
        }
        const page = this.addPage(db, command.title.trim() || "Meeting", "page", []);
        this.dbs.rowCreated(db, page.id);
        this.dbs.setCell(page.id, "date", { type: "date", value: { start: command.at, end: null } });
        const tab = (part: "summary" | "notes" | "transcript"): MemBlock => ({ id: newId(), kind: { type: "meetingSection", part }, indent: 0, text: "", marks: [] });
        const line = (): MemBlock => ({ id: newId(), kind: { type: "paragraph" }, indent: 1, text: "", marks: [] });
        page.blocks = [tab("summary"), line(), tab("notes"), line(), tab("transcript"), line()];
        this.workspaceChanged();
        return { type: "meetingStarted", page: this.info().find((p) => p.id === page.id)! };
      }
      case "openEventNote": {
        const ev = command.event;
        const made = this.pages.find((p) => p.trashedAt === undefined && p.properties.some((x) => x.name === "Calendar event" && x.value.type === "text" && x.value.value === ev.id));
        if (made) return { type: "meetingStarted", page: this.info().find((p) => p.id === made.id)! };
        const started = await this.handle({ type: "startMeeting", title: ev.title, at: ev.start });
        if (started.type !== "meetingStarted") fail("internal", "no meeting");
        const page = this.page(started.page.id);
        const db = page.parent!;
        const link = ev.link ?? ev.meetingUrl;
        if (link) this.dbs.setCell(page.id, "event", { type: "url", value: link });
        if (ev.meetingUrl && ev.meetingUrl !== link) {
          if (!this.dbs.schema(db).properties.some((p) => p.id === "call"))
            this.dbs.putProperty(db, { id: "call", name: "Video call", kind: { type: "url" }, options: [], position: 6, description: null });
          this.dbs.setCell(page.id, "call", { type: "url", value: ev.meetingUrl });
        }
        const people = (ev.people?.length ? ev.people : ev.attendees.map((a) => (a.includes("@") ? { name: null, email: a } : { name: a, email: null })))
          .map((a) => ({ id: a.email ?? a.name ?? "", name: a.name ?? a.email ?? "", email: a.email }))
          .filter((a) => a.id);
        if (people.length) this.dbs.setCell(page.id, "attendees", { type: "people", value: people });
        this.dbs.setCell(page.id, "date", { type: "date", value: { start: ev.start, end: ev.end } });
        page.properties.push({ name: "Calendar event", value: { type: "text", value: ev.id } });
        this.workspaceChanged();
        return { type: "meetingStarted", page: this.info().find((p) => p.id === page.id)! };
      }
      case "attachMeetingRecording":
      case "attachMeetingAudio": {
        const data = command.type === "attachMeetingAudio" ? command.data : this.recordingFiles.get(command.path);
        if (data === undefined) fail("storage", "the recording couldn't be read: no such file");
        if (command.type === "attachMeetingRecording") this.recordingFiles.delete(command.path);
        const added = await this.handle({ type: "addAttachment", name: command.name, mime: command.mime, data });
        if (added.type !== "attachment") fail("internal", "no attachment");
        const p = this.page(command.page);
        const t = this.tab(p, "transcript");
        const audio: MemBlock = { id: newId(), kind: added.kind, indent: 1, text: "", marks: [] };
        if (!t) p.blocks.push({ id: newId(), kind: { type: "meetingSection", part: "transcript" }, indent: 0, text: "", marks: [] }, audio);
        else {
          // At the end of the tab; an empty line left alone there gives way.
          const only = t[1] - t[0] === 2 ? p.blocks[t[0] + 1]! : null;
          if (only && only.kind.type === "paragraph" && only.text === "") p.blocks.splice(t[0] + 1, 1, audio);
          else p.blocks.splice(t[1], 0, audio);
        }
        this.reloaded(p.id);
        return added;
      }
      case "setMeetingStatus":
        this.meetingStatus(command.page, command.status);
        return { type: "done" };
      case "transcribeMeeting": {
        if (!this.files.has(command.blob)) fail("invalid", "The recording isn't here.");
        this.meetingStatus(command.page, "Transcribing: part 1 of 1");
        const timer = setTimeout(() => {
          this.fakeTranscript(command.page, command.blob, command.transcription);
          if (command.summaries) this.fakeSummary(command.page, command.summaries);
        }, 400);
        this.transcribing.set(command.page, timer);
        return { type: "done" };
      }
      case "summarizeMeeting": {
        const p = this.page(command.page);
        if (!this.tabText(p, "transcript").length && !this.tabText(p, "notes").length)
          fail("invalid", "There's nothing to summarize yet: transcribe a recording or write some notes first.");
        // A model on this device says Summarizing… at once (`drusite_core::ai::summarize_meeting`).
        // The server only takes the job: its Summarizing… reaches this device as it syncs back
        // (in an end-to-end encrypted workspace, when the app next asks, every half minute).
        const page = command.page;
        const summarise = () => this.transcribing.set(page, setTimeout(() => this.fakeSummary(page, command.summaries), 400));
        if (command.summaries.startsWith("device:")) {
          this.meetingStatus(page, "Summarizing…");
          summarise();
        } else {
          this.transcribing.set(
            page,
            setTimeout(() => {
              this.meetingStatus(page, "Summarizing…");
              summarise();
            }, MEETING_SYNC_MS),
          );
        }
        return { type: "done" };
      }
      case "stopMeeting": {
        const timer = this.transcribing.get(command.page);
        if (timer) {
          clearTimeout(timer);
          this.transcribing.delete(command.page);
          const p = this.page(command.page);
          this.meetingStatus(command.page, this.tabText(p, "summary").length ? "Done" : this.tabText(p, "transcript").length ? "Transcribed" : "Stopped");
        }
        return { type: "done" };
      }
      case "readAttachment": {
        const data = this.files.get(command.blob);
        if (data === undefined) fail("notHere", "the file is on its way from the server");
        return { type: "attachmentData", data };
      }
      case "readPicture": {
        // No HEIC decoder here: pictures come back as they are.
        const data = this.files.get(command.blob);
        if (data === undefined) fail("notHere", "the file is on its way from the server");
        return { type: "picture", data, mime: null };
      }
      case "bridgeStatus":
      case "setBridgeFolder":
      case "importFolder":
        fail("unsupported", "the Markdown folder is in the desktop app");
      case "agents":
        return {
          type: "agents",
          local: {
            available: true,
            ...this.localAgents,
            url: `http://127.0.0.1:${this.localAgents.port}/mcp`,
            problem: null,
          },
          tokens: this.agentTokens,
        };
      case "agentActivity": {
        // As the core: newest first (by time, then ID), filtered, a page after the cursor's call.
        const q = command.query;
        const limit = Math.min(Math.max(q.limit ?? 25, 1), 100);
        const all = [...this.serverAgentCalls].sort((a, b) => (newer(a, b) ? -1 : 1));
        const after = q.after;
        const passing = all.filter((c) => passes(q, c) && (after == null || newer(after, c)));
        const calls = passing.slice(0, limit);
        const last = calls[calls.length - 1];
        return {
          type: "agentActivity",
          calls,
          next: passing.length > limit && last ? { at: last.at, id: last.id } : null,
          agents: [...new Set(all.map((c) => c.agent))].sort(),
          serverProblem: null,
        };
      }
      case "setLocalAgents":
        this.localAgents = { enabled: command.enabled, port: command.port };
        this.emit({ type: "agentsChanged" });
        return { type: "done" };
      case "makeAgentToken": {
        // As the app's core does: a random secret, of which the server gets only a hash (here, a
        // stand-in) and its last 4 characters.
        const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        const bytes = crypto.getRandomValues(new Uint8Array(43));
        const token = `dra_${[...bytes].map((b) => alphabet[b % 64]).join("")}`;
        return {
          type: "agentTokenMade",
          token,
          body: JSON.stringify({ id: newId(), tokenHash: `hash-of-${token}`, tokenHint: token.slice(-4) }),
        };
      }
      case "createAgentToken": {
        const name = command.name.trim();
        if (!name) fail("invalid", "give the agent a name of up to 100 characters");
        this.agentTokens = [
          ...this.agentTokens,
          {
            id: newId(),
            name,
            access: { write: command.access.write, journal: command.access.write && command.access.journal },
            createdAt: Date.now(),
            lastUsedAt: null,
          },
        ];
        this.emit({ type: "agentsChanged" });
        return { type: "agentToken", token: `drusite_local_${newId()}`, url: `http://127.0.0.1:${this.localAgents.port}/mcp` };
      }
      case "revokeAgentToken":
        this.agentTokens = this.agentTokens.filter((t) => t.id !== command.id);
        this.emit({ type: "agentsChanged" });
        return { type: "done" };
      case "undoAgentCall":
        fail("invalid", "no such agent call");
      case "emptyTrash":
        this.deleteForever(this.trash().map((t) => t.id));
        return { type: "done" };
      case "openPage": {
        const p = this.page(command.page);
        this.open.set(p.id, (this.open.get(p.id) ?? 0) + 1);
        return { type: "opened", view: { id: p.id, title: p.title, blocks: this.blocks(p.id), shapes: this.shapes(p.id) } };
      }
      case "closePage": {
        const views = (this.open.get(command.page) ?? 0) - 1;
        if (views > 0) this.open.set(command.page, views);
        else this.open.delete(command.page);
        return { type: "done" };
      }
      case "accountStatus":
        return {
          type: "account",
          status: this.account,
        };
      case "signIn":
      case "cancelSignIn":
      case "signOut":
        fail("unsupported", "Signing in needs the Drusite app; in a browser, notes aren't saved.");
      case "setProperty": {
        const page = this.page(command.page);
        const name = command.name.trim();
        if (name === "" || /[\u0000-\u001f]/.test(name)) fail("invalid", `not a property name: ${JSON.stringify(name)}`);
        if (this.isEntryRow(page.id) && (name === DATE || name === MOOD)) {
          const v = command.value;
          const column = name === DATE ? "date" : "mood";
          if (v === null) this.dbs.setCell(page.id, column, null);
          else if (v.type === "date") this.dbs.setCell(page.id, column, { type: "date", value: { start: v.value, end: null } });
          else if (v.type === "number" && v.value !== null) this.dbs.setCell(page.id, column, { type: "number", value: v.value });
          else fail("invalid", `an entry's ${name} can't hold that`);
          this.keepEntryTitle(page.id);
          this.workspaceChanged();
          return { type: "done" };
        }
        if (command.value?.type === "typed") {
          // As the core: an option that isn't known yet is made, one with no such option refused.
          const { kind, options } = command.value.value;
          if (["title", "formula", "relation", "rollup", "uniqueId"].includes(kind.type)) fail("invalid", `a page's "${name}" can't be that ${kind.type}`);
          const known = this.ownOptions.get(propertyKey(name)) ?? [];
          const fresh = options.filter((o) => !known.some((k) => k.id === o.id));
          if (fresh.length) this.ownOptions.set(propertyKey(name), [...known, ...fresh]);
        }
        page.properties = page.properties.filter((p) => p.name !== name);
        if (command.value) page.properties.push({ name, value: structuredClone(command.value) });
        page.editedAt = Date.now();
        this.keepEntryTitle(page.id);
        this.workspaceChanged();
        return { type: "done" };
      }
      case "renameProperty": {
        const page = this.page(command.page);
        const to = command.to.trim();
        const p = page.properties.find((x) => x.name === command.name);
        if (!p || !to) fail("invalid", `the page has no property "${command.name}"`);
        if (page.properties.some((x) => x !== p && x.name === to)) fail("invalid", `the page has a property "${to}" already`);
        const options = this.ownOptions.get(propertyKey(p.name));
        if (options && !this.ownOptions.has(propertyKey(to))) this.ownOptions.set(propertyKey(to), structuredClone(options));
        p.name = to;
        this.workspaceChanged();
        return { type: "done" };
      }
      case "pageProperties":
        return { type: "pageProperties", properties: this.ownProperties() };
      case "setPropertyOptions": {
        const key = propertyKey(command.name);
        const options = command.options.map((o) => ({ ...o, id: o.id || `${key}-${propertyKey(o.name)}-${++counter}` }));
        this.ownOptions.set(key, options);
        this.workspaceChanged();
        return { type: "propertyOptions", options };
      }
      case "openJournalDay":
        return { type: "journalDay", ...this.journalDay(command.date) };
      case "joinJournalEntries": {
        const [into, from] = [this.page(command.into), this.page(command.from)];
        const day = (p: MemPage) => this.info().find((x) => x.id === p.id)?.properties.find((x) => x.name === DATE)?.value;
        const [a, b] = [day(into), day(from)];
        if (into === from || a?.type !== "date" || b?.type !== "date" || a.value !== b.value) fail("invalid", "those aren't two entries for one day");
        this.joinBlocks(into, from);
        for (const child of [...from.children]) {
          this.page(child).parent = into.id;
          into.children.push(child);
        }
        from.children = [];
        from.trashedAt ??= Date.now();
        this.pageRedrawn(into);
        this.workspaceChanged();
        return { type: "done" };
      }
      case "compareEntries":
        return { type: "comparison", rows: compared(this.blocks(command.left), this.blocks(command.right)) };
      case "pageClashes":
        return { type: "clashes", clashes: this.clashesOf(command.page).list(this.blocks(command.page)), settled: this.clashesOf(command.page).settled };
      case "settleClash": {
        const page = this.page(command.page);
        const clash = this.clashesOf(page.id).settle(command.clash, command.keep) ?? fail("invalid", "that's settled already");
        const before = page.blocks;
        if (command.keep !== null) page.blocks = page.blocks.filter((b) => b.id === command.keep || !clash.blocks.includes(b.id));
        const undo = newId();
        this.settled.set(undo, () => {
          page.blocks = before;
          this.clashesOf(page.id).add(clash.blocks);
        });
        this.pageRedrawn(page);
        return { type: "clashSettled", undo };
      }
      case "unsettleClash":
        (this.settled.get(command.undo) ?? fail("invalid", "nothing to take back"))();
        this.pageRedrawn(this.page(command.page));
        return { type: "done" };
      case "peekJournalDay":
        return { type: "journalPeek", ...this.peekJournalDay(command.date) };
      case "queryPages":
        return { type: "pages", pages: runQuery(this.info(), command.query) };
      case "settings":
        return { type: "settings", settings: this.currentSettings() };
      case "setSetting": {
        const s = command.setting;
        if (s.type === "askJournal") {
          this.settings.askJournal = s.value;
        } else if (s.type === "meetingInstructions") {
          this.settings.meetingInstructions = s.value?.trim() || null;
        } else if (s.type === "weekStart") {
          if (s.value < 0 || s.value > 6) fail("invalid", `week start ${s.value} isn't a weekday (0-6)`);
          this.settings.weekStart = s.value;
        } else {
          const id = s.value ?? null;
          if (id !== null) this.page(id);
          if (s.type === "journalParent") this.settings.journalParent = id;
          else if (id !== null && !this.isTemplate(id))
            fail("invalid", "the journal's template is a page marked as a template (⋯ → Use as template)");
          else this.settings.journalTemplate = id;
        }
        this.workspaceChanged();
        return { type: "settings", settings: this.currentSettings() };
      }
      case "search":
        return { type: "searchResults", hits: this.search(command.query, command.tags ?? [], command.limit) };
      case "peekPage": {
        const all = this.blocks(command.page);
        const start = Math.max(0, all.findIndex((b) => b.id === command.from));
        return {
          type: "pagePeek",
          blocks: all.slice(start, start + 12).map((b, i) => {
            const text = this.textWith(this.page(command.page).blocks[start + i]!);
            return { ...b, spans: text ? [{ text, marks: toMarks({}) }] : [] };
          }),
        };
      }
      case "backlinks":
        return { type: "backlinks", links: this.backlinks(command.page) };
      case "turnIntoPage":
        return { type: "pageCreated", page: this.turnIntoPage(command.page, command.block) };
      case "askStatus":
        return {
          type: "askStatus",
          status: {
            signedIn: true,
            available: true,
            message: null,
            reason: null,
            model: this.ai.defaultChat().name,
            modelRef: this.ai.defaultChat().ref,
            semantic: false,
            embeddingModel: null,
            indexing: 0,
            pageScope: true,
          },
        };
      case "conversations":
        return {
          type: "conversations",
          conversations: this.conversations
            .map((c) => ({ id: c.id, title: c.title, updatedAt: this.conversationTimes.get(c.id) ?? 0 }))
            .sort((a, b) => b.updatedAt - a.updatedAt),
        };
      case "conversation": {
        const c = this.conversations.find((x) => x.id === command.id);
        if (!c) fail("account", "not found");
        const titles = new Map(this.pages.map((p) => [p.id, p.title]));
        return {
          type: "conversation",
          conversation: {
            ...c,
            messages: c.messages.map((m) => ({
              ...m,
              sources: m.sources.map((s) => ({ ...s, title: titles.get(s.page) ?? "", missing: !titles.has(s.page) || this.trashed(s.page) })),
            })),
          },
        };
      }
      case "renameConversation": {
        const c = this.conversations.find((x) => x.id === command.id);
        if (!c) fail("account", "not found");
        const title = command.title.trim();
        if (title === "") fail("account", "a title has 1 to 120 characters");
        c.title = title;
        return { type: "done" };
      }
      case "deleteConversation":
        this.conversations = this.conversations.filter((c) => c.id !== command.id);
        return { type: "done" };
      case "ask":
        this.ask(command.request, command.conversation, command.question, command.page ?? null, command.model ?? null);
        return { type: "done" };
      case "cancelAsk":
        // What it had written stays, as in the core.
        this.asking.get(command.request)?.();
        this.asking.delete(command.request);
        return { type: "done" };
      case "share":
      case "localShare":
        this.page(command.page);
        return { type: "share", share: this.shareInfo(command.page) };
      case "publish": {
        if (this.trashed(command.page)) fail("account", "this page is in the trash; restore it to publish it");
        const c = command.change;
        if (c.expiry?.type === "set" && c.expiry.at <= Date.now()) fail("account", "the expiry date must be in the future");
        if (c.password?.type === "set" && c.password.password.length < 4)
          fail("account", "a page's password needs 4 to 256 characters");
        const s = this.shares.get(command.page) ?? {
          token: this.newToken(),
          includeSubpages: false,
          allowIndexing: false,
          expiresAt: null,
          password: null,
        };
        if (c.includeSubpages !== null) s.includeSubpages = c.includeSubpages;
        if (c.allowIndexing !== null) s.allowIndexing = c.allowIndexing;
        if (c.expiry) s.expiresAt = c.expiry.type === "set" ? c.expiry.at : null;
        if (c.password) s.password = c.password.type === "set" ? c.password.password : null;
        this.shares.set(command.page, s);
        this.emit({ type: "pagesChanged", pages: this.info() });
        return { type: "share", share: this.shareInfo(command.page) };
      }
      case "unpublish":
        this.shares.delete(command.page);
        this.emit({ type: "pagesChanged", pages: this.info() });
        return { type: "share", share: this.shareInfo(command.page) };
      case "regenerateShareLink": {
        const s = this.shares.get(command.page) ?? fail("account", "this page isn't published");
        s.token = this.newToken();
        this.emit({ type: "pagesChanged", pages: this.info() });
        return { type: "share", share: this.shareInfo(command.page) };
      }
      case "ready":
        return { type: "done" };
      case "createDatabase": {
        const page = this.addPage(command.parent, command.title, "database", []);
        this.dbs.create(page.id, command.inline, command.template);
        this.workspaceChanged();
        if (!command.placed) this.placeSubpage(command.parent, page.id);
        return { type: "databaseCreated", page: this.info().find((p) => p.id === page.id)!, schema: this.dbs.schema(page.id) };
      }
      case "database":
        return { type: "database", schema: this.dbs.schema(command.database) };
      case "queryView":
        // As the core: rows with no unique ID yet get theirs as the database is shown.
        if (this.dbs.isDatabase(command.database) && this.dbs.numberAllRows(command.database) > 0) this.workspaceChanged();
        return { type: "view", result: this.dbs.query(command.database, command.view, command.clock, command.adjust) };
      case "rowCells": {
        const parent = this.page(command.row).parent;
        if (parent === null || !this.dbs.isDatabase(parent)) return { type: "rowCells", schema: null, row: null };
        if (this.dbs.numberAllRows(parent) > 0) this.workspaceChanged();
        return { type: "rowCells", schema: this.dbs.schema(parent), row: this.dbs.row(parent, command.row, command.clock.utcOffset) };
      }
      case "putProperty": {
        // As the core (drusite-formula): a formula needs one.
        const kind = command.property.kind;
        if (kind.type === "formula" && kind.expression.trim() === "") fail("invalid", "the formula is empty");
        const schema = this.dbs.putProperty(command.database, command.property);
        this.workspaceChanged();
        return { type: "database", schema };
      }
      case "deleteProperty": {
        if ((command.property === "date" || command.property === "mood") && command.database === this.currentSettings().journalParent)
          fail("invalid", "the journal keeps its Date and Mood");
        const schema = this.dbs.deleteProperty(command.database, command.property);
        this.workspaceChanged();
        return { type: "database", schema };
      }
      case "putView": {
        const schema = this.dbs.putView(command.database, command.view);
        this.workspaceChanged();
        return { type: "database", schema };
      }
      case "deleteView": {
        const schema = this.dbs.deleteView(command.database, command.view);
        this.workspaceChanged();
        return { type: "database", schema };
      }
      case "setCell":
        if (command.property === "title") {
          const title = command.value?.type === "text" ? command.value.value : "";
          this.mayRename(command.row, title);
          this.page(command.row).title = title;
          this.dbs.touch(command.row);
        } else this.dbs.setCell(command.row, command.property, command.value);
        if (command.property === "date") this.keepEntryTitle(command.row);
        this.workspaceChanged();
        return { type: "done" };
      case "createRow": {
        const kind = command.database === this.currentSettings().journalParent ? "journal" : "page";
        const page = this.addPage(command.database, command.title, kind, []);
        if (command.after !== null) {
          const kids = this.page(command.database).children;
          kids.splice(kids.indexOf(page.id), 1);
          kids.splice(kids.indexOf(command.after) + 1, 0, page.id);
        }
        for (const c of command.values) this.dbs.setCell(page.id, c.property, c.value);
        this.dbs.rowCreated(command.database, page.id);
        this.workspaceChanged();
        return { type: "pageCreated", page: this.info().find((p) => p.id === page.id)! };
      }
      case "duplicateRow": {
        const from = this.page(command.row);
        const db = this.info().find((p) => p.id === command.row)?.parent;
        if (!db || this.page(db).kind !== "database") throw new Error("that page isn't a database's row");
        // As the core: everything is read before anything is made, so a copy is whole or not
        // there; a value its property no longer takes (an option deleted since) is left out.
        const schema = this.dbs.schema(db);
        const values = this.dbs.valuesOf(command.row).filter(([property, value]) => {
          const def = schema.properties.find((p) => p.id === property);
          if (!def || value.type === "uniqueId") return false;
          if (value.type === "select" || value.type === "status") return def.options.some((o) => o.id === value.value);
          return true;
        });
        // A page's icon, cover and content; an inline database or canvas it shows from under
        // itself is copied under the copy (its rows and shapes too), so the copy shows its own.
        const copyContent = (src: MemPage, to: MemPage): void => {
          to.icon = src.icon;
          to.cover = src.cover;
          to.blocks = [];
          for (const b of src.blocks) {
            const kind = structuredClone(b.kind);
            const shown = kind.type === "database" ? kind.database : kind.type === "canvas" ? kind.canvas : null;
            if (shown !== null && this.page(shown).parent === src.id) {
              if (this.trashed(shown)) continue;
              if (kind.type === "database") kind.database = copyDatabase(shown, to.id);
              if (kind.type === "canvas") kind.canvas = copyCanvas(shown, to.id);
            }
            to.blocks.push({ ...structuredClone(b), kind, id: newId() });
          }
          if (to.blocks.length === 0) to.blocks = [{ id: newId(), kind: { type: "paragraph" }, indent: 0, text: "", marks: [] }];
        };
        const copyCanvas = (src: PageId, parent: PageId): PageId => {
          const c = this.addPage(parent, this.page(src).title, "canvas", []);
          c.shapes = new Map([...(this.page(src).shapes ?? new Map<ShapeId, Shape>())].map(([id, s]) => [id, structuredClone(s)]));
          return c.id;
        };
        const copyDatabase = (src: PageId, parent: PageId): PageId => {
          const old = this.dbs.schema(src);
          const copy = this.addPage(parent, this.page(src).title, "database", []);
          copy.icon = this.page(src).icon;
          copy.cover = this.page(src).cover;
          this.dbs.create(copy.id, old.inline, "empty");
          const fresh = this.dbs.schema(copy.id).views;
          for (const p of old.properties) {
            const def = structuredClone(p);
            if (def.kind.type === "relation" && def.kind.database === src) def.kind.database = copy.id;
            this.dbs.putProperty(copy.id, def);
          }
          for (const v of old.views) this.dbs.putView(copy.id, structuredClone(v));
          for (const v of fresh) this.dbs.deleteView(copy.id, v.id);
          const rows = this.page(src).children.filter((r) => !this.trashed(r));
          const made = new Map(rows.map((r) => [r, this.addPage(copy.id, this.page(r).title, this.page(r).kind, structuredClone(this.page(r).properties))]));
          for (const [r, to] of made) {
            for (const [property, value] of this.dbs.valuesOf(r)) {
              // Links among its own rows go to their copies.
              const def = old.properties.find((p) => p.id === property);
              const v =
                value.type === "relation" && def?.kind.type === "relation" && def.kind.database === src
                  ? { ...value, value: value.value.flatMap((x) => made.get(x)?.id ?? []) }
                  : structuredClone(value);
              this.dbs.setCell(to.id, property, v);
            }
            to.template = this.page(r).template;
            copyContent(this.page(r), to);
          }
          return copy.id;
        };
        const page = this.addPage(db, `${from.title} (copy)`, "page", []);
        const kids = this.page(db).children;
        kids.splice(kids.indexOf(page.id), 1);
        kids.splice(kids.indexOf(command.row) + 1, 0, page.id);
        // Its values, but an ID number of its own (rowCreated gives the next).
        for (const [property, value] of values) this.dbs.setCell(page.id, property, value);
        this.dbs.rowCreated(db, page.id);
        copyContent(from, page);
        this.workspaceChanged();
        return { type: "pageCreated", page: this.info().find((p) => p.id === page.id)! };
      }
      case "checkFormula":
        return { type: "formulaCheck", check: { result: formulaType(command.expression, this.dbs.schema(command.database).properties), error: null } };
      case "importNotion":
      case "importNotionData":
      case "importNotionApi":
      case "notionToken":
      case "forgetNotionToken":
        fail("unsupported", "importing from Notion needs the Drusite app");
      case "checkForUpdates": {
        // The UI's tests set what GitHub "has" (window.drusiteFakeRelease); by default, nothing newer.
        const fake = (globalThis as { drusiteFakeRelease?: { version: string; prerelease?: boolean } }).drusiteFakeRelease;
        const offered = fake && (command.prereleases || !fake.prerelease) ? fake : null;
        const update = offered
          ? {
              version: offered.version,
              prerelease: !!offered.prerelease,
              notes: "Canvas, and Check for Updates.",
              url: `https://github.com/drusitehq/drusite/releases/tag/v${offered.version}`,
              published: "2026-12-01T00:00:00Z",
              assets: [],
            }
          : null;
        return { type: "updateCheck", check: { current: "0.0.0-test", update, install: update ? "inApp" : "notes", download: null } };
      }
      case "installUpdate":
      case "openReleaseLink":
      case "openWebLink":
        fail("unsupported", "that needs the Drusite app");
      case "createCanvas": {
        const page = this.addPage(command.parent, command.title, "canvas", []);
        page.shapes = new Map();
        this.emit({ type: "pagesChanged", pages: this.info() });
        if (!command.placed) this.placeSubpage(command.parent, page.id);
        return { type: "pageCreated", page: this.info().find((p) => p.id === page.id)! };
      }
      case "editCanvas": {
        if (!this.open.has(command.page)) fail("pageNotOpen", `page ${command.page} isn't open`);
        const p = this.page(command.page);
        if (p.kind !== "canvas") fail("invalid", "that page isn't a canvas");
        const shapes = (p.shapes ??= new Map());
        const changed: Shape[] = [];
        const removed: ShapeId[] = [];
        for (const e of command.edits) {
          if (e.type === "put") {
            const s = structuredClone(e.shape);
            shapes.set(s.id, s);
            changed.push(s);
          } else if (shapes.delete(e.shape)) {
            removed.push(e.shape);
          }
        }
        const live = changed.filter((s) => shapes.has(s.id) && !removed.includes(s.id));
        return { type: "edited", outcome: { created: [], patch: { upserted: [], removed: [], order: null, shapes: live.map((s) => structuredClone(s)), shapesRemoved: removed } } };
      }
      case "edit":
        // As in the core, only an open page takes edits.
        if (!this.open.has(command.page)) fail("pageNotOpen", `page ${command.page} isn't open`);
        return { type: "edited", outcome: this.edit(command.page, command.edits) };
      default:
        // The AI commands, answered by `this.ai` above.
        fail("unsupported", `${command.type} isn't here`);
    }
  }

  private edit(pageId: PageId, edits: Edit[]): { created: BlockId[]; patch: PagePatch } {
    const p = this.page(pageId);
    const before = this.blocks(pageId);
    const touched = new Set<BlockId>();
    const created: BlockId[] = [];
    const find = (id: BlockId) => {
      const i = p.blocks.findIndex((b) => b.id === id);
      if (i < 0) fail("unknownBlock", `no block ${id}`);
      return i;
    };
    for (const e of edits) {
      switch (e.type) {
        case "insertText": {
          const b = p.blocks[find(e.block)]!;
          checkPos(b, e.pos);
          const prev = e.pos > 0 ? b.marks[e.pos - 1]! : {};
          const next = e.pos < b.text.length ? b.marks[e.pos]! : {};
          const inherited: MarkSet = {};
          for (const k of KEYS) if (prev[k] !== undefined && (next[k] === prev[k] || GROWS.has(k))) inherited[k] = prev[k];
          b.text = b.text.slice(0, e.pos) + e.text + b.text.slice(e.pos);
          b.marks.splice(e.pos, 0, ...Array.from({ length: e.text.length }, () => ({ ...inherited })));
          touched.add(b.id);
          break;
        }
        case "deleteText": {
          const b = p.blocks[find(e.block)]!;
          checkPos(b, e.pos);
          checkPos(b, e.pos + e.len);
          b.text = b.text.slice(0, e.pos) + b.text.slice(e.pos + e.len);
          b.marks.splice(e.pos, e.len);
          touched.add(b.id);
          break;
        }
        case "format": {
          const b = p.blocks[find(e.block)]!;
          checkPos(b, e.start);
          checkPos(b, e.end);
          const k = e.mark.type as MarkKey;
          for (let i = e.start; i < e.end; i++) {
            const m = { ...b.marks[i]! };
            if (e.on) m[k] = e.mark.type === "link" ? e.mark.href : true;
            else delete m[k];
            b.marks[i] = m;
          }
          touched.add(b.id);
          break;
        }
        case "split": {
          const i = find(e.block);
          const b = p.blocks[i]!;
          checkPos(b, e.pos);
          const id = newId();
          const indent = this.shownIndents(p)[i]!;
          p.blocks.splice(i + 1, 0, { id, kind: e.kind, indent, text: b.text.slice(e.pos), marks: b.marks.slice(e.pos) });
          b.text = b.text.slice(0, e.pos);
          b.marks = b.marks.slice(0, e.pos);
          created.push(id);
          touched.add(b.id).add(id);
          break;
        }
        case "insertBlock": {
          const i = e.after === null ? -1 : find(e.after);
          const indent = i < 0 ? 0 : this.shownIndents(p)[i]!;
          const id = newId();
          p.blocks.splice(i + 1, 0, { id, kind: e.kind, indent, text: "", marks: [] });
          created.push(id);
          touched.add(id);
          break;
        }
        case "join": {
          const i = find(e.block);
          if (i === 0) break;
          const prev = p.blocks[i - 1]!;
          const b = p.blocks[i]!;
          prev.text += b.text;
          prev.marks = prev.marks.concat(b.marks);
          p.blocks.splice(i, 1);
          touched.add(prev.id);
          break;
        }
        case "deleteBlock":
          // As in the core, even the last block goes; the editor always sends what replaces it
          // in the same batch.
          p.blocks.splice(find(e.block), 1);
          break;
        case "setKind":
          p.blocks[find(e.block)]!.kind = e.kind;
          touched.add(e.block);
          break;
        case "setColor":
        case "setBackground":
        case "setDirection": {
          const b = p.blocks[find(e.block)]!;
          const style: BlockStyle = { ...b.style };
          if (e.type === "setColor") style.color = e.color ?? undefined;
          else if (e.type === "setBackground") style.background = e.background ?? undefined;
          else style.dir = e.dir ?? undefined;
          for (const k of Object.keys(style) as (keyof BlockStyle)[]) if (style[k] === undefined) delete style[k];
          b.style = style;
          touched.add(e.block);
          break;
        }
        case "setIndent": {
          const i = find(e.block);
          const limit = i === 0 ? 0 : this.shownIndents(p)[i - 1]! + 1;
          p.blocks[i]!.indent = Math.min(e.indent, limit, 8);
          touched.add(e.block);
          break;
        }
        case "moveBlock": {
          const i = find(e.block);
          if (e.after === e.block) break;
          const [b] = p.blocks.splice(i, 1);
          const at = e.after === null ? 0 : find(e.after) + 1;
          p.blocks.splice(at, 0, b!);
          touched.add(e.block);
          break;
        }
      }
    }
    const after = this.blocks(pageId);
    const old = new Map(before.map((b) => [b.id, b]));
    const upserted = after
      .map((b, i) => ({ b, i }))
      .filter(({ b }) => touched.has(b.id) || old.get(b.id)?.indent !== b.indent)
      .map(({ b, i }) => ({ block: b, after: i > 0 ? after[i - 1]!.id : null }));
    const live = new Set(after.map((b) => b.id));
    return { created, patch: { upserted, removed: before.map((b) => b.id).filter((id) => !live.has(id)), order: null, shapes: [], shapesRemoved: [] } };
  }

  /** A canvas's shapes, by `z` then ID, as the core lists them. */
  private shapes(page: PageId): Shape[] {
    const all = [...(this.page(page).shapes?.values() ?? [])].map((s) => structuredClone(s));
    return all.sort((a, b) => (a.z < b.z ? -1 : a.z > b.z ? 1 : a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  }
}
