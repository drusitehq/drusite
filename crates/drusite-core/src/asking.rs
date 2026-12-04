// SPDX-License-Identifier: AGPL-3.0-or-later

//! Ask your notes on the device, for end-to-end encrypted workspaces (docs/phase11.md §6.2).
//!
//! The server can't read the workspace, so it can't find the blocks an answer draws on. This
//! device does what the server does for a standard workspace, over its own index: the blocks with
//! the question's telling words, and (with an embedding model) those close in meaning, fused;
//! then the prompt, built the same way (`drusite_model::ask`). Where the prompt goes is the app's
//! choice: a provider on this device, or (with the workspace's opt-in) the server's model.

use std::collections::{HashMap, HashSet};

use drusite_model::ask::{self, Source};
use drusite_model::journal::ASK_JOURNAL_SETTING;
use drusite_model::{BlockId, PageId, PageKind};
use serde::{Deserialize, Serialize};

use crate::api::{ApiError, ErrorCode};
use crate::engine::Core;

/// The most blocks an answer draws on, and the most characters of them: the server's defaults.
pub const SOURCES: usize = 12;
pub const MAX_CONTEXT_CHARS: usize = 24_000;
/// Earlier turns sent with a question.
pub const HISTORY_TURNS: usize = 4;
/// How far down each ranking fusion looks, the most blocks taken from one page, and a block's
/// longest text.
const DEPTH: usize = 60;
const PER_PAGE: usize = 4;
const MAX_BLOCK_CHARS: usize = 2_000;
/// How alike in meaning a block must be to count, as the server's default.
pub const MIN_SIMILARITY: f32 = 0.3;

/// A block an answer may cite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Retrieved {
    pub page: PageId,
    /// None when the page matched by its title and has no text of its own to cite.
    pub block: Option<BlockId>,
    pub title: String,
    pub text: String,
}

/// An earlier turn of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub user: bool,
    pub text: String,
}

/// What goes to the chat model, and the sources its citations name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskPrompt {
    pub system: String,
    /// Alternating, the user's first and last.
    pub messages: Vec<Turn>,
    pub sources: Vec<Retrieved>,
}

/// What a ranking found: a block, a page's title, or a database row's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Hit {
    Block(BlockId),
    Title,
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

impl Core {
    /// The blocks to answer `question` from, best first. `within` narrows them to a page and the
    /// pages inside it; `meaning` is a vector of the question and the model that made it.
    pub fn ask_retrieve(
        &mut self,
        question: &str,
        within: Option<PageId>,
        meaning: Option<(&str, &[f32])>,
    ) -> Result<Vec<Retrieved>, ApiError> {
        let journal =
            self.workspace.settings()?.into_iter().any(|(k, v)| {
                k == ASK_JOURNAL_SETTING && v == drusite_crdt::SettingValue::Bool(true)
            });
        let nodes = self.workspace.pages()?;
        let parents: HashMap<PageId, Option<PageId>> =
            nodes.iter().map(|n| (n.id, n.parent)).collect();
        let inside = |mut at: PageId, page: PageId| {
            for _ in 0..=parents.len() {
                if at == page {
                    return true;
                }
                match parents.get(&at).copied().flatten() {
                    Some(p) => at = p,
                    None => return false,
                }
            }
            false
        };
        let mut titles: HashMap<PageId, String> = HashMap::new();
        let mut excluded: HashSet<PageId> = HashSet::new();
        for n in &nodes {
            let out = (n.kind == PageKind::Journal && !journal)
                || self.workspace.is_trashed(n.id).unwrap_or(true)
                || within.is_some_and(|w| !inside(n.id, w));
            if out {
                excluded.insert(n.id);
            } else {
                titles.insert(n.id, n.title.clone());
            }
        }
        let values = self.row_values_text(&nodes);

        let words: Vec<(PageId, Hit)> = self
            .ask_by_words(question, &excluded, DEPTH)?
            .into_iter()
            .map(|f| (f.page, f.block.map_or(Hit::Title, Hit::Block)))
            .collect();
        let by_meaning: Vec<(PageId, Hit)> = match meaning {
            Some((model, vector)) => self
                .by_meaning(model, vector, DEPTH * 2, MIN_SIMILARITY)?
                .into_iter()
                .filter(|(p, _)| !excluded.contains(p))
                .map(|(p, b)| (p, b.map_or(Hit::Title, Hit::Block)))
                .take(DEPTH)
                .collect(),
            None => Vec::new(),
        };
        let mut ranked: Vec<((PageId, Hit), f64)> =
            ask::fuse([words, by_meaning]).into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

        let mut per_page: HashMap<PageId, usize> = HashMap::new();
        let mut loaded: HashMap<PageId, Option<Vec<drusite_model::Block>>> = HashMap::new();
        let mut taken: HashSet<(PageId, Hit)> = HashSet::new();
        let mut out = Vec::new();
        let mut chars = 0;
        for ((page, hit), _) in ranked {
            if out.len() >= SOURCES || chars >= MAX_CONTEXT_CHARS {
                break;
            }
            let Some(title) = titles.get(&page) else {
                continue;
            };
            let count = per_page.entry(page).or_default();
            if *count >= PER_PAGE {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = loaded.entry(page) {
                let blocks = match self.open.get(&page) {
                    Some(o) => o.page.blocks().ok(),
                    None => self
                        .store
                        .load_page(page)
                        .ok()
                        .and_then(|(p, _)| p.blocks().ok()),
                };
                slot.insert(blocks);
            }
            let Some(Some(blocks)) = loaded.get(&page) else {
                continue;
            };
            let room = MAX_CONTEXT_CHARS.saturating_sub(chars);
            match hit {
                Hit::Title => {
                    // The page matched by its title (or a row by its values): its opening
                    // blocks stand in for it, cited as the first of them.
                    let mut text = values.get(&page).cloned().unwrap_or_default();
                    let mut first = None;
                    for b in blocks {
                        let t = b.text_with(|p| self.mention_title(p));
                        if t.trim().is_empty() || !taken.insert((page, Hit::Block(b.id))) {
                            continue;
                        }
                        first.get_or_insert(b.id);
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&t);
                        if text.chars().count() >= MAX_BLOCK_CHARS {
                            break;
                        }
                    }
                    if first.is_none()
                        && (!values.contains_key(&page) || !taken.insert((page, Hit::Title)))
                    {
                        continue;
                    }
                    let text = cut(&text, MAX_BLOCK_CHARS.min(room));
                    chars += text.chars().count() + title.chars().count();
                    *count += 1;
                    out.push(Retrieved {
                        page,
                        block: first,
                        title: title.clone(),
                        text,
                    });
                }
                Hit::Block(id) => {
                    let Some(b) = blocks.iter().find(|b| b.id == id) else {
                        continue;
                    };
                    let text = b.text_with(|p| self.mention_title(p));
                    if text.trim().is_empty() || !taken.insert((page, hit)) {
                        continue;
                    }
                    let text = cut(&text, MAX_BLOCK_CHARS.min(room));
                    chars += text.chars().count();
                    *count += 1;
                    out.push(Retrieved {
                        page,
                        block: Some(id),
                        title: title.clone(),
                        text,
                    });
                }
            }
        }
        Ok(out)
    }

    /// The prompt for `question`, after `history` (oldest first), as the server builds it.
    /// `tag` is six random bytes naming the sources' element for this question.
    pub fn ask_prompt(
        &mut self,
        question: &str,
        history: &[Turn],
        today: &str,
        within: Option<PageId>,
        meaning: Option<(&str, &[f32])>,
        tag: [u8; 6],
    ) -> Result<AskPrompt, ApiError> {
        if question.trim().is_empty() {
            return Err(ApiError::new(ErrorCode::Invalid, "Ask a question."));
        }
        let search = match history.iter().rev().find(|t| t.user) {
            Some(p) => format!("{}\n{question}", p.text),
            None => question.to_owned(),
        };
        let sources = self.ask_retrieve(&search, within, meaning)?;
        Ok(prompt(question, history, today, sources, tag))
    }
}

/// The prompt from the sources found: the conversation so far, then the question with them.
pub fn prompt(
    question: &str,
    history: &[Turn],
    today: &str,
    sources: Vec<Retrieved>,
    tag: [u8; 6],
) -> AskPrompt {
    let tag = ask::tag_from(tag);
    let numbered: Vec<Source> = sources
        .iter()
        .enumerate()
        .map(|(i, s)| Source {
            n: i + 1,
            page_title: s.title.clone(),
            text: s.text.clone(),
        })
        .collect();
    let start = history.len().saturating_sub(HISTORY_TURNS * 2);
    let mut messages: Vec<Turn> = Vec::new();
    for t in &history[start..] {
        let text = if t.user {
            t.text.clone()
        } else if t.text.trim().is_empty() {
            continue;
        } else {
            ask::without_citations(&t.text)
        };
        // Providers want turns to alternate, starting with the user's.
        match messages.last_mut() {
            Some(last) if last.user == t.user => {
                last.text.push_str("\n\n");
                last.text.push_str(&text);
            }
            None if !t.user => {}
            _ => messages.push(Turn { user: t.user, text }),
        }
    }
    if messages.last().is_some_and(|m| m.user) {
        messages.push(Turn {
            user: false,
            text: "(no answer)".to_owned(),
        });
    }
    messages.push(Turn {
        user: true,
        text: ask::question(&tag, &numbered, question),
    });
    AskPrompt {
        system: ask::system(&tag, today),
        messages,
        sources,
    }
}

// ---- Chats, kept in this account's own document (docs/phase11.md §6.3) ----------------------

use crate::api::{AskMessage, AskRole, Conversation, ConversationSummary};

/// The longest a chat's title is, from its first question.
const TITLE_CHARS: usize = 80;

fn not_here() -> ApiError {
    ApiError::new(
        ErrorCode::NotHere,
        "Your chats aren't on this device yet: they come once it has synced with the server.",
    )
}

impl Core {
    /// This account's own document, loaded (made first, to write to it, if it isn't here).
    fn account_page(
        &mut self,
        make: bool,
    ) -> Result<Option<(drusite_crdt::Page, crate::store::SavePoint, uuid::Uuid)>, ApiError> {
        if !self.encrypted_here() {
            return Err(not_here());
        }
        let Some(doc) = self.ensure_account_document(make).map_err(ApiError::from)? else {
            return if make { Err(not_here()) } else { Ok(None) };
        };
        let (page, at) = self
            .store
            .load_page(PageId::from_uuid(doc))
            .map_err(|_| not_here())?;
        Ok(Some((page, at, doc)))
    }

    /// This account's own document, to write to.
    fn account_page_mut(
        &mut self,
    ) -> Result<(drusite_crdt::Page, crate::store::SavePoint, uuid::Uuid), ApiError> {
        self.account_page(true)?.ok_or_else(not_here)
    }

    /// Whether Ask runs on this device here: the open workspace is end-to-end encrypted, so the
    /// server can't find the blocks.
    pub fn asks_here(&self) -> bool {
        self.encrypted_here()
    }

    /// The chats kept here, most recent first.
    pub fn local_conversations(&mut self) -> Result<Vec<ConversationSummary>, ApiError> {
        let Some((page, _, _)) = self.account_page(false)? else {
            return Ok(Vec::new());
        };
        Ok(page
            .chats()?
            .into_iter()
            .map(|c| ConversationSummary {
                id: c.id,
                title: c.title,
                updated_at: c.updated_at,
            })
            .collect())
    }

    /// One chat, its sources marked missing where the page is gone or out of Ask's reach.
    pub fn local_conversation(&mut self, id: &str) -> Result<Conversation, ApiError> {
        let (page, _, _) = self.account_page(false)?.ok_or_else(not_here)?;
        let (summary, raw) = page
            .chat(id)?
            .ok_or_else(|| ApiError::new(ErrorCode::NotHere, "That chat isn't here any more."))?;
        let alive: HashSet<PageId> = self
            .workspace
            .pages()?
            .into_iter()
            .filter(|n| !self.workspace.is_trashed(n.id).unwrap_or(true))
            .map(|n| n.id)
            .collect();
        let mut messages: Vec<AskMessage> = raw
            .iter()
            .filter_map(|m| serde_json::from_str::<AskMessage>(m).ok())
            .collect();
        messages.sort_by_key(|m| m.at);
        for m in &mut messages {
            for s in &mut m.sources {
                s.missing = !alive.contains(&s.page);
            }
        }
        let model = messages.iter().rev().find_map(|m| {
            (m.role == AskRole::Assistant)
                .then(|| m.model_ref.clone())
                .flatten()
        });
        Ok(Conversation {
            id: summary.id,
            title: summary.title,
            model,
            messages,
        })
    }

    /// A chat's turns so far, for the next question's prompt.
    pub fn local_history(&mut self, id: &str) -> Result<Vec<Turn>, ApiError> {
        Ok(self
            .local_conversation(id)?
            .messages
            .into_iter()
            .map(|m| Turn {
                user: m.role == AskRole::User,
                text: m.text,
            })
            .collect())
    }

    /// Adds messages to chat `id`, making it (titled from `question`) if it's new.
    pub fn local_chat_add(
        &mut self,
        id: &str,
        question: &str,
        messages: &[AskMessage],
    ) -> Result<(), ApiError> {
        let (mut page, mut at, doc) = self.account_page_mut()?;
        let title: String = question.trim().chars().take(TITLE_CHARS).collect();
        let raw: Vec<String> = messages
            .iter()
            .filter_map(|m| serde_json::to_string(m).ok())
            .collect();
        let now = messages
            .iter()
            .map(|m| m.at)
            .max()
            .unwrap_or_else(crate::trash::now_ms);
        page.chat_add(id, &title, now, &raw)?;
        self.store.save_page(&page, &mut at)?;
        self.changed(doc);
        Ok(())
    }

    pub fn local_chat_rename(&mut self, id: &str, title: &str) -> Result<(), ApiError> {
        let (mut page, mut at, doc) = self.account_page_mut()?;
        let title: String = title.trim().chars().take(200).collect();
        if !page.chat_rename(id, &title)? {
            return Err(ApiError::new(
                ErrorCode::NotHere,
                "That chat isn't here any more.",
            ));
        }
        self.store.save_page(&page, &mut at)?;
        self.changed(doc);
        Ok(())
    }

    pub fn local_chat_delete(&mut self, id: &str) -> Result<(), ApiError> {
        let (mut page, mut at, doc) = self.account_page_mut()?;
        if page.chat_delete(id)? {
            self.store.save_page(&page, &mut at)?;
            self.changed(doc);
        }
        Ok(())
    }
}

/// A new chat's ID, or a message's.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// A question as kept.
pub fn user_message(text: &str, at: i64) -> AskMessage {
    AskMessage {
        id: new_id(),
        role: AskRole::User,
        text: text.to_owned(),
        sources: Vec::new(),
        model: None,
        model_ref: None,
        error: None,
        at,
    }
}

/// The sources an answer cites, numbered as its prompt numbered them.
pub fn cited_sources(
    sources: &[Retrieved],
    answer: &str,
) -> (Vec<crate::api::AskSource>, Vec<u32>) {
    let cited: Vec<u32> = ask::cited(answer, sources.len())
        .into_iter()
        .filter_map(|n| u32::try_from(n).ok())
        .collect();
    (numbered(sources), cited)
}

/// Sources as the UI shows them, numbered from 1.
pub fn numbered(sources: &[Retrieved]) -> Vec<crate::api::AskSource> {
    sources
        .iter()
        .enumerate()
        .map(|(i, s)| crate::api::AskSource {
            n: u32::try_from(i + 1).unwrap_or(u32::MAX),
            page: s.page,
            block: s.block,
            title: s.title.clone(),
            missing: false,
        })
        .collect()
}
