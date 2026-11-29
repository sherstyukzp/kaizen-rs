//! Kaizen domain model: entities, validation and business rules.
//!
//! This crate has no I/O. Everything here is shared by the server, the CLI,
//! the MCP tools and (later) the desktop app.
//!
//! Entities are plain data. Their identity, version and sync metadata live in
//! the record envelope owned by the sync layer, so the same struct is used for
//! API bodies, MCP tool results and storage.

mod entity;
mod error;
pub mod goal;
pub mod habit;
pub mod life_area;
pub mod note;
pub mod people;
pub mod settings;
pub mod smart_list;
pub mod task;

pub use entity::{Entity, EntityKind, Id, Reference, new_id};
pub use error::ValidationError;
pub use goal::{Goal, GoalProgressEntry, GoalProgressType, GoalStatus};
pub use habit::{Habit, HabitEndCondition, HabitEntry, HabitEntryStatus, HabitFrequency};
pub use life_area::LifeArea;
pub use note::Note;
pub use people::{Person, Tag};
pub use settings::{TimeFormat, UserSettings};
pub use smart_list::{DateFilter, SmartList};
pub use task::{Priority, Task};
