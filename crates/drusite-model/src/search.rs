// SPDX-License-Identifier: AGPL-3.0-or-later

//! Search results as people see them: snippets with the matching words marked. The device's
//! index and the server's search both make them this way.

use serde::{Deserialize, Serialize};
use specta::Type;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// How much text a snippet shows around the first match, in characters.
pub const SNIPPET_CHARS: usize = 160;

/// A piece of a search snippet; `highlight` marks the words that matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SnippetPart {
    pub text: String,
    pub highlight: bool,
}

/// `text` in lower case with accents taken off, as searches match it.
fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether a search finds an agent call by its summary (Settings → Agents, What agents
/// changed): every word of the search is in it (its page's title is, in quotes), case and
/// accents ignored, a word's start finding the whole. The server and the apps search alike.
pub fn summary_matches(summary: &str, search: &str) -> bool {
    let summary = fold(summary);
    search
        .split_whitespace()
        .all(|word| summary.contains(&fold(word)))
}

/// The words of `text`, lower case with accents taken off, for matching.
pub fn fold_words(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// How much of a text is looked through for a match, in bytes. A block is seldom a thousandth of
/// it; one that's larger still shows its beginning.
const LOOKED_THROUGH: usize = 1 << 20;

/// The words a search is for, to test many others against: each once, and none that starts with
/// another, as whatever starts with it starts with the shorter one too.
struct Wanted<'a>(Vec<&'a str>);

impl<'a> Wanted<'a> {
    fn new(words: &'a [String]) -> Self {
        let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
        words.sort_unstable();
        words.dedup_by(|word, before| word.starts_with(&**before));
        Self(words)
    }

    /// Whether `word` starts with one of them. Only the last that sorts before it can be that
    /// one: any between them would start with it too.
    fn begins(&self, word: &str) -> bool {
        let after = self.0.partition_point(|w| *w <= word);
        after > 0 && word.starts_with(self.0[after - 1])
    }
}

/// A window of `text` around its first matching word, with every word that starts with one of
/// `words` (as [`fold_words`] gives them) marked.
pub fn snippet(text: &str, words: &[String]) -> Vec<SnippetPart> {
    let wanted = Wanted::new(words);
    let looked = &text[..text.floor_char_boundary(LOOKED_THROUGH)];
    // Where the window ends at the latest, once there's a match to put it around.
    let mut last = usize::MAX;
    // Find word boundaries the same way the index does, but keep the original text.
    let mut spans: Vec<(usize, usize, bool)> = Vec::new(); // byte ranges of words, matched?
    let mut start = None;
    for (i, c) in looked
        .char_indices()
        .chain(std::iter::once((looked.len(), ' ')))
    {
        if i > last {
            break;
        }
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            let folded = fold_words(&text[s..i]).concat();
            let hit = wanted.begins(&folded);
            if hit && last == usize::MAX {
                last = text[s..]
                    .char_indices()
                    .nth(SNIPPET_CHARS)
                    .map_or(text.len(), |(n, _)| s + n);
            }
            spans.push((s, i, hit));
        }
    }
    let first = spans.iter().find(|s| s.2).map_or(0, |s| s.0);
    // Start a little before the first hit, on a word boundary, and end after SNIPPET_CHARS.
    let lead = text[..first]
        .char_indices()
        .rev()
        .nth(40)
        .map_or(0, |(i, _)| i);
    let from = spans
        .iter()
        .map(|s| s.0)
        .find(|&s| s >= lead)
        .unwrap_or(first)
        .min(first);
    let to = text[from..]
        .char_indices()
        .nth(SNIPPET_CHARS)
        .map_or(text.len(), |(i, _)| from + i);

    let mut out: Vec<SnippetPart> = Vec::new();
    let mut push = |s: &str, highlight: bool| {
        if s.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(last) if last.highlight == highlight => last.text.push_str(s),
            _ => out.push(SnippetPart {
                text: s.to_owned(),
                highlight,
            }),
        }
    };
    if from > 0 {
        push("…", false);
    }
    let mut at = from;
    for &(s, e, hit) in spans.iter().filter(|s| s.2 && s.0 >= from && s.1 <= to) {
        push(&text[at..s], false);
        push(&text[s..e], hit);
        at = e;
    }
    push(&text[at..to], false);
    if to < text.len() {
        push("…", false);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_search_finds_summaries_holding_each_of_its_words() {
        use super::summary_matches;
        let s = "Replaced 4 blocks in “Oracle Cloud”";
        assert!(summary_matches(s, "oracle"));
        assert!(summary_matches(s, "  cloud   REPLACED "));
        assert!(summary_matches(s, "orac"));
        assert!(summary_matches(s, ""));
        assert!(!summary_matches(s, "oracle journal"));
        assert!(summary_matches(
            "Set “Status” on “Café Ünïcode”",
            "cafe UNICODE"
        ));
    }

    use super::*;

    #[test]
    fn folding() {
        assert_eq!(fold_words("Café NOIR, naïve!"), ["cafe", "noir", "naive"]);
    }

    #[test]
    fn marks_words_that_start_with_a_query_word() {
        let parts = snippet("Coffee at Café Noir", &fold_words("cafe no"));
        let shown: String = parts
            .iter()
            .map(|p| {
                if p.highlight {
                    format!("[{}]", p.text)
                } else {
                    p.text.clone()
                }
            })
            .collect();
        assert_eq!(shown, "Coffee at [Café] [Noir]");
    }

    #[test]
    fn a_word_matches_by_its_start_however_many_are_searched_for() {
        let words = |s: &str| fold_words(s);
        let list = words("no cafe cafeteria no nob a1");
        let wanted = Wanted::new(&list);
        assert_eq!(wanted.0, ["a1", "cafe", "no"]);
        for (word, want) in [
            ("cafe", true),
            ("cafes", true),
            ("caf", false),
            ("noble", true),
            ("n", false),
            ("zoo", false),
            ("a", false),
            ("a12", true),
        ] {
            assert_eq!(wanted.begins(word), want, "{word}");
        }
        assert!(!Wanted::new(&[]).begins("x"));
    }

    #[test]
    fn a_long_search_of_a_long_text_ends() {
        // Every word against every other: ten billion comparisons.
        let text = "ab ".repeat(2_000_000);
        let words: Vec<String> = (0..20_000).map(|i| format!("b{i}")).collect();
        let start = std::time::Instant::now();
        let parts = snippet(&text, &words);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
        assert!(parts.iter().all(|p| !p.highlight));
        assert!(parts[0].text.starts_with("ab ab"));
    }

    #[test]
    fn snippets_window_long_text() {
        let long = format!("{} needle {}", "word ".repeat(60), "tail ".repeat(60));
        let parts = snippet(&long, &["needle".into()]);
        let text: String = parts.iter().map(|p| p.text.as_str()).collect();
        assert!(text.starts_with('…') && text.ends_with('…'));
        assert!(text.chars().count() < SNIPPET_CHARS + 50);
        assert!(parts.iter().any(|p| p.highlight && p.text == "needle"));
    }
}
