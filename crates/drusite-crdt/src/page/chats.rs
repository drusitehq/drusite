// SPDX-License-Identifier: AGPL-3.0-or-later

//! Your own document in an end-to-end encrypted workspace (docs/phase11.md §6.3): a page-format
//! document that isn't in the page tree, sealed with a key only your devices hold. It keeps your
//! Ask chats, which the server can't keep for an encrypted workspace, in its `chats` root map:
//! one `LoroMap` per chat (its title and when it changed), with its messages in a `LoroList`,
//! each message one JSON string. Messages are only ever added, so two devices answering at once
//! both keep theirs.

use drusite_model::PageId;
use loro::{LoroList, LoroMap, LoroValue, ValueOrContainer};

use super::Page;
use crate::{Error, Result};

const CHATS: &str = "chats";
const KIND: &str = "account";

/// A chat, as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    /// Unix milliseconds.
    pub updated_at: i64,
}

impl Page {
    /// Creates someone's own document in an encrypted workspace, with its fixed ID.
    pub fn create_account(id: PageId) -> Result<Self> {
        let mut page = Self::create()?;
        let meta = page.inner.doc.get_map("meta");
        meta.insert("page", id.to_string())?;
        meta.insert("kind", KIND)?;
        page.inner.doc.commit();
        page.inner.id = id;
        Ok(page)
    }

    /// Whether this is someone's own document rather than a page.
    pub fn is_account(&self) -> bool {
        matches!(
            self.inner.doc.get_map("meta").get("kind"),
            Some(ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == KIND
        )
    }

    /// The chats, newest first.
    pub fn chats(&self) -> Result<Vec<ChatSummary>> {
        self.guard.run(|| {
            let chats = self.inner.doc.get_map(CHATS);
            let mut out = Vec::new();
            chats.for_each(|id, v| {
                if let ValueOrContainer::Container(loro::Container::Map(m)) = v {
                    out.push(ChatSummary {
                        id: id.to_owned(),
                        title: string(&m, "title").unwrap_or_default(),
                        updated_at: int(&m, "updated"),
                    });
                }
            });
            out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
            Ok(out)
        })
    }

    /// A chat's title and its messages (each as it was added), if it's here.
    pub fn chat(&self, id: &str) -> Result<Option<(ChatSummary, Vec<String>)>> {
        self.guard.run(|| {
            let Some(m) = self.inner.chat(id) else {
                return Ok(None);
            };
            let summary = ChatSummary {
                id: id.to_owned(),
                title: string(&m, "title").unwrap_or_default(),
                updated_at: int(&m, "updated"),
            };
            let mut messages = Vec::new();
            if let Some(list) = messages_of(&m) {
                list.for_each(|v| {
                    if let ValueOrContainer::Value(LoroValue::String(s)) = v {
                        messages.push(s.to_string());
                    }
                });
            }
            Ok(Some((summary, messages)))
        })
    }

    /// Adds messages to chat `id`, making it (titled `title`) if it's new.
    pub fn chat_add(&mut self, id: &str, title: &str, at: i64, messages: &[String]) -> Result<()> {
        if self.is_poisoned() {
            return Err(Error::Poisoned);
        }
        self.guard.run(|| {
            let chats = self.inner.doc.get_map(CHATS);
            let chat = match self.inner.chat(id) {
                Some(m) => m,
                None => {
                    let m = chats.insert_container(id, LoroMap::new())?;
                    m.insert("title", title)?;
                    m.insert("created", at)?;
                    m.insert_container("messages", LoroList::new())?;
                    m
                }
            };
            chat.insert("updated", at)?;
            let list = match messages_of(&chat) {
                Some(l) => l,
                None => chat.insert_container("messages", LoroList::new())?,
            };
            for message in messages {
                list.push(message.as_str())?;
            }
            self.inner.commit();
            Ok(())
        })
    }

    pub fn chat_rename(&mut self, id: &str, title: &str) -> Result<bool> {
        self.guard.run(|| {
            let Some(m) = self.inner.chat(id) else {
                return Ok(false);
            };
            m.insert("title", title)?;
            self.inner.commit();
            Ok(true)
        })
    }

    pub fn chat_delete(&mut self, id: &str) -> Result<bool> {
        self.guard.run(|| {
            if self.inner.chat(id).is_none() {
                return Ok(false);
            }
            self.inner.doc.get_map(CHATS).delete(id)?;
            self.inner.commit();
            Ok(true)
        })
    }
}

impl super::Inner {
    fn chat(&self, id: &str) -> Option<LoroMap> {
        match self.doc.get_map(CHATS).get(id)? {
            ValueOrContainer::Container(loro::Container::Map(m)) => Some(m),
            ValueOrContainer::Value(_) | ValueOrContainer::Container(_) => None,
        }
    }
}

fn messages_of(m: &LoroMap) -> Option<LoroList> {
    match m.get("messages")? {
        ValueOrContainer::Container(loro::Container::List(l)) => Some(l),
        ValueOrContainer::Value(_) | ValueOrContainer::Container(_) => None,
    }
}

fn string(m: &LoroMap, key: &str) -> Option<String> {
    match m.get(key)? {
        ValueOrContainer::Value(LoroValue::String(s)) => Some(s.to_string()),
        ValueOrContainer::Value(_) | ValueOrContainer::Container(_) => None,
    }
}

fn int(m: &LoroMap, key: &str) -> i64 {
    match m.get(key) {
        Some(ValueOrContainer::Value(LoroValue::I64(i))) => i,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn chats_from_two_devices_both_keep_their_messages() {
        let id = PageId::new();
        let mut mac = Page::create_account(id).unwrap();
        assert!(mac.is_account() && mac.id() == id);
        mac.chat_add("c1", "Roof", 10, &["q1".into(), "a1".into()])
            .unwrap();
        let mut phone = Page::load(&mac.export_snapshot().unwrap()).unwrap();
        assert_eq!(phone.id(), id);
        mac.chat_add("c1", "Roof", 20, &["q2".into()]).unwrap();
        phone.chat_add("c1", "Roof", 30, &["q3".into()]).unwrap();
        phone.chat_add("c2", "Taxes", 40, &["q".into()]).unwrap();
        mac.import(&phone.export_snapshot().unwrap()).unwrap();
        let (_, messages) = mac.chat("c1").unwrap().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(&messages[..2], ["q1", "a1"]);
        assert_eq!(mac.chats().unwrap()[0].title, "Taxes");
        assert!(mac.chat_rename("c2", "Tax 2027").unwrap());
        assert!(mac.chat_delete("c1").unwrap());
        assert_eq!(mac.chats().unwrap().len(), 1);
        assert!(!mac.chat_delete("c1").unwrap());
    }
}
