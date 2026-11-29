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

export class MemoryServer {
  private readonly spaces = new Map<string, WorkspaceServer>();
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

  call(ws: string, method: string, path: string, body: unknown): unknown {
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
    const [head, second, third] = route.split("/");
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
        if (!(owner || (role === "editor" && s.editorsCanInvite))) fail("account", "only owners can invite people to this workspace");
        const out = [];
        for (const email of b.emails as string[]) {
          if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) fail("account", `“${email}” isn't an email address`);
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
      case "DELETE ":
        if (!owner) fail("account", "only the workspace's owners can do that");
        s.deletedAt = Date.now();
        return null;
      default:
        return this.more(ws, s, role, method, head ?? "", second, third, b);
    }
  }

  /** Page access and analytics: filled in by the features that need them. */
  more(
    _ws: string,
    _s: WorkspaceServer,
    _role: string,
    method: string,
    head: string,
    second: string | undefined,
    third: string | undefined,
    _body: Record<string, unknown>,
  ): unknown {
    fail("account", `the test server has no ${method} ${head}/${second ?? ""}/${third ?? ""}`);
  }
}
