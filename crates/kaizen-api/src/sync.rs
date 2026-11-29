use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use kaizen_sync::{
    DEFAULT_PULL_LIMIT, MAX_PUSH_MUTATIONS, PullResponse, PushRequest, PushResponse,
};
use serde::Deserialize;

use crate::auth::Auth;
use crate::{ApiError, AppState};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/sync/push", post(push))
        .route("/v1/sync/pull", get(pull))
}

async fn push(
    State(state): State<AppState>,
    auth: Auth,
    Json(body): Json<PushRequest>,
) -> Result<Json<PushResponse>, ApiError> {
    if body.mutations.len() > MAX_PUSH_MUTATIONS {
        return Err(ApiError::invalid_field(
            "mutations",
            format!("at most {MAX_PUSH_MUTATIONS} per push"),
        ));
    }
    let results = state.store.push(auth.author(), &body.mutations).await?;
    Ok(Json(PushResponse { results }))
}

#[derive(Deserialize)]
struct PullQuery {
    #[serde(default)]
    since: u64,
    limit: Option<u32>,
}

async fn pull(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<PullQuery>,
) -> Result<Json<PullResponse>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_PULL_LIMIT);
    Ok(Json(state.store.pull(auth.user_id, q.since, limit).await?))
}
