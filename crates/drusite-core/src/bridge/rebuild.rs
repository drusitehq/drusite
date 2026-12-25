// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pages made again from their files: a folder chosen on a device that doesn't have them, because
//! the folder is all that's left.
//!
//! A file can point at one read after it, so what a round made is gone over once more when it's
//! all there ([`Core::bridge_link_up`]): links between pages, relations between databases, views.

use std::collections::HashMap;

use drusite_crdt::SettingValue;
use drusite_markdown::{SchemaFile, SchemaProperty, read_schema};
use drusite_model::database::{
    Color, Grouping, Layout, NumberFormat, PropertyDef, PropertyKind, RollupFunction, SelectOption,
    StatusGroup, TITLE, View, ViewProperty, short_id,
};
use drusite_model::tag::{TAGS_PROPERTY, split_tags, tag_key};
use drusite_model::{Block, PageId, PageKind, PropertyValue, journal};

use super::{Links, wanted_of};
use crate::api::ApiError;
use crate::bridge::paths::layout;
use crate::engine::Core;
use crate::folder::Folder;

/// A page a round made for a new file.
pub(super) struct Made {
    pub page: PageId,
    pub path: String,
    pub text: String,
}

/// A stored or computed kind that needs nothing but the property itself; not a relation or rollup.
fn kind_of(p: &SchemaProperty) -> Option<PropertyKind> {
    Some(match p.kind.as_str() {
        "number" => PropertyKind::Number {
            format: p
                .format
                .as_deref()
                .and_then(|f| NumberFormat::ALL.into_iter().find(|n| n.api_name() == f))
                .unwrap_or_default(),
        },
        "select" => PropertyKind::Select,
        "multi_select" => PropertyKind::MultiSelect,
        "status" => PropertyKind::Status,
        "date" => PropertyKind::Date,
        "checkbox" => PropertyKind::Checkbox,
        "url" => PropertyKind::Url,
        "email" => PropertyKind::Email,
        "phone_number" => PropertyKind::Phone,
        "files" => PropertyKind::Files,
        "people" => PropertyKind::People,
        "created_time" => PropertyKind::CreatedTime,
        "created_by" => PropertyKind::CreatedBy,
        "last_edited_time" => PropertyKind::EditedTime,
        "last_edited_by" => PropertyKind::EditedBy,
        "unique_id" => PropertyKind::UniqueId { prefix: None },
        "formula" => PropertyKind::Formula {
            expression: p.formula.clone()?,
        },
        "title" | "relation" | "rollup" => return None,
        _ => PropertyKind::Text,
    })
}

fn def_of(p: &SchemaProperty, kind: PropertyKind, position: usize) -> PropertyDef {
    #[allow(clippy::cast_precision_loss)]
    let at = |i: usize| i as f64;
    let options = if kind.has_options() {
        &p.options[..]
    } else {
        &[]
    };
    PropertyDef {
        id: p
            .id
            .clone()
            .filter(|id| id != TITLE)
            .unwrap_or_else(short_id),
        name: p.name.clone(),
        options: options
            .iter()
            .enumerate()
            .map(|(i, name)| SelectOption {
                id: short_id(),
                name: name.clone(),
                // The file has no colours: one each, after the plain one.
                color: Color::ALL[1 + i % (Color::ALL.len() - 1)],
                group: matches!(kind, PropertyKind::Status).then(|| {
                    p.groups
                        .get(i)
                        .and_then(|g| StatusGroup::from_key(g))
                        .unwrap_or(match i {
                            0 => StatusGroup::ToDo,
                            _ if i + 1 == options.len() => StatusGroup::Complete,
                            _ => StatusGroup::InProgress,
                        })
                }),
                position: at(i),
            })
            .collect(),
        kind,
        position: at(position + 1),
        description: None,
    }
}

/// Whether a block links to a page of `made`.
fn points_at(b: &drusite_crdt::merge::Wanted, made: &HashMap<String, PageId>) -> bool {
    // Whatever way a block names a page, it's in its text form.
    let said = format!("{:?}{:?}", b.kind, b.spans);
    made.keys().any(|id| said.contains(id.as_str()))
}

impl Core {
    /// Gives a database made for a file the properties the file says it had. Relations, rollups
    /// and views come in [`Core::bridge_link_up`], once every database and row is here.
    pub(super) fn database_from_file(&mut self, db: PageId, text: &str) -> Result<(), ApiError> {
        let file = read_schema(text).unwrap_or_default();
        let title = file.properties.iter().find(|p| p.kind == "title");
        self.workspace.put_property(
            db,
            &PropertyDef {
                id: TITLE.into(),
                name: title.map_or_else(|| "Name".to_owned(), |p| p.name.clone()),
                kind: PropertyKind::Title,
                options: Vec::new(),
                position: 0.0,
                description: None,
            },
        )?;
        for (i, p) in file.properties.iter().enumerate() {
            if let Some(kind) = kind_of(p) {
                // One the workspace won't take (a name that isn't one) is left out.
                let _ = self.workspace.put_property(db, &def_of(p, kind, i));
            }
        }
        Ok(())
    }

    /// The second look at what a round made (see the module docs).
    pub(super) fn bridge_link_up(&mut self, root: &Folder, made: &[Made]) -> Result<(), ApiError> {
        // The pages, by the IDs they had where the files were written.
        let was: HashMap<PageId, PageId> = made
            .iter()
            .filter_map(|m| {
                let (yaml, _) = drusite_markdown::split_frontmatter(&m.text);
                let id = drusite_markdown::Frontmatter::parse(yaml?).id?;
                Some((id, m.page))
            })
            .collect();
        for m in made {
            if self.workspace.is_database(m.page) {
                let file = read_schema(&m.text).unwrap_or_default();
                self.database_links(m.page, &file, &was)?;
            }
        }
        self.journal_from_files(made)?;

        let nodes = self.workspace.pages()?;
        let paths = layout(&nodes);
        let titles: HashMap<PageId, String> =
            nodes.iter().map(|n| (n.id, n.title.clone())).collect();
        let new: HashMap<String, PageId> =
            made.iter().map(|m| (m.page.to_string(), m.page)).collect();
        for m in made {
            let links = Links::new(root, &m.path, &paths, &titles, &self.store);
            let md = drusite_markdown::read(&m.text, &links);
            drop(links);
            // Values of the properties the database has only now.
            for p in &md.front.properties {
                if self.row_property_from_file(m.page, &p.name, Some(&p.value))? {
                    self.workspace.set_property(m.page, &p.name, None)?;
                    // Read as the page's tags while there was no such column.
                    if p.name == TAGS_PROPERTY
                        && let PropertyValue::Text(list) = &p.value
                    {
                        for tag in split_tags(list) {
                            let own = md.front.tags.iter().any(|t| tag_key(t) == tag_key(&tag));
                            self.workspace.set_tag(m.page, &tag, own)?;
                        }
                    }
                }
            }
            let mut wanted = wanted_of(&md);
            if !wanted.iter().any(|b| points_at(b, &new)) {
                continue;
            }
            // The blocks are the ones the first look made, in the same order.
            let (now, _): (Vec<Block>, _) = self.bridge_page(m.page)?;
            if now.len() == wanted.len() {
                for (b, now) in wanted.iter_mut().zip(&now) {
                    b.id = Some(now.id);
                }
            }
            self.bridge_merge(m.page, None, &wanted)?;
        }
        Ok(())
    }

    /// A database's relations, rollups and views, from its file. `was` is this round's pages by
    /// their old IDs.
    fn database_links(
        &mut self,
        db: PageId,
        file: &SchemaFile,
        was: &HashMap<PageId, PageId>,
    ) -> Result<(), ApiError> {
        for (i, p) in file.properties.iter().enumerate() {
            if p.kind != "relation" {
                continue;
            }
            let target = p
                .database
                .as_deref()
                .and_then(|d| d.parse::<PageId>().ok())
                .map(|d| was.get(&d).copied().unwrap_or(d))
                .filter(|d| self.workspace.is_database(*d));
            // To a database that isn't here: the rows' names, as text.
            let kind = target.map_or(PropertyKind::Text, |database| PropertyKind::Relation {
                database,
                twin: None,
                mirror: false,
                single: false,
            });
            let _ = self.workspace.put_property(db, &def_of(p, kind, i));
        }
        for (i, p) in file.properties.iter().enumerate() {
            let Some((relation, target, function)) = &p.rollup else {
                continue;
            };
            let schema = self.workspace.schema(db)?;
            if let Some(relation) = schema.property_named(relation)
                && let Some(function) = RollupFunction::from_api_name(function)
            {
                let kind = PropertyKind::Rollup {
                    relation: relation.id.clone(),
                    target: target.clone(),
                    function,
                };
                let _ = self.workspace.put_property(db, &def_of(p, kind, i));
            }
        }

        let schema = self.workspace.schema(db)?;
        let shown: Vec<ViewProperty> = schema
            .properties
            .iter()
            .map(|p| ViewProperty {
                id: p.id.clone(),
                width: None,
                wrap: None,
            })
            .collect();
        let first = |want: fn(&PropertyKind) -> bool| {
            schema
                .properties
                .iter()
                .find(|p| want(&p.kind))
                .map(|p| p.id.clone())
        };
        let named = |name: &Option<String>| {
            name.as_deref()
                .and_then(|n| schema.property_named(n))
                .map(|p| p.id.clone())
        };
        let mut views: Vec<View> = Vec::new();
        for v in &file.views {
            let Some(layout) = Layout::from_name(&v.layout) else {
                continue;
            };
            let mut view = View::new(short_id(), v.name.clone(), layout);
            let group = named(&v.group).or_else(|| {
                (layout == Layout::Board)
                    .then(|| {
                        first(|k| matches!(k, PropertyKind::Status))
                            .or_else(|| first(|k| matches!(k, PropertyKind::Select)))
                    })
                    .flatten()
            });
            view.group = group.map(|property| Grouping {
                property,
                hidden: Vec::new(),
                hide_empty: false,
                date_unit: None,
                collapsed: Vec::new(),
            });
            view.date_property = named(&v.date).or_else(|| {
                (layout == Layout::Calendar)
                    .then(|| first(|k| matches!(k, PropertyKind::Date)))
                    .flatten()
            });
            views.push(view);
        }
        if views.is_empty() {
            views.push(View::new(short_id(), "Table", Layout::Table));
        }
        for (i, mut view) in views.into_iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            {
                view.position = i as f64;
            }
            view.properties.clone_from(&shown);
            self.workspace.put_view(db, &view)?;
        }
        Ok(())
    }

    /// A workspace without a journal takes the one its files were of: the database whose rows are
    /// journal entries.
    fn journal_from_files(&mut self, made: &[Made]) -> Result<(), ApiError> {
        if self.settings()?.journal_parent.is_some() {
            return Ok(());
        }
        let nodes = self.workspace.pages()?;
        let journal = nodes
            .iter()
            .filter(|n| n.kind == PageKind::Journal && made.iter().any(|m| m.page == n.id))
            .filter_map(|n| n.parent)
            .find(|p| {
                made.iter().any(|m| m.page == *p)
                    && self
                        .workspace
                        .schema(*p)
                        .is_ok_and(|s| s.property(journal::DATE_COLUMN).is_some())
            });
        if let Some(id) = journal {
            self.workspace.set_setting(
                journal::JOURNAL_PARENT_SETTING,
                Some(SettingValue::Text(id.to_string())),
            )?;
        }
        Ok(())
    }
}

/// Whether a file holds a merge Git couldn't finish: its three markers, each at the start of a
/// line, in order, outside code.
pub(super) fn has_conflict(text: &str) -> bool {
    let mut fence: Option<&str> = None;
    let mut found = 0;
    for line in text.lines() {
        let start = line.trim_start();
        if let Some(f) = fence {
            if start.starts_with(f) {
                fence = None;
            }
        } else if start.starts_with("```") {
            fence = Some("```");
        } else if start.starts_with("~~~") {
            fence = Some("~~~");
        }
        // Inside a conflict a fence may be opened by one side only: once begun, it counts.
        if fence.is_some() && found == 0 {
            continue;
        }
        match found {
            0 if line.starts_with("<<<<<<< ") => found = 1,
            1 if line.trim_end() == "=======" => found = 2,
            2 if line.starts_with(">>>>>>> ") => return true,
            _ => {}
        }
    }
    false
}
