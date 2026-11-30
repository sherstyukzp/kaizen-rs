use chrono::{DateTime, NaiveDate, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind, Id, Reference, opt_ref, refs};
use crate::error::{ValidationError, check};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    #[default]
    None,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Task {
    pub title: String,
    pub notes: String,
    pub priority: Priority,
    /// The day the task must be done by.
    pub due_date: Option<NaiveDate>,
    /// The day the user plans to work on it.
    pub scheduled_date: Option<NaiveDate>,
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    pub duration_minutes: Option<u32>,
    pub completed_at: Option<DateTime<Utc>>,
    /// New tasks land in the inbox until they get a goal or a life area.
    pub is_inbox: bool,
    pub life_area_id: Option<Id>,
    pub goal_id: Option<Id>,
    pub tag_ids: Vec<Id>,
    pub person_ids: Vec<Id>,
    pub sort_order: i64,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Default for Task {
    fn default() -> Self {
        Self {
            title: String::new(),
            notes: String::new(),
            priority: Priority::None,
            due_date: None,
            scheduled_date: None,
            start_time: None,
            end_time: None,
            duration_minutes: None,
            completed_at: None,
            is_inbox: true,
            life_area_id: None,
            goal_id: None,
            tag_ids: Vec::new(),
            person_ids: Vec::new(),
            sort_order: 0,
            archived_at: None,
        }
    }
}

impl Task {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    pub fn is_completed(&self) -> bool {
        self.completed_at.is_some()
    }

    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }

    fn is_open(&self) -> bool {
        !self.is_completed() && !self.is_archived()
    }

    /// Open and scheduled or due on `today`. Overdue tasks are not included;
    /// see [`Task::is_overdue`].
    pub fn is_today(&self, today: NaiveDate) -> bool {
        self.is_open() && (self.scheduled_date == Some(today) || self.due_date == Some(today))
    }

    pub fn is_overdue(&self, today: NaiveDate) -> bool {
        self.is_open() && self.due_date.is_some_and(|d| d < today)
    }

    /// Open, in the inbox, and not assigned to a goal or a life area.
    pub fn is_in_inbox(&self) -> bool {
        self.is_open() && self.is_inbox && self.goal_id.is_none() && self.life_area_id.is_none()
    }

    /// Open and scheduled after `today`.
    pub fn is_upcoming(&self, today: NaiveDate) -> bool {
        self.is_open() && self.scheduled_date.is_some_and(|d| d > today)
    }

    pub fn complete(&mut self, at: DateTime<Utc>) {
        self.completed_at = Some(at);
    }

    pub fn uncomplete(&mut self) {
        self.completed_at = None;
    }

    pub fn matches_query(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.title.to_lowercase().contains(&q) || self.notes.to_lowercase().contains(&q)
    }
}

impl Entity for Task {
    const KIND: EntityKind = EntityKind::Task;

    fn normalize(&mut self) {
        self.title = self.title.trim().to_owned();
        if self.goal_id.is_some() || self.life_area_id.is_some() {
            self.is_inbox = false;
        }
        self.tag_ids.sort();
        self.tag_ids.dedup();
        self.person_ids.sort();
        self.person_ids.dedup();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("title", &self.title, 1000)?;
        check::max_len("notes", &self.notes, 100_000)?;
        if let (Some(start), Some(end)) = (self.start_time, self.end_time)
            && end < start
        {
            return Err(ValidationError::new(
                "end_time",
                "must not be before start_time",
            ));
        }
        Ok(())
    }

    fn references(&self) -> Vec<Reference> {
        opt_ref(EntityKind::LifeArea, self.life_area_id)
            .into_iter()
            .chain(opt_ref(EntityKind::Goal, self.goal_id))
            .chain(refs(EntityKind::Tag, &self.tag_ids))
            .chain(refs(EntityKind::Person, &self.person_ids))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_id;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
    }

    #[test]
    fn today_uses_scheduled_or_due_date() {
        let mut t = Task::new("a");
        assert!(!t.is_today(day(10)));
        t.scheduled_date = Some(day(10));
        assert!(t.is_today(day(10)));
        t.scheduled_date = None;
        t.due_date = Some(day(10));
        assert!(t.is_today(day(10)));
        t.complete(Utc::now());
        assert!(!t.is_today(day(10)));
    }

    #[test]
    fn overdue_and_upcoming() {
        let mut t = Task::new("a");
        t.due_date = Some(day(9));
        assert!(t.is_overdue(day(10)));
        t.scheduled_date = Some(day(11));
        assert!(t.is_upcoming(day(10)));
        assert!(!t.is_upcoming(day(11)));
    }

    #[test]
    fn assigning_a_goal_leaves_the_inbox() {
        let mut t = Task::new("a");
        assert!(t.is_in_inbox());
        t.goal_id = Some(new_id());
        assert!(!t.is_in_inbox());
        t.normalize();
        assert!(!t.is_inbox);
        t.goal_id = None;
        assert!(!t.is_in_inbox(), "normalized tasks stay out of the inbox");
    }

    #[test]
    fn archived_tasks_are_not_in_any_view() {
        let mut t = Task::new("a");
        t.scheduled_date = Some(day(10));
        t.archived_at = Some(Utc::now());
        assert!(!t.is_today(day(10)));
        assert!(!t.is_in_inbox());
    }

    #[test]
    fn validation() {
        assert!(Task::new("  ").validate().is_err());
        assert!(Task::new("ok").validate().is_ok());
        let mut t = Task::new("ok");
        t.start_time = Some(Utc::now());
        t.end_time = Some(Utc::now() - chrono::Duration::hours(1));
        assert_eq!(t.validate().unwrap_err().field, "end_time");
    }

    #[test]
    fn partial_json_gets_defaults() {
        let t: Task = serde_json::from_str(r#"{"title":"Buy milk","priority":"high"}"#).unwrap();
        assert!(t.is_inbox);
        assert_eq!(t.priority, Priority::High);
    }
}
