//! The OpenAPI 3.1 description of `/v1`, served at `/v1/openapi.json`.
//!
//! Entity schemas come from the domain types (via `schemars`), so the spec
//! cannot drift from what the server validates. Mobile clients generate
//! their networking code from it.

use std::sync::LazyLock;

use axum::Json;
use kaizen_domain::{
    Goal, GoalProgressEntry, Habit, HabitEntry, LifeArea, Note, Person, SmartList, Tag, Task,
    UserSettings,
};
use kaizen_sync::{PullResponse, PushRequest, PushResponse};
use schemars::generate::SchemaSettings;
use serde_json::{Map, Value, json};

use crate::entities::COLLECTIONS;

static SPEC: LazyLock<Value> = LazyLock::new(build);

pub async fn serve() -> Json<Value> {
    Json(SPEC.clone())
}

/// The spec as a JSON value.
pub fn spec() -> Value {
    SPEC.clone()
}

fn schema_ref(name: &str) -> Value {
    json!({ "$ref": format!("#/components/schemas/{name}") })
}

fn body(schema: Value) -> Value {
    json!({ "required": true, "content": { "application/json": { "schema": schema } } })
}

fn ok(description: &str, schema: Value) -> Value {
    json!({ "description": description, "content": { "application/json": { "schema": schema } } })
}

fn errors() -> Value {
    json!({
        "401": { "$ref": "#/components/responses/Unauthorized" },
        "404": { "$ref": "#/components/responses/NotFound" },
        "409": { "$ref": "#/components/responses/Conflict" },
        "422": { "$ref": "#/components/responses/Invalid" }
    })
}

fn with_errors(mut responses: Value) -> Value {
    if let (Value::Object(r), Value::Object(e)) = (&mut responses, errors()) {
        for (k, v) in e {
            r.entry(k).or_insert(v);
        }
    }
    responses
}

/// The record form of an entity: metadata plus the entity fields.
fn record_of(entity: &str) -> Value {
    json!({ "allOf": [schema_ref("RecordMeta"), schema_ref(entity)] })
}

fn build() -> Value {
    let mut generator = SchemaSettings::draft2020_12()
        .with(|s| s.definitions_path = "/components/schemas".into())
        .into_generator();

    let entities: Vec<(&str, &str, Value)> = vec![
        (
            "tasks",
            "Task",
            generator.subschema_for::<Task>().to_value(),
        ),
        (
            "goals",
            "Goal",
            generator.subschema_for::<Goal>().to_value(),
        ),
        (
            "goal-progress",
            "GoalProgressEntry",
            generator.subschema_for::<GoalProgressEntry>().to_value(),
        ),
        (
            "habits",
            "Habit",
            generator.subschema_for::<Habit>().to_value(),
        ),
        (
            "habit-entries",
            "HabitEntry",
            generator.subschema_for::<HabitEntry>().to_value(),
        ),
        (
            "life-areas",
            "LifeArea",
            generator.subschema_for::<LifeArea>().to_value(),
        ),
        ("tags", "Tag", generator.subschema_for::<Tag>().to_value()),
        (
            "people",
            "Person",
            generator.subschema_for::<Person>().to_value(),
        ),
        (
            "notes",
            "Note",
            generator.subschema_for::<Note>().to_value(),
        ),
        (
            "smart-lists",
            "SmartList",
            generator.subschema_for::<SmartList>().to_value(),
        ),
    ];
    debug_assert_eq!(entities.len(), COLLECTIONS.len());
    generator.subschema_for::<UserSettings>();
    generator.subschema_for::<PushRequest>();
    generator.subschema_for::<PushResponse>();
    generator.subschema_for::<PullResponse>();
    let mut schemas = generator.take_definitions(true);

    schemas.insert(
        "RecordMeta".into(),
        json!({
            "type": "object",
            "required": ["id", "version", "created_at", "updated_at"],
            "properties": {
                "id": { "type": "string", "format": "uuid", "description": "UUIDv7, may be chosen by the client on create." },
                "version": { "type": "integer", "minimum": 1, "description": "Send back on writes to detect conflicts." },
                "created_at": { "type": "string", "format": "date-time" },
                "updated_at": { "type": "string", "format": "date-time" }
            }
        }),
    );
    schemas.insert(
        "Error".into(),
        json!({
            "type": "object",
            "required": ["error"],
            "properties": { "error": {
                "type": "object",
                "required": ["code", "message"],
                "properties": {
                    "code": { "type": "string", "enum": ["unauthorized", "forbidden", "not_found", "invalid", "exists", "version_conflict", "internal"] },
                    "message": { "type": "string" },
                    "field": { "type": "string", "description": "The invalid field, for `invalid`." },
                    "current": { "type": "object", "description": "The server's record, for `version_conflict`." }
                }
            }}
        }),
    );
    schemas.insert(
        "Session".into(),
        json!({
            "type": "object",
            "required": ["token", "token_id", "user"],
            "properties": {
                "token": { "type": "string", "description": "Bearer token; shown once." },
                "token_id": { "type": "string", "format": "uuid" },
                "user": schema_ref("User")
            }
        }),
    );
    schemas.insert(
        "User".into(),
        json!({
            "type": "object",
            "required": ["id", "email", "is_admin", "created_at"],
            "properties": {
                "id": { "type": "string", "format": "uuid" },
                "email": { "type": "string" },
                "display_name": { "type": ["string", "null"] },
                "is_admin": { "type": "boolean" },
                "created_at": { "type": "string", "format": "date-time" }
            }
        }),
    );

    let mut paths = Map::new();
    let id_param = json!([{ "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }]);
    for (collection, name, _) in &entities {
        let tag = *name;
        paths.insert(
            format!("/v1/{collection}"),
            json!({
                "get": {
                    "tags": [tag], "operationId": format!("list{name}"),
                    "parameters": [{ "name": "archived", "in": "query", "schema": { "type": "boolean" }, "description": "Include archived records." }],
                    "responses": with_errors(json!({ "200": ok("Live records", json!({ "type": "array", "items": record_of(name) })) }))
                },
                "post": {
                    "tags": [tag], "operationId": format!("create{name}"),
                    "description": "Create. The body may carry an `id` (UUIDv7) chosen by the client.",
                    "requestBody": body(schema_ref(name)),
                    "responses": with_errors(json!({ "201": ok("Created", record_of(name)) }))
                }
            }),
        );
        paths.insert(
            format!("/v1/{collection}/{{id}}"),
            json!({
                "parameters": id_param,
                "get": {
                    "tags": [tag], "operationId": format!("get{name}"),
                    "responses": with_errors(json!({ "200": ok("The record", record_of(name)) }))
                },
                "put": {
                    "tags": [tag], "operationId": format!("replace{name}"),
                    "description": "Replace the whole entity (creates it if missing). Include `version` to fail with 409 on a concurrent change.",
                    "requestBody": body(schema_ref(name)),
                    "responses": with_errors(json!({ "200": ok("Updated", record_of(name)) }))
                },
                "patch": {
                    "tags": [tag], "operationId": format!("update{name}"),
                    "description": "Change only the given fields; `null` clears one. Include `version` to detect conflicts.",
                    "requestBody": body(json!({ "type": "object" })),
                    "responses": with_errors(json!({ "200": ok("Updated", record_of(name)) }))
                },
                "delete": {
                    "tags": [tag], "operationId": format!("delete{name}"),
                    "parameters": [{ "name": "version", "in": "query", "schema": { "type": "integer" } }],
                    "responses": with_errors(json!({ "204": { "description": "Deleted" } }))
                }
            }),
        );
    }

    let device_today = json!({ "type": "object",
        "required": ["date", "tasks", "habits", "tasks_open", "habits_done", "habits_total"],
        "properties": {
            "date": { "type": "string", "format": "date" },
            "tasks": { "type": "array", "items": { "type": "object", "properties": {
                "id": { "type": "string", "format": "uuid" }, "title": { "type": "string" },
                "done": { "type": "boolean" }, "overdue": { "type": "boolean" } } } },
            "habits": { "type": "array", "items": { "type": "object", "properties": {
                "id": { "type": "string", "format": "uuid" }, "title": { "type": "string" },
                "done": { "type": "boolean" }, "value": { "type": "number" },
                "target": { "type": ["number", "null"] }, "streak": { "type": "integer" } } } },
            "tasks_open": { "type": "integer" }, "habits_done": { "type": "integer" }, "habits_total": { "type": "integer" } } });
    let date_q = json!([{ "name": "date", "in": "query", "schema": { "type": "string", "format": "date" }, "description": "Default: today in the user's time zone." }]);
    let tasks = json!({ "type": "array", "items": record_of("Task") });
    let mut extra = json!({
        "/v1/info": { "get": { "tags": ["Server"], "operationId": "info", "security": [],
            "responses": { "200": ok("Server info", json!({ "type": "object" })) } } },
        "/v1/auth/register": { "post": { "tags": ["Auth"], "operationId": "register", "security": [],
            "description": "The first account becomes the admin; later ones need `invite_code` unless registration is open.",
            "requestBody": body(json!({ "type": "object", "required": ["email", "password"], "properties": {
                "email": { "type": "string" }, "password": { "type": "string", "minLength": 8 },
                "display_name": { "type": "string" }, "invite_code": { "type": "string" }, "device_name": { "type": "string" } } })),
            "responses": with_errors(json!({ "201": ok("Signed in", schema_ref("Session")), "403": { "$ref": "#/components/responses/Forbidden" } })) } },
        "/v1/auth/login": { "post": { "tags": ["Auth"], "operationId": "login", "security": [],
            "requestBody": body(json!({ "type": "object", "required": ["email", "password"], "properties": {
                "email": { "type": "string" }, "password": { "type": "string" }, "device_name": { "type": "string" } } })),
            "responses": with_errors(json!({ "200": ok("Signed in", schema_ref("Session")) })) } },
        "/v1/auth/pair": { "post": { "tags": ["Auth"], "operationId": "pair", "security": [],
            "description": "Sign a new device in with a pairing code (from `kaizen-server pair` or `POST /v1/me/pair-codes`). Dashes and case do not matter.",
            "requestBody": body(json!({ "type": "object", "required": ["code"], "properties": {
                "code": { "type": "string" }, "device_name": { "type": "string" } } })),
            "responses": with_errors(json!({ "201": ok("Signed in", schema_ref("Session")) })) } },
        "/v1/me/pair-codes": { "post": { "tags": ["Auth"], "operationId": "createPairCode",
            "description": "A 10-minute code to sign another device in to this account.",
            "responses": with_errors(json!({ "201": ok("Code", json!({ "type": "object", "required": ["code", "expires_at"], "properties": {
                "code": { "type": "string" }, "expires_at": { "type": "string", "format": "date-time" } } })) })) } },
        "/v1/auth/logout": { "post": { "tags": ["Auth"], "operationId": "logout",
            "responses": { "204": { "description": "Token revoked" } } } },
        "/v1/me": { "get": { "tags": ["Auth"], "operationId": "me",
            "responses": with_errors(json!({ "200": ok("The user", schema_ref("User")) })) } },
        "/v1/settings": {
            "get": { "tags": ["Settings"], "operationId": "getSettings",
                "responses": with_errors(json!({ "200": ok("Settings", record_of("UserSettings")) })) },
            "put": { "tags": ["Settings"], "operationId": "putSettings", "requestBody": body(schema_ref("UserSettings")),
                "responses": with_errors(json!({ "200": ok("Settings", record_of("UserSettings")) })) } },
        "/v1/views/today": { "get": { "tags": ["Views"], "operationId": "today", "parameters": date_q,
            "responses": with_errors(json!({ "200": ok("Overdue and today's tasks, habits due, active goals", json!({ "type": "object" })) })) } },
        "/v1/views/inbox": { "get": { "tags": ["Views"], "operationId": "inbox",
            "responses": with_errors(json!({ "200": ok("Inbox tasks", tasks.clone()) })) } },
        "/v1/views/upcoming": { "get": { "tags": ["Views"], "operationId": "upcoming", "parameters": date_q,
            "responses": with_errors(json!({ "200": ok("Tasks scheduled later", tasks.clone()) })) } },
        "/v1/views/habits": { "get": { "tags": ["Views"], "operationId": "habitStatuses", "parameters": date_q,
            "responses": with_errors(json!({ "200": ok("Habits with status, streak and completion rate", json!({ "type": "array" })) })) } },
        "/v1/views/goals": { "get": { "tags": ["Views"], "operationId": "goalStatuses",
            "parameters": [{ "name": "status", "in": "query", "schema": { "type": "string", "enum": ["active", "completed", "paused", "cancelled"] } }],
            "responses": with_errors(json!({ "200": ok("Goals with computed progress", json!({ "type": "array" })) })) } },
        "/v1/device/today": { "get": { "tags": ["Device"], "operationId": "deviceToday",
            "description": "Compact Today for companion devices (e-ink displays). Works with a `[\"device\"]` API key, which can call only `/v1/device/*`.",
            "parameters": [{ "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": 20 }, "description": "Most tasks and habits to list. Default 8." }],
            "responses": with_errors(json!({ "200": ok("Open tasks, today's habits and totals; titles are cut to 40 characters", device_today) })) } },
        "/v1/device/tasks/{id}/toggle": { "post": { "tags": ["Device"], "operationId": "deviceToggleTask", "parameters": id_param,
            "responses": with_errors(json!({ "200": ok("The task after completing or reopening it", json!({ "type": "object" })) })) } },
        "/v1/device/habits/{id}/toggle": { "post": { "tags": ["Device"], "operationId": "deviceToggleHabit", "parameters": id_param,
            "description": "Marks today's habit done with its daily target as the amount, or removes today's entries if it is done.",
            "responses": with_errors(json!({ "200": ok("The habit's status today", json!({ "type": "object" })) })) } },
        "/v1/sync/push": { "post": { "tags": ["Sync"], "operationId": "push", "requestBody": body(schema_ref("PushRequest")),
            "responses": with_errors(json!({ "200": ok("One result per mutation", schema_ref("PushResponse")) })) } },
        "/v1/sync/pull": { "get": { "tags": ["Sync"], "operationId": "pull",
            "parameters": [
                { "name": "since", "in": "query", "schema": { "type": "integer", "minimum": 0 } },
                { "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": kaizen_sync::MAX_PULL_LIMIT } }],
            "responses": with_errors(json!({ "200": ok("Changes after `since`", schema_ref("PullResponse")) })) } }
    });
    if let Value::Object(extra) = extra.take() {
        paths.extend(extra);
    }

    let error = |d: &str| json!({ "description": d, "content": { "application/json": { "schema": schema_ref("Error") } } });
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Kaizen API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Self-hosted Kaizen server. Authenticate with `Authorization: Bearer <token>` from login or an API key."
        },
        "servers": [{ "url": "http://kaizen.local:8420" }],
        "security": [{ "bearer": [] }],
        "paths": paths,
        "components": {
            "schemas": schemas,
            "securitySchemes": { "bearer": { "type": "http", "scheme": "bearer" } },
            "responses": {
                "Unauthorized": error("Missing or invalid token"),
                "Forbidden": error("Not allowed"),
                "NotFound": error("No such record"),
                "Conflict": error("Exists already, or changed since `version`"),
                "Invalid": error("Validation failed")
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_is_complete() {
        let s = spec();
        assert_eq!(s["openapi"], "3.1.0");
        for (c, _) in COLLECTIONS {
            assert!(s["paths"][format!("/v1/{c}")].is_object(), "{c}");
        }
        for name in [
            "Task",
            "Habit",
            "HabitEndCondition",
            "PushRequest",
            "PullResponse",
            "Record",
        ] {
            assert!(
                s["components"]["schemas"][name].is_object(),
                "{name} schema missing"
            );
        }
        // Every $ref resolves.
        let text = s.to_string();
        for part in text.split("\"$ref\":\"#/components/").skip(1) {
            let path = part.split('"').next().unwrap();
            let (section, name) = path.split_once('/').unwrap();
            assert!(
                s["components"][section][name].is_object(),
                "dangling ref {path}"
            );
        }
    }
}
