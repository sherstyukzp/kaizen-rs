use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::ValidationError;

/// Every record is identified by a UUIDv7 that the client generates, so a
/// record can be created offline and referenced before it reaches the server.
pub type Id = Uuid;

/// A new time-ordered id.
pub fn new_id() -> Id {
    Uuid::now_v7()
}

/// The kinds of records that sync between devices.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    LifeArea,
    Tag,
    Person,
    Goal,
    GoalProgressEntry,
    Habit,
    HabitEntry,
    Task,
    Note,
    SmartList,
    Settings,
}

impl EntityKind {
    pub const ALL: [EntityKind; 11] = [
        EntityKind::LifeArea,
        EntityKind::Tag,
        EntityKind::Person,
        EntityKind::Goal,
        EntityKind::GoalProgressEntry,
        EntityKind::Habit,
        EntityKind::HabitEntry,
        EntityKind::Task,
        EntityKind::Note,
        EntityKind::SmartList,
        EntityKind::Settings,
    ];

    /// The wire name, e.g. `goal_progress_entry`.
    pub fn as_str(self) -> &'static str {
        match self {
            EntityKind::LifeArea => "life_area",
            EntityKind::Tag => "tag",
            EntityKind::Person => "person",
            EntityKind::Goal => "goal",
            EntityKind::GoalProgressEntry => "goal_progress_entry",
            EntityKind::Habit => "habit",
            EntityKind::HabitEntry => "habit_entry",
            EntityKind::Task => "task",
            EntityKind::Note => "note",
            EntityKind::SmartList => "smart_list",
            EntityKind::Settings => "settings",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Validates a JSON body as this kind of entity and returns it normalized.
    pub fn validate_json(
        self,
        value: serde_json::Value,
    ) -> Result<serde_json::Value, ValidationError> {
        fn run<T: Entity>(value: serde_json::Value) -> Result<serde_json::Value, ValidationError> {
            let mut entity: T = serde_json::from_value(value)
                .map_err(|e| ValidationError::new("data", e.to_string()))?;
            entity.normalize();
            entity.validate()?;
            serde_json::to_value(entity).map_err(|e| ValidationError::new("data", e.to_string()))
        }
        match self {
            EntityKind::LifeArea => run::<crate::LifeArea>(value),
            EntityKind::Tag => run::<crate::Tag>(value),
            EntityKind::Person => run::<crate::Person>(value),
            EntityKind::Goal => run::<crate::Goal>(value),
            EntityKind::GoalProgressEntry => run::<crate::GoalProgressEntry>(value),
            EntityKind::Habit => run::<crate::Habit>(value),
            EntityKind::HabitEntry => run::<crate::HabitEntry>(value),
            EntityKind::Task => run::<crate::Task>(value),
            EntityKind::Note => run::<crate::Note>(value),
            EntityKind::SmartList => run::<crate::SmartList>(value),
            EntityKind::Settings => run::<crate::UserSettings>(value),
        }
    }
}

impl std::fmt::Display for EntityKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A link from one record to another, e.g. a task to its goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Reference {
    pub kind: EntityKind,
    pub id: Id,
}

/// Implemented by every syncable entity.
pub trait Entity: Serialize + DeserializeOwned + Clone + Send + Sync + 'static {
    const KIND: EntityKind;

    /// Fixes up derived state before validation, e.g. a task assigned to a
    /// goal leaves the inbox.
    fn normalize(&mut self) {}

    fn validate(&self) -> Result<(), ValidationError>;

    /// The records this one points at.
    fn references(&self) -> Vec<Reference> {
        Vec::new()
    }
}

pub(crate) fn refs(kind: EntityKind, ids: &[Id]) -> impl Iterator<Item = Reference> + '_ {
    ids.iter().map(move |&id| Reference { kind, id })
}

pub(crate) fn opt_ref(kind: EntityKind, id: Option<Id>) -> Option<Reference> {
    id.map(|id| Reference { kind, id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_round_trip() {
        for kind in EntityKind::ALL {
            assert_eq!(EntityKind::parse(kind.as_str()), Some(kind));
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }

    #[test]
    fn ids_are_v7() {
        assert_eq!(new_id().get_version_num(), 7);
    }
}
