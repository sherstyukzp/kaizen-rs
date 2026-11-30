//! `/v1/device/*`: a small API for companion devices such as an e-ink
//! display with buttons (e.g. an ESP32). Responses are compact and flat so a
//! microcontroller can parse them with little memory.
//!
//! An API key created with `"scopes": ["device"]` can call only these routes.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{NaiveDate, Utc};
use kaizen_domain::habit::TargetPeriod;
use kaizen_domain::{EntityKind, HabitEntry, HabitEntryStatus, Id, Task, new_id};
use kaizen_store::views::HabitStatus;
use kaizen_sync::Mutation;
use serde::{Deserialize, Serialize};

use crate::auth::Auth;
use crate::entities::write;
use crate::{ApiError, AppState};

/// Titles longer than this are cut, so a small screen can show them.
pub const MAX_TITLE_CHARS: usize = 40;
const DEFAULT_LIMIT: usize = 8;
const MAX_LIMIT: usize = 20;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/device/today", get(today))
        .route("/v1/device/tasks/{id}/toggle", post(toggle_task))
        .route("/v1/device/habits/{id}/toggle", post(toggle_habit))
}

#[derive(Deserialize)]
struct TodayQuery {
    /// Most tasks and habits to list (default 8, at most 20).
    limit: Option<usize>,
}

#[derive(Serialize)]
pub struct DeviceToday {
    pub date: NaiveDate,
    /// Open tasks: overdue first, then today's.
    pub tasks: Vec<DeviceTask>,
    /// Habits scheduled today.
    pub habits: Vec<DeviceHabit>,
    /// Totals, including what did not fit in the lists.
    pub tasks_open: usize,
    pub habits_done: usize,
    pub habits_total: usize,
}

#[derive(Serialize)]
pub struct DeviceTask {
    pub id: Id,
    pub title: String,
    pub done: bool,
    pub overdue: bool,
}

#[derive(Serialize)]
pub struct DeviceHabit {
    pub id: Id,
    pub title: String,
    pub done: bool,
    pub value: f64,
    /// The daily target amount, if the habit has one.
    pub target: Option<f64>,
    pub streak: u32,
}

fn short(title: &str) -> String {
    let title = title.trim();
    if title.chars().count() <= MAX_TITLE_CHARS {
        return title.to_owned();
    }
    let mut s: String = title.chars().take(MAX_TITLE_CHARS - 1).collect();
    s.push('…');
    s
}

fn habit(h: &HabitStatus) -> DeviceHabit {
    DeviceHabit {
        id: h.habit.id,
        title: short(&h.habit.data.title),
        done: h.completed,
        value: h.value,
        target: h
            .habit
            .data
            .target
            .as_ref()
            .filter(|t| t.period == TargetPeriod::Day)
            .map(|t| t.count),
        streak: h.streak,
    }
}

async fn today(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<TodayQuery>,
) -> Result<Json<DeviceToday>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let date = state.store.today(auth.user_id).await?;
    let view = state.store.today_view(auth.user_id, date).await?;
    let open: Vec<DeviceTask> = view
        .overdue
        .iter()
        .map(|t| (t, true))
        .chain(view.tasks.iter().map(|t| (t, false)))
        .filter(|(t, _)| t.data.completed_at.is_none())
        .map(|(t, overdue)| DeviceTask {
            id: t.id,
            title: short(&t.data.title),
            done: false,
            overdue,
        })
        .collect();
    let scheduled: Vec<&HabitStatus> = view.habits.iter().filter(|h| h.scheduled).collect();
    Ok(Json(DeviceToday {
        date,
        tasks_open: open.len(),
        habits_done: scheduled.iter().filter(|h| h.completed).count(),
        habits_total: scheduled.len(),
        tasks: open.into_iter().take(limit).collect(),
        habits: scheduled.into_iter().take(limit).map(habit).collect(),
    }))
}

/// Completes an open task, or reopens a completed one.
async fn toggle_task(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Id>,
) -> Result<Json<DeviceTask>, ApiError> {
    let (record, mut task) = state
        .store
        .get_entity::<Task>(auth.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    task.completed_at = match task.completed_at {
        Some(_) => None,
        None => Some(Utc::now()),
    };
    let data = serde_json::to_value(&task).map_err(|e| ApiError::Internal(e.to_string()))?;
    write(
        &state,
        &auth,
        Mutation::upsert(EntityKind::Task, id, record.version, data),
    )
    .await?;
    let today = state.store.today(auth.user_id).await?;
    Ok(Json(DeviceTask {
        id,
        title: short(&task.title),
        done: task.completed_at.is_some(),
        overdue: task.due_date.is_some_and(|d| d < today),
    }))
}

/// Marks today's habit done (with its daily target as the amount), or, if
/// it is done already, removes today's entries.
async fn toggle_habit(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Id>,
) -> Result<Json<DeviceHabit>, ApiError> {
    let date = state.store.today(auth.user_id).await?;
    let status = state
        .store
        .habit_status(auth.user_id, id, date)
        .await?
        .ok_or(ApiError::NotFound)?;
    if status.completed {
        let entries = state
            .store
            .list_entities::<HabitEntry>(auth.user_id)
            .await?;
        for (record, entry) in entries {
            if entry.habit_id == id && entry.date == date {
                write(
                    &state,
                    &auth,
                    Mutation::delete(EntityKind::HabitEntry, record.id, record.version),
                )
                .await?;
            }
        }
    } else {
        let target = status
            .habit
            .data
            .target
            .as_ref()
            .filter(|t| t.period == TargetPeriod::Day)
            .map(|t| (t.count - status.value).max(0.0))
            .filter(|v| *v > 0.0)
            .unwrap_or(1.0);
        let entry = HabitEntry {
            habit_id: id,
            date,
            status: HabitEntryStatus::Completed,
            value: target,
        };
        let data = serde_json::to_value(&entry).map_err(|e| ApiError::Internal(e.to_string()))?;
        write(
            &state,
            &auth,
            Mutation::upsert(EntityKind::HabitEntry, new_id(), 0, data),
        )
        .await?;
    }
    let status = state
        .store
        .habit_status(auth.user_id, id, date)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(habit(&status)))
}
