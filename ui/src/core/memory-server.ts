// SPDX-License-Identifier: AGPL-3.0-or-later

// A stand-in for the server's API (`Command::Api`) in the in-memory core: members and
// invitations, page access and analytics, kept in memory the way the server keeps them
// (`crates/drusite-server/src/members.rs`, `access.rs`, `analytics.rs`). Enough for the UI's
// tests; it checks roles as the server does where the UI shows the difference.

import type { ApiError } from "./types";

function fail(code: ApiError["code"], message: string): never {
  throw { code, message } satisfies ApiError;
}

interface Member {
  user: string;
  name: string;
  email: string;
  role: string;
  addedAt: number;
  you: boolean;
}

interface Invite {
  id: string;
  email: string;
  role: string;
  page: string | null;
  expiresAt: number;
}

interface WorkspaceServer {
  members: Member[];
  invites: Invite[];
  editorsCanInvite: boolean;
  allowGuests: boolean;
  inviteLink: string | null;
  inviteLinkDomains: string;
  deletedAt: number | null;
  /** Page access: page → people (by email) and their role, and whether every member has it. */
  access: Map<string, { everyone: string | null; people: { email: string; name: string; role: string; guest: boolean }[] }>;
  /** Views per page per day (yyyy-mm-dd → count), and the viewers who allow it. */
  views: Map<string, Map<string, number>>;
  viewers: Map<string, Map<string, { name: string; email: string; last: number }>>;
  showViews: boolean;
}

let counter = 0;
const id = () => `00000000-0000-7000-9000-${(++counter).toString(16).padStart(12, "0")}`;

/** What the test server asks of the in-memory core: a page's section, and moving it. */
export interface MemoryPages {
  section(page: string): "workspace" | "private" | "shared";
  setSection(page: string, section: "workspace" | "private" | "shared"): void;
}

/** A connected calendar account, as `GET /api/v1/calendars` lists it. */
export interface CalendarAccount {
  id: string;
  kind: string;
  name: string;
  url: string | null;
  problem: string | null;
  calendars: { id: string; name: string; color: string | null; shown: boolean }[];
}

/** A token or signed-in agent through the server, as `GET /api/v1/agent-tokens` lists it. */
export interface ServerAgent {
  id: string;
  name: string;
  kind: "token" | "oauth";
  access: { write: boolean; journal: boolean; delete: boolean; publish: boolean; workspaces: string[] | null };
  encryptedWorkspaces: string[];
  unsigned?: boolean;
  tokenHint: string;
  createdAt: number;
  lastUsedAt: number | null;
  expiresAt: number;
  expired: boolean;
}

/** The server's MCP address, in tests. */
const MCP_URL = "https://notes.example.test/mcp";

export class MemoryServer {
  private readonly spaces = new Map<string, WorkspaceServer>();
  /** The account's fonts (`/api/v1/fonts`), each with its file in base64. */
  private fontChoices = { interface: "default", pages: "default", code: "default" };
  private installedFonts: { id: string; family: string; fileName: string; format: string; weight: number; italic: boolean; size: number; hash: string; createdAt: string; data: string }[] = [];

  /**
   * `/api/v1/fonts`, as the server answers. The server parses each font; this only looks at its
   * first bytes, and calls its family after its file.
   */
  /** The choices as the server answers: by area, plus `body` and `heading` for 1.3.3's apps. */
  private fontChoicesView() {
    return { ...this.fontChoices, body: this.fontChoices.pages, heading: "default" };
  }

  private fonts(method: string, path: string, body: unknown): unknown {
    const route = path.slice("api/v1/fonts".length);
    const b = (body ?? {}) as Record<string, unknown>;
    const view = ({ data: _, ...f }: (typeof this.installedFonts)[number]) => f;
    if (method === "GET" && route === "") {
      return { choices: this.fontChoicesView(), fonts: this.installedFonts.map(view), limits: { maxBytes: 10 * 1024 * 1024 } };
    }
    if (method === "PUT" && route === "/choices") {
      // By area, or as a 1.3.3 app sends them (`body`, `heading`, `code`), as the server takes them.
      const want = {
        interface: String(b.interface ?? this.fontChoices.interface),
        pages: String(b.pages ?? b.body ?? ""),
        code: String(b.code ?? ""),
      };
      const families = new Set(this.installedFonts.map((f) => f.family));
      for (const c of [want.interface, want.pages, want.code]) {
        const ok = ["default", "system", "serif", "mono"].includes(c) || (c?.startsWith("font:") && families.has(c.slice(5)));
        if (!ok) fail("invalid", `"${c}" isn't a built-in font or one you've installed`);
      }
      this.fontChoices = want;
      return this.fontChoicesView();
    }
    if (method === "POST" && route === "") {
      const data = String(b.data ?? "");
      const fileName = String(b.fileName ?? "font");
      const magic = atob(data.slice(0, 8)).slice(0, 4);
      const format = ({ wOF2: "woff2", wOFF: "woff", OTTO: "otf", true: "ttf", "\0\x01\0\0": "ttf" } as Record<string, string>)[magic];
      if (!format) fail("invalid", "This isn't a font file Drusite can use: it takes .woff2, .woff, .ttf and .otf.");
      const hash = `${data.length}-${data.slice(0, 16)}-${data.slice(-16)}`;
      const same = this.installedFonts.find((f) => f.hash === hash);
      if (same) return view(same);
      const family = fileName.replace(/\.[^.]*$/, "").replace(/-(Regular|Bold|Italic|BoldItalic)$/, "");
      const font = { id: id(), family, fileName, format, weight: /Bold/.test(fileName) ? 700 : 400, italic: /Italic/.test(fileName), size: Math.floor((data.length * 3) / 4), hash, createdAt: new Date().toISOString(), data };
      this.installedFonts.push(font);
      return view(font);
    }
    const one = /^\/([^/]+)(\/file)?$/.exec(route);
    const font = one && this.installedFonts.find((f) => f.id === one[1]);
    if (!font) return fail("invalid", "not found");
    if (method === "GET" && one[2]) return { hash: font.hash, data: font.data };
    if (method === "DELETE" && !one[2]) {
      this.installedFonts = this.installedFonts.filter((f) => f !== font);
      if (!this.installedFonts.some((f) => f.family === font.family)) {
        const gone = `font:${font.family}`;
        for (const k of ["interface", "pages", "code"] as const) if (this.fontChoices[k] === gone) this.fontChoices[k] = "default";
      }
      return null;
    }
    return fail("invalid", "not found");
  }

  constructor(private readonly pages: MemoryPages) {}
  /** Who this device is signed in as: the in-memory core's account. */
  me: { email: string; name: string } = { email: "you@example.test", name: "You" };

  /** The workspace's state, made with this device's person as its owner the first time. */
  space(ws: string): WorkspaceServer {
    let s = this.spaces.get(ws);
    if (!s) {
      s = {
        members: [{ user: id(), name: this.me.name, email: this.me.email, role: "owner", addedAt: Date.now(), you: true }],
        invites: [],
        editorsCanInvite: false,
        allowGuests: true,
        inviteLink: null,
        inviteLinkDomains: "",
        deletedAt: null,
        access: new Map(),
        views: new Map(),
        viewers: new Map(),
        showViews: true,
      };
      this.spaces.set(ws, s);
    }
    return s;
  }

  /** Tests: someone else is in the workspace. */
  addMember(ws: string, email: string, role: string): void {
    const s = this.space(ws);
    s.members.push({ user: id(), name: email.split("@")[0]!, email, role, addedAt: Date.now(), you: false });
  }

  private role(ws: string): string {
    return this.space(ws).members.find((m) => m.you)?.role ?? fail("account", "not found");
  }

  /** The person's agents through the server (Settings → Agents → Tokens), as `agent_tokens.rs`
   *  keeps them. Tests read `tokenHashes` to tell which secret works. */
  readonly agentTokens: ServerAgent[] = [];
  readonly tokenHashes = new Map<string, string>();

  private tokens(method: string, path: string, body: unknown): unknown {
    const b = (body ?? {}) as Record<string, unknown>;
    const [, , , id, verb] = path.split("/");
    const find = () => this.agentTokens.find((t) => t.id === id) ?? fail("invalid", "not found");
    const access = (a: Record<string, unknown>, workspaces: string[] | null) => {
      const write = Boolean(a.write);
      return { write, journal: write && Boolean(a.journal), delete: write && Boolean(a.delete), publish: write && Boolean(a.publish), workspaces };
    };
    if (!id && method === "GET") return this.agentTokens;
    if (!id && method === "POST") {
      const name = String(b.name ?? "").trim();
      if (!name || name.length > 100) fail("invalid", "give the agent a name of up to 100 characters");
      const days = Number(b.days);
      if (!(days >= 1 && days <= 365)) fail("invalid", "a token lasts from 1 to 365 days");
      const workspaces = (b.workspaces as string[] | undefined) ?? [];
      if (!workspaces.length) fail("invalid", "choose at least one workspace");
      const now = Date.now();
      const t: ServerAgent = {
        id: String(b.id),
        name,
        kind: "token",
        access: access(b, workspaces),
        encryptedWorkspaces: [],
        tokenHint: String(b.tokenHint ?? ""),
        createdAt: now,
        lastUsedAt: null,
        expiresAt: now + days * 86400_000,
        expired: false,
      };
      this.agentTokens.unshift(t);
      this.tokenHashes.set(t.id, String(b.tokenHash));
      return { id: t.id, mcpUrl: MCP_URL, expiresAt: t.expiresAt };
    }
    if (id && !verb && method === "PATCH") {
      const t = find();
      t.access = access(b, t.access.workspaces);
      return t.access;
    }
    if (id && !verb && method === "DELETE") {
      this.agentTokens.splice(this.agentTokens.indexOf(find()), 1);
      this.tokenHashes.delete(id);
      return { status: "revoked" };
    }
    if (id && verb === "rotate" && method === "POST") {
      const old = find();
      if (old.kind !== "token" || old.expired) fail("invalid", "not found");
      const t: ServerAgent = { ...old, id: String(b.id), tokenHint: String(b.tokenHint ?? ""), lastUsedAt: null, unsigned: false };
      this.agentTokens.splice(this.agentTokens.indexOf(old), 1, t);
      this.tokenHashes.delete(old.id);
      this.tokenHashes.set(t.id, String(b.tokenHash));
      return { id: t.id, mcpUrl: MCP_URL, expiresAt: t.expiresAt };
    }
    return fail("invalid", "not found");
  }

  /** Connected calendars, as `crates/drusite-server/src/calendars` keeps them. */
  calendarAccounts: CalendarAccount[] = [];
  /** A Google sign-in in the browser: done on the next look. */
  private googlePending = false;
  private nextcloudPolls = new Map<string, number>();

  private calendars(method: string, path: string, body: unknown): unknown {
    const b = (body ?? {}) as Record<string, unknown>;
    const route = path.replace(/^api\/v1\/calendars\/?/, "").split("?")[0]!;
    const add = (kind: string, name: string, calendars: string[]) => {
      const a: CalendarAccount = {
        id: id(),
        kind,
        name,
        url: kind === "caldav" ? "https://cloud.example.test/remote.php/dav/" : null,
        problem: null,
        calendars: calendars.map((n, i) => ({ id: id(), name: n, color: ["#4f8ff7", "#e0794d", "#36a36f"][i % 3]!, shown: true })),
      };
      this.calendarAccounts.push(a);
      return a;
    };
    if (method === "GET" && route === "") {
      if (this.googlePending) {
        this.googlePending = false;
        add("google", "ada@example.test", ["Ada", "Holidays"]);
      }
      return { enabled: true, google: true, microsoft: false, accounts: this.calendarAccounts };
    }
    if (method === "GET" && route === "events") return this.calendarEvents(path);
    if (method === "POST" && route === "caldav") {
      if (b.password === "wrong") fail("invalid", "The server didn't accept the user name and password. With Nextcloud, use an app password (Settings → Security).");
      return { account: add("caldav", `${String(b.username)} on ${String(b.url).replace(/^https?:\/\//, "").split("/")[0]}`, ["Work"]).id };
    }
    if (method === "POST" && route === "feed") {
      if (!/^(https?|webcals?):\/\//.test(String(b.url))) fail("invalid", "That isn't a calendar's address (https://… or webcal://…).");
      return { account: add("ics", String(b.name || "School"), [String(b.name || "School")]).id };
    }
    if (method === "POST" && route === "nextcloud") {
      const flow = id();
      this.nextcloudPolls.set(flow, 0);
      return { flow, login: `${String(b.url).replace(/\/$/, "")}/index.php/login/v2/flow` };
    }
    const nc = /^nextcloud\/(.+)$/.exec(route);
    if (method === "POST" && nc) {
      const n = this.nextcloudPolls.get(nc[1]!);
      if (n === undefined) fail("invalid", "That sign-in has expired; start again.");
      if (n < 1) {
        this.nextcloudPolls.set(nc[1]!, n + 1);
        return { done: false };
      }
      this.nextcloudPolls.delete(nc[1]!);
      return { done: true, account: add("caldav", "ada on cloud.example.test", ["Personal", "Family"]).id };
    }
    const oauth = /^oauth\/(google|microsoft)$/.exec(route);
    if (method === "POST" && oauth) {
      if (oauth[1] === "microsoft") fail("unsupported", "This server isn't set up for Outlook and Microsoft 365; its admin adds an OAuth app first (docs/self-hosting/calendars.md).");
      this.googlePending = true;
      return { url: "https://accounts.example.test/o/oauth2/v2/auth?state=memory" };
    }
    const shown = /^shown\/(.+)$/.exec(route);
    if (method === "PATCH" && shown) {
      const c = this.calendarAccounts.flatMap((a) => a.calendars).find((c) => c.id === shown[1]);
      if (!c) fail("invalid", "not found");
      c.shown = Boolean(b.shown);
      return { shown: c.shown };
    }
    const acc = /^accounts\/([^/]+)(\/refresh)?$/.exec(route);
    if (acc) {
      const i = this.calendarAccounts.findIndex((a) => a.id === acc[1]);
      if (i < 0) fail("invalid", "not found");
      if (method === "DELETE") this.calendarAccounts.splice(i, 1);
      return null;
    }
    return fail("invalid", "not found");
  }

  /** Events around the range asked for: one today, one tomorrow evening, a whole day after. */
  private calendarEvents(path: string): unknown {
    const from = new Date(new URL(`https://x/${path}`).searchParams.get("from") ?? Date.now());
    const day = (n: number, h: number, m = 0) => {
      const d = new Date(from);
      d.setDate(d.getDate() + n);
      d.setHours(h, m, 0, 0);
      return d;
    };
    const iso = (d: Date) => d.toISOString().replace(/\.\d{3}Z$/, "Z");
    const ymd = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
    const events: unknown[] = [];
    for (const a of this.calendarAccounts) {
      for (const c of a.calendars.filter((c) => c.shown)) {
        const base = { calendar: c.id, calendarName: c.name, color: c.color, location: null, link: null };
        if (c.name === "Work" || c.name === "Ada" || c.name === "Personal") {
          events.push({ ...base, id: `${c.id}:review`, title: "Design review", start: iso(day(0, 23, 30)), end: iso(day(1, 0, 15)), allDay: false, attendees: [{ name: "Grace Hopper", email: "grace@example.test" }], meetingUrl: "https://meet.google.com/abc-defg-hij" });
          events.push({ ...base, id: `${c.id}:roadmap`, title: "Roadmap review", start: iso(day(1, 18)), end: iso(day(1, 19)), allDay: false, attendees: [{ name: null, email: "sam@example.test" }], meetingUrl: null });
        } else {
          events.push({ ...base, id: `${c.id}:term`, title: "Term starts", start: ymd(day(2, 0)), end: ymd(day(3, 0)), allDay: true, attendees: [], meetingUrl: null });
        }
      }
    }
    return { events, problems: [] };
  }

  call(ws: string, method: string, path: string, body: unknown): unknown {
    if (path === "api/v1/calendars" || path.startsWith("api/v1/calendars/") || path.startsWith("api/v1/calendars?")) return this.calendars(method, path, body);
    if (path === "api/v1/agent-tokens" || path.startsWith("api/v1/agent-tokens/")) return this.tokens(method, path, body);
    if (path === "api/v1/fonts" || path.startsWith("api/v1/fonts/")) return this.fonts(method, path, body);
    if (path === "api/v1/workspaces/deleted") {
      return [...this.spaces.entries()]
        .filter(([, s]) => s.deletedAt !== null && s.members.some((m) => m.you && m.role === "owner"))
        .map(([w, s]) => ({ id: w, name: "Deleted workspace", deletedForGoodAt: s.deletedAt! + 30 * 86400_000 }));
    }
    const restore = /^api\/v1\/workspaces\/([^/]+)\/restore$/.exec(path);
    if (restore) {
      this.space(restore[1]!).deletedAt = null;
      return null;
    }
    const b = (body ?? {}) as Record<string, unknown>;
    const s = this.space(ws);
    const role = this.role(ws);
    const owner = role === "owner";
    const route = path.replace(/^ws\/?/, "").replace(`api/v1/workspaces/${ws}/`, "");
    const [head, second, third, fourth] = route.split("/");
    switch (`${method} ${head ?? ""}${second ? "/:" : ""}${third ? `/${third}` : ""}`) {
      case "GET members":
        return {
          members: s.members,
          invites: role === "viewer" ? [] : s.invites,
          editorsCanInvite: s.editorsCanInvite,
          allowGuests: s.allowGuests,
          inviteLink: owner ? s.inviteLink : null,
          inviteLinkDomains: s.inviteLinkDomains,
          role,
          canEmail: false,
          invitesCreateAccounts: true,
        };
      case "POST invites": {
        if (typeof b.page !== "string" && !(owner || (role === "editor" && s.editorsCanInvite))) fail("account", "only owners can invite people to this workspace");
        const out = [];
        for (const email of b.emails as string[]) {
          if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) fail("account", `“${email}” isn't an email address`);
          if (typeof b.page === "string") {
            const { added } = this.sharePage(s, b.page, email, b.role as string);
            out.push({ email, link: added ? null : `https://notes.example.test/join/${id()}`, sent: false, added });
            continue;
          }
          if (s.members.some((m) => m.email.toLowerCase() === email.toLowerCase())) {
            out.push({ email, link: null, sent: false, added: true });
            continue;
          }
          const invite = { id: id(), email, role: b.role as string, page: (b.page as string) ?? null, expiresAt: Date.now() + 7 * 86400_000 };
          s.invites.unshift(invite);
          out.push({ email, link: `https://notes.example.test/join/${invite.id}`, sent: false, added: false });
        }
        return out;
      }
      case "DELETE invites/:":
        s.invites = s.invites.filter((i) => i.id !== second);
        return null;
      case "POST invites/:/renew": {
        const i = s.invites.find((x) => x.id === second) ?? fail("account", "not found");
        return { email: i.email, link: `https://notes.example.test/join/${id()}`, sent: false, added: false };
      }
      case "PATCH members/:": {
        if (!owner) fail("account", "only the workspace's owners can do that");
        const m = s.members.find((x) => x.user === second) ?? fail("account", "not found");
        if (m.role === "owner" && b.role !== "owner" && s.members.filter((x) => x.role === "owner").length <= 1)
          fail("account", "make someone else an owner first: a workspace needs one");
        m.role = b.role as string;
        return null;
      }
      case "DELETE members/:": {
        const m = s.members.find((x) => x.user === second) ?? fail("account", "not found");
        if (!m.you && !owner) fail("account", "only the workspace's owners can do that");
        if (m.role === "owner" && s.members.filter((x) => x.role === "owner").length <= 1)
          fail("account", "make someone else an owner first: a workspace needs one");
        s.members = s.members.filter((x) => x !== m);
        return null;
      }
      case "PATCH settings":
        if (!owner) fail("account", "only the workspace's owners can do that");
        if (typeof b.editorsCanInvite === "boolean") s.editorsCanInvite = b.editorsCanInvite;
        if (typeof b.allowGuests === "boolean") s.allowGuests = b.allowGuests;
        return null;
      case "POST invite-link":
        if (!owner) fail("account", "only the workspace's owners can do that");
        s.inviteLink = (b.role as string | null) ?? null;
        s.inviteLinkDomains = (b.domains as string) ?? "";
        return { link: s.inviteLink ? `https://notes.example.test/join/${id()}` : null };
      case "GET encryption?checks=files":
        return { encryption: "standard", converting: null, documents: 0, documentsLeft: 0, treesLeft: 0, filesLeft: 0, withoutKeys: [], agents: [] };
      case "DELETE ":
        if (!owner) fail("account", "only the workspace's owners can do that");
        s.deletedAt = Date.now();
        return null;
      default:
        return this.more(ws, s, role, method, head ?? "", second, third, b, fourth);
    }
  }

  /** Page access, and analytics. */
  more(
    ws: string,
    s: WorkspaceServer,
    role: string,
    method: string,
    head: string,
    second: string | undefined,
    third: string | undefined,
    body: Record<string, unknown>,
    fourth?: string,
  ): unknown {
    const me = s.members.find((m) => m.you)!;
    if (head === "trees" && method === "GET") return [];
    if (head === "views" && method === "POST") {
      for (const v of (body.views as { page: string; at: number }[]) ?? []) {
        const day = new Date(v.at).toISOString().slice(0, 10);
        const days = s.views.get(v.page) ?? new Map<string, number>();
        days.set(day, (days.get(day) ?? 0) + 1);
        s.views.set(v.page, days);
        if (s.showViews) {
          const who = s.viewers.get(v.page) ?? new Map();
          who.set(me.email, { name: me.name, email: me.email, last: v.at });
          s.viewers.set(v.page, who);
        }
      }
      return { counted: ((body.views as unknown[]) ?? []).length };
    }
    if (head === "view-history") {
      if (method === "PUT") {
        s.showViews = !!body.show;
        if (!s.showViews) for (const who of s.viewers.values()) who.delete(me.email);
      }
      return { show: s.showViews };
    }
    if (head === "updates" && method === "GET") return [];
    if (head === "pages" && second && third?.startsWith("analytics")) {
      const days = [...(s.views.get(second) ?? new Map<string, number>()).entries()].map(([day, members]) => ({ day, members, public: 0 }));
      const total = days.reduce((n, d) => n + d.members, 0);
      return {
        enabled: true,
        days,
        total,
        publicTotal: 0,
        viewers: role === "viewer" ? null : [...(s.viewers.get(second)?.values() ?? [])].map((v) => ({ name: v.name, email: v.email, at: v.last, you: v.email === me.email, agent: null })),
        createdBy: { name: me.name, email: me.email, at: Date.now() - 3600_000, you: true, agent: null },
        editedBy: [{ name: me.name, email: me.email, at: Date.now() - 60_000, you: true, agent: null }],
        showViews: s.showViews,
        onlyYou: s.members.length < 2,
      };
    }
    if (head === "pages" && second) {
      const page = second;
      const access = () => {
        const a = s.access.get(page);
        const section = this.pages.section(page);
        const people = section === "workspace" ? [] : [{ user: me.user, name: me.name, email: me.email, role: "editor", guest: false, you: true }, ...(a?.people ?? []).map((p) => ({ user: p.email, name: p.name, email: p.email, role: p.role, guest: p.guest, you: false }))];
        return {
          tree: section === "workspace" ? null : `tree-${page}`,
          everyone: section === "workspace" ? "editor" : (a?.everyone ?? null),
          people,
          private: section === "private",
          canShare: role !== "viewer",
          guestsAllowed: s.allowGuests,
        };
      };
      if (third === "access" && method === "GET") return access();
      if (third === "move" && method === "POST") {
        if (role === "viewer") fail("account", "only members who can edit can move pages");
        const to = body.to === "private" ? "private" : "workspace";
        if (to === "workspace") s.access.delete(page);
        this.pages.setSection(page, to);
        return access();
      }
      if (third === "access" && method === "PATCH" && !fourth) {
        const a = s.access.get(page) ?? { everyone: null, people: [] };
        a.everyone = (body.everyone as string | null) ?? null;
        s.access.set(page, a);
        if (this.pages.section(page) === "workspace" && a.everyone === null) this.pages.setSection(page, "private");
        return access();
      }
      if (third === "access" && fourth) {
        const a = s.access.get(page) ?? { everyone: null, people: [] };
        if (method === "DELETE") a.people = a.people.filter((p) => p.email !== fourth);
        else a.people = a.people.map((p) => (p.email === fourth ? { ...p, role: body.role as string } : p));
        s.access.set(page, a);
        if (this.pages.section(page) !== "workspace") this.pages.setSection(page, a.people.length > 0 ? "shared" : "private");
        return access();
      }
    }
    void ws;
    fail("account", `the test server has no ${method} ${head}/${second ?? ""}/${third ?? ""}`);
  }

  /** Inviting to a page: a member gets it at once; anyone else a link, as a guest. */
  private sharePage(s: WorkspaceServer, page: string, email: string, role: string): { added: boolean } {
    const a = s.access.get(page) ?? { everyone: null, people: [] };
    const member = s.members.find((m) => m.email.toLowerCase() === email.toLowerCase());
    if (!a.people.some((p) => p.email === email)) a.people.push({ email, name: email.split("@")[0]!, role, guest: !member });
    s.access.set(page, a);
    if (this.pages.section(page) === "private") this.pages.setSection(page, "shared");
    if (this.pages.section(page) === "workspace" && !member) a.everyone = "editor";
    return { added: !!member };
  }
}
