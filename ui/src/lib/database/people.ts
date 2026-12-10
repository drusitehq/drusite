// SPDX-License-Identifier: AGPL-3.0-or-later

// Who a people property offers, as Notion's does: the people who can open the database. Signed
// in to a server, that's every member when the whole workspace has the database, and whoever it's
// shared with by name, guests too. The server is asked about the database's own page, since its
// rows go wherever it goes. Viewers are offered with editors: Notion lists everyone with access.
//
// Without a server to ask (signed out, a workspace only on this device), or offline before the
// first answer, nobody can say who has access: the signed-in account and the people already in
// the database are offered, and an email can be typed.
//
// Answers are kept for the session, so the list shows at once and still works offline.

import type { CoreClient } from "../../core/client";
import type { PageId, Person } from "../../core/types";

/** Someone who can be picked. */
export interface Candidate {
  person: Person;
  you: boolean;
  guest: boolean;
}

export interface Directory {
  people: Candidate[];
  /** The server's list: only these can be picked, nothing typed. */
  server: boolean;
}

/** The fields of `GET ws/members` and `GET ws/pages/…/access` this needs. */
interface Someone {
  name: string;
  email: string;
  you: boolean;
  guest?: boolean;
}

const byDatabase = new Map<PageId, Directory>();
const membersOf = new Map<string, Someone[]>();
const warmed = new Set<PageId>();

/** People are known by email; addresses differ only in case. */
export const samePerson = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The last answer for `database`, if there was one this session. */
export function known(database: PageId): Directory | null {
  return byDatabase.get(database) ?? null;
}

/** Everyone `database` can be assigned to, from the server when it can say. */
export async function whoCanOpen(client: CoreClient, database: PageId): Promise<Directory> {
  const account = await client.accountStatus().catch(() => null);
  const signedIn = !!account && account.phase !== "signedOut" && !!account.server;
  const workspace = signedIn ? (await client.listWorkspaces().catch(() => [])).find((w) => w.current) : undefined;
  // A workspace only on this device has no one else in it.
  if (!workspace?.role) return local(client, database, signedIn ? account.email : null);
  try {
    const access = await client.api<{ everyone: string | null; people: Someone[] }>("GET", `ws/pages/${database}/access`);
    let members: Someone[] = [];
    if (access.everyone !== null) {
      // A guest can't list the members, only the people named on the page.
      members = await client.api<{ members: Someone[] }>("GET", "ws/members").then(
        (v) => v.members,
        () => membersOf.get(workspace.id) ?? [],
      );
      membersOf.set(workspace.id, members);
    }
    const out: Directory = { people: listed([...members, ...access.people]), server: true };
    byDatabase.set(database, out);
    return out;
  } catch {
    // Offline, most likely: the last answer, or the workspace's members, or what's here.
    const last = byDatabase.get(database);
    if (last) return last;
    const members = membersOf.get(workspace.id);
    if (members?.length) return { people: listed(members), server: true };
    return local(client, database, account?.email ?? null);
  }
}

/** Asks ahead, once a session, so the first popover opens on the list; nothing is said if it can't. */
export function warm(client: CoreClient, database: PageId): void {
  if (warmed.has(database)) return;
  warmed.add(database);
  void whoCanOpen(client, database).catch(() => {});
}

/** The people already in the database, and the signed-in account. */
async function local(client: CoreClient, database: PageId, email: string | null): Promise<Directory> {
  const seen: Candidate[] = [];
  const add = (p: Person, you: boolean) => {
    const same = seen.find((c) => samePerson(c.person.id, p.id));
    if (same) same.you ||= you;
    else seen.push({ person: p, you, guest: false });
  };
  try {
    const r = await client.queryView(database, null);
    for (const g of r.groups) for (const row of g.rows) for (const c of row.cells) if (c.value?.type === "people") for (const p of c.value.value) add(p, false);
  } catch {
    // No rows to read: only the account, then.
  }
  if (email) add({ id: email, name: email.split("@")[0]!, email }, true);
  return { people: sorted(seen), server: false };
}

/** The server's people as candidates, once each, you first, then by name. */
function listed(people: Someone[]): Candidate[] {
  const out: Candidate[] = [];
  for (const s of people) {
    if (!s.email) continue;
    const same = out.find((c) => samePerson(c.person.id, s.email));
    if (same) {
      same.you ||= s.you;
      // A member named on the page is a member, not a guest.
      same.guest &&= !!s.guest;
    } else out.push({ person: { id: s.email, name: s.name || s.email.split("@")[0]!, email: s.email }, you: s.you, guest: !!s.guest });
  }
  return sorted(out);
}

function sorted(list: Candidate[]): Candidate[] {
  return list.sort((a, b) => Number(b.you) - Number(a.you) || a.person.name.localeCompare(b.person.name, undefined, { sensitivity: "base" }));
}
