// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's own properties of the types a database has: a select, a person, a link, a file.
//!
//! Text, a number, a checkbox and a day are [`PropertyValue`]'s own. The rest are a [`Typed`]:
//! the database's kind and value as they are, so a page and a database's row are read, shown and
//! edited alike. Left out are the kinds that mean nothing without a database: a formula, a
//! relation, a rollup and an ID.

use serde::{Deserialize, Serialize};
use specta::Type;
use unicode_normalization::UnicodeNormalization;

use crate::database::{
    DateTime, DateValue, NumberFormat, OptionId, Person, PropertyKind, SelectOption, Value,
};
use crate::{Day, PropertyValue};

/// A page's own property of a database's type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Typed {
    pub kind: PropertyKind,
    /// `None` when it's empty. Filled in by Drusite for a page's created and edited facts: a
    /// time is a number, its Unix milliseconds, and a person is people. Those aren't stored, and
    /// are ignored when set.
    pub value: Option<Value>,
    /// The options chosen, so the value can be shown by itself. Every option there is to choose
    /// from is asked for apart. Set with an option that isn't known yet, it's made.
    pub options: Vec<SelectOption>,
}

/// What makes two names the same property, for the options they share: the name in lower case.
pub fn property_key(name: &str) -> String {
    name.trim().to_lowercase().nfc().collect()
}

/// Whether a page can have a property of `kind` of its own.
pub const fn fits_page(kind: &PropertyKind) -> bool {
    !matches!(
        kind,
        PropertyKind::Title
            | PropertyKind::Relation { .. }
            | PropertyKind::Rollup { .. }
            | PropertyKind::Formula { .. }
            | PropertyKind::UniqueId { .. }
    )
}

/// The kind called `name` in a file or by an agent, if a page can have it.
pub fn kind_named(name: &str) -> Option<PropertyKind> {
    let plain: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '-' { '_' } else { c })
        .collect();
    Some(match plain.as_str() {
        "text" => PropertyKind::Text,
        "number" => PropertyKind::Number {
            format: NumberFormat::Number,
        },
        "checkbox" => PropertyKind::Checkbox,
        "date" => PropertyKind::Date,
        "select" => PropertyKind::Select,
        "multi_select" | "multiselect" => PropertyKind::MultiSelect,
        "status" => PropertyKind::Status,
        "url" | "link" => PropertyKind::Url,
        "email" => PropertyKind::Email,
        "phone_number" | "phone" => PropertyKind::Phone,
        "files" | "file" => PropertyKind::Files,
        "people" | "person" => PropertyKind::People,
        "created_time" => PropertyKind::CreatedTime,
        "created_by" => PropertyKind::CreatedBy,
        "last_edited_time" | "edited_time" => PropertyKind::EditedTime,
        "last_edited_by" | "edited_by" => PropertyKind::EditedBy,
        _ => return None,
    })
}

/// The ID of the option `name` of property `property`, when it has none yet. It comes from the
/// names, so two devices that each make "Done" while apart make one option.
pub fn option_id(property: &str, name: &str) -> OptionId {
    // FNV-1a: must stay the same between versions.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in property_key(property)
        .bytes()
        .chain([0])
        .chain(property_key(name).bytes())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

impl Typed {
    /// The options chosen, by ID.
    pub fn chosen(&self) -> Vec<&str> {
        match &self.value {
            Some(Value::Select(o) | Value::Status(o)) => vec![o.as_str()],
            Some(Value::MultiSelect(ids)) => ids.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }

    /// Each thing it holds as text a person would type: an option's name, someone's email, a
    /// link. One for a single value, none when it's empty.
    pub fn parts(&self) -> Vec<String> {
        let person = |p: &Person| p.email.clone().unwrap_or_else(|| p.name.clone());
        match &self.value {
            None => Vec::new(),
            Some(Value::Select(_) | Value::Status(_) | Value::MultiSelect(_)) => self
                .chosen()
                .iter()
                .filter_map(|id| self.options.iter().find(|o| o.id == *id))
                .map(|o| o.name.clone())
                .collect(),
            Some(Value::People(people)) => people.iter().map(person).collect(),
            Some(Value::Files(files)) => files
                .iter()
                .map(|f| f.url.clone().unwrap_or_else(|| f.name.clone()))
                .collect(),
            Some(Value::Date(d)) => vec![match d.end {
                Some(end) => format!("{} → {end}", d.start),
                None => d.start.to_string(),
            }],
            Some(Value::Text(s) | Value::Url(s) | Value::Email(s) | Value::Phone(s)) => {
                vec![s.clone()]
            }
            Some(Value::Number(n))
                if matches!(
                    self.kind,
                    PropertyKind::CreatedTime | PropertyKind::EditedTime
                ) =>
            {
                #[allow(clippy::cast_possible_truncation)]
                let at = utc(*n as i64);
                at.map(|t| t.to_string()).into_iter().collect()
            }
            Some(Value::Number(n)) => vec![crate::database::js_number(*n)],
            Some(Value::Checkbox(b)) => vec![b.to_string()],
            Some(Value::Relation(_) | Value::UniqueId(_)) => Vec::new(),
        }
    }
}

/// A moment (Unix milliseconds) as a date and time in UTC.
pub fn utc(ms: i64) -> Option<DateTime> {
    let t = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()?;
    let day: Day = format!("{:04}-{:02}-{:02}", t.year(), u8::from(t.month()), t.day())
        .parse()
        .ok()?;
    Some(DateTime {
        day,
        minutes: Some(u16::from(t.hour()) * 60 + u16::from(t.minute())),
    })
}

impl PropertyValue {
    /// A page's property of `kind` holding `value`: the plain sort where there is one, which
    /// apps from before the others read too. `None` when a page can't have that kind, or the
    /// value isn't one of it.
    pub fn of(
        kind: PropertyKind,
        value: Option<Value>,
        options: Vec<SelectOption>,
    ) -> Option<Self> {
        if !fits_page(&kind) {
            return None;
        }
        let value = value.filter(|v| !v.is_empty());
        let plain = |kind: &PropertyKind| {
            matches!(
                kind,
                PropertyKind::Number {
                    format: NumberFormat::Number
                }
            )
        };
        Some(match (kind, value) {
            (PropertyKind::Text, None) => Self::Text(String::new()),
            (PropertyKind::Text, Some(Value::Text(s))) => Self::Text(s),
            (PropertyKind::Checkbox, None) => Self::Checkbox(false),
            (PropertyKind::Checkbox, Some(Value::Checkbox(b))) => Self::Checkbox(b),
            (kind, Some(Value::Number(n))) if plain(&kind) => Self::Number(n),
            (
                PropertyKind::Date,
                Some(Value::Date(DateValue {
                    start: DateTime { day, minutes: None },
                    end: None,
                })),
            ) => Self::Date(day),
            (kind, value) => {
                if kind.is_stored() && value.as_ref().is_some_and(|v| !v.fits(&kind)) {
                    return None;
                }
                Self::Typed(Typed {
                    kind,
                    value,
                    options,
                })
            }
        })
    }

    /// Its type, as a database's.
    pub fn kind(&self) -> PropertyKind {
        match self {
            Self::Text(_) => PropertyKind::Text,
            Self::Number(_) => PropertyKind::Number {
                format: NumberFormat::Number,
            },
            Self::Checkbox(_) => PropertyKind::Checkbox,
            Self::Date(_) => PropertyKind::Date,
            Self::Typed(t) => t.kind.clone(),
        }
    }

    /// It as text a person would type, several joined with commas; empty when there's nothing.
    pub fn text(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Number(n) => crate::database::js_number(*n),
            Self::Checkbox(b) => b.to_string(),
            Self::Date(d) => d.to_string(),
            Self::Typed(t) => t.parts().join(", "),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_value_stays_plain() {
        let day: Day = "2026-12-24".parse().unwrap();
        let date = |minutes, end| {
            Value::Date(DateValue {
                start: DateTime { day, minutes },
                end,
            })
        };
        assert_eq!(
            PropertyValue::of(PropertyKind::Date, Some(date(None, None)), vec![]),
            Some(PropertyValue::Date(day))
        );
        let timed = PropertyValue::of(PropertyKind::Date, Some(date(Some(630), None)), vec![]);
        assert_eq!(timed.unwrap().text(), "2026-12-24T10:30");
        // A date with nothing in it is still a date.
        let empty = PropertyValue::of(PropertyKind::Date, None, vec![]).unwrap();
        assert_eq!(
            (empty.kind(), empty.text()),
            (PropertyKind::Date, String::new())
        );
    }

    #[test]
    fn a_page_takes_no_kind_that_needs_a_database() {
        let formula = PropertyKind::Formula {
            expression: "1".into(),
        };
        assert_eq!(PropertyValue::of(formula, None, vec![]), None);
        assert_eq!(kind_named("rollup"), None);
        // Nor a value of another type.
        let wrong = Some(Value::Url("https://example.com".into()));
        assert_eq!(PropertyValue::of(PropertyKind::Email, wrong, vec![]), None);
    }

    #[test]
    fn names_make_the_same_option_on_every_device() {
        assert_eq!(option_id("Status", "Done"), option_id("status ", "done"));
        assert_ne!(option_id("Status", "Done"), option_id("Stage", "Done"));
        // Kept in documents: it must never change.
        assert_eq!(option_id("Status", "Done").len(), 16);
    }

    #[test]
    fn a_moment_reads_as_utc() {
        assert_eq!(
            utc(1_798_150_659_251).unwrap().to_string(),
            "2026-12-24T22:17"
        );
    }
}
