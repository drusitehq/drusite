// SPDX-License-Identifier: AGPL-3.0-or-later

//! The documentation against the code. These fail when the docs drift:
//!
//! - the generated reference pages (configuration, both command lines) differ from what the code
//!   makes now. `cargo xtask docs` writes them again;
//! - a config key has no doc comment, so its reference row would say nothing;
//! - any page names a setting the server doesn't have: a `DRUSITE__…` variable, a `[table] key`,
//!   or a key in a TOML example;
//! - a Helm value is missing from the values reference, or the reference lists one the chart
//!   doesn't have;
//! - a relative link points at a file that isn't there.
//!
//! With `DRUSITE_BLESS_DOCS=1` the generated pages are written instead of compared.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use clap::CommandFactory as _;
use drusite_server::config_reference as reference;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bless() -> bool {
    std::env::var_os("DRUSITE_BLESS_DOCS").is_some()
}

/// Compares a generated page with the repository's, or writes it when blessing.
fn generated(relative: &str, made: &str) {
    let path = repo().join(relative);
    if bless() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, made).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    // Git on Windows may check text out with CRLF.
    let have = have.replace("\r\n", "\n");
    assert!(
        have == made,
        "{relative} is out of date with the code. Run `cargo xtask docs` and commit the result.\n\
         First difference at line {}.",
        have.lines()
            .zip(made.lines())
            .position(|(a, b)| a != b)
            .map_or_else(
                || have.lines().count().min(made.lines().count()) + 1,
                |n| n + 1
            )
    );
}

#[test]
fn config_reference_is_current() {
    generated("docs/reference/config.md", &reference::markdown());
}

#[test]
fn every_config_key_has_a_doc_comment() {
    let missing = reference::undocumented();
    assert!(
        missing.is_empty(),
        "these config keys have no doc comment in crates/drusite-server/src/config.rs, so the \
         configuration reference can't say what they do: {missing:?}"
    );
}

// ── The command lines ────────────────────────────────────────────────────────────────────────

fn arg_name(arg: &clap::Arg) -> String {
    let value = arg.get_value_names().and_then(|v| v.first()).map_or_else(
        || arg.get_id().as_str().to_ascii_uppercase(),
        ToString::to_string,
    );
    let takes_value = arg.get_num_args().is_some_and(|n| n.takes_values());
    if arg.is_positional() {
        return format!("`<{value}>`");
    }
    let mut name = String::new();
    if let Some(short) = arg.get_short() {
        let _ = write!(name, "`-{short}`, ");
    }
    if let Some(long) = arg.get_long() {
        if takes_value {
            let _ = write!(name, "`--{long} <{value}>`");
        } else {
            let _ = write!(name, "`--{long}`");
        }
    }
    name
}

fn command_section(out: &mut String, cmd: &clap::Command, path: &str, seen: &mut BTreeSet<String>) {
    let _ = writeln!(out, "## `{path}`\n");
    if let Some(about) = cmd.get_long_about().or_else(|| cmd.get_about()) {
        let _ = writeln!(out, "{about}\n");
    }
    let usage = cmd.clone().render_usage().to_string();
    let usage = usage.trim_start_matches("Usage: ").trim();
    let _ = writeln!(out, "```text\n{usage}\n```\n");
    let args: Vec<&clap::Arg> = cmd
        .get_arguments()
        .filter(|a| !matches!(a.get_id().as_str(), "help" | "version"))
        .filter(|a| !a.is_hide_set())
        .filter(|a| !a.is_global_set() || seen.insert(a.get_id().to_string()))
        .collect();
    if !args.is_empty() {
        out.push_str("| Argument | Environment | Default | What it does |\n|---|---|---|---|\n");
        for arg in args {
            let env = arg
                .get_env()
                .map_or_else(String::new, |e| format!("`{}`", e.to_string_lossy()));
            let default = arg
                .get_default_values()
                .iter()
                .map(|d| format!("`{}`", d.to_string_lossy()))
                .collect::<Vec<_>>()
                .join(", ");
            let help = arg
                .get_long_help()
                .or_else(|| arg.get_help())
                .map(|h| {
                    h.to_string()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            assert!(
                !help.is_empty(),
                "`{path}`'s {} has no doc comment, so the CLI reference can't say what it does",
                arg_name(arg)
            );
            let required = if arg.is_required_set() {
                " (required)"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "| {}{required} | {env} | {default} | {} |",
                arg_name(arg),
                help.replace('|', "\\|")
            );
        }
        out.push('\n');
    }
    for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
        command_section(out, sub, &format!("{path} {}", sub.get_name()), seen);
    }
}

fn cli_page(mut cmd: clap::Command, title: &str, intro: &str) -> String {
    cmd.build();
    let mut out = format!(
        "<!-- Generated from the command's own definition by `cargo xtask docs`. Don't edit this \
         page: change the doc comments in the code, then run it again. CI fails when the two \
         disagree. -->\n\n# {title}\n\n{intro}\n\n"
    );
    let name = cmd.get_name().to_owned();
    command_section(&mut out, &cmd, &name, &mut BTreeSet::new());
    out
}

#[test]
fn cli_references_are_current() {
    generated(
        "docs/reference/cli/drusite-server.md",
        &cli_page(
            drusite_server::cli::Cli::command(),
            "`drusite-server`",
            "The server binary, in the `ghcr.io/pranavajk1/drusite-server` image. With no command \
             it serves. In the image, run a command with `docker run --rm \
             ghcr.io/pranavajk1/drusite-server:1 <command>`, or `docker compose run --rm drusite \
             <command>` beside a Compose deployment, so it reads the same config.",
        ),
    );
    generated(
        "docs/reference/cli/drusite-agent.md",
        &cli_page(
            drusite_agent::cli::Cli::command(),
            "`drusite agent`",
            "The agent device, in the `ghcr.io/pranavajk1/drusite-agent` image and the \
             `drusite-agent-<version>-<target>` release archives. Its stores are encrypted with a \
             key from `DRUSITE_AGENT_STORE_KEY` (64 hex digits), the file `--store-key-file` \
             names, or, failing both, one `enroll` makes in the data folder. See \
             [Agents: MCP and agent devices](../../self-hosting/agents.md).",
        ),
    );
}

// ── Every page names only settings that exist ────────────────────────────────────────────────

/// The pages checked: the docs (but not the phase plans, which are history and say what was
/// planned then) and the top-level Markdown files.
fn pages() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "md") {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&repo().join("docs"), &mut out);
    out.retain(|p| {
        let name = p.file_name().unwrap().to_string_lossy();
        !(name.starts_with("phase") && p.parent().unwrap().ends_with("docs"))
    });
    for top in [
        "README.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "deploy/README.md",
    ] {
        out.push(repo().join(top));
    }
    out.sort();
    out
}

fn relative(path: &Path) -> String {
    path.strip_prefix(repo())
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Whether dotted `path` names `known` (which writes a table's own name as `<id>`).
fn matches(known: &str, path: &str) -> bool {
    let known: Vec<&str> = known.split('.').collect();
    let path: Vec<&str> = path.split('.').collect();
    known.len() == path.len()
        && known
            .iter()
            .zip(&path)
            .all(|(k, p)| k == p || *k == "<id>" || p.starts_with('<'))
}

struct Known {
    keys: Vec<String>,
    tables: Vec<String>,
}

impl Known {
    fn new() -> Self {
        Self {
            keys: reference::keys().into_iter().map(|k| k.path).collect(),
            tables: reference::tables(),
        }
    }

    fn key(&self, path: &str) -> bool {
        let path = path.strip_suffix("_file").unwrap_or(path);
        self.keys.iter().any(|k| matches(k, path))
    }

    /// A table, or the start of one (`ai.providers`, whose tables are `ai.providers.<id>`).
    fn table(&self, path: &str) -> bool {
        let depth = path.split('.').count();
        self.tables.iter().any(|t| {
            let prefix: Vec<&str> = t.split('.').take(depth).collect();
            matches(&prefix.join("."), path)
        })
    }

    /// `DRUSITE__AUTH__PASSWORD__ENABLED`, or a table's prefix (`DRUSITE__SEARCH__EMBEDDINGS__`).
    fn env(&self, var: &str) -> bool {
        let rest = var.trim_start_matches(drusite_server::config::ENV_PREFIX);
        if let Some(prefix) = rest.strip_suffix("__") {
            let path = prefix.to_ascii_lowercase().replace("__", ".");
            return self.table(&path);
        }
        let path = rest.to_ascii_lowercase().replace("__", ".");
        self.key(&path)
    }

    fn toml(&self, at: &str, table: &toml::Table, problems: &mut Vec<String>) {
        for (key, value) in table {
            let path = if at.is_empty() {
                key.clone()
            } else {
                format!("{at}.{key}")
            };
            match value {
                toml::Value::Table(inner) if self.table(&path) => self.toml(&path, inner, problems),
                _ if self.key(&path) => {}
                _ => problems.push(path),
            }
        }
    }
}

/// The `DRUSITE_…` variables something reads: every one named in the code, the images, the
/// deployment files and the workflows (but not the docs, which are what's being checked).
fn other_variables() -> BTreeSet<String> {
    fn walk(dir: &Path, out: &mut BTreeSet<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if !matches!(
                    name.to_str(),
                    Some("target" | "node_modules" | "build" | ".gradle")
                ) {
                    walk(&path, out);
                }
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                out.extend(words_after(&text, "DRUSITE_"));
            }
        }
    }
    let mut vars = BTreeSet::new();
    for dir in [
        "crates",
        "xtask",
        "deploy",
        "ui/src",
        "ui/scripts",
        ".github",
    ] {
        walk(&repo().join(dir), &mut vars);
    }
    for file in ["Dockerfile", "Dockerfile.agent"] {
        if let Ok(text) = std::fs::read_to_string(repo().join(file)) {
            vars.extend(words_after(&text, "DRUSITE_"));
        }
    }
    vars
}

fn words_after(text: &str, marker: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let tail = &rest[at..];
        let len = tail
            .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
            .unwrap_or(tail.len());
        out.push(tail[..len].to_owned());
        rest = &tail[len.max(1)..];
    }
    out
}

/// Inline code spans (`like this`) outside fenced blocks, and the fenced blocks with their
/// language.
fn code(text: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut spans = Vec::new();
    let mut blocks = Vec::new();
    let mut fence: Option<(String, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(lang) = trimmed.strip_prefix("```") {
            match fence.take() {
                Some(block) => blocks.push(block),
                None => fence = Some((lang.trim().to_owned(), String::new())),
            }
            continue;
        }
        if let Some((_, body)) = &mut fence {
            body.push_str(line);
            body.push('\n');
            continue;
        }
        let mut parts = line.split('`');
        parts.next();
        while let Some(span) = parts.next() {
            spans.push(span.to_owned());
            parts.next();
        }
    }
    (spans, blocks)
}

#[test]
fn pages_name_only_settings_the_server_has() {
    let known = Known::new();
    let others = other_variables();
    let mut problems = Vec::new();
    for page in pages() {
        let text = std::fs::read_to_string(&page).unwrap();
        let name = relative(&page);
        for var in words_after(&text, "DRUSITE__") {
            // How the variables are named, said in general.
            if var == "DRUSITE__SECTION__KEY" || var == "DRUSITE__" {
                continue;
            }
            if !known.env(&var) {
                problems.push(format!("{name}: {var} isn't a config key's variable"));
            }
        }
        for var in words_after(&text, "DRUSITE_") {
            if var.starts_with("DRUSITE__") || var == "DRUSITE_" {
                continue;
            }
            if !others.contains(&var) {
                problems.push(format!("{name}: {var} isn't read by anything"));
            }
        }
        let (spans, blocks) = code(&text);
        for span in spans {
            // `[auth.password] enabled`, `[e2ee]`
            let Some(inner) = span.strip_prefix('[') else {
                continue;
            };
            let Some((table, rest)) = inner.split_once(']') else {
                continue;
            };
            if !table.starts_with(|c: char| c.is_ascii_lowercase())
                || !table
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-<>".contains(c))
            {
                continue;
            }
            if !known.table(table) {
                problems.push(format!("{name}: `[{table}]` isn't a config table"));
                continue;
            }
            let key = rest.trim();
            if !key.is_empty()
                && key.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                && !known.key(&format!("{table}.{key}"))
            {
                problems.push(format!("{name}: `[{table}] {key}` isn't a config key"));
            }
        }
        for (lang, body) in blocks {
            if lang != "toml" {
                continue;
            }
            match body.parse::<toml::Table>() {
                Ok(table) => {
                    let mut bad = Vec::new();
                    known.toml("", &table, &mut bad);
                    for path in bad {
                        problems.push(format!(
                            "{name}: a TOML example sets `{path}`, which isn't a config key"
                        ));
                    }
                }
                Err(e) => problems.push(format!("{name}: a TOML example doesn't parse: {e}")),
            }
        }
    }
    assert!(
        problems.is_empty(),
        "the docs name settings the server doesn't have:\n{}",
        problems.join("\n")
    );
}

#[test]
fn relative_links_point_at_files() {
    let mut problems = Vec::new();
    for page in pages() {
        let text = std::fs::read_to_string(&page).unwrap();
        let (_, blocks) = code(&text);
        let mut prose = text.clone();
        for (_, body) in &blocks {
            prose = prose.replace(body.as_str(), "");
        }
        let mut rest = prose.as_str();
        while let Some(at) = rest.find("](") {
            let tail = &rest[at + 2..];
            let end = tail.find(')').unwrap_or(tail.len());
            let target = &tail[..end];
            rest = &tail[end..];
            if target.is_empty()
                || target.starts_with('#')
                || target.contains("://")
                || target.starts_with("mailto:")
            {
                continue;
            }
            let file = target.split('#').next().unwrap_or(target);
            if !page.parent().unwrap().join(file).exists() {
                problems.push(format!("{}: {target}", relative(&page)));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "links to files that aren't there:\n{}",
        problems.join("\n")
    );
}

// ── The Helm chart's values ──────────────────────────────────────────────────────────────────

fn helm_leaves(at: &str, yaml: &yaml_rust2::Yaml, out: &mut Vec<String>) {
    match yaml {
        yaml_rust2::Yaml::Hash(map) if !map.is_empty() => {
            for (k, v) in map {
                let key = k.as_str().unwrap_or_default();
                let path = if at.is_empty() {
                    key.to_owned()
                } else {
                    format!("{at}.{key}")
                };
                helm_leaves(&path, v, out);
            }
        }
        _ => out.push(at.to_owned()),
    }
}

#[test]
fn helm_values_are_all_documented() {
    let values = std::fs::read_to_string(repo().join("deploy/helm/drusite/values.yaml")).unwrap();
    let docs = std::fs::read_to_string(repo().join("docs/reference/helm-values.md")).unwrap();
    let yaml = yaml_rust2::YamlLoader::load_from_str(&values).unwrap();
    let mut leaves = Vec::new();
    helm_leaves("", &yaml[0], &mut leaves);
    let documented: BTreeSet<String> = docs
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split_once('`').map(|(k, _)| k.to_owned()))
        .collect();
    let leaves: BTreeSet<String> = leaves.into_iter().collect();
    let missing: Vec<_> = leaves.difference(&documented).collect();
    let extra: Vec<_> = documented.difference(&leaves).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "docs/reference/helm-values.md and deploy/helm/drusite/values.yaml disagree.\n\
         In the chart but not the docs: {missing:?}\nIn the docs but not the chart: {extra:?}"
    );
}

// ── The README's downloads ───────────────────────────────────────────────────────────────────

#[test]
fn readme_downloads_are_this_version() {
    // A pre-release doesn't move the README; `cargo xtask bump` moves it for a release.
    let version = env!("CARGO_PKG_VERSION");
    if version.contains('-') {
        return;
    }
    let readme = std::fs::read_to_string(repo().join("README.md")).unwrap();
    let marker = "/releases/download/v";
    let linked: BTreeSet<&str> = readme
        .match_indices(marker)
        .filter_map(|(at, _)| readme[at + marker.len()..].split('/').next())
        .collect();
    assert!(
        linked.len() == 1 && linked.contains(version),
        "README.md's download links are for {linked:?}, not {version}. `cargo xtask bump` moves \
         them; or change them by hand."
    );
}
