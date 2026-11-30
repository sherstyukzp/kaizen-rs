//! CRUD for every entity under `/v1/{collection}`.
//!
//! Records are returned flat: `{"id", "version", "created_at",
//! "updated_at", ...entity fields}`. Writes take an optional `version`: when
//! given, the write fails with 409 if the record has changed since; when
//! omitted, the write applies to whatever is current (last write wins).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use kaizen_domain::{EntityKind, Id, new_id};
use kaizen_sync::{Mutation, MutationStatus, Record};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::auth::Auth;
use crate::{ApiError, AppState};

/// URL collection name for each kind. Settings have their own route.
pub const COLLECTIONS: [(&str, EntityKind); 10] = [
    ("tasks", EntityKind::Task),
    ("goals", EntityKind::Goal),
    ("goal-progress", EntityKind::GoalProgressEntry),
    ("habits", EntityKind::Habit),
    ("habit-entries", EntityKind::HabitEntry),
    ("life-areas", EntityKind::LifeArea),
    ("tags", EntityKind::Tag),
    ("people", EntityKind::Person),
    ("notes", EntityKind::Note),
    ("smart-lists", EntityKind::SmartList),
];

fn kind_of(collection: &str) -> Result<EntityKind, ApiError> {
    COLLECTIONS
        .iter()
        .find(|(name, _)| *name == collection)
        .map(|(_, k)| *k)
        .ok_or(ApiError::NotFound)
}

/// The flat JSON form of a record.
pub fn record_json(r: &Record) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), Value::String(r.id.to_string()));
    out.insert("version".into(), r.version.into());
    out.insert(
        "created_at".into(),
        serde_json::to_value(r.created_at).unwrap_or_default(),
    );
    out.insert(
        "updated_at".into(),
        serde_json::to_value(r.updated_at).unwrap_or_default(),
    );
    if r.deleted {
        out.insert("deleted".into(), Value::Bool(true));
    }
    if let Some(Value::Object(data)) = &r.data {
        for (k, v) in data {
            out.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Value::Object(out)
}

/// Splits a request body into the entity data and the optional `version`.
fn split_body(body: Value) -> Result<(Map<String, Value>, Option<u64>), ApiError> {
    let Value::Object(mut map) = body else {
        return Err(ApiError::invalid("body must be a JSON object"));
    };
    let version = match map.remove("version") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| ApiError::invalid_field("version", "must be a positive integer"))?,
        ),
    };
    for meta in ["id", "created_at", "updated_at", "deleted", "rev"] {
        map.remove(meta);
    }
    Ok((map, version))
}

/// Applies a mutation and maps the outcome to an HTTP result.
pub(crate) async fn write(state: &AppState, auth: &Auth, m: Mutation) -> Result<Record, ApiError> {
    let r = state.store.apply(auth.author(), &m).await?;
    match r.status {
        MutationStatus::Applied => r
            .record
            .ok_or_else(|| ApiError::Internal("applied without record".into())),
        MutationStatus::Conflict => match r.record {
            Some(rec) if rec.deleted => Err(ApiError::NotFound),
            Some(rec) => Err(ApiError::Conflict(Box::new(rec))),
            None => Err(ApiError::Internal("conflict without record".into())),
        },
        MutationStatus::Rejected => Err(ApiError::rejected(r.error)),
    }
}

/// The live record `id` of `kind`, or 404.
pub(crate) async fn current(
    state: &AppState,
    auth: &Auth,
    kind: EntityKind,
    id: Id,
) -> Result<Record, ApiError> {
    state
        .store
        .get(auth.user_id, id)
        .await?
        .filter(|r| r.kind == kind && !r.deleted)
        .ok_or(ApiError::NotFound)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/{collection}", get(list).post(create))
        .route(
            "/v1/{collection}/{id}",
            get(read).put(replace).patch(update).delete(remove),
        )
}

#[derive(Deserialize)]
struct ListQuery {
    /// Include archived records (default: false).
    #[serde(default)]
    archived: bool,
}

async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Path(collection): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let kind = kind_of(&collection)?;
    let records = state.store.list(auth.user_id, kind).await?;
    Ok(Json(
        records
            .iter()
            .filter(|r| {
                q.archived
                    || r.data
                        .as_ref()
                        .and_then(|d| d.get("archived_at"))
                        .is_none_or(Value::is_null)
            })
            .map(record_json)
            .collect(),
    ))
}

async fn create(
    State(state): State<AppState>,
    auth: Auth,
    Path(collection): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let kind = kind_of(&collection)?;
    let id = match body.get("id") {
        Some(v) => serde_json::from_value::<Id>(v.clone())
            .map_err(|_| ApiError::invalid_field("id", "must be a UUID"))?,
        None => new_id(),
    };
    let (data, _) = split_body(body)?;
    if state.store.get(auth.user_id, id).await?.is_some() {
        return Err(ApiError::Exists(format!("{kind} {id} already exists")));
    }
    let record = write(
        &state,
        &auth,
        Mutation::upsert(kind, id, 0, Value::Object(data)),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(record_json(&record))))
}

async fn read(
    State(state): State<AppState>,
    auth: Auth,
    Path((collection, id)): Path<(String, Id)>,
) -> Result<Json<Value>, ApiError> {
    let kind = kind_of(&collection)?;
    Ok(Json(record_json(&current(&state, &auth, kind, id).await?)))
}

/// Replaces the whole entity; creates it if it does not exist.
async fn replace(
    State(state): State<AppState>,
    auth: Auth,
    Path((collection, id)): Path<(String, Id)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let kind = kind_of(&collection)?;
    let (data, version) = split_body(body)?;
    let base = match version {
        Some(v) => v,
        None => state
            .store
            .get(auth.user_id, id)
            .await?
            .map_or(0, |r| r.version),
    };
    let record = write(
        &state,
        &auth,
        Mutation::upsert(kind, id, base, Value::Object(data)),
    )
    .await?;
    Ok(Json(record_json(&record)))
}

/// Changes only the fields in the body; `null` clears a field.
async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path((collection, id)): Path<(String, Id)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let kind = kind_of(&collection)?;
    let (patch, version) = split_body(body)?;
    let cur = current(&state, &auth, kind, id).await?;
    let mut data = match cur.data {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    data.extend(patch);
    let base = version.unwrap_or(cur.version);
    let record = write(
        &state,
        &auth,
        Mutation::upsert(kind, id, base, Value::Object(data)),
    )
    .await?;
    Ok(Json(record_json(&record)))
}

#[derive(Deserialize)]
struct DeleteQuery {
    version: Option<u64>,
}

async fn remove(
    State(state): State<AppState>,
    auth: Auth,
    Path((collection, id)): Path<(String, Id)>,
    Query(q): Query<DeleteQuery>,
) -> Result<StatusCode, ApiError> {
    let kind = kind_of(&collection)?;
    let cur = current(&state, &auth, kind, id).await?;
    write(
        &state,
        &auth,
        Mutation::delete(kind, id, q.version.unwrap_or(cur.version)),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
