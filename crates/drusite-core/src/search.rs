// SPDX-License-Identifier: AGPL-3.0-or-later

//! Full-text search on the device, with tantivy.
//!
//! The index lives in memory only: written to disk it would be the notes in plain text next to
//! the encrypted store. It is built from the store the first time someone searches, and after
//! that only the pages that changed (here or through sync) are indexed again, just before the
//! next search. One tantivy document per block, plus one per page for its title, so a hit can
//! point at the block it came from.

use std::collections::{HashMap, HashSet};

use drusite_model::{BlockId, BlockKind, PageId};

use drusite_model::search::{fold_words, snippet};

use crate::api::{ApiError, ErrorCode, SearchHit};
use crate::engine::Core;

#[cfg(any(target_family = "wasm", test))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod memory;
#[cfg(not(target_family = "wasm"))]
mod tantivy_index;

#[cfg(target_family = "wasm")]
use memory::Index;
#[cfg(not(target_family = "wasm"))]
use tantivy_index::Index;

/// One document the index found: a block, a page's title (no block, no text), or a row's values
/// (no block, the values as text).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub(crate) page: PageId,
    pub(crate) block: Option<BlockId>,
    pub(crate) text: Option<String>,
}

/// The search state the core keeps: the index once built, and what changed since.
#[derive(Default)]
pub(crate) struct Search {
    built: Option<Built>,
    dirty: HashSet<PageId>,
    titles_changed: bool,
    /// Pages whose vectors were found up to date, with the title then (`crate::meaning`).
    pub(crate) vectors_checked: HashMap<PageId, String>,
    /// What pages link to, for backlinks, once read.
    links: Option<Links>,
    /// Pages whose links may have changed since.
    links_dirty: HashSet<PageId>,
}

/// What each page links to, for backlinks: read from every page the first time a page's
/// backlinks are asked for, then only from the pages that change. It's kept apart from the
/// search index so that opening a page, which asks for its backlinks, doesn't build the index:
/// only searching needs that, and it holds every page's text.
#[derive(Default)]
struct Links {
    /// The pages read.
    read: HashSet<PageId>,
    /// The blocks of each page that link to other pages, with the pages each links to.
    by_page: HashMap<PageId, Vec<(drusite_model::Block, Vec<PageId>)>>,
}

struct Built {
    index: Index,
    /// The titles indexed, to see which changed.
    titles: HashMap<PageId, String>,
}

impl Search {
    /// A page's blocks changed (or it arrived from the server).
    pub(crate) fn page_changed(&mut self, page: PageId) {
        self.vectors_checked.remove(&page);
        if self.built.is_some() {
            self.dirty.insert(page);
        }
        if self.links.is_some() {
            self.links_dirty.insert(page);
        }
    }

    /// The workspace changed: titles, pages added, moved or deleted.
    pub(crate) fn workspace_changed(&mut self) {
        self.titles_changed = true;
    }

    /// Forget everything (another workspace was adopted).
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

fn search_error(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, format!("search index: {e}"))
}

impl Core {
    /// Brings the index up to date: built the first time, then only what changed.
    fn refresh_index(&mut self) -> Result<(), ApiError> {
        let pages = self.workspace.pages()?;
        // A row's values count as part of its title here: when they change, it's indexed again.
        let values = self.row_values_text(&pages);
        let titles: HashMap<PageId, String> = pages
            .iter()
            .map(|p| {
                let v = values.get(&p.id).map_or("", String::as_str);
                (p.id, format!("{}\u{1}{v}", p.title))
            })
            .collect();
        let (mut built, mut todo) = match self.search.built.take() {
            Some(built) => {
                let mut todo = std::mem::take(&mut self.search.dirty);
                if std::mem::take(&mut self.search.titles_changed) {
                    // Pages added, renamed or gone.
                    for (id, title) in &titles {
                        if built.titles.get(id) != Some(title) {
                            todo.insert(*id);
                        }
                    }
                    todo.extend(built.titles.keys().filter(|id| !titles.contains_key(id)));
                }
                (built, todo)
            }
            None => {
                self.search.dirty.clear();
                self.search.titles_changed = false;
                (
                    Built {
                        index: Index::new()?,
                        titles: HashMap::new(),
                    },
                    titles.keys().copied().collect(),
                )
            }
        };
        if todo.is_empty() {
            self.search.built = Some(built);
            return Ok(());
        }
        let mut retry = HashSet::new();
        let shown_title = |id: PageId| {
            titles.get(&id).map(|t| {
                t.split_once('\u{1}')
                    .map_or(t.as_str(), |(t, _)| t)
                    .to_owned()
            })
        };
        for page in todo.drain() {
            built.index.remove_page(page);
            built.titles.remove(&page);
            let Some(title) = titles.get(&page) else {
                continue; // deleted
            };
            let (shown, vals) = title.split_once('\u{1}').unwrap_or((title.as_str(), ""));
            built.index.add_title(page, shown)?;
            if !vals.is_empty() {
                built.index.add_values(page, vals)?;
            }
            built.titles.insert(page, title.clone());
            let blocks = match self.open.get(&page) {
                Some(open) => open.page.blocks(),
                None => match self.store.load_page(page) {
                    Ok((p, _)) => p.blocks(),
                    // Not here yet (still coming from the server): try again next time.
                    Err(crate::Error::UnknownDoc(_)) => {
                        retry.insert(page);
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                },
            }?;
            for block in blocks {
                if matches!(block.kind, BlockKind::Divider | BlockKind::Query { .. }) {
                    continue;
                }
                // A mention is found by its page's title.
                let text = block.text_with(shown_title);
                if !text.trim().is_empty() {
                    built.index.add_block(page, block.id, &text)?;
                }
            }
        }
        built.index.commit()?;
        self.search.dirty.extend(retry);
        self.search.built = Some(built);
        Ok(())
    }

    /// Ask's ranking by words (docs/phase11.md §6.2), as the server's: blocks with any of the
    /// question's telling words, leaving out words so common here that they say nothing, which
    /// works in any language without a list of stop words. Pages in `excluded` are left out.
    pub(crate) fn ask_by_words(
        &mut self,
        question: &str,
        excluded: &HashSet<PageId>,
        depth: usize,
    ) -> Result<Vec<Found>, ApiError> {
        let mut seen = HashSet::new();
        let words: Vec<String> = Index::words(question)
            .into_iter()
            .filter(|w| w.chars().count() >= 2 && seen.insert(w.clone()))
            .take(24)
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        self.refresh_index()?;
        let built = self
            .search
            .built
            .as_ref()
            .ok_or_else(|| search_error("not built"))?;
        let (total, with) = built.index.counts(&words);
        let mut stats: Vec<(&String, usize)> =
            words.iter().zip(with).filter(|(_, n)| *n > 0).collect();
        if stats.is_empty() {
            return Ok(Vec::new());
        }
        // A word on more than a quarter of the documents (and more than a handful) says
        // nothing; if every word is like that, the rarest few still count.
        let common = (total / 4).max(12);
        stats.sort_by_key(|(_, n)| *n);
        let mut telling: Vec<String> = stats
            .iter()
            .filter(|(_, n)| *n <= common)
            .map(|(w, _)| (*w).clone())
            .collect();
        if telling.is_empty() {
            telling = stats.iter().take(3).map(|(w, _)| (*w).clone()).collect();
        }
        let found = built.index.search_any(&telling, depth * 2)?;
        Ok(found
            .into_iter()
            .filter(|f| !excluded.contains(&f.page))
            .take(depth)
            .collect())
    }

    /// Brings what pages link to up to date (`Links`): pages not read yet, or changed since. If
    /// reading fails, it's all read again next time.
    fn refresh_links(&mut self, pages: &[PageId]) -> Result<(), ApiError> {
        let mut links = self.search.links.take().unwrap_or_default();
        let dirty = std::mem::take(&mut self.search.links_dirty);
        let live: HashSet<PageId> = pages.iter().copied().collect();
        links.read.retain(|p| live.contains(p));
        links.by_page.retain(|p, _| live.contains(p));
        let mut retry = HashSet::new();
        let todo: Vec<PageId> = pages
            .iter()
            .copied()
            .filter(|p| dirty.contains(p) || !links.read.contains(p))
            .collect();
        for page in todo {
            links.by_page.remove(&page);
            let blocks = match self.open.get(&page) {
                Some(open) => open.page.blocks()?,
                None => match self.store.load_page(page) {
                    Ok((p, _)) => p.blocks()?,
                    // Not here yet (still coming from the server): read it next time.
                    Err(crate::Error::UnknownDoc(_)) => {
                        retry.insert(page);
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                },
            };
            links.read.insert(page);
            let linking: Vec<_> = blocks
                .into_iter()
                .filter_map(|block| {
                    let to = block.links();
                    (!to.is_empty()).then_some((block, to))
                })
                .collect();
            if !linking.is_empty() {
                links.by_page.insert(page, linking);
            }
        }
        self.search.links_dirty.extend(retry);
        self.search.links = Some(links);
        Ok(())
    }

    /// The pages linking to `target`, in page-tree order: by a link or a mention, or by showing
    /// it as a block, except where the block is just where the page sits as a subpage.
    pub(crate) fn backlinks(
        &mut self,
        target: PageId,
    ) -> Result<Vec<crate::api::Backlink>, ApiError> {
        self.workspace.title(target)?;
        let order: Vec<PageId> = self.workspace.pages()?.iter().map(|p| p.id).collect();
        self.refresh_links(&order)?;
        let parent = self.workspace.parent(target)?;
        let links = self
            .search
            .links
            .as_ref()
            .ok_or_else(|| search_error("links not read"))?;
        let mut out = Vec::new();
        for &source in order.iter().filter(|&&p| p != target) {
            let Some(blocks) = links.by_page.get(&source) else {
                continue;
            };
            let hit = blocks.iter().find(|(block, to)| {
                to.contains(&target)
                    && !(Some(source) == parent
                        && block.kind.shown_page() == Some(target)
                        && !block.spans.iter().any(|s| {
                            s.marks.link.as_deref().and_then(drusite_model::linked_page)
                                == Some(target)
                        }))
            });
            if let Some((block, _)) = hit {
                let text = if block.kind.shown_page() == Some(target) {
                    String::new()
                } else {
                    let full = block.text_with(|p| self.mention_title(p));
                    let full = full.replace(['\n', '\r'], " ");
                    let mut cut: String = full.chars().take(160).collect();
                    if cut.len() < full.len() {
                        cut.push('…');
                    }
                    cut
                };
                out.push(crate::api::Backlink {
                    page: source,
                    block: Some(block.id),
                    text,
                });
            }
        }
        Ok(out)
    }

    /// Each database row's values as one line of text.
    pub(crate) fn row_values_text(
        &self,
        pages: &[drusite_crdt::PageNode],
    ) -> HashMap<PageId, String> {
        let mut out = HashMap::new();
        let clock = crate::database::Clock::utc();
        let db = crate::database::compute::Db::new(&self.workspace, clock.now, clock.utc_offset);
        for p in pages
            .iter()
            .filter(|p| p.kind == drusite_model::PageKind::Database)
        {
            let Some(schema) = db.schema(p.id) else {
                continue;
            };
            for row in db.all_rows(p.id) {
                let text: Vec<String> = row
                    .cells
                    .iter()
                    .filter(|c| c.property != drusite_model::database::TITLE && !c.text.is_empty())
                    .filter_map(|c| {
                        let name = &schema.property(&c.property)?.name;
                        Some(format!("{name}: {}", c.text))
                    })
                    .collect();
                if !text.is_empty() {
                    out.insert(row.id, text.join(" · "));
                }
            }
        }
        out
    }

    /// Pages matching every word of `query`, the last word as a prefix (so results follow the
    /// typing), best first: at most one hit per page, at the block that matched best. With
    /// `tags`, only pages that have them all; without words, every such page, the newest first
    /// (a page's ID says when it was made, a journal entry's its day).
    pub(crate) fn search(
        &mut self,
        query: &str,
        tags: &[String],
        limit: u32,
    ) -> Result<Vec<SearchHit>, ApiError> {
        if tags.is_empty() {
            return self.search_in(query, None, limit);
        }
        let mut pages = self.workspace.pages()?;
        pages.retain(|p| drusite_model::tag::has_all(&p.tags, tags));
        if Index::words(query).is_empty() {
            pages.sort_by_key(|p| std::cmp::Reverse(p.id));
            pages.truncate(limit as usize);
            return Ok(pages
                .into_iter()
                .map(|p| SearchHit {
                    page: p.id,
                    title: p.title,
                    block: None,
                    snippet: Vec::new(),
                })
                .collect());
        }
        let only: HashSet<PageId> = pages.into_iter().map(|p| p.id).collect();
        self.search_in(query, Some(&only), limit)
    }

    /// Pages matching every word of `query`, as [`Self::search`] finds them; of the pages
    /// `only`, if given.
    pub(crate) fn search_in(
        &mut self,
        query: &str,
        only: Option<&HashSet<PageId>>,
        limit: u32,
    ) -> Result<Vec<SearchHit>, ApiError> {
        let marked = fold_words(query);
        let words = Index::words(query);
        if limit == 0 || words.is_empty() || only.is_some_and(HashSet::is_empty) {
            return Ok(Vec::new());
        }
        self.refresh_index()?;
        let built = self
            .search
            .built
            .as_ref()
            .ok_or_else(|| search_error("not built"))?;
        // Several blocks of one page can match; look further than `limit` to fill it with pages.
        let wanted = (limit as usize).saturating_mul(8).max(64);
        let top = built.index.search(&words, only, wanted)?;

        let titles: HashMap<PageId, String> = self
            .workspace
            .pages()?
            .into_iter()
            .map(|p| (p.id, p.title))
            .collect();
        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        for found in top {
            let page = found.page;
            let Some(title) = titles.get(&page) else {
                continue; // deleted since it was indexed
            };
            if !seen.insert(page) {
                continue;
            }
            let block = found.block;
            let snippet = match &block {
                Some(_) => snippet(found.text.as_deref().unwrap_or_default(), &marked),
                // A row's values matched (they have no block), or else the title.
                None => match found.text.as_deref() {
                    Some(values) => snippet(values, &marked),
                    None => snippet(title, &marked),
                },
            };
            hits.push(SearchHit {
                page,
                title: title.clone(),
                block,
                snippet,
            });
            if hits.len() == limit as usize {
                break;
            }
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::StoreKey;
    use crate::api::{Command, Edit, Response};

    fn core() -> (Core, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        (core, dir)
    }

    fn page(core: &mut Core, title: &str, lines: &[&str]) -> (PageId, Vec<BlockId>) {
        let Response::PageCreated { page } = core
            .handle(Command::CreatePage {
                parent: None,
                title: title.into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        let Response::Opened { view } = core.handle(Command::OpenPage { page: page.id }).unwrap()
        else {
            panic!()
        };
        let mut ids = vec![view.blocks[0].id];
        for (i, line) in lines.iter().enumerate() {
            let block = ids[i];
            let Response::Edited { outcome } = core
                .handle(Command::Edit {
                    page: page.id,
                    edits: vec![
                        Edit::InsertText {
                            block,
                            pos: 0,
                            text: (*line).into(),
                        },
                        Edit::Split {
                            block,
                            pos: line.encode_utf16().count() as u32,
                            kind: BlockKind::Paragraph,
                        },
                    ],
                })
                .unwrap()
            else {
                panic!()
            };
            ids.push(outcome.created[0]);
        }
        core.handle(Command::ClosePage { page: page.id }).unwrap();
        (page.id, ids)
    }

    fn link(core: &mut Core, from: PageId, block: BlockId, to: PageId) {
        core.handle(Command::Edit {
            page: from,
            edits: vec![Edit::Format {
                block,
                start: 0,
                end: 4,
                mark: drusite_model::Mark::Link {
                    href: format!("{}{to}", drusite_model::PAGE_LINK),
                },
                on: true,
            }],
        })
        .unwrap();
    }

    fn backlinks(core: &mut Core, page: PageId) -> Vec<PageId> {
        match core.handle(Command::Backlinks { page }).unwrap() {
            Response::Backlinks { links } => links.into_iter().map(|l| l.page).collect(),
            other => panic!("{other:?}"),
        }
    }

    /// Every page asks for its backlinks when it opens, so they mustn't build the search index,
    /// which holds every page's text: they read what pages link to once, then what changes.
    #[test]
    fn backlinks_read_links_without_building_the_index() {
        let (mut core, _dir) = core();
        let (target, _) = page(&mut core, "Target", &[]);
        let (a, a_blocks) = page(&mut core, "A", &["See this"]);
        let (b, b_blocks) = page(&mut core, "B", &["Also this"]);
        core.handle(Command::OpenPage { page: a }).unwrap();
        link(&mut core, a, a_blocks[0], target);
        assert_eq!(backlinks(&mut core, target), vec![a]);
        assert!(
            core.search.built.is_none(),
            "backlinks built the search index"
        );

        // A page that links later, open or not, counts; a page that's gone doesn't.
        core.handle(Command::OpenPage { page: b }).unwrap();
        link(&mut core, b, b_blocks[0], target);
        core.handle(Command::ClosePage { page: b }).unwrap();
        assert_eq!(backlinks(&mut core, target), vec![a, b]);
        core.handle(Command::DeletePage { page: a }).unwrap();
        assert_eq!(backlinks(&mut core, target), vec![b]);
        assert!(core.search.built.is_none());

        // Searching builds the index, and backlinks still work beside it.
        assert!(!search(&mut core, "also").is_empty());
        assert!(core.search.built.is_some());
        assert_eq!(backlinks(&mut core, target), vec![b]);
    }

    fn search(core: &mut Core, q: &str) -> Vec<SearchHit> {
        match core
            .handle(Command::Search {
                query: q.into(),
                tags: Vec::new(),
                limit: 10,
            })
            .unwrap()
        {
            Response::SearchResults { hits } => hits,
            other => panic!("{other:?}"),
        }
    }

    fn shown(hit: &SearchHit) -> String {
        hit.snippet
            .iter()
            .map(|p| {
                if p.highlight {
                    format!("[{}]", p.text)
                } else {
                    p.text.clone()
                }
            })
            .collect()
    }

    #[test]
    fn finds_blocks_and_titles_and_follows_changes() {
        let (mut core, _dir) = core();
        let (walks, blocks) = page(
            &mut core,
            "Walks",
            &["A long walk by the river", "Coffee at Café Noir"],
        );
        let (recipes, _) = page(&mut core, "Recipes", &["River trout with lemon"]);

        let hits = search(&mut core, "walk river");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, walks);
        assert_eq!(hits[0].block, Some(blocks[0]));
        assert_eq!(shown(&hits[0]), "A long [walk] by the [river]");

        // Accents fold, case doesn't matter, and the last word is a prefix.
        let hits = search(&mut core, "cafe no");
        assert_eq!(hits[0].block, Some(blocks[1]));
        assert_eq!(shown(&hits[0]), "Coffee at [Café] [Noir]");

        // Both pages mention the river.
        let pages: HashSet<_> = search(&mut core, "river").iter().map(|h| h.page).collect();
        assert_eq!(pages, HashSet::from([walks, recipes]));

        // A title match points at the page, not a block.
        let hits = search(&mut core, "recip");
        assert_eq!((hits[0].page, hits[0].block), (recipes, None));

        // Edits, renames and deletes show up in the next search.
        core.handle(Command::OpenPage { page: walks }).unwrap();
        core.handle(Command::Edit {
            page: walks,
            edits: vec![Edit::InsertText {
                block: blocks[2],
                pos: 0,
                text: "Saw a heron".into(),
            }],
        })
        .unwrap();
        assert_eq!(search(&mut core, "heron")[0].block, Some(blocks[2]));
        core.handle(Command::RenamePage {
            page: recipes,
            title: "Cooking".into(),
        })
        .unwrap();
        assert!(search(&mut core, "recipes").is_empty());
        assert_eq!(search(&mut core, "cooking")[0].page, recipes);
        core.handle(Command::DeletePage { page: recipes }).unwrap();
        assert!(search(&mut core, "trout").is_empty());
        assert!(search(&mut core, "  ").is_empty());
    }

    /// Found among the tagged pages even when the best of all pages are others, and without
    /// words, all of them, the newest first.
    #[test]
    fn tags_narrow_a_search_and_list_their_pages() {
        let (mut core, _dir) = core();
        let tag = |core: &mut Core, page: PageId, tag: &str| {
            core.handle(Command::SetPageTag {
                page,
                tag: tag.into(),
                on: true,
            })
            .unwrap();
        };
        let (long, _) = page(
            &mut core,
            "Long",
            &["A river that takes many more words to say than the others do"],
        );
        // More of them, each a better match, than a search looks at for one result.
        for n in 0..70 {
            page(&mut core, &format!("Other {n}"), &["river"]);
        }
        let (new, _) = page(&mut core, "New", &["Nothing much"]);
        tag(&mut core, long, "Water");
        tag(&mut core, new, "water");
        tag(&mut core, new, "calm");
        let mut find = |query: &str, tags: &[&str]| -> Vec<PageId> {
            match core
                .handle(Command::Search {
                    query: query.into(),
                    tags: tags.iter().map(|t| (*t).to_owned()).collect(),
                    limit: 1,
                })
                .unwrap()
            {
                Response::SearchResults { hits } => hits.into_iter().map(|h| h.page).collect(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(find("river", &["water"]), [long]);
        assert_eq!(find("", &["#Water"]), [new]);
        assert_eq!(find("nothing", &["water", "calm"]), [new]);
        assert!(find("river", &["water", "calm"]).is_empty());
        assert!(find("river", &["dry"]).is_empty());
        assert!(find("", &["dry"]).is_empty());
        assert!(find("", &[]).is_empty());
    }
}
