// SPDX-License-Identifier: AGPL-3.0-or-later

// What agents changed, as the core lists it (crates/drusite-core/src/agent_activity.rs): the
// filters a call passes, and the search, which finds a call when every word is in its summary,
// case and accents ignored (drusite_model::search::summary_matches). For the browser's own list
// and the in-memory core, which do in TypeScript what the core does in Rust.

import type { AgentActivityQuery, AgentCall, AgentCursor } from "./types";

const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** Whether a call passes the query's search and filters. */
export function passes(q: AgentActivityQuery, c: AgentCall): boolean {
  const summary = fold(c.summary);
  return (
    (q.search ?? "")
      .split(/\s+/)
      .filter(Boolean)
      .every((w) => summary.includes(fold(w))) &&
    (q.agent == null || c.agent === q.agent) &&
    (q.since == null || c.at >= q.since) &&
    (q.until == null || c.at < q.until) &&
    (q.undone == null || (c.undoneAt !== null) === q.undone)
  );
}

/** Whether `a` is listed before (is newer than) `b`: by time, then by ID. */
export function newer(a: AgentCursor, b: AgentCursor): boolean {
  return a.at > b.at || (a.at === b.at && a.id > b.id);
}
