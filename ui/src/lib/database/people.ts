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
import type { PageId, PageInfo, Person, RowView } from "../../core/types";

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
  return byDatabase.get(database) ?? answered.get(database) ?? null;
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

/** Every row of `database`, whatever its views filter out: the pages under it. (A view's query
 *  answers only the rows its filter lets through, so a picker reading one would miss the rest.) */
export async function rowsOf(client: CoreClient, database: PageId): Promise<PageInfo[]> {
  const pages = await client.listPages();
  const byId = new Map(pages.map((p) => [p.id, p]));
  const order = byId.get(database)?.children ?? [];
  // A template (the journal's) is no row.
  const rows = pages.filter((p) => p.parent === database && !p.template);
  return rows.sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
}

/** What's been read, this session, of the rows a database's first view leaves out: which rows,
 *  and the people on them. Each such row costs a call of its own (the core has no query without
 *  a filter), so it's read once, not on every opening of the database, a row or the picker. */
interface Elsewhere {
  rows: Set<PageId>;
  people: Map<string, Person>;
}
const elsewhere = new Map<PageId, Elsewhere>();
const answered = new Map<PageId, Directory>();
/** How many left-out rows are read at a time, and how many an answer waits for: the rest are
 *  read after it, for the next one. */
const AT_ONCE = 16;
const WAIT_FOR = 128;

function elsewhereIn(database: PageId): Elsewhere {
  let e = elsewhere.get(database);
  if (!e) elsewhere.set(database, (e = { rows: new Set(), people: new Map() }));
  return e;
}

/** People just put on a row of `database` where no server lists who can be picked: they're
 *  offered from then on, whichever row it was (one the first view leaves out isn't read again). */
export function noted(database: PageId, people: Person[]): void {
  const e = elsewhereIn(database);
  for (const p of people) if (!p.agent && !e.people.has(p.id.toLowerCase())) e.people.set(p.id.toLowerCase(), p);
}

/** Reads `rows` a few at a time, keeping the people on them. One that couldn't be read is tried
 *  again next time. */
async function readRows(client: CoreClient, e: Elsewhere, rows: PageId[]): Promise<void> {
  for (let i = 0; i < rows.length; i += AT_ONCE) {
    await Promise.all(
      rows.slice(i, i + AT_ONCE).map(async (id) => {
        const row = await client.rowCells(id).then(
          (r) => r.row,
          () => null,
        );
        if (!row) return void e.rows.delete(id);
        for (const c of row.cells) if (c.value?.type === "people") for (const p of c.value.value) if (!e.people.has(p.id.toLowerCase())) e.people.set(p.id.toLowerCase(), p);
      }),
    );
  }
}

/** The people already in the database, and the signed-in account. */
async function local(client: CoreClient, database: PageId, email: string | null): Promise<Directory> {
  const seen: Candidate[] = [];
  const add = (p: Person, you: boolean) => {
    const same = seen.find((c) => samePerson(c.person.id, p.id));
    if (same) same.you ||= you;
    else seen.push({ person: p, you, guest: false });
  };
  const e = elsewhereIn(database);
  try {
    const r = await client.queryView(database, null);
    const got = new Set<PageId>();
    for (const g of r.groups)
      for (const row of g.rows) {
        got.add(row.id);
        for (const c of row.cells) if (c.value?.type === "people") for (const p of c.value.value) add(p, false);
      }
    // The first view's filter left rows out: the ones not read yet this session are, so the
    // people only on those are offered too. A long database answers after the first of them and
    // reads on, a few at a time, for the next asking.
    if (r.shown < r.total && r.schema.properties.some((p) => p.kind.type === "people")) {
      const rest = (await rowsOf(client, database)).map((p) => p.id).filter((id) => !got.has(id) && !e.rows.has(id));
      // Taken before any is read, so two askers at once don't both read them.
      for (const id of rest) e.rows.add(id);
      await readRows(client, e, rest.slice(0, WAIT_FOR));
      void readRows(client, e, rest.slice(WAIT_FOR));
    }
  } catch {
    // No rows to read (a page, with people in a property of its own): whoever pages have in
    // theirs, the account, and whoever was found before.
    for (const page of await client.listPages().catch(() => []))
      for (const { value } of page.properties) if (value.type === "typed" && value.value.kind.type === "people" && value.value.value?.type === "people") for (const p of value.value.value.value) add(p, false);
  }
  for (const p of e.people.values()) add(p, false);
  if (email) add({ id: email, name: email.split("@")[0]!, email }, true);
  const out: Directory = { people: sorted(seen), server: false };
  answered.set(database, out);
  return out;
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
