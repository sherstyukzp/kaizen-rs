use chrono::{DateTime, NaiveDate, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind, Id, Reference, opt_ref, refs};
use crate::error::{ValidationError, check};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    #[default]
    Active,
    Completed,
    Paused,
    Cancelled,
}

/// How progress towards a goal is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoalProgressType {
    /// Share of linked tasks that are completed.
    #[default]
    CompletedTasks,
    Numeric,
    Money,
    Percentage,
    Weight,
    Distance,
    Time,
    Custom,
}

impl GoalProgressType {
    /// The unit shown when this type is first picked.
    pub fn default_label(self) -> &'static str {
        match self {
            GoalProgressType::Money => "$",
            GoalProgressType::Weight => "kg",
            GoalProgressType::Distance => "km",
            GoalProgressType::Time => "h",
            _ => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Goal {
    pub title: String,
    /// Why the goal matters.
    pub vision: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub status: GoalStatus,
    pub start_date: Option<NaiveDate>,
    pub target_date: Option<NaiveDate>,
    pub progress_type: GoalProgressType,
    pub progress_start: f64,
    pub progress_target: f64,
    /// Currency symbol or unit, e.g. `$`, `kg`, `books`.
    pub progress_label: String,
    pub life_area_id: Option<Id>,
    pub tag_ids: Vec<Id>,
    pub is_favorite: bool,
    pub sort_order: i64,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Default for Goal {
    fn default() -> Self {
        Self {
            title: String::new(),
            vision: String::new(),
            icon: None,
            color: None,
            status: GoalStatus::Active,
            start_date: None,
            target_date: None,
            progress_type: GoalProgressType::CompletedTasks,
            progress_start: 0.0,
            progress_target: 100.0,
            progress_label: String::new(),
            life_area_id: None,
            tag_ids: Vec::new(),
            is_favorite: false,
            sort_order: 0,
            archived_at: None,
        }
    }
}

/// Counts of tasks linked to a goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaskCounts {
    pub completed: usize,
    pub total: usize,
}

impl Goal {
    /// The current value: the latest entry by date (ties broken by order in
    /// the slice, later wins), or the start value when there are no entries.
    pub fn current_value<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a GoalProgressEntry>,
    ) -> f64 {
        entries
            .into_iter()
            .fold(None::<&GoalProgressEntry>, |best, e| match best {
                Some(b) if b.date > e.date => Some(b),
                _ => Some(e),
            })
            .map_or(self.progress_start, |e| e.value)
    }

    /// Progress from 0.0 to 1.0.
    pub fn progress(&self, current: f64, tasks: TaskCounts) -> f64 {
        let raw = match self.progress_type {
            GoalProgressType::CompletedTasks => {
                if tasks.total == 0 {
                    0.0
                } else {
                    tasks.completed as f64 / tasks.total as f64
                }
            }
            // Saving up: the start value is money already saved, so progress
            // is the share of the target. Decreasing money goals (cutting
            // spending) use the generic formula.
            GoalProgressType::Money if self.progress_target > self.progress_start => {
                if self.progress_target > 0.0 {
                    current / self.progress_target
                } else {
                    0.0
                }
            }
            _ => {
                let range = self.progress_target - self.progress_start;
                if range.abs() <= 1e-4 {
                    0.0
                } else {
                    (current - self.progress_start) / range
                }
            }
        };
        if raw.is_finite() {
            raw.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Days from `today` to the target date; negative when it has passed.
    pub fn days_remaining(&self, today: NaiveDate) -> Option<i64> {
        self.target_date.map(|t| (t - today).num_days())
    }
}

impl Entity for Goal {
    const KIND: EntityKind = EntityKind::Goal;

    fn normalize(&mut self) {
        self.title = self.title.trim().to_owned();
        self.tag_ids.sort();
        self.tag_ids.dedup();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("title", &self.title, 500)?;
        check::max_len("vision", &self.vision, 100_000)?;
        check::max_len("progress_label", &self.progress_label, 100)?;
        check::finite("progress_start", self.progress_start)?;
        check::finite("progress_target", self.progress_target)?;
        if let (Some(s), Some(t)) = (self.start_date, self.target_date)
            && t < s
        {
            return Err(ValidationError::new(
                "target_date",
                "must not be before start_date",
            ));
        }
        Ok(())
    }

    fn references(&self) -> Vec<Reference> {
        opt_ref(EntityKind::LifeArea, self.life_area_id)
            .into_iter()
            .chain(refs(EntityKind::Tag, &self.tag_ids))
            .collect()
    }
}

/// One measurement towards a goal, e.g. "saved $1200 on 3 March".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GoalProgressEntry {
    pub goal_id: Id,
    pub date: NaiveDate,
    pub value: f64,
    #[serde(default)]
    pub note: String,
}

impl Entity for GoalProgressEntry {
    const KIND: EntityKind = EntityKind::GoalProgressEntry;

    fn validate(&self) -> Result<(), ValidationError> {
        check::finite("value", self.value)?;
        check::max_len("note", &self.note, 10_000)
    }

    fn references(&self) -> Vec<Reference> {
        vec![Reference {
            kind: EntityKind::Goal,
            id: self.goal_id,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_id;

    fn goal(t: GoalProgressType, start: f64, target: f64) -> Goal {
        Goal {
            title: "g".into(),
            progress_type: t,
            progress_start: start,
            progress_target: target,
            ..Goal::default()
        }
    }

    fn entry(goal_id: Id, d: u32, value: f64) -> GoalProgressEntry {
        GoalProgressEntry {
            goal_id,
            date: NaiveDate::from_ymd_opt(2026, 3, d).unwrap(),
            value,
            note: String::new(),
        }
    }

    #[test]
    fn completed_tasks_progress() {
        let g = goal(GoalProgressType::CompletedTasks, 0.0, 100.0);
        assert_eq!(g.progress(0.0, TaskCounts::default()), 0.0);
        assert_eq!(
            g.progress(
                0.0,
                TaskCounts {
                    completed: 5,
                    total: 10
                }
            ),
            0.5
        );
    }

    #[test]
    fn money_saving_is_share_of_target() {
        let g = goal(GoalProgressType::Money, 2_000.0, 10_000.0);
        assert!((g.progress(5_000.0, TaskCounts::default()) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn money_cutting_uses_range() {
        let g = goal(GoalProgressType::Money, 1_000.0, 500.0);
        assert!((g.progress(750.0, TaskCounts::default()) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn decreasing_weight_goal() {
        let g = goal(GoalProgressType::Weight, 90.0, 80.0);
        assert!((g.progress(85.0, TaskCounts::default()) - 0.5).abs() < 1e-9);
        assert_eq!(g.progress(95.0, TaskCounts::default()), 0.0);
        assert_eq!(g.progress(70.0, TaskCounts::default()), 1.0);
    }

    #[test]
    fn empty_range_is_zero() {
        let g = goal(GoalProgressType::Numeric, 5.0, 5.0);
        assert_eq!(g.progress(5.0, TaskCounts::default()), 0.0);
    }

    #[test]
    fn current_value_is_latest_entry() {
        let g = goal(GoalProgressType::Numeric, 3.0, 100.0);
        assert_eq!(g.current_value(&[]), 3.0);
        let id = new_id();
        let entries = [entry(id, 5, 50.0), entry(id, 9, 70.0), entry(id, 2, 99.0)];
        assert_eq!(g.current_value(&entries), 70.0);
    }

    #[test]
    fn target_before_start_is_invalid() {
        let mut g = goal(GoalProgressType::Numeric, 0.0, 1.0);
        g.start_date = NaiveDate::from_ymd_opt(2026, 5, 1);
        g.target_date = NaiveDate::from_ymd_opt(2026, 4, 1);
        assert_eq!(g.validate().unwrap_err().field, "target_date");
    }
}
