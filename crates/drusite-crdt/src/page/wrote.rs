// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who wrote a line, as the page's own changes show it.
//!
//! What a page says of who wrote an answer (the records of `page/clash`, and the message of a
//! change that wrote someone's text again) is text like any other: whoever can edit the page can
//! write it. Who made a change is not, as the server and the sealed entries hold each change to
//! its writer. So what the page says is only where to look. A name counts when that writer's own
//! typing left a line reading just so, in the page as they had it then. Nobody is named for a line
//! that reads otherwise now, whether that's by what someone typed in it, took out of it, or put
//! around what they had written.

use drusite_model::table;
use loro::{ChangeMeta, Frontiers, ID};

use super::apart::MOVED;
use super::clash::Written;
use super::{Page, Past};
use crate::MARKER;

/// The most work done for the names of one page's answers, in about a microsecond each. A page that
/// needs more was made to: the rest of its answers have no name.
const MOST_WORK: usize = 1_000_000;
/// The most changes looked at that one writer made in the second a claim names.
const MOST_TRIES: usize = 32;
/// The most changes followed from one to the next.
const MOST_STEPS: usize = 10_000;
/// How often what was written again can have been written again before.
const DEEP: usize = 4;
/// The most lines that read alike looked at in one version.
const MOST_ALIKE: usize = 20;

/// A line, and who the page says wrote it: nothing to show before [`Writers::who`] found it so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// How it reads. Two, where what's around an answer may have had a space more.
    pub(super) readings: Vec<String>,
    /// It's a block's whole text, not a line in one.
    pub(super) whole: bool,
    /// The likeliest first.
    pub(super) by: Vec<Written>,
}

impl Said {
    pub(super) fn of(readings: Vec<String>, whole: bool) -> Self {
        Self {
            readings,
            whole,
            by: Vec::new(),
        }
    }

    /// The writers named.
    pub fn peers(&self) -> impl Iterator<Item = u64> + '_ {
        self.by.iter().map(|w| w.peer)
    }

    fn reads(&self, line: &str) -> Option<usize> {
        let same = |r: &String| r.split_whitespace().eq(line.split_whitespace());
        self.readings.iter().position(same)
    }
}

/// Finds out who wrote lines, from one page's changes.
#[derive(Debug)]
pub struct Writers<'a> {
    page: &'a Page,
    /// The page as it was after the last operation looked at.
    then: Option<(Past, ID)>,
    left: usize,
    /// How many changes, writers and letters the page has: what going back in it costs depends on.
    size: [usize; 3],
}

/// Whether a change with this message is its writer's own writing, and not something written again
/// or put back.
fn typed(message: Option<&str>) -> bool {
    message.is_none_or(|m| {
        m == "folder" || m == "meeting" || m.starts_with("agent:") || m.starts_with("import:")
    })
}

/// Who a change that wrote someone's text again says wrote it.
pub(super) fn moved_from(message: Option<&str>) -> Option<Written> {
    let (peer, at) = message?.strip_prefix(MOVED)?.split_once(':')?;
    Some(Written {
        peer: peer.parse().ok()?,
        at: at.parse().ok()?,
    })
}

fn last_of(change: &ChangeMeta) -> ID {
    let len = i32::try_from(change.len).unwrap_or(i32::MAX);
    ID::new(
        change.id.peer,
        change.id.counter.saturating_add(len).saturating_sub(1),
    )
}

impl Page {
    pub fn writers(&self) -> Writers<'_> {
        let changes = self.inner.doc.len_changes();
        let letters = self.inner.layout.body_len();
        Writers {
            page: self,
            then: None,
            left: MOST_WORK,
            size: [changes, self.version().len(), letters],
        }
    }

    /// What whoever made operation `id` had just before it: a page only they can have had, whatever
    /// anyone writes since.
    pub(super) fn before(&self, id: ID) -> Option<Self> {
        let doc = &self.inner.doc;
        // A choice says which operation it is, and could say anything.
        let change = doc
            .oplog_vv()
            .includes_id(id)
            .then(|| doc.get_change(id))??;
        let mut had = doc.frontiers_to_vv(&change.deps)?;
        if id.counter > change.id.counter {
            had.insert(id.peer, id.counter);
        }
        self.fork_at(&had).ok()
    }
}

impl Writers<'_> {
    /// Whether there's work left for a text this long.
    pub(super) fn may_read(&mut self, letters: usize) -> bool {
        let left = self.left.checked_sub(letters);
        self.left = left.unwrap_or(0);
        left.is_some()
    }

    /// Who wrote the line, if one of those named did, and which reading of it they left.
    pub(super) fn find(&mut self, line: &Said) -> Option<(Written, usize)> {
        line.by.iter().find_map(|&by| self.check(line, by, DEEP))
    }

    /// Who wrote the line, if one of those named did.
    pub fn who(&mut self, line: &Said) -> Option<Written> {
        self.find(line).map(|(by, _)| by)
    }

    fn check(&mut self, line: &Said, by: Written, deep: usize) -> Option<(Written, usize)> {
        for change in self.made_at(by) {
            let message = change.message.as_deref();
            if typed(message) {
                if let Some(reading) = self.left_it(&change, line) {
                    let by = Written {
                        peer: change.id.peer,
                        at: change.timestamp,
                    };
                    return Some((by, reading));
                }
            } else if deep > 0
                && let Some(from) = moved_from(message)
                && let Some(found) = self.check(line, from, deep - 1)
            {
                return Some(found);
            }
        }
        None
    }

    /// The changes in the page's text that a writer made at a time, the latest first, without those
    /// that say nothing of who wrote what they did: what was repeated, or put back.
    fn made_at(&mut self, by: Written) -> Vec<ChangeMeta> {
        let doc = &self.page.inner.doc;
        let end = doc.oplog_vv().get(&by.peer).copied().unwrap_or(0);
        let ends = |c: &ChangeMeta| last_of(c).counter.saturating_add(1);
        // A writer's changes are in the order of their times.
        let (mut from, mut to) = (0, end);
        while from < to {
            let Some(c) = doc.get_change(ID::new(by.peer, from + (to - from) / 2)) else {
                return Vec::new();
            };
            if c.timestamp < by.at {
                from = ends(&c);
            } else {
                to = c.id.counter;
            }
        }
        let mut out = Vec::new();
        let body = loro::ContainerID::new_root("body", loro::ContainerType::Text);
        while from < end && out.len() < MOST_STEPS {
            self.left = self.left.saturating_sub(1);
            let Some(c) = doc.get_change(ID::new(by.peer, from)) else {
                break;
            };
            if c.timestamp != by.at {
                break;
            }
            from = ends(&c);
            let message = c.message.as_deref();
            if (typed(message) || moved_from(message).is_some_and(|from| from != by))
                && doc.get_changed_containers_in(c.id, c.len).contains(&body)
            {
                out.push(c);
            }
        }
        out.reverse();
        out.truncate(MOST_TRIES);
        out
    }

    /// Whether `change`'s writer typed in a line that read like this right after, or once they had
    /// taken out more of it before hearing anything new.
    fn left_it(&mut self, change: &ChangeMeta, line: &Said) -> Option<usize> {
        let typed_last = last_of(change);
        let found = self.reads_at(typed_last, change, line);
        if found.is_some() {
            return found;
        }
        let done = self.last_alone(typed_last);
        (done != typed_last)
            .then(|| self.reads_at(done, change, line))
            .flatten()
    }

    /// The last operation of this writer that follows from `id` with nothing heard of in between,
    /// so that everything since is their own.
    fn last_alone(&mut self, mut id: ID) -> ID {
        for _ in 0..MOST_STEPS {
            self.left = self.left.saturating_sub(1);
            let next = ID::new(id.peer, id.counter.saturating_add(1));
            let Some(c) = self.page.inner.doc.get_change(next) else {
                break;
            };
            if c.deps != Frontiers::from(id) || !typed(c.message.as_deref()) {
                break;
            }
            id = last_of(&c);
        }
        id
    }

    /// Whether, just after `at`, the page had such a line with something in it that `change` typed.
    fn reads_at(&mut self, at: ID, change: &ChangeMeta, line: &Said) -> Option<usize> {
        let then = self.go_to(at)?;
        let theirs = |id: ID| {
            id.peer == change.id.peer
                && (change.id.counter..=last_of(change).counter).contains(&id.counter)
        };
        let mut alike = 0;
        for block in then.order() {
            let text = then.inner.raw_text(block).ok()?.replace(MARKER, "");
            let ends = |c: char| !line.whole && matches!(c, '\n' | table::CELL | table::ROW);
            if !text.split(ends).any(|l| line.reads(l).is_some()) {
                continue;
            }
            alike += 1;
            if alike > MOST_ALIKE {
                break;
            }
            let letters = then.letters(block)?;
            for l in letters.split(|l| ends(l.ch)) {
                let text: String = l.iter().map(|l| l.ch).collect();
                let reading = line.reads(&text);
                if reading.is_some() && l.iter().any(|l| !l.ch.is_whitespace() && theirs(l.id)) {
                    return reading;
                }
            }
        }
        None
    }

    /// About what it costs to go from the version looked at to the one after `at`: a part for the
    /// page as a whole, and one for each change between the two, more of both with more writers.
    fn cost(&self, at: ID) -> usize {
        let [changes, writers, letters] = self.size;
        let version = |id: ID| self.page.inner.doc.frontiers_to_vv(&Frontiers::from(id));
        let from = match &self.then {
            Some((_, id)) => version(*id),
            None => Some(self.page.version()),
        };
        let between = from.zip(version(at)).map_or(changes, |(from, to)| {
            let ops = |a: &loro::VersionVector, b: &loro::VersionVector| -> usize {
                let spans = a.sub_iter(b).map(|s| s.counter.end - s.counter.start);
                spans.filter_map(|n| usize::try_from(n).ok()).sum()
            };
            (ops(&from, &to) + ops(&to, &from)).min(changes)
        });
        let shared = writers.saturating_mul(changes) / 500;
        let gone_over = between.saturating_mul(150 + writers) / 100;
        10 + changes / 2 + shared + gone_over + letters / 20
    }

    /// The page as it was just after `at`. `None` once enough has been gone over.
    fn go_to(&mut self, at: ID) -> Option<&Page> {
        if self.then.as_ref().is_none_or(|(_, id)| *id != at) {
            let cost = self.cost(at);
            self.left = self.left.checked_sub(cost)?;
            let mut page = match self.then.take() {
                Some((page, _)) => page,
                None => self.page.past().ok()?,
            };
            page.after(&Frontiers::from(at)).ok()?;
            self.then = Some((page, at));
        }
        self.then.as_ref().map(|(past, _)| past.page())
    }
}
