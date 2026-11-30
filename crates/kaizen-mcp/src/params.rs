//! Tool parameters. Optional fields that are left out are not changed.

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DateParam {
    /// YYYY-MM-DD, 'today' (default), 'tomorrow' or 'yesterday'.
    pub date: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdParam {
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct KindParam {
    /// life_area, tag, person or smart_list.
    pub kind: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListTasksParams {
    /// today (default), overdue, inbox, upcoming, open, completed.
    pub filter: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchParams {
    pub query: String,
    /// Also search completed tasks (tasks only).
    pub include_completed: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct TaskFields {
    pub title: Option<String>,
    pub notes: Option<String>,
    /// none, low, medium or high.
    pub priority: Option<String>,
    /// The day it must be done by.
    pub due_date: Option<String>,
    /// The day to work on it.
    pub scheduled_date: Option<String>,
    pub duration_minutes: Option<u32>,
    pub goal_id: Option<String>,
    pub life_area_id: Option<String>,
    pub tag_ids: Option<Vec<String>>,
    pub person_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateTaskParams {
    pub id: String,
    #[serde(flatten)]
    pub fields: TaskFields,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LogHabitParams {
    pub habit_id: String,
    /// YYYY-MM-DD or 'today' (default).
    pub date: Option<String>,
    /// completed (default), skipped or failed.
    pub status: Option<String>,
    /// Amount for habits with a target (default 1).
    pub value: Option<f64>,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct HabitTargetParam {
    pub count: f64,
    /// times, steps, kg, ml, cup, minutes, hours, km, ... or any word.
    pub unit: String,
    /// day (default), week, month or year.
    pub period: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct HabitFields {
    pub title: Option<String>,
    pub notes: Option<String>,
    /// weekly (default), monthly or interval.
    pub frequency: Option<String>,
    /// For weekly: e.g. ["Mon", "Wed", "Fri"].
    pub weekdays: Option<Vec<String>>,
    /// For monthly: days 1..31.
    pub month_days: Option<Vec<u32>>,
    /// For interval: every N days.
    pub interval_days: Option<u32>,
    pub start_date: Option<String>,
    pub target: Option<HabitTargetParam>,
    /// HH:MM:SS local time.
    pub reminder_time: Option<String>,
    pub goal_id: Option<String>,
    pub life_area_id: Option<String>,
    pub tag_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateHabitParams {
    pub id: String,
    #[serde(flatten)]
    pub fields: HabitFields,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListGoalsParams {
    /// active (default), completed, paused, cancelled or all.
    pub status: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct GoalFields {
    pub title: Option<String>,
    /// Why this goal matters.
    pub vision: Option<String>,
    /// active, completed, paused or cancelled.
    pub status: Option<String>,
    pub start_date: Option<String>,
    pub target_date: Option<String>,
    /// completed_tasks, numeric, money, percentage, weight, distance, time or custom.
    pub progress_type: Option<String>,
    pub progress_start: Option<f64>,
    pub progress_target: Option<f64>,
    /// Unit or currency, e.g. "$", "kg", "books".
    pub progress_label: Option<String>,
    pub life_area_id: Option<String>,
    pub tag_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateGoalParams {
    pub id: String,
    #[serde(flatten)]
    pub fields: GoalFields,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GoalProgressParams {
    pub goal_id: String,
    pub value: f64,
    /// YYYY-MM-DD or 'today' (default).
    pub date: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListNotesParams {
    /// all (default), pinned or favorites.
    pub filter: Option<String>,
    /// At most this many (default 50).
    pub limit: Option<u32>,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct NoteFields {
    pub title: Option<String>,
    /// Markdown.
    pub content: Option<String>,
    pub is_pinned: Option<bool>,
    pub is_favorite: Option<bool>,
    pub goal_id: Option<String>,
    pub life_area_id: Option<String>,
    pub tag_ids: Option<Vec<String>>,
    pub person_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateNoteParams {
    pub id: String,
    #[serde(flatten)]
    pub fields: NoteFields,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateItemParams {
    /// life_area, tag, person or smart_list.
    pub kind: String,
    /// The fields, e.g. {"name": "Health", "color": "green"}.
    pub data: Map<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ArchiveParams {
    pub id: String,
    /// true (default) to archive, false to restore.
    pub archived: Option<bool>,
}
