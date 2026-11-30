//! Synced records: push (apply mutations), pull (changes since a revision)
//! and reads for the API.

use chrono::{DateTime, SubsecRound, Utc};
use kaizen_domain::{Entity, EntityKind, Id};
use kaizen_sync::{Mutation, MutationResult, MutationStatus, Op, PullResponse, Record};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, Sqlite, Transaction};
use uuid::Uuid;

use crate::{Error, Result, Store, parse_ts, parse_uuid, ts};

const RECORD_COLUMNS: &str = "kind, id, version, rev, deleted, data, created_at, updated_at";

fn record_from_row(row: &SqliteRow) -> Result<Record> {
    let kind: String = row.try_get("kind")?;
    let data: Option<String> = row.try_get("data")?;
    let version: i64 = row.try_get("version")?;
    let rev: i64 = row.try_get("rev")?;
    Ok(Record {
        kind: EntityKind::parse(&kind).ok_or_else(|| Error::Corrupt(format!("kind {kind:?}")))?,
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        version: version as u64,
        rev: rev as u64,
        deleted: row.try_get("deleted")?,
        created_at: parse_ts(&row.try_get::<String, _>("created_at")?)?,
        updated_at: parse_ts(&row.try_get::<String, _>("updated_at")?)?,
        data: data
            .map(|d| serde_json::from_str(&d))
            .transpose()
            .map_err(|e| Error::Corrupt(e.to_string()))?,
    })
}

/// Who is writing: the user and, if known, the token (device) they use.
#[derive(Debug, Clone, Copy)]
pub struct Author {
    pub user_id: Uuid,
    pub device_id: Option<Uuid>,
}

impl Store {
    /// Applies `mutations` in order and returns one result per mutation. All
    /// writes of one push share a transaction.
    pub async fn push(
        &self,
        author: Author,
        mutations: &[Mutation],
    ) -> Result<Vec<MutationResult>> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let mut results = Vec::with_capacity(mutations.len());
        // Microseconds: what the database stores, so responses match reads.
        let now = Utc::now().trunc_subsecs(6);
        for m in mutations {
            results.push(apply(&mut tx, author, m, now).await?);
        }
        tx.commit().await?;
        Ok(results)
    }

    /// Applies one mutation. Used by the REST API, which writes through the
    /// same path as sync so every change gets a revision.
    pub async fn apply(&self, author: Author, mutation: &Mutation) -> Result<MutationResult> {
        Ok(self
            .push(author, std::slice::from_ref(mutation))
            .await?
            .remove(0))
    }

    /// Records changed after revision `since`, oldest first.
    pub async fn pull(&self, user_id: Uuid, since: u64, limit: u32) -> Result<PullResponse> {
        let limit = limit.clamp(1, kaizen_sync::MAX_PULL_LIMIT);
        let rows = sqlx::query(
            "SELECT kind, id, version, rev, deleted, data, created_at, updated_at FROM records
             WHERE user_id = ? AND rev > ? ORDER BY rev LIMIT ?",
        )
        .bind(user_id.to_string())
        .bind(since as i64)
        .bind(i64::from(limit) + 1)
        .fetch_all(self.pool())
        .await?;
        let has_more = rows.len() > limit as usize;
        let records = rows
            .iter()
            .take(limit as usize)
            .map(record_from_row)
            .collect::<Result<Vec<_>>>()?;
        let next_since = records.last().map_or(since, |r| r.rev);
        Ok(PullResponse {
            records,
            next_since,
            has_more,
        })
    }

    /// The highest revision of any of the user's records.
    pub async fn latest_rev(&self, user_id: Uuid) -> Result<u64> {
        let rev: Option<i64> = sqlx::query_scalar("SELECT MAX(rev) FROM records WHERE user_id = ?")
            .bind(user_id.to_string())
            .fetch_one(self.pool())
            .await?;
        Ok(rev.unwrap_or(0) as u64)
    }

    /// A record, including tombstones.
    pub async fn get(&self, user_id: Uuid, id: Id) -> Result<Option<Record>> {
        let sql = format!("SELECT {RECORD_COLUMNS} FROM records WHERE user_id = ? AND id = ?");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(user_id.to_string())
            .bind(id.to_string())
            .fetch_optional(self.pool())
            .await?
            .as_ref()
            .map(record_from_row)
            .transpose()
    }

    /// Live (not deleted) records of one kind, oldest first.
    pub async fn list(&self, user_id: Uuid, kind: EntityKind) -> Result<Vec<Record>> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM records
             WHERE user_id = ? AND kind = ? AND deleted = 0 ORDER BY id"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(user_id.to_string())
            .bind(kind.as_str())
            .fetch_all(self.pool())
            .await?
            .iter()
            .map(record_from_row)
            .collect()
    }

    /// Live records of one kind, decoded. Records whose data no longer fits
    /// the type are skipped with a warning.
    pub async fn list_entities<T: Entity>(&self, user_id: Uuid) -> Result<Vec<(Record, T)>> {
        Ok(self
            .list(user_id, T::KIND)
            .await?
            .into_iter()
            .filter_map(|r| match r.decode::<T>() {
                Some(e) => Some((r, e)),
                None => {
                    tracing::warn!(id = %r.id, kind = %r.kind, "skipping undecodable record");
                    None
                }
            })
            .collect())
    }

    /// A live record of type `T`, decoded.
    pub async fn get_entity<T: Entity>(
        &self,
        user_id: Uuid,
        id: Id,
    ) -> Result<Option<(Record, T)>> {
        Ok(self
            .get(user_id, id)
            .await?
            .filter(|r| !r.deleted && r.kind == T::KIND)
            .and_then(|r| r.decode::<T>().map(|e| (r, e))))
    }

    /// Forgets idempotency results older than `before`.
    pub async fn prune_mutations(&self, before: DateTime<Utc>) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM mutations WHERE created_at < ?")
            .bind(ts(before))
            .execute(self.pool())
            .await?
            .rows_affected())
    }
}

fn result(
    m: &Mutation,
    status: MutationStatus,
    record: Option<Record>,
    error: Option<String>,
) -> MutationResult {
    MutationResult {
        mutation_id: m.mutation_id,
        id: m.id,
        status,
        record,
        error,
    }
}

fn rejected(m: &Mutation, error: impl Into<String>) -> MutationResult {
    result(m, MutationStatus::Rejected, None, Some(error.into()))
}

async fn apply(
    tx: &mut Transaction<'static, Sqlite>,
    author: Author,
    m: &Mutation,
    now: DateTime<Utc>,
) -> Result<MutationResult> {
    let user = author.user_id.to_string();

    // A retry: answer with what we answered before.
    let seen: Option<String> =
        sqlx::query_scalar("SELECT result FROM mutations WHERE user_id = ? AND mutation_id = ?")
            .bind(&user)
            .bind(m.mutation_id.to_string())
            .fetch_optional(&mut **tx)
            .await?;
    if let Some(seen) = seen {
        return serde_json::from_str(&seen).map_err(|e| Error::Corrupt(e.to_string()));
    }

    let outcome = decide(tx, author, m, now).await?;
    if outcome.status != MutationStatus::Conflict {
        // Conflicts are not stored: a retry should see the latest state.
        sqlx::query(
            "INSERT INTO mutations (user_id, mutation_id, result, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(&user)
        .bind(m.mutation_id.to_string())
        .bind(serde_json::to_string(&outcome).map_err(|e| Error::Corrupt(e.to_string()))?)
        .bind(ts(now))
        .execute(&mut **tx)
        .await?;
    }
    Ok(outcome)
}

async fn decide(
    tx: &mut Transaction<'static, Sqlite>,
    author: Author,
    m: &Mutation,
    now: DateTime<Utc>,
) -> Result<MutationResult> {
    if m.kind == EntityKind::Settings && m.id != author.user_id {
        return Ok(rejected(m, "settings id must be the user id"));
    }

    let data = match m.op {
        Op::Delete => None,
        Op::Upsert => {
            let Some(raw) = m.data.clone() else {
                return Ok(rejected(m, "upsert needs data"));
            };
            match m.kind.validate_json(raw) {
                Ok(d) => Some(d),
                Err(e) => return Ok(rejected(m, e.to_string())),
            }
        }
    };

    let sql = format!("SELECT {RECORD_COLUMNS} FROM records WHERE user_id = ? AND id = ?");
    let existing = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(author.user_id.to_string())
        .bind(m.id.to_string())
        .fetch_optional(&mut **tx)
        .await?
        .as_ref()
        .map(record_from_row)
        .transpose()?;

    let (version, created_at) = match &existing {
        None => (1, now),
        Some(cur) => {
            if cur.kind != m.kind {
                return Ok(rejected(m, format!("id belongs to a {}", cur.kind)));
            }
            let same_state = cur.deleted == data.is_none() && cur.data == data;
            if same_state {
                // Nothing would change (a delete of a tombstone, or two
                // devices making the same edit): accept without writing.
                return Ok(result(m, MutationStatus::Applied, existing.clone(), None));
            }
            if m.base_version != cur.version {
                return Ok(result(m, MutationStatus::Conflict, existing.clone(), None));
            }
            (cur.version + 1, cur.created_at)
        }
    };

    let rev: i64 =
        sqlx::query_scalar("UPDATE sync_counter SET rev = rev + 1 WHERE id = 1 RETURNING rev")
            .fetch_one(&mut **tx)
            .await?;
    let data_text = data.as_ref().map(serde_json::Value::to_string);
    sqlx::query(
        "INSERT INTO records (user_id, id, kind, version, rev, deleted, data, created_at, updated_at, updated_by)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (user_id, id) DO UPDATE SET
            version = excluded.version, rev = excluded.rev, deleted = excluded.deleted,
            data = excluded.data, updated_at = excluded.updated_at, updated_by = excluded.updated_by",
    )
    .bind(author.user_id.to_string())
    .bind(m.id.to_string())
    .bind(m.kind.as_str())
    .bind(version as i64)
    .bind(rev)
    .bind(data.is_none())
    .bind(data_text)
    .bind(ts(created_at))
    .bind(ts(now))
    .bind(author.device_id.map(|d| d.to_string()))
    .execute(&mut **tx)
    .await?;

    let record = Record {
        kind: m.kind,
        id: m.id,
        version,
        rev: rev as u64,
        deleted: data.is_none(),
        created_at,
        updated_at: now,
        data,
    };
    Ok(result(m, MutationStatus::Applied, Some(record), None))
}
