//! The Kaizen sync protocol.
//!
//! Every change a device makes is a [`Mutation`]. Devices push batches of
//! mutations and pull [`Record`]s changed since the last revision they saw.
//!
//! - **Global revision.** Each accepted write gets the next value of one
//!   server-wide counter (`rev`). A device keeps the highest `rev` it has
//!   pulled and asks for everything after it.
//! - **Optimistic concurrency.** Each record has a `version` that grows by one
//!   on every write. A mutation carries the version it was based on; if the
//!   server has moved on, the mutation is a [`MutationStatus::Conflict`] and
//!   the server's copy comes back, so the device can merge and retry.
//! - **Tombstones.** Deletes are kept as records with `deleted: true` so they
//!   reach every device.
//! - **Idempotency.** A retried mutation with the same `mutation_id` returns
//!   the stored result and changes nothing.

use chrono::{DateTime, Utc};
use kaizen_domain::{EntityKind, Id};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Most mutations accepted in one push.
pub const MAX_PUSH_MUTATIONS: usize = 500;
/// Default and maximum number of records in one pull page.
pub const DEFAULT_PULL_LIMIT: u32 = 500;
pub const MAX_PULL_LIMIT: u32 = 2000;

/// A stored record with its sync metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Record {
    pub kind: EntityKind,
    pub id: Id,
    /// Grows by one on every write to this record. Starts at 1.
    pub version: u64,
    /// Server-wide revision of the last write.
    pub rev: u64,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The entity as JSON; `None` for tombstones.
    pub data: Option<serde_json::Value>,
}

impl Record {
    /// Decodes the entity. `None` for tombstones or if the data does not fit
    /// the type.
    pub fn decode<T: kaizen_domain::Entity>(&self) -> Option<T> {
        if self.kind != T::KIND {
            return None;
        }
        self.data
            .as_ref()
            .and_then(|d| serde_json::from_value(d.clone()).ok())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// Create or replace the whole entity with `data`.
    Upsert,
    Delete,
}

/// One change made on a device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Mutation {
    /// Unique per change; a retry reuses it.
    pub mutation_id: Uuid,
    pub kind: EntityKind,
    pub id: Id,
    /// The version the device last saw, or 0 for a record it created.
    #[serde(default)]
    pub base_version: u64,
    pub op: Op,
    /// The full entity for `upsert`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl Mutation {
    pub fn upsert(kind: EntityKind, id: Id, base_version: u64, data: serde_json::Value) -> Self {
        Self {
            mutation_id: Uuid::now_v7(),
            kind,
            id,
            base_version,
            op: Op::Upsert,
            data: Some(data),
        }
    }

    pub fn delete(kind: EntityKind, id: Id, base_version: u64) -> Self {
        Self {
            mutation_id: Uuid::now_v7(),
            kind,
            id,
            base_version,
            op: Op::Delete,
            data: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MutationStatus {
    /// Written; `record` is the new state.
    Applied,
    /// The server has a newer version; `record` is the server's copy.
    Conflict,
    /// Invalid; see `error`. Retrying the same mutation will not help.
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MutationResult {
    pub mutation_id: Uuid,
    pub id: Id,
    pub status: MutationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Record>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PushRequest {
    pub mutations: Vec<Mutation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PushResponse {
    /// One result per mutation, in order.
    pub results: Vec<MutationResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PullResponse {
    /// Changed records in `rev` order.
    pub records: Vec<Record>,
    /// Pass as `since` in the next pull.
    pub next_since: u64,
    /// More records are waiting; pull again right away.
    pub has_more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutation_wire_format() {
        let m: Mutation = serde_json::from_str(
            r#"{"mutation_id":"0193a5b0-0000-7000-8000-000000000001","kind":"task",
                "id":"0193a5b0-0000-7000-8000-000000000002","op":"upsert","data":{"title":"x"}}"#,
        )
        .unwrap();
        assert_eq!(m.base_version, 0);
        assert_eq!(m.op, Op::Upsert);
        let back = serde_json::to_value(&m).unwrap();
        assert_eq!(back["kind"], "task");
    }
}
