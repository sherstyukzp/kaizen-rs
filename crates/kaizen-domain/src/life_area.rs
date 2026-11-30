use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind};
use crate::error::{ValidationError, check};

/// A broad area of life (health, work, family) that groups goals, habits,
/// tasks and notes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LifeArea {
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub is_favorite: bool,
    pub sort_order: i64,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Entity for LifeArea {
    const KIND: EntityKind = EntityKind::LifeArea;

    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("name", &self.name, 200)?;
        check::max_len("description", &self.description, 10_000)
    }
}
