// SPDX-License-Identifier: AGPL-3.0-or-later

//! YAML frontmatter: a page's properties, and the facts about it a file needs to carry.

use drusite_model::database::PropertyKind;
use drusite_model::tag::{TAGS_PROPERTY, split_tags, tag_key};
use drusite_model::{Day, PageId, PageKind, Property, PropertyValue};
use std::collections::BTreeMap;
use yaml_rust2::{Yaml, YamlLoader};

/// What a page's frontmatter says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frontmatter {
    /// `drusite-id`: which page the file is.
    pub id: Option<PageId>,
    /// `drusite-kind`, when it isn't an ordinary page.
    pub kind: PageKind,
    /// `drusite-title`: written only when the file's name can't carry the title.
    pub title: Option<String>,
    /// `drusite-template: true`: the page is a template, which journal entries can start from.
    pub template: bool,
    /// The page's tags, written as Obsidian has them (`tags`, a list). Reading a file leaves
    /// that key among the properties, since it can be a database's column of that name: who
    /// knows it isn't calls [`Self::take_tags`].
    pub tags: Vec<String>,
    /// The page has a property called `tags`, so its tags go under `drusite-tags` instead.
    pub tags_apart: bool,
    /// Everything else, by name. Lists (Obsidian's `aliases`) read as text joined with `, `;
    /// [`Self::lists`] has them apart. A value read is one of the plain sorts: who knows which
    /// type the page has it as makes it that (`drusite_db::markdown::set_own`).
    pub properties: Vec<Property>,
    /// `drusite-types`: the type of each property that isn't plain, by the property's name, as
    /// the file says. Written from the properties themselves.
    pub types: BTreeMap<String, String>,
    /// The items of each property written as a list. Only for a file that was read.
    pub lists: BTreeMap<String, Vec<String>>,
    /// YAML written after the rest (a database's `drusite-schema`). Reading a file leaves it
    /// empty: [`read_schema`] reads it.
    pub extra: String,
}

const ID: &str = "drusite-id";
const KIND: &str = "drusite-kind";
const TITLE: &str = "drusite-title";
const TEMPLATE: &str = "drusite-template";
const OWN_TAGS: &str = "drusite-tags";
const TYPES: &str = "drusite-types";

/// Splits a file into its frontmatter's YAML (between `---` lines at the very start) and the
/// rest. No frontmatter: none, and the whole file.
pub fn split_frontmatter(file: &str) -> (Option<&str>, &str) {
    let file = file.strip_prefix('\u{feff}').unwrap_or(file);
    let Some(rest) = file
        .strip_prefix("---\n")
        .or_else(|| file.strip_prefix("---\r\n"))
    else {
        return (None, file);
    };
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            return (Some(&rest[..at]), &rest[at + line.len()..]);
        }
        at += line.len();
    }
    // Never closed: not frontmatter.
    (None, file)
}

impl Frontmatter {
    /// Reads frontmatter YAML. Anything that isn't a mapping of names to values reads as
    /// nothing: a broken header never loses the page.
    pub fn parse(yaml: &str) -> Self {
        let mut out = Self::default();
        let Ok(docs) = YamlLoader::load_from_str(yaml) else {
            return out;
        };
        let Some(Yaml::Hash(map)) = docs.into_iter().next() else {
            return out;
        };
        for (key, value) in map {
            let Some(key) = scalar_text(&key) else {
                continue;
            };
            match key.as_str() {
                ID => out.id = scalar_text(&value).and_then(|s| s.parse().ok()),
                KIND => {
                    out.kind =
                        scalar_text(&value).map_or(PageKind::Page, |k| PageKind::from_name(&k));
                }
                TITLE => out.title = scalar_text(&value),
                TEMPLATE => out.template = scalar_text(&value).is_some_and(|v| v == "true"),
                OWN_TAGS => {
                    out.tags_apart = true;
                    if let Some(PropertyValue::Text(list)) = property_value(&value) {
                        out.tags = split_tags(&list);
                    }
                }
                TYPES => {
                    if let Yaml::Hash(types) = &value {
                        out.types = types
                            .iter()
                            .filter_map(|(name, kind)| {
                                Some((scalar_text(name)?, scalar_text(kind)?))
                            })
                            .collect();
                    }
                }
                // Not a property (see `extra`).
                k if k.starts_with("drusite-") => {}
                _ => {
                    if let Yaml::Array(items) = &value {
                        out.lists
                            .insert(key.clone(), items.iter().filter_map(scalar_text).collect());
                    }
                    if let Some(value) = property_value(&value) {
                        out.properties.push(Property { name: key, value });
                    }
                }
            }
        }
        out
    }

    /// Reads the file's `tags` as the page's tags, where no property has that name. A lone
    /// value is a tag too (`tags: 2026`).
    pub fn take_tags(&mut self) {
        let Some(at) = self.properties.iter().position(|p| p.name == TAGS_PROPERTY) else {
            return;
        };
        let list = self.properties.remove(at).value.text();
        self.lists.remove(TAGS_PROPERTY);
        for tag in split_tags(&list) {
            if !self.tags.iter().any(|t| tag_key(t) == tag_key(&tag)) {
                self.tags.push(tag);
            }
        }
    }

    /// Whether there is anything to write.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The YAML, without the `---` lines.
    pub fn to_yaml(&self) -> String {
        let mut out = String::new();
        if let Some(id) = self.id {
            out.push_str(&format!("{ID}: {id}\n"));
        }
        if self.kind != PageKind::Page {
            out.push_str(&format!("{KIND}: {}\n", self.kind.name()));
        }
        if let Some(title) = &self.title {
            out.push_str(&format!("{TITLE}: {}\n", quote(title)));
        }
        if self.template {
            out.push_str(&format!("{TEMPLATE}: true\n"));
        }
        if !self.tags.is_empty() {
            let key = if self.tags_apart {
                OWN_TAGS
            } else {
                TAGS_PROPERTY
            };
            out.push_str(&format!("{key}:\n"));
            for tag in &self.tags {
                out.push_str(&format!("  - {}\n", quote(tag)));
            }
        }
        let mut props: Vec<&Property> = self.properties.iter().collect();
        props.sort_by(|a, b| a.name.cmp(&b.name));
        for p in &props {
            let value = match &p.value {
                PropertyValue::Text(s) => quote(s),
                PropertyValue::Number(n) => number(*n),
                PropertyValue::Checkbox(b) => b.to_string(),
                PropertyValue::Date(d) => d.to_string(),
                PropertyValue::Typed(t) => {
                    let parts = t.parts();
                    if parts.is_empty() {
                        quote("")
                    } else if several(&t.kind) {
                        let items: Vec<String> = parts
                            .iter()
                            .map(|v| format!("\n  - {}", quote(v)))
                            .collect();
                        items.concat()
                    } else {
                        quote(&parts.concat())
                    }
                }
            };
            let gap = if value.starts_with('\n') { "" } else { " " };
            out.push_str(&format!("{}:{gap}{value}\n", quote_key(&p.name)));
        }
        let typed: Vec<(&str, &str)> = props
            .iter()
            .filter_map(|p| match &p.value {
                PropertyValue::Typed(t) => Some((p.name.as_str(), t.kind.name())),
                _ => None,
            })
            .collect();
        if !typed.is_empty() {
            out.push_str(&format!("{TYPES}:\n"));
            for (name, kind) in typed {
                out.push_str(&format!("  {}: {kind}\n", quote_key(name)));
            }
        }
        out.push_str(&self.extra);
        out
    }
}

/// Whether a property of this kind holds several things, written as a list.
fn several(kind: &PropertyKind) -> bool {
    matches!(
        kind,
        PropertyKind::MultiSelect | PropertyKind::People | PropertyKind::Files
    )
}

/// What a database's file says of it (`drusite-schema`): enough to make the database again.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SchemaFile {
    pub properties: Vec<SchemaProperty>,
    pub views: Vec<SchemaView>,
}

/// One property of a [`SchemaFile`], in the words of the file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SchemaProperty {
    pub name: String,
    pub kind: String,
    /// Its ID in the database the file was written from (files from before 0.12.5 have none).
    pub id: Option<String>,
    /// A number's format.
    pub format: Option<String>,
    pub formula: Option<String>,
    /// The database a relation is to, as the workspace the file was written from knew it.
    pub database: Option<String>,
    /// A rollup's relation (by name), property (by ID) and function.
    pub rollup: Option<(String, String, String)>,
    pub options: Vec<String>,
    /// Each of a status property's options' group.
    pub groups: Vec<String>,
}

/// One view of a [`SchemaFile`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SchemaView {
    pub name: String,
    pub layout: String,
    /// The property it groups by, by name.
    pub group: Option<String>,
    /// The date property a calendar places rows by, by name.
    pub date: Option<String>,
}

/// The `drusite-schema` of a database's file, if it has one.
pub fn read_schema(file: &str) -> Option<SchemaFile> {
    let docs = YamlLoader::load_from_str(split_frontmatter(file).0?).ok()?;
    let schema = &docs.first()?["drusite-schema"];
    let text = |y: &Yaml, key: &str| scalar_text(&y[key]);
    let texts = |y: &Yaml, key: &str| -> Vec<String> {
        y[key]
            .as_vec()
            .map(|v| v.iter().filter_map(scalar_text).collect())
            .unwrap_or_default()
    };
    let properties = schema["properties"]
        .as_vec()?
        .iter()
        .filter_map(|p| {
            let rollup = &p["rollup"];
            Some(SchemaProperty {
                name: text(p, "name")?,
                kind: text(p, "type")?,
                id: text(p, "id"),
                format: text(p, "format"),
                formula: text(p, "formula"),
                database: text(p, "database"),
                rollup: text(rollup, "relation")
                    .zip(text(rollup, "property"))
                    .zip(text(rollup, "function"))
                    .map(|((r, p), f)| (r, p, f)),
                options: texts(p, "options"),
                groups: texts(p, "groups"),
            })
        })
        .collect();
    let views = schema["views"]
        .as_vec()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some(SchemaView {
                name: text(v, "name")?,
                layout: text(v, "layout")?,
                group: text(v, "group"),
                date: text(v, "date"),
            })
        })
        .collect();
    Some(SchemaFile { properties, views })
}

fn scalar_text(y: &Yaml) -> Option<String> {
    Some(match y {
        Yaml::String(s) | Yaml::Real(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => b.to_string(),
        _ => return None,
    })
}

fn property_value(y: &Yaml) -> Option<PropertyValue> {
    Some(match y {
        Yaml::String(s) => match s.parse::<Day>() {
            Ok(d) if s.len() == 10 => PropertyValue::Date(d),
            _ => PropertyValue::Text(s.clone()),
        },
        Yaml::Integer(i) => PropertyValue::Number(*i as f64),
        Yaml::Real(r) => PropertyValue::Number(r.parse().ok().filter(|n: &f64| n.is_finite())?),
        Yaml::Boolean(b) => PropertyValue::Checkbox(*b),
        Yaml::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(scalar_text).collect();
            PropertyValue::Text(parts.join(", "))
        }
        _ => return None,
    })
}

fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// A string as YAML: plain when that reads back as the same string, double-quoted otherwise.
fn quote(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with(|c: char| c.is_whitespace() || "-?:,[]{}#&*!|>'\"%@`~=".contains(c))
        && !s.ends_with(char::is_whitespace)
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.ends_with(':')
        && !s.chars().any(char::is_control)
        && matches!(
            YamlLoader::load_from_str(&format!("k: {s}")).ok().as_deref(),
            Some([Yaml::Hash(m)]) if m.values().next() == Some(&Yaml::String(s.to_owned()))
        );
    if plain {
        return s.to_owned();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn quote_key(s: &str) -> String {
    let q = quote(s);
    // A plain key also mustn't contain what ends a key.
    if q.starts_with('"') || s.contains(':') || s.contains('#') {
        if q.starts_with('"') {
            q
        } else {
            format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
        }
    } else {
        q
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_frontmatter_only_at_the_start() {
        assert_eq!(
            split_frontmatter("---\na: 1\n---\nbody"),
            (Some("a: 1\n"), "body")
        );
        assert_eq!(
            split_frontmatter("body\n---\na: 1\n---\n"),
            (None, "body\n---\na: 1\n---\n")
        );
        assert_eq!(
            split_frontmatter("---\nnever closed"),
            (None, "---\nnever closed")
        );
    }

    #[test]
    fn values_keep_their_types_and_awkward_text_survives() {
        let id = PageId::new();
        let f = Frontmatter {
            id: Some(id),
            kind: PageKind::Journal,
            title: Some("a/b: c".into()),
            template: true,
            tags: vec![],
            tags_apart: false,
            properties: vec![
                Property {
                    name: "mood".into(),
                    value: PropertyValue::Number(4.0),
                },
                Property {
                    name: "ratio".into(),
                    value: PropertyValue::Number(0.25),
                },
                Property {
                    name: "done".into(),
                    value: PropertyValue::Checkbox(true),
                },
                Property {
                    name: "date".into(),
                    value: PropertyValue::Date("2026-11-26".parse().unwrap()),
                },
                Property {
                    name: "looks like a date".into(),
                    value: PropertyValue::Text("2026-11-26x".into()),
                },
                Property {
                    name: "yes".into(),
                    value: PropertyValue::Text("true".into()),
                },
                Property {
                    name: "n".into(),
                    value: PropertyValue::Text("12".into()),
                },
                Property {
                    name: "odd: key #1".into(),
                    value: PropertyValue::Text("- \"quoted\" \\ #x\nline".into()),
                },
                Property {
                    name: "empty".into(),
                    value: PropertyValue::Text(String::new()),
                },
            ],
            extra: String::new(),
            ..Default::default()
        };
        let back = Frontmatter::parse(&f.to_yaml());
        let mut want = f.clone();
        want.properties.sort_by(|a, b| a.name.cmp(&b.name));
        let mut got = back;
        got.properties.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(got, want, "{}", f.to_yaml());
    }

    #[test]
    fn tags_are_a_list_and_survive_a_property_of_their_name() {
        let tags: Vec<String> = ["recipes", "2026", "a: b", "yes]", "- x", "true"]
            .map(str::to_owned)
            .to_vec();
        let mut f = Frontmatter {
            tags: tags.clone(),
            ..Frontmatter::default()
        };
        assert!(f.to_yaml().starts_with("tags:\n  - recipes\n"));
        let mut back = Frontmatter::parse(&f.to_yaml());
        assert!(back.tags.is_empty(), "not until it's known they are");
        back.take_tags();
        assert_eq!(back, f, "{}", f.to_yaml());

        // A database with a column called tags: that's the column's.
        f.tags_apart = true;
        f.properties.push(Property {
            name: "tags".into(),
            value: PropertyValue::Text("soup, stew".into()),
        });
        assert_eq!(Frontmatter::parse(&f.to_yaml()), f, "{}", f.to_yaml());

        for (yaml, want) in [
            ("tags: 'recipes, #weekend'", vec!["recipes", "weekend"]),
            ("tags: 2026", vec!["2026"]),
            ("tags: []", vec![]),
            ("tags:", vec![]),
            ("tags: [Bread, bread]", vec!["Bread"]),
        ] {
            let mut f = Frontmatter::parse(yaml);
            f.take_tags();
            assert_eq!(f.tags, want, "{yaml}");
            assert!(f.properties.is_empty(), "{yaml}");
        }
    }

    #[test]
    fn obsidian_frontmatter_reads() {
        let f = Frontmatter::parse(
            "tags: [journal, daily]\nmood: 🙂\naliases:\n  - Today\nrating: 3\n",
        );
        let get = |n: &str| {
            f.properties
                .iter()
                .find(|p| p.name == n)
                .map(|p| p.value.clone())
        };
        assert_eq!(
            get("tags"),
            Some(PropertyValue::Text("journal, daily".into()))
        );
        assert_eq!(get("mood"), Some(PropertyValue::Text("🙂".into())));
        assert_eq!(get("aliases"), Some(PropertyValue::Text("Today".into())));
        assert_eq!(get("rating"), Some(PropertyValue::Number(3.0)));
        assert_eq!(Frontmatter::parse(": : not yaml ["), Frontmatter::default());
    }

    #[test]
    fn typed_properties_say_their_type_and_list_what_they_hold() {
        use drusite_model::database::{Color, SelectOption, Value};
        use drusite_model::own::Typed;
        let option = |id: &str, name: &str| SelectOption {
            id: id.into(),
            name: name.into(),
            color: Color::Blue,
            group: None,
            position: 0.0,
        };
        let typed = |name: &str, kind, value, options| Property {
            name: name.into(),
            value: PropertyValue::Typed(Typed {
                kind,
                value,
                options,
            }),
        };
        let f = Frontmatter {
            properties: vec![
                typed(
                    "Where",
                    PropertyKind::MultiSelect,
                    Some(Value::MultiSelect(vec!["a".into(), "b".into()])),
                    vec![option("a", "Paris, France"), option("b", "Home")],
                ),
                typed(
                    "Link",
                    PropertyKind::Url,
                    Some(Value::Url("https://example.com/a#b".into())),
                    vec![],
                ),
                typed("Stage: now", PropertyKind::Status, None, vec![]),
            ],
            ..Default::default()
        };
        let yaml = f.to_yaml();
        assert!(
            yaml.contains("Where:\n  - Paris, France\n  - Home\n"),
            "{yaml}"
        );
        let back = Frontmatter::parse(&yaml);
        assert_eq!(back.types["Where"], "multi_select");
        assert_eq!(back.types["Link"], "url");
        assert_eq!(back.types["Stage: now"], "status");
        // A comma in a name doesn't part it: the list is kept as one.
        assert_eq!(back.lists["Where"], ["Paris, France", "Home"]);
        assert_eq!(back.properties.len(), 3, "the types aren't a property");
    }
}
