// SPDX-License-Identifier: AGPL-3.0-or-later

//! How a model is named in saved choices: where its provider is, the provider, and the model's
//! own ID. `server:lab/big-model`, `account:<uuid>/gpt-5`, `device:<uuid>/llama3.2`. Model IDs
//! may have slashes of their own (`gemini/gemini-3.5-flash`); provider IDs never do.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// In the server's config, for everyone on it.
    Server,
    /// In someone's account, kept on the server.
    Account,
    /// On one device; the server never calls it.
    Device,
}

impl Place {
    const fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Account => "account",
            Self::Device => "device",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelRef {
    pub place: Place,
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn parse(s: &str) -> Option<Self> {
        let (place, rest) = s.split_once(':')?;
        let place = match place {
            "server" => Place::Server,
            "account" => Place::Account,
            "device" => Place::Device,
            _ => return None,
        };
        let (provider, model) = rest.split_once('/')?;
        if provider.is_empty() || model.trim().is_empty() || s.len() > 600 {
            return None;
        }
        Some(Self {
            place,
            provider: provider.to_owned(),
            model: model.to_owned(),
        })
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}/{}", self.place.name(), self.provider, self.model)
    }
}

impl Serialize for ModelRef {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ModelRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom("not a model reference"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_round_trip_with_slashes_in_model_ids() {
        for s in [
            "server:lab/big-model",
            "account:0190c3a4-0000-7000-8000-000000000000/gemini/gemini-3.5-flash",
            "device:abc/llama3.2:3b",
        ] {
            let r = ModelRef::parse(s).unwrap_or_else(|| panic!("{s}"));
            assert_eq!(r.to_string(), s);
        }
        let r = ModelRef::parse("server:lab/a/b").unwrap_or_else(|| panic!());
        assert_eq!((r.provider.as_str(), r.model.as_str()), ("lab", "a/b"));
        for bad in [
            "lab/x",
            "server:lab",
            "server:/x",
            "cloud:x/y",
            "server:lab/ ",
        ] {
            assert!(ModelRef::parse(bad).is_none(), "{bad}");
        }
    }
}
