//! Tags and people: small labels attached to tasks, notes, goals and habits.

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind};
use crate::error::{ValidationError, check};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Tag {
    pub name: String,
    pub color: Option<String>,
    pub is_favorite: bool,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Entity for Tag {
    const KIND: EntityKind = EntityKind::Tag;

    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("name", &self.name, 100)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub color: Option<String>,
    pub is_favorite: bool,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Entity for Person {
    const KIND: EntityKind = EntityKind::Person;

    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("name", &self.name, 100)
    }
}
