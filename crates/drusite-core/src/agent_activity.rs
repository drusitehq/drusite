// SPDX-License-Identifier: AGPL-3.0-or-later

//! What agents changed, a page at a time (DRU-23): the list in Settings → Agents, newest first,
//! with a search and filters. A list has two sources on the apps: this device's calls (its local
//! MCP endpoint) and the server's. Each gives a page and where it stopped; [`merge`] makes one
//! page of them, and a cursor (the last call shown) that both sources go on from.

use crate::api::{AgentActivityQuery, AgentCall, AgentCursor};

/// Calls to a page, unless the query asks for another number.
pub const PAGE: u32 = 25;
/// The most to a page.
pub const MAX_PAGE: u32 = 100;

impl AgentActivityQuery {
    /// How many calls to a page.
    pub fn page_size(&self) -> u32 {
        self.limit.unwrap_or(PAGE).clamp(1, MAX_PAGE)
    }

    /// The search's words, if it has any.
    pub fn words(&self) -> Option<&str> {
        self.search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Whether a call passes the search and filters (wherever it is in the list).
    pub fn passes(&self, call: &AgentCall) -> bool {
        self.words()
            .is_none_or(|w| drusite_model::search::summary_matches(&call.summary, w))
            && self.agent.as_deref().is_none_or(|a| call.agent == a)
            && self.since.is_none_or(|t| call.at >= t)
            && self.until.is_none_or(|t| call.at < t)
            && self.undone.is_none_or(|u| call.undone_at.is_some() == u)
    }

    /// Whether a call comes after the page the query starts from.
    pub fn after_cursor(&self, call: &AgentCall) -> bool {
        self.after.as_ref().is_none_or(|c| older(call, c))
    }
}

/// Where a page that ends with `call` stops.
pub fn cursor_of(call: &AgentCall) -> AgentCursor {
    AgentCursor {
        at: call.at,
        id: call.id.clone(),
    }
}

/// Whether `call` is listed after (is older than) the cursor's call: by time, then by ID.
fn older(call: &AgentCall, cursor: &AgentCursor) -> bool {
    (call.at, call.id.as_str()) < (cursor.at, cursor.id.as_str())
}

/// One source's page of calls, newest first, and where it stopped: `next` is set when it may have
/// more, and every call of it that passes, newer than `next`, is in `calls`.
#[derive(Debug, Default)]
pub struct SourcePage {
    pub calls: Vec<AgentCall>,
    pub next: Option<AgentCursor>,
}

/// One page of `limit` calls from several sources' pages, and where it stops. Past the newest
/// point a source stopped at, what it has isn't known yet: the page ends there, and the next one
/// asks every source from there on, so nothing is skipped or shown twice.
pub fn merge(limit: usize, sources: Vec<SourcePage>) -> (Vec<AgentCall>, Option<AgentCursor>) {
    let boundary = sources
        .iter()
        .filter_map(|s| s.next.as_ref())
        .max_by(|a, b| (a.at, a.id.as_str()).cmp(&(b.at, b.id.as_str())))
        .cloned();
    let mut calls: Vec<AgentCall> = sources
        .into_iter()
        .flat_map(|s| s.calls)
        .filter(|c| boundary.as_ref().is_none_or(|b| !older(c, b)))
        .collect();
    calls.sort_by(|a, b| (b.at, b.id.as_str()).cmp(&(a.at, a.id.as_str())));
    if calls.len() > limit {
        calls.truncate(limit);
        let next = calls.last().map(cursor_of);
        return (calls, next);
    }
    (calls, boundary)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::api::AgentSource;

    fn call(id: &str, at: i64, source: AgentSource) -> AgentCall {
        AgentCall {
            id: id.to_owned(),
            source,
            agent: "Claude Code".to_owned(),
            tool: "append_to_page".to_owned(),
            summary: format!("Added a block to “{id}”"),
            at,
            undone_at: None,
            pages: Vec::new(),
        }
    }

    fn ids(calls: &[AgentCall]) -> Vec<&str> {
        calls.iter().map(|c| c.id.as_str()).collect()
    }

    /// Two sources, read a page at a time from each with the merged cursor, give every call once,
    /// in order, however they interleave.
    #[test]
    fn pages_of_two_sources_list_every_call_once_in_order() {
        let device: Vec<AgentCall> = [(9, "d9"), (7, "d7"), (7, "d7b"), (3, "d3"), (1, "d1")]
            .iter()
            .map(|(at, id)| call(id, *at, AgentSource::Device))
            .collect();
        let server: Vec<AgentCall> = [(8, "s8"), (7, "s7"), (6, "s6"), (2, "s2")]
            .iter()
            .map(|(at, id)| call(id, *at, AgentSource::Server))
            .collect();
        let page_of = |all: &[AgentCall], q: &AgentActivityQuery, n: usize| {
            let mut calls: Vec<AgentCall> =
                all.iter().filter(|c| q.after_cursor(c)).cloned().collect();
            calls.sort_by(|a, b| (b.at, &b.id).cmp(&(a.at, &a.id)));
            let more = calls.len() > n;
            calls.truncate(n);
            let next = more.then(|| cursor_of(calls.last().unwrap()));
            SourcePage { calls, next }
        };
        let mut q = AgentActivityQuery {
            limit: Some(2),
            ..Default::default()
        };
        let mut seen = Vec::new();
        loop {
            let (calls, next) = merge(2, vec![page_of(&device, &q, 2), page_of(&server, &q, 2)]);
            assert!(calls.len() <= 2);
            seen.extend(calls.into_iter().map(|c| c.id));
            match next {
                Some(n) => q.after = Some(n),
                None => break,
            }
        }
        assert_eq!(
            seen,
            ["d9", "s8", "s7", "d7b", "d7", "s6", "d3", "s2", "d1"]
        );
    }

    /// Two sources that each stopped at the end of a full page: the next page starts after the
    /// last call shown, so the calls held back (here d7 and s7) come on it, none skipped.
    #[test]
    fn calls_held_back_at_a_page_boundary_come_on_the_next_page() {
        let device = |after: Option<&AgentCursor>| {
            let all = [
                call("d9", 9, AgentSource::Device),
                call("d7", 7, AgentSource::Device),
                call("d1", 1, AgentSource::Device),
            ];
            let rest: Vec<AgentCall> = all
                .into_iter()
                .filter(|c| after.is_none_or(|a| older(c, a)))
                .collect();
            let next = (rest.len() > 2).then(|| cursor_of(&rest[1]));
            SourcePage {
                calls: rest.into_iter().take(2).collect(),
                next,
            }
        };
        let server = |after: Option<&AgentCursor>| {
            let all = [
                call("s8", 8, AgentSource::Server),
                call("s7", 7, AgentSource::Server),
                call("s2", 2, AgentSource::Server),
            ];
            let rest: Vec<AgentCall> = all
                .into_iter()
                .filter(|c| after.is_none_or(|a| older(c, a)))
                .collect();
            let next = (rest.len() > 2).then(|| cursor_of(&rest[1]));
            SourcePage {
                calls: rest.into_iter().take(2).collect(),
                next,
            }
        };
        let (first, next) = merge(2, vec![device(None), server(None)]);
        assert_eq!(ids(&first), ["d9", "s8"]);
        let next = next.unwrap();
        let (second, next) = merge(2, vec![device(Some(&next)), server(Some(&next))]);
        assert_eq!(ids(&second), ["s7", "d7"]);
        let next = next.unwrap();
        let (third, next) = merge(2, vec![device(Some(&next)), server(Some(&next))]);
        assert_eq!(ids(&third), ["s2", "d1"]);
        assert!(next.is_none());
    }

    /// A source that stopped reading (a search through a long history) ends the page where it
    /// stopped: the other's older calls wait for the next page.
    #[test]
    fn a_page_ends_where_a_source_stopped_reading() {
        let device = SourcePage {
            calls: vec![
                call("d9", 9, AgentSource::Device),
                call("d2", 2, AgentSource::Device),
            ],
            next: None,
        };
        let server = SourcePage {
            calls: vec![call("s8", 8, AgentSource::Server)],
            next: Some(AgentCursor {
                at: 5,
                id: "x".to_owned(),
            }),
        };
        let (calls, next) = merge(25, vec![device, server]);
        assert_eq!(ids(&calls), ["d9", "s8"]);
        assert_eq!(next.unwrap().at, 5);
    }

    #[test]
    fn filters_and_search_pick_calls() {
        let mut c = call("a", 100, AgentSource::Device);
        c.summary = "Replaced 4 blocks in “Oracle Cloud”".to_owned();
        let q = |f: fn(&mut AgentActivityQuery)| {
            let mut q = AgentActivityQuery::default();
            f(&mut q);
            q
        };
        assert!(q(|q| q.search = Some(" cloud ORACLE ".into())).passes(&c));
        assert!(!q(|q| q.search = Some("oracle journal".into())).passes(&c));
        assert!(q(|q| q.agent = Some("Claude Code".into())).passes(&c));
        assert!(!q(|q| q.agent = Some("Hermes".into())).passes(&c));
        assert!(q(|q| (q.since, q.until) = (Some(100), Some(101))).passes(&c));
        assert!(!q(|q| q.until = Some(100)).passes(&c));
        assert!(q(|q| q.undone = Some(false)).passes(&c));
        assert!(!q(|q| q.undone = Some(true)).passes(&c));
        assert_eq!(q(|q| q.limit = Some(1000)).page_size(), MAX_PAGE);
        assert_eq!(q(|_| ()).page_size(), PAGE);
    }
}
