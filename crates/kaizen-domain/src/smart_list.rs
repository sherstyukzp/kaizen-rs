use chrono::{Days, NaiveDate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind, Id, Reference, refs};
use crate::error::{ValidationError, check};
use crate::task::{Priority, Task};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateFilter {
    #[default]
    Any,
    Today,
    /// Today and the next six days.
    Next7Days,
    HasDate,
    NoDate,
}

impl DateFilter {
    pub fn matches(self, date: Option<NaiveDate>, today: NaiveDate) -> bool {
        match self {
            DateFilter::Any => true,
            DateFilter::HasDate => date.is_some(),
            DateFilter::NoDate => date.is_none(),
            DateFilter::Today => date == Some(today),
            DateFilter::Next7Days => date.is_some_and(|d| {
                d >= today
                    && today
                        .checked_add_days(Days::new(7))
                        .is_none_or(|end| d < end)
            }),
        }
    }
}

/// A saved filter over tasks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SmartList {
    pub name: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub is_favorite: bool,
    pub sort_order: i64,
    /// All filters must match (AND); otherwise any one (OR).
    pub match_all: bool,
    pub tag_ids: Vec<Id>,
    pub person_ids: Vec<Id>,
    pub life_area_ids: Vec<Id>,
    pub goal_ids: Vec<Id>,
    pub priorities: Vec<Priority>,
    pub scheduled: DateFilter,
    pub due: DateFilter,
    /// Case-insensitive words matched against the title and notes.
    pub keywords: Vec<String>,
}

impl SmartList {
    /// Whether `task` belongs in this list. A list with no filters matches
    /// every task. Completed and archived tasks are the caller's concern.
    pub fn matches(&self, task: &Task, today: NaiveDate) -> bool {
        let mut results = Vec::with_capacity(8);
        if !self.tag_ids.is_empty() {
            results.push(task.tag_ids.iter().any(|t| self.tag_ids.contains(t)));
        }
        if !self.person_ids.is_empty() {
            results.push(task.person_ids.iter().any(|p| self.person_ids.contains(p)));
        }
        if !self.life_area_ids.is_empty() {
            results.push(
                task.life_area_id
                    .is_some_and(|a| self.life_area_ids.contains(&a)),
            );
        }
        if !self.goal_ids.is_empty() {
            results.push(task.goal_id.is_some_and(|g| self.goal_ids.contains(&g)));
        }
        if !self.priorities.is_empty() {
            results.push(self.priorities.contains(&task.priority));
        }
        if self.scheduled != DateFilter::Any {
            results.push(self.scheduled.matches(task.scheduled_date, today));
        }
        if self.due != DateFilter::Any {
            results.push(self.due.matches(task.due_date, today));
        }
        if !self.keywords.is_empty() {
            results.push(self.keywords.iter().any(|k| task.matches_query(k)));
        }
        if results.is_empty() {
            return true;
        }
        if self.match_all {
            results.iter().all(|&r| r)
        } else {
            results.iter().any(|&r| r)
        }
    }
}

impl Entity for SmartList {
    const KIND: EntityKind = EntityKind::SmartList;

    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
        self.keywords = self
            .keywords
            .iter()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .collect();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::required("name", &self.name, 200)
    }

    fn references(&self) -> Vec<Reference> {
        refs(EntityKind::Tag, &self.tag_ids)
            .chain(refs(EntityKind::Person, &self.person_ids))
            .chain(refs(EntityKind::LifeArea, &self.life_area_ids))
            .chain(refs(EntityKind::Goal, &self.goal_ids))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_id;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 10).unwrap()
    }

    #[test]
    fn empty_list_matches_everything() {
        assert!(SmartList::default().matches(&Task::new("x"), today()));
    }

    #[test]
    fn and_vs_or() {
        let tag = new_id();
        let mut task = Task::new("x");
        task.tag_ids = vec![tag];
        task.priority = Priority::Low;
        let mut list = SmartList {
            tag_ids: vec![tag],
            priorities: vec![Priority::High],
            ..SmartList::default()
        };
        assert!(list.matches(&task, today()), "OR: tag matches");
        list.match_all = true;
        assert!(!list.matches(&task, today()), "AND: priority does not");
    }

    #[test]
    fn date_filters() {
        let t = today();
        let in_6 = t.checked_add_days(Days::new(6));
        let in_7 = t.checked_add_days(Days::new(7));
        assert!(DateFilter::Next7Days.matches(in_6, t));
        assert!(!DateFilter::Next7Days.matches(in_7, t));
        assert!(DateFilter::NoDate.matches(None, t));
        assert!(DateFilter::Today.matches(Some(t), t));
    }

    #[test]
    fn keywords_match_notes_case_insensitively() {
        let mut task = Task::new("Call");
        task.notes = "about the Invoice".into();
        let list = SmartList {
            keywords: vec!["invoice".into()],
            ..SmartList::default()
        };
        assert!(list.matches(&task, today()));
    }
}
