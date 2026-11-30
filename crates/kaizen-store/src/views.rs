//! Read models built from records with the domain rules: Today, Inbox,
//! habit status, goal progress, smart lists. Shared by the REST API and the
//! MCP tools so they always agree.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use kaizen_domain::goal::TaskCounts;
use kaizen_domain::habit::HabitLog;
use kaizen_domain::{
    Entity, Goal, GoalProgressEntry, GoalStatus, Habit, HabitEntry, Id, Note, SmartList, Task,
    UserSettings,
};
use kaizen_sync::Record;
use serde::Serialize;
use uuid::Uuid;

use crate::{Result, Store};

/// An entity with its id and version, flattened for JSON.
#[derive(Debug, Clone, Serialize)]
pub struct Item<T> {
    pub id: Id,
    pub version: u64,
    pub updated_at: DateTime<Utc>,
    #[serde(flatten)]
    pub data: T,
}

impl<T> Item<T> {
    fn new(record: &Record, data: T) -> Self {
        Self {
            id: record.id,
            version: record.version,
            updated_at: record.updated_at,
            data,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HabitStatus {
    #[serde(flatten)]
    pub habit: Item<Habit>,
    pub scheduled: bool,
    pub completed: bool,
    pub finished: bool,
    /// Sum of completed values on the day.
    pub value: f64,
    pub streak: u32,
    pub completion_rate_30d: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GoalStatusView {
    #[serde(flatten)]
    pub goal: Item<Goal>,
    pub current_value: f64,
    /// 0.0 ..= 1.0
    pub progress: f64,
    pub tasks_completed: usize,
    pub tasks_total: usize,
    pub days_remaining: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TodayView {
    pub date: NaiveDate,
    pub overdue: Vec<Item<Task>>,
    pub tasks: Vec<Item<Task>>,
    pub habits: Vec<HabitStatus>,
    pub goals: Vec<GoalStatusView>,
}

fn sort_tasks(tasks: &mut [Item<Task>]) {
    tasks.sort_by(|a, b| {
        a.data
            .sort_order
            .cmp(&b.data.sort_order)
            .then(b.data.priority.cmp(&a.data.priority))
            .then(a.id.cmp(&b.id))
    });
}

impl Store {
    /// The user's settings, or the defaults if none were saved.
    pub async fn settings(&self, user_id: Uuid) -> Result<UserSettings> {
        Ok(self
            .get_entity::<UserSettings>(user_id, user_id)
            .await?
            .map(|(_, s)| s)
            .unwrap_or_default())
    }

    /// Today's date for the user, in their time zone.
    pub async fn today(&self, user_id: Uuid) -> Result<NaiveDate> {
        Ok(self.settings(user_id).await?.today(Utc::now()))
    }

    async fn items<T: Entity>(&self, user_id: Uuid) -> Result<Vec<Item<T>>> {
        Ok(self
            .list_entities::<T>(user_id)
            .await?
            .into_iter()
            .map(|(r, e)| Item::new(&r, e))
            .collect())
    }

    async fn tasks_where(
        &self,
        user_id: Uuid,
        keep: impl Fn(&Task) -> bool,
    ) -> Result<Vec<Item<Task>>> {
        let mut tasks: Vec<_> = self
            .items::<Task>(user_id)
            .await?
            .into_iter()
            .filter(|t| keep(&t.data))
            .collect();
        sort_tasks(&mut tasks);
        Ok(tasks)
    }

    pub async fn inbox(&self, user_id: Uuid) -> Result<Vec<Item<Task>>> {
        self.tasks_where(user_id, Task::is_in_inbox).await
    }

    pub async fn upcoming(&self, user_id: Uuid, today: NaiveDate) -> Result<Vec<Item<Task>>> {
        let mut tasks = self.tasks_where(user_id, |t| t.is_upcoming(today)).await?;
        tasks.sort_by_key(|t| (t.data.scheduled_date, t.data.sort_order));
        Ok(tasks)
    }

    /// Open tasks (not completed, not archived).
    pub async fn open_tasks(&self, user_id: Uuid) -> Result<Vec<Item<Task>>> {
        self.tasks_where(user_id, |t| !t.is_completed() && t.archived_at.is_none())
            .await
    }

    /// Recently completed tasks, newest first.
    pub async fn completed_tasks(&self, user_id: Uuid, limit: usize) -> Result<Vec<Item<Task>>> {
        let mut tasks = self.tasks_where(user_id, Task::is_completed).await?;
        tasks.sort_by_key(|t| std::cmp::Reverse(t.data.completed_at));
        tasks.truncate(limit);
        Ok(tasks)
    }

    pub async fn search_tasks(
        &self,
        user_id: Uuid,
        query: &str,
        include_completed: bool,
    ) -> Result<Vec<Item<Task>>> {
        self.tasks_where(user_id, |t| {
            t.archived_at.is_none()
                && (include_completed || !t.is_completed())
                && t.matches_query(query)
        })
        .await
    }

    pub async fn search_notes(&self, user_id: Uuid, query: &str) -> Result<Vec<Item<Note>>> {
        let mut notes: Vec<_> = self
            .items::<Note>(user_id)
            .await?
            .into_iter()
            .filter(|n| n.data.archived_at.is_none() && n.data.matches_query(query))
            .collect();
        notes.sort_by_key(|n| std::cmp::Reverse(n.updated_at));
        Ok(notes)
    }

    /// Notes, pinned first, then most recently updated.
    pub async fn notes(&self, user_id: Uuid) -> Result<Vec<Item<Note>>> {
        let mut notes: Vec<_> = self
            .items::<Note>(user_id)
            .await?
            .into_iter()
            .filter(|n| n.data.archived_at.is_none())
            .collect();
        notes.sort_by(|a, b| {
            b.data
                .is_pinned
                .cmp(&a.data.is_pinned)
                .then(b.updated_at.cmp(&a.updated_at))
        });
        Ok(notes)
    }

    /// Open tasks matching a smart list.
    pub async fn smart_list_tasks(
        &self,
        user_id: Uuid,
        list: &SmartList,
        today: NaiveDate,
    ) -> Result<Vec<Item<Task>>> {
        self.tasks_where(user_id, |t| {
            !t.is_completed() && t.archived_at.is_none() && list.matches(t, today)
        })
        .await
    }

    /// Every non-archived habit with its status on `date`.
    pub async fn habit_statuses(&self, user_id: Uuid, date: NaiveDate) -> Result<Vec<HabitStatus>> {
        let entries = self.list_entities::<HabitEntry>(user_id).await?;
        let mut by_habit: HashMap<Id, Vec<HabitEntry>> = HashMap::new();
        for (_, e) in entries {
            by_habit.entry(e.habit_id).or_default().push(e);
        }
        let mut out: Vec<_> = self
            .items::<Habit>(user_id)
            .await?
            .into_iter()
            .filter(|h| !h.data.is_archived())
            .map(|h| {
                let entries = by_habit.remove(&h.id).unwrap_or_default();
                habit_status(h, &entries, date)
            })
            .collect();
        out.sort_by_key(|h| (h.habit.data.sort_order, h.habit.id));
        Ok(out)
    }

    /// One habit's status on `date`.
    pub async fn habit_status(
        &self,
        user_id: Uuid,
        habit_id: Id,
        date: NaiveDate,
    ) -> Result<Option<HabitStatus>> {
        let Some((record, habit)) = self.get_entity::<Habit>(user_id, habit_id).await? else {
            return Ok(None);
        };
        let entries: Vec<_> = self
            .list_entities::<HabitEntry>(user_id)
            .await?
            .into_iter()
            .map(|(_, e)| e)
            .filter(|e| e.habit_id == habit_id)
            .collect();
        Ok(Some(habit_status(
            Item::new(&record, habit),
            &entries,
            date,
        )))
    }

    /// Goals (optionally only one status) with computed progress.
    pub async fn goal_statuses(
        &self,
        user_id: Uuid,
        status: Option<GoalStatus>,
        today: NaiveDate,
    ) -> Result<Vec<GoalStatusView>> {
        let mut entries: HashMap<Id, Vec<GoalProgressEntry>> = HashMap::new();
        for (_, e) in self.list_entities::<GoalProgressEntry>(user_id).await? {
            entries.entry(e.goal_id).or_default().push(e);
        }
        let mut counts: HashMap<Id, TaskCounts> = HashMap::new();
        for (_, t) in self.list_entities::<Task>(user_id).await? {
            if let Some(goal) = t.goal_id
                && t.archived_at.is_none()
            {
                let c = counts.entry(goal).or_default();
                c.total += 1;
                c.completed += usize::from(t.is_completed());
            }
        }
        let mut out: Vec<_> = self
            .items::<Goal>(user_id)
            .await?
            .into_iter()
            .filter(|g| g.data.archived_at.is_none() && status.is_none_or(|s| g.data.status == s))
            .map(|g| {
                let current = g
                    .data
                    .current_value(entries.get(&g.id).into_iter().flatten());
                let c = counts.get(&g.id).copied().unwrap_or_default();
                GoalStatusView {
                    current_value: current,
                    progress: g.data.progress(current, c),
                    tasks_completed: c.completed,
                    tasks_total: c.total,
                    days_remaining: g.data.days_remaining(today),
                    goal: g,
                }
            })
            .collect();
        out.sort_by_key(|g| (g.goal.data.sort_order, g.goal.id));
        Ok(out)
    }

    /// The day at a glance: overdue and today's tasks, habits due, active goals.
    pub async fn today_view(&self, user_id: Uuid, date: NaiveDate) -> Result<TodayView> {
        let overdue = self.tasks_where(user_id, |t| t.is_overdue(date)).await?;
        let tasks = self.tasks_where(user_id, |t| t.is_today(date)).await?;
        let habits = self
            .habit_statuses(user_id, date)
            .await?
            .into_iter()
            .filter(|h| h.scheduled && !h.finished)
            .collect();
        let goals = self
            .goal_statuses(user_id, Some(GoalStatus::Active), date)
            .await?;
        Ok(TodayView {
            date,
            overdue,
            tasks,
            habits,
            goals,
        })
    }
}

fn habit_status(habit: Item<Habit>, entries: &[HabitEntry], date: NaiveDate) -> HabitStatus {
    let log = HabitLog::new(entries);
    let h = &habit.data;
    let value = entries
        .iter()
        .filter(|e| e.date == date && e.status == kaizen_domain::HabitEntryStatus::Completed)
        .map(|e| e.value)
        .sum();
    HabitStatus {
        scheduled: h.is_scheduled_on(date),
        completed: h.is_completed_on(date, &log),
        finished: h.is_finished(date, &log),
        value,
        streak: h.current_streak(date, &log),
        completion_rate_30d: h.completion_rate(date, 30, &log),
        habit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Author;
    use kaizen_domain::{EntityKind, new_id};
    use kaizen_sync::Mutation;
    use serde_json::json;

    #[tokio::test]
    async fn today_view_combines_tasks_habits_and_goals() {
        let store = Store::in_memory().await.unwrap();
        let user = store.create_user("a@x", "h", None, true).await.unwrap().id;
        let a = Author {
            user_id: user,
            device_id: None,
        };
        let (goal, habit) = (new_id(), new_id());
        let ms = vec![
            Mutation::upsert(EntityKind::Goal, goal, 0, json!({"title":"Ship"})),
            Mutation::upsert(
                EntityKind::Task,
                new_id(),
                0,
                json!({"title":"today","scheduled_date":"2026-11-30","goal_id":goal}),
            ),
            Mutation::upsert(
                EntityKind::Task,
                new_id(),
                0,
                json!({"title":"done","goal_id":goal,"completed_at":"2026-11-29T10:00:00Z"}),
            ),
            Mutation::upsert(
                EntityKind::Task,
                new_id(),
                0,
                json!({"title":"late","due_date":"2026-11-28"}),
            ),
            Mutation::upsert(
                EntityKind::Task,
                new_id(),
                0,
                json!({"title":"later","scheduled_date":"2026-12-05"}),
            ),
            Mutation::upsert(
                EntityKind::Habit,
                habit,
                0,
                json!({"title":"Read","weekdays":["Mon"]}),
            ),
            Mutation::upsert(
                EntityKind::HabitEntry,
                new_id(),
                0,
                json!({"habit_id":habit,"date":"2026-11-30","value":1}),
            ),
        ];
        store.push(a, &ms).await.unwrap();

        let date = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(); // Monday
        let v = store.today_view(user, date).await.unwrap();
        assert_eq!(v.tasks.len(), 1);
        assert_eq!(v.tasks[0].data.title, "today");
        assert_eq!(v.overdue.len(), 1);
        assert_eq!(v.habits.len(), 1);
        assert!(v.habits[0].completed);
        assert_eq!(v.habits[0].streak, 1);
        assert_eq!(v.goals.len(), 1);
        assert_eq!(v.goals[0].tasks_total, 2);
        assert!((v.goals[0].progress - 0.5).abs() < 1e-9);

        assert_eq!(store.upcoming(user, date).await.unwrap().len(), 1);
        assert_eq!(store.inbox(user).await.unwrap().len(), 2, "late + later");
        let json = serde_json::to_value(&v).unwrap();
        assert!(json["tasks"][0]["id"].is_string());
        assert_eq!(json["tasks"][0]["title"], "today");
    }
}
