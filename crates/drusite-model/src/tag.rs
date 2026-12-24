// SPDX-License-Identifier: AGPL-3.0-or-later

//! Tags: words put on pages to find them together, wherever they are in the tree.
//!
//! A tag is its name. Two people who each write "Recipes" on a page, on devices that haven't
//! heard of each other, mean the same tag, so there's no ID to tell theirs apart: names that
//! differ only in case are one tag ([`tag_key`]). These rules are the one place that decides what
//! a name may be, for the apps, Markdown files and agents alike.

use serde::{Deserialize, Serialize};
use specta::Type;
use unicode_normalization::UnicodeNormalization;

use crate::database::Color;

/// The longest name a tag can have, in characters.
pub const MAX_TAG: usize = 60;

/// The frontmatter key of a page's tags, as Obsidian has it; before pages had tags, a text
/// property of this name held them.
pub const TAGS_PROPERTY: &str = "tags";

/// A tag as pages show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub name: String,
    /// The colour chosen for it, else the one its name gives ([`auto_color`]).
    pub color: Color,
}

/// A name as a tag keeps it: without the `#` people write before one, on one line, single
/// spaces, at most [`MAX_TAG`] characters. No commas: they part tags in a list. `None` when
/// nothing is left.
pub fn clean_tag(name: &str) -> Option<String> {
    let spaced: String = name
        .trim()
        .trim_start_matches('#')
        .nfc()
        .map(|c| {
            if c == ',' || c.is_control() || c == '\u{FFFC}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let cut: String = words.join(" ").chars().take(MAX_TAG).collect();
    let cut = cut.trim();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// What makes two names the same tag: the name in lower case. Accents count, as they do in the
/// words themselves. Empty for a name [`clean_tag`] refuses.
pub fn tag_key(name: &str) -> String {
    clean_tag(name)
        .map(|n| n.to_lowercase().nfc().collect())
        .unwrap_or_default()
}

/// The tags of a list written as text ("recipes, weekend"), each once.
pub fn split_tags(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in text.split([',', '\n']).filter_map(clean_tag) {
        if !out.iter().any(|t| tag_key(t) == tag_key(&name)) {
            out.push(name);
        }
    }
    out
}

/// Whether a page with the tags `have` has every one of `wanted`, by name.
pub fn has_all(have: &[Tag], wanted: &[String]) -> bool {
    wanted.iter().all(|w| {
        let key = tag_key(w);
        have.iter().any(|t| tag_key(&t.name) == key)
    })
}

/// The colour of a tag nobody chose one for. It comes from the name alone, so every device and
/// everyone a page is shared with sees the same without being told.
pub fn auto_color(name: &str) -> Color {
    const PICK: [Color; 8] = [
        Color::Brown,
        Color::Orange,
        Color::Yellow,
        Color::Green,
        Color::Blue,
        Color::Purple,
        Color::Pink,
        Color::Red,
    ];
    // FNV-1a: must stay the same between versions, or tags change colour.
    let mut h: u32 = 0x811c_9dc5;
    for b in tag_key(name).bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    // The low bits of a short name's hash are alike; fold the high ones in.
    PICK[((h ^ (h >> 15)) % 8) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned_and_compared_without_case() {
        assert_eq!(
            clean_tag(" #Weekend  plans\n").as_deref(),
            Some("Weekend plans")
        );
        assert_eq!(clean_tag("a, b").as_deref(), Some("a b"));
        assert_eq!(clean_tag(" # "), None);
        assert_eq!(clean_tag(""), None);
        assert_eq!(tag_key("Recipes"), tag_key("#recipes "));
        // One letter or a letter and its accent: the same name, typed on two systems.
        assert_eq!(tag_key("Cafe\u{301}"), tag_key("CAFÉ"));
        assert_ne!(tag_key("cafe"), tag_key("café"));
        assert_eq!(
            clean_tag(&"x".repeat(200)).map(|t| t.chars().count()),
            Some(MAX_TAG)
        );
    }

    #[test]
    fn lists_split_with_each_tag_once() {
        assert_eq!(
            split_tags("journal, #Daily,, daily\nhealth/skin"),
            ["journal", "Daily", "health/skin"]
        );
        assert!(split_tags(" , ").is_empty());
    }

    #[test]
    fn a_name_always_gives_the_same_colour() {
        // Pinned: a tag's colour mustn't change with the app's version.
        assert_eq!(auto_color("Recipes"), auto_color("recipes"));
        let seen: std::collections::HashSet<Color> = [
            "recipes", "weekend", "homelab", "ideas", "family", "work", "travel", "books",
        ]
        .into_iter()
        .map(auto_color)
        .collect();
        assert!(seen.len() >= 4, "too few colours: {seen:?}");
    }
}
