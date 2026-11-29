//! Computed views and settings.

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::NaiveDate;
use kaizen_domain::{EntityKind, GoalStatus, Id, SmartList, Task, UserSettings};
use kaizen_store::views::{GoalStatusView, HabitStatus, Item, TodayView};
use kaizen_sync::Mutation;
use serde::Deserialize;
use serde_json::Value;

use crate::auth::Auth;
use crate::entities::{record_json, write};
use crate::{ApiError, AppState};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/settings", get(get_settings).put(put_settings))
        .route("/v1/views/today", get(today))
        .route("/v1/views/inbox", get(inbox))
        .route("/v1/views/upcoming", get(upcoming))
        .route("/v1/views/habits", get(habits))
        .route("/v1/views/goals", get(goals))
        .route("/v1/views/smart-lists/{id}", get(smart_list))
}

#[derive(Deserialize)]
struct DateQuery {
    /// Defaults to today in the user's time zone.
    date: Option<NaiveDate>,
}

async fn day(state: &AppState, auth: &Auth, q: &DateQuery) -> Result<NaiveDate, ApiError> {
    match q.date {
        Some(d) => Ok(d),
        None => Ok(state.store.today(auth.user_id).await?),
    }
}

async fn get_settings(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    let found = state.store.get(auth.user_id, auth.user_id).await?;
    Ok(Json(match found.filter(|r| !r.deleted) {
        Some(r) => record_json(&r),
        None => {
            let mut v = serde_json::to_value(UserSettings::default())
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            v["id"] = Value::String(auth.user_id.to_string());
            v["version"] = 0.into();
            v
        }
    }))
}

async fn put_settings(
    State(state): State<AppState>,
    auth: Auth,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let version = match body.as_object_mut().and_then(|m| m.remove("version")) {
        Some(v) => v.as_u64(),
        None => state
            .store
            .get(auth.user_id, auth.user_id)
            .await?
            .map(|r| r.version),
    }
    .unwrap_or(0);
    let m = Mutation::upsert(EntityKind::Settings, auth.user_id, version, body);
    Ok(Json(record_json(&write(&state, &auth, m).await?)))
}

async fn today(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<DateQuery>,
) -> Result<Json<TodayView>, ApiError> {
    let date = day(&state, &auth, &q).await?;
    Ok(Json(state.store.today_view(auth.user_id, date).await?))
}

async fn inbox(
    State(state): State<AppState>,
    auth: Auth,
) -> Result<Json<Vec<Item<Task>>>, ApiError> {
    Ok(Json(state.store.inbox(auth.user_id).await?))
}

async fn upcoming(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<DateQuery>,
) -> Result<Json<Vec<Item<Task>>>, ApiError> {
    let date = day(&state, &auth, &q).await?;
    Ok(Json(state.store.upcoming(auth.user_id, date).await?))
}

async fn habits(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<DateQuery>,
) -> Result<Json<Vec<HabitStatus>>, ApiError> {
    let date = day(&state, &auth, &q).await?;
    Ok(Json(state.store.habit_statuses(auth.user_id, date).await?))
}

#[derive(Deserialize)]
struct GoalsQuery {
    status: Option<GoalStatus>,
}

async fn goals(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<GoalsQuery>,
) -> Result<Json<Vec<GoalStatusView>>, ApiError> {
    let today = state.store.today(auth.user_id).await?;
    Ok(Json(
        state
            .store
            .goal_statuses(auth.user_id, q.status, today)
            .await?,
    ))
}

async fn smart_list(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Id>,
) -> Result<Json<Vec<Item<Task>>>, ApiError> {
    let (_, list) = state
        .store
        .get_entity::<SmartList>(auth.user_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let today = state.store.today(auth.user_id).await?;
    Ok(Json(
        state
            .store
            .smart_list_tasks(auth.user_id, &list, today)
            .await?,
    ))
}
