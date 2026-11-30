// SPDX-License-Identifier: AGPL-3.0-or-later

//! The configuration reference (`docs/reference/config.md`), generated from the config's own
//! types and doc comments so the documentation can't drift from the code. `tests/docs.rs`
//! fails when the page in the repository isn't what this makes, and `cargo xtask docs` writes it.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde_json::{Map, Value};

/// The config's JSON Schema, from its types and doc comments.
pub fn schema() -> Value {
    serde_json::to_value(schemars::schema_for!(crate::config::Config)).expect("a schema is JSON")
}

/// One key the config accepts.
#[derive(Debug, Clone)]
pub struct Key {
    /// Its dotted path, with `<id>` for a table's own name: `auth.oidc.<id>.issuer`.
    pub path: String,
    pub type_label: String,
    /// `None` when it has no default; then `required` says whether it must be set.
    pub default: Option<String>,
    pub required: bool,
    pub description: String,
}

/// A table of the config (`[auth.passkeys]`), with its keys.
#[derive(Debug)]
struct Section {
    /// Dotted, empty for the top level.
    path: String,
    description: String,
    keys: Vec<Key>,
    /// For `[keys]`: the tables `source` chooses between: its value, a description, its keys.
    variants: Vec<(String, String, Vec<Key>)>,
}

/// A table inside the one being walked, to walk next: its path, schema and description.
type Child<'a> = (String, &'a Value, String);

struct Walker<'a> {
    defs: &'a Map<String, Value>,
    sections: Vec<Section>,
}

impl<'a> Walker<'a> {
    fn resolve(&self, schema: &'a Value) -> &'a Value {
        match schema.get("$ref").and_then(Value::as_str) {
            Some(r) => {
                let name = r.trim_start_matches("#/$defs/");
                self.defs.get(name).map_or(schema, |d| self.resolve(d))
            }
            None => schema,
        }
    }

    /// The schema without a `null` alternative (an `Option`), resolved.
    fn unwrap_optional(&self, schema: &'a Value) -> &'a Value {
        if let Some(any) = schema.get("anyOf").and_then(Value::as_array) {
            let not_null: Vec<&Value> = any
                .iter()
                .filter(|s| s.get("type").and_then(Value::as_str) != Some("null"))
                .collect();
            if not_null.len() == 1 && any.len() == 2 {
                return self.resolve(not_null[0]);
            }
        }
        self.resolve(schema)
    }

    fn is_table(schema: &Value) -> bool {
        schema.get("properties").is_some()
    }

    fn is_map(schema: &Value) -> bool {
        schema.get("type").and_then(Value::as_str) == Some("object")
            && schema
                .get("additionalProperties")
                .is_some_and(Value::is_object)
    }

    fn is_tagged(schema: &Value) -> bool {
        schema
            .get("oneOf")
            .and_then(Value::as_array)
            .is_some_and(|v| v.iter().all(Self::is_table))
    }

    fn walk(&mut self, path: &str, schema: &'a Value, description: String) {
        let schema = self.unwrap_optional(schema);
        let description = if description.is_empty() {
            text(schema.get("description"))
        } else {
            description
        };
        if Self::is_tagged(schema) {
            let mut variants = Vec::new();
            for variant in schema["oneOf"].as_array().into_iter().flatten() {
                let (keys, _) = self.keys(path, variant);
                variants.push((tag_of(variant), text(variant.get("description")), keys));
            }
            self.sections.push(Section {
                path: path.to_owned(),
                description,
                keys: Vec::new(),
                variants,
            });
            return;
        }
        let (keys, children) = self.keys(path, schema);
        self.sections.push(Section {
            path: path.to_owned(),
            description,
            keys,
            variants: Vec::new(),
        });
        for (child, child_schema, child_description) in children {
            self.walk(&child, child_schema, child_description);
        }
    }

    /// A table's plain keys, and the tables inside it to walk next.
    fn keys(&self, path: &str, table: &'a Value) -> (Vec<Key>, Vec<Child<'a>>) {
        let required: BTreeSet<&str> = table
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let tagged = !tag_of(table).is_empty();
        let mut keys = Vec::new();
        let mut children = Vec::new();
        for (name, field) in table
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let full = join(path, name);
            let inner = self.unwrap_optional(field);
            let description = text(field.get("description"));
            if Self::is_table(inner) || Self::is_tagged(inner) {
                children.push((full, field, description));
            } else if Self::is_map(inner) {
                children.push((
                    join(&full, "<id>"),
                    &inner["additionalProperties"],
                    description,
                ));
            } else if tagged && name == "source" {
                // A tagged table's tag heads its own part of the page.
            } else {
                keys.push(Key {
                    path: full,
                    type_label: self.type_label(field),
                    default: field.get("default").and_then(default_label),
                    required: required.contains(name.as_str()),
                    description,
                });
            }
        }
        (keys, children)
    }

    fn type_label(&self, schema: &'a Value) -> String {
        let schema = self.unwrap_optional(schema);
        if let Some(values) = enum_values(schema) {
            return values.join(", ");
        }
        if let Some(any) = schema.get("anyOf").and_then(Value::as_array) {
            return any
                .iter()
                .map(|s| self.type_label(s))
                .collect::<Vec<_>>()
                .join(" or ");
        }
        if Self::is_table(schema) {
            let names: Vec<&str> = schema["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.as_str())
                .collect();
            return format!("table `{{ {} }}`", names.join(", "));
        }
        let ty = match schema.get("type") {
            Some(Value::String(s)) => s.as_str(),
            Some(Value::Array(types)) => types
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null")
                .unwrap_or("any"),
            _ => "any",
        };
        match (ty, schema.get("format").and_then(Value::as_str)) {
            ("string", Some("uri")) => "URL".to_owned(),
            ("string", Some("secret")) => "string (secret)".to_owned(),
            ("array", _) => {
                let item = schema
                    .get("items")
                    .map_or_else(|| "any".to_owned(), |i| self.type_label(i));
                format!("list of {item}")
            }
            (other, _) => other.to_owned(),
        }
    }
}

fn join(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

/// A doc comment as one paragraph: rustdoc wraps lines, a table cell can't.
fn text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// For a table chosen by `source`, that source's value.
fn tag_of(table: &Value) -> String {
    table
        .pointer("/properties/source/const")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default()
}

/// An enum's values, quoted as TOML writes them.
fn enum_values(schema: &Value) -> Option<Vec<String>> {
    fn of(s: &Value) -> Option<Vec<String>> {
        if let Some(c) = s.get("const").and_then(Value::as_str) {
            Some(vec![format!("`\"{c}\"`")])
        } else {
            s.get("enum").and_then(Value::as_array).map(|e| {
                e.iter()
                    .filter_map(Value::as_str)
                    .map(|v| format!("`\"{v}\"`"))
                    .collect()
            })
        }
    }
    match schema.get("oneOf").and_then(Value::as_array) {
        Some(one) => one
            .iter()
            .map(of)
            .collect::<Option<Vec<_>>>()
            .map(|v| v.concat()),
        None => of(schema),
    }
}

fn default_label(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Object(_) => None,
        Value::String(s) => Some(format!("`\"{s}\"`")),
        Value::Array(items) => Some(format!(
            "`[{}]`",
            items
                .iter()
                .map(|i| match i {
                    Value::String(s) => format!("\"{s}\""),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        )),
        other => Some(format!("`{other}`")),
    }
}

fn sections() -> Vec<Section> {
    let schema = schema();
    let empty = Map::new();
    let defs = schema
        .get("$defs")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let mut walker = Walker {
        defs,
        sections: Vec::new(),
    };
    walker.walk("", &schema, String::new());
    walker.sections
}

/// Every key the config accepts, tables' own names as `<id>`.
pub fn keys() -> Vec<Key> {
    let mut keys = Vec::new();
    for section in sections() {
        if !section.variants.is_empty() {
            keys.push(Key {
                path: join(&section.path, "source"),
                type_label: section
                    .variants
                    .iter()
                    .map(|(tag, _, _)| format!("`\"{tag}\"`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                default: None,
                required: true,
                description: section.description.clone(),
            });
        }
        keys.extend(section.keys);
        for (_, _, variant) in section.variants {
            keys.extend(variant);
        }
    }
    keys
}

/// Every table the config has, dotted, tables' own names as `<id>`.
pub fn tables() -> Vec<String> {
    sections()
        .into_iter()
        .map(|s| s.path)
        .filter(|p| !p.is_empty())
        .collect()
}

/// The environment variable for a dotted path: `DRUSITE__AUTH__OIDC__<ID>__ISSUER`.
pub fn env_var(path: &str) -> String {
    format!(
        "{}{}",
        crate::config::ENV_PREFIX,
        path.replace('.', "__").to_ascii_uppercase()
    )
}

/// The anchor a key's row has: `auth.oidc.<id>.issuer` → `auth-oidc-id-issuer`.
pub fn anchor(path: &str) -> String {
    path.chars()
        .filter_map(|c| match c {
            '.' | '_' => Some('-'),
            '<' | '>' => None,
            c => Some(c.to_ascii_lowercase()),
        })
        .collect()
}

fn table(out: &mut String, keys: &[Key]) {
    if keys.is_empty() {
        return;
    }
    out.push_str("| Key | Type | Default | What it does |\n|---|---|---|---|\n");
    for key in keys {
        let name = key.path.rsplit('.').next().unwrap_or(&key.path);
        let default = match (&key.default, key.required) {
            (Some(d), _) => d.clone(),
            (None, true) => "**required**".to_owned(),
            (None, false) => "unset".to_owned(),
        };
        let _ = writeln!(
            out,
            "| <a id=\"{anchor}\"></a>`{name}` | {ty} | {default} | {desc} |",
            anchor = anchor(&key.path),
            ty = key.type_label.replace('|', "\\|"),
            desc = key.description.replace('|', "\\|"),
        );
    }
    out.push('\n');
}

const INTRO: &str = "\
Every setting `drusite-server` reads, made from the server's own code, so it matches the version \
these docs are for. The [self-hosting guides](../self-hosting/README.md) say when you'd want each \
one.

## How values are read

- **One TOML file**, named by `--config` or `DRUSITE_CONFIG`. \
[`drusite.example.toml`](https://github.com/pranavajk1/drusite/blob/main/crates/drusite-server/drusite.example.toml) \
is a commented example.
- **Any key from the environment.** `DRUSITE__`, then the table and the key, separated by double \
underscores, in capitals: `[auth.password] enabled` is `DRUSITE__AUTH__PASSWORD__ENABLED`. `true`, \
`false`, numbers and `[...]` lists are read as TOML; anything else is a string (quote it, \
`'\"123\"'`, to force one). The environment wins over the file.
- **Any key from a file.** Add `_file` to a key to read its value from that file, with the \
trailing newline removed: `url_file = \"/run/secrets/database-url\"`, or \
`DRUSITE__DATABASE__URL_FILE`. Setting both `url` and `url_file` is an error. Use it for every \
secret, so none sits in the config.
- **Unknown keys are errors**, so a typo stops the server instead of being ignored. \
`drusite-server check-config` loads a config, says what's wrong with it, and exits.
- **Tables written `<id>` are named by you**: `[auth.oidc.<id>]` might be `[auth.oidc.keycloak]`, \
and its variables are then `DRUSITE__AUTH__OIDC__KEYCLOAK__…`.
- **unset** means the key has no value unless you give it one; what that means is in its row.

";

/// `docs/reference/config.md`.
pub fn markdown() -> String {
    let mut out = String::from(
        "<!-- Generated from crates/drusite-server/src/config.rs by `cargo xtask docs`. Don't \
         edit this page: change the doc comments there, then run it again. CI fails when the \
         two disagree. -->\n\n# Configuration reference\n\n",
    );
    out.push_str(INTRO);
    for section in sections() {
        if section.path.is_empty() {
            out.push_str("## Top level\n\n");
        } else {
            let _ = writeln!(out, "## `[{}]`\n", section.path);
        }
        if !section.description.is_empty() {
            let _ = writeln!(out, "{}\n", section.description);
        }
        if !section.keys.is_empty() || !section.variants.is_empty() {
            let env = if section.path.is_empty() {
                format!("{}<KEY>", crate::config::ENV_PREFIX)
            } else {
                format!("{}__<KEY>", env_var(&section.path))
            };
            let _ = writeln!(out, "Environment: `{env}`.\n");
        }
        table(&mut out, &section.keys);
        for (tag, description, keys) in &section.variants {
            let _ = writeln!(out, "### `source = \"{tag}\"`\n");
            if !description.is_empty() {
                let _ = writeln!(out, "{description}\n");
            }
            table(&mut out, keys);
        }
    }
    out
}

/// Keys with no doc comment: the reference would have nothing to say about them.
pub fn undocumented() -> Vec<String> {
    keys()
        .into_iter()
        .filter(|k| k.description.trim().is_empty())
        .map(|k| k.path)
        .collect()
}
