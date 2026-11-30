//! Users, device tokens, API keys and invites.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::{Error, Result, Store, parse_ts, parse_uuid, ts};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    #[serde(skip)]
    pub password_hash: String,
    pub display_name: Option<String>,
    pub is_admin: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenKind {
    /// A signed-in app on a phone, desktop or CLI.
    Device,
    /// A key for scripts and MCP clients.
    ApiKey,
}

impl TokenKind {
    fn as_str(self) -> &'static str {
        match self {
            TokenKind::Device => "device",
            TokenKind::ApiKey => "api_key",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        match s {
            "device" => Ok(TokenKind::Device),
            "api_key" => Ok(TokenKind::ApiKey),
            other => Err(Error::Corrupt(format!("token kind {other:?}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Token {
    pub id: Uuid,
    pub user_id: Uuid,
    pub kind: TokenKind,
    pub name: String,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl Token {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|e| e > now)
    }
}

pub struct NewToken<'a> {
    pub user_id: Uuid,
    pub kind: TokenKind,
    pub name: &'a str,
    /// SHA-256 of the secret, hex encoded. Hashing is the caller's job.
    pub secret_hash: &'a str,
    pub scopes: &'a [String],
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Invite {
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
}

fn opt_ts(row: &SqliteRow, col: &str) -> Result<Option<DateTime<Utc>>> {
    row.try_get::<Option<String>, _>(col)?
        .map(|s| parse_ts(&s))
        .transpose()
}

fn user_from_row(row: &SqliteRow) -> Result<User> {
    Ok(User {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        email: row.try_get("email")?,
        password_hash: row.try_get("password_hash")?,
        display_name: row.try_get("display_name")?,
        is_admin: row.try_get("is_admin")?,
        created_at: parse_ts(&row.try_get::<String, _>("created_at")?)?,
    })
}

fn token_from_row(row: &SqliteRow) -> Result<Token> {
    let scopes: String = row.try_get("scopes")?;
    Ok(Token {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        user_id: parse_uuid(&row.try_get::<String, _>("user_id")?)?,
        kind: TokenKind::parse(&row.try_get::<String, _>("kind")?)?,
        name: row.try_get("name")?,
        scopes: scopes
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        created_at: parse_ts(&row.try_get::<String, _>("created_at")?)?,
        last_used_at: opt_ts(row, "last_used_at")?,
        expires_at: opt_ts(row, "expires_at")?,
        revoked_at: opt_ts(row, "revoked_at")?,
    })
}

fn unique_violation(e: sqlx::Error, what: &str) -> Error {
    match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => Error::Conflict(what.to_owned()),
        _ => Error::Db(e),
    }
}

impl Store {
    pub async fn count_users(&self) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(self.pool())
            .await?)
    }

    /// Creates a user. Emails are unique regardless of case.
    pub async fn create_user(
        &self,
        email: &str,
        password_hash: &str,
        display_name: Option<&str>,
        is_admin: bool,
    ) -> Result<User> {
        let user = User {
            id: Uuid::now_v7(),
            email: email.trim().to_owned(),
            password_hash: password_hash.to_owned(),
            display_name: display_name.map(str::to_owned),
            is_admin,
            created_at: Utc::now(),
        };
        sqlx::query(
            "INSERT INTO users (id, email, password_hash, display_name, is_admin, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(user.id.to_string())
        .bind(&user.email)
        .bind(&user.password_hash)
        .bind(&user.display_name)
        .bind(user.is_admin)
        .bind(ts(user.created_at))
        .execute(self.pool())
        .await
        .map_err(|e| unique_violation(e, "email"))?;
        Ok(user)
    }

    pub async fn user_by_email(&self, email: &str) -> Result<Option<User>> {
        sqlx::query("SELECT * FROM users WHERE email = ?")
            .bind(email.trim())
            .fetch_optional(self.pool())
            .await?
            .as_ref()
            .map(user_from_row)
            .transpose()
    }

    pub async fn user(&self, id: Uuid) -> Result<User> {
        sqlx::query("SELECT * FROM users WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(self.pool())
            .await?
            .as_ref()
            .map(user_from_row)
            .transpose()?
            .ok_or(Error::NotFound)
    }

    pub async fn list_users(&self) -> Result<Vec<User>> {
        sqlx::query("SELECT * FROM users ORDER BY created_at")
            .fetch_all(self.pool())
            .await?
            .iter()
            .map(user_from_row)
            .collect()
    }

    pub async fn set_password(&self, user_id: Uuid, password_hash: &str) -> Result<()> {
        let done = sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(password_hash)
            .bind(user_id.to_string())
            .execute(self.pool())
            .await?;
        if done.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// Deletes a user and everything they own.
    pub async fn delete_user(&self, user_id: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(user_id.to_string())
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn create_token(&self, new: NewToken<'_>) -> Result<Token> {
        let token = Token {
            id: Uuid::now_v7(),
            user_id: new.user_id,
            kind: new.kind,
            name: new.name.to_owned(),
            scopes: new.scopes.to_vec(),
            created_at: Utc::now(),
            last_used_at: None,
            expires_at: new.expires_at,
            revoked_at: None,
        };
        sqlx::query(
            "INSERT INTO tokens (id, user_id, kind, name, secret_hash, scopes, created_at, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(token.id.to_string())
        .bind(token.user_id.to_string())
        .bind(token.kind.as_str())
        .bind(&token.name)
        .bind(new.secret_hash)
        .bind(token.scopes.join(","))
        .bind(ts(token.created_at))
        .bind(token.expires_at.map(ts))
        .execute(self.pool())
        .await
        .map_err(|e| unique_violation(e, "token"))?;
        Ok(token)
    }

    /// Finds an active token by its secret hash and records the use.
    pub async fn authenticate_token(&self, secret_hash: &str) -> Result<Option<Token>> {
        let Some(row) = sqlx::query("SELECT * FROM tokens WHERE secret_hash = ?")
            .bind(secret_hash)
            .fetch_optional(self.pool())
            .await?
        else {
            return Ok(None);
        };
        let token = token_from_row(&row)?;
        let now = Utc::now();
        if !token.is_active(now) {
            return Ok(None);
        }
        // Coarse: at most one write per token per minute.
        if token
            .last_used_at
            .is_none_or(|t| now - t > chrono::Duration::minutes(1))
        {
            sqlx::query("UPDATE tokens SET last_used_at = ? WHERE id = ?")
                .bind(ts(now))
                .bind(token.id.to_string())
                .execute(self.pool())
                .await?;
        }
        Ok(Some(token))
    }

    pub async fn list_tokens(&self, user_id: Uuid) -> Result<Vec<Token>> {
        sqlx::query("SELECT * FROM tokens WHERE user_id = ? ORDER BY created_at")
            .bind(user_id.to_string())
            .fetch_all(self.pool())
            .await?
            .iter()
            .map(token_from_row)
            .collect()
    }

    /// Revokes one of the user's tokens.
    pub async fn revoke_token(&self, user_id: Uuid, token_id: Uuid) -> Result<()> {
        let done = sqlx::query(
            "UPDATE tokens SET revoked_at = COALESCE(revoked_at, ?) WHERE id = ? AND user_id = ?",
        )
        .bind(ts(Utc::now()))
        .bind(token_id.to_string())
        .bind(user_id.to_string())
        .execute(self.pool())
        .await?;
        if done.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub async fn create_invite(
        &self,
        created_by: Uuid,
        code_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<Invite> {
        let invite = Invite {
            created_by,
            created_at: Utc::now(),
            expires_at,
            used_at: None,
        };
        sqlx::query(
            "INSERT INTO invites (code_hash, created_by, created_at, expires_at) VALUES (?, ?, ?, ?)",
        )
        .bind(code_hash)
        .bind(created_by.to_string())
        .bind(ts(invite.created_at))
        .bind(ts(expires_at))
        .execute(self.pool())
        .await
        .map_err(|e| unique_violation(e, "invite"))?;
        Ok(invite)
    }

    /// Marks an unused, unexpired invite as used by `user_id`. Returns false
    /// when there is no such invite.
    pub async fn redeem_invite(&self, code_hash: &str, user_id: Uuid) -> Result<bool> {
        let now = ts(Utc::now());
        let done = sqlx::query(
            "UPDATE invites SET used_by = ?, used_at = ?
             WHERE code_hash = ? AND used_at IS NULL AND expires_at > ?",
        )
        .bind(user_id.to_string())
        .bind(&now)
        .bind(code_hash)
        .bind(&now)
        .execute(self.pool())
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Whether an invite can still be used.
    pub async fn invite_is_valid(&self, code_hash: &str) -> Result<bool> {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM invites WHERE code_hash = ? AND used_at IS NULL AND expires_at > ?",
        )
        .bind(code_hash)
        .bind(ts(Utc::now()))
        .fetch_one(self.pool())
        .await?;
        Ok(n == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn users_and_tokens() {
        let store = Store::in_memory().await.unwrap();
        let user = store
            .create_user("Me@Example.com", "hash", Some("Me"), true)
            .await
            .unwrap();
        assert!(matches!(
            store.create_user("me@example.com", "x", None, false).await,
            Err(Error::Conflict(_))
        ));
        let found = store
            .user_by_email("ME@example.COM")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, user.id);

        let scopes = vec!["read".to_owned()];
        let token = store
            .create_token(NewToken {
                user_id: user.id,
                kind: TokenKind::ApiKey,
                name: "claude",
                secret_hash: "abc",
                scopes: &scopes,
                expires_at: None,
            })
            .await
            .unwrap();
        let auth = store.authenticate_token("abc").await.unwrap().unwrap();
        assert_eq!(auth.id, token.id);
        assert_eq!(auth.scopes, scopes);
        assert!(store.authenticate_token("nope").await.unwrap().is_none());

        store.revoke_token(user.id, token.id).await.unwrap();
        assert!(store.authenticate_token("abc").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn invites_are_single_use() {
        let store = Store::in_memory().await.unwrap();
        let admin = store.create_user("a@x", "h", None, true).await.unwrap();
        let other = store.create_user("b@x", "h", None, false).await.unwrap();
        let expires = Utc::now() + chrono::Duration::days(1);
        store
            .create_invite(admin.id, "code", expires)
            .await
            .unwrap();
        assert!(store.invite_is_valid("code").await.unwrap());
        assert!(store.redeem_invite("code", other.id).await.unwrap());
        assert!(!store.redeem_invite("code", other.id).await.unwrap());
        assert!(!store.invite_is_valid("code").await.unwrap());
    }
}

impl Store {
    /// A stable random id for this server, created on first use.
    pub async fn server_id(&self) -> Result<Uuid> {
        let fresh = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO server_meta (key, value) VALUES ('server_id', ?) ON CONFLICT DO NOTHING",
        )
        .bind(&fresh)
        .execute(self.pool())
        .await?;
        let id: String =
            sqlx::query_scalar("SELECT value FROM server_meta WHERE key = 'server_id'")
                .fetch_one(self.pool())
                .await?;
        parse_uuid(&id)
    }

    pub async fn create_pair_code(
        &self,
        user_id: Uuid,
        code_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        sqlx::query("INSERT INTO pair_codes (code_hash, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)")
            .bind(code_hash)
            .bind(user_id.to_string())
            .bind(ts(Utc::now()))
            .bind(ts(expires_at))
            .execute(self.pool())
            .await
            .map_err(|e| unique_violation(e, "pair code"))?;
        Ok(())
    }

    /// Uses up a pairing code and returns whose it was.
    pub async fn redeem_pair_code(&self, code_hash: &str) -> Result<Option<Uuid>> {
        let now = ts(Utc::now());
        let user: Option<String> = sqlx::query_scalar(
            "UPDATE pair_codes SET used_at = ?
             WHERE code_hash = ? AND used_at IS NULL AND expires_at > ?
             RETURNING user_id",
        )
        .bind(&now)
        .bind(code_hash)
        .bind(&now)
        .fetch_optional(self.pool())
        .await?;
        user.map(|u| parse_uuid(&u)).transpose()
    }
}

#[cfg(test)]
mod pairing_tests {
    use super::*;

    #[tokio::test]
    async fn server_id_is_stable() {
        let store = Store::in_memory().await.unwrap();
        assert_eq!(
            store.server_id().await.unwrap(),
            store.server_id().await.unwrap()
        );
    }

    #[tokio::test]
    async fn pair_codes_are_single_use_and_expire() {
        let store = Store::in_memory().await.unwrap();
        let u = store.create_user("a@x", "h", None, true).await.unwrap();
        let soon = Utc::now() + chrono::Duration::minutes(10);
        store.create_pair_code(u.id, "c1", soon).await.unwrap();
        assert_eq!(store.redeem_pair_code("c1").await.unwrap(), Some(u.id));
        assert_eq!(store.redeem_pair_code("c1").await.unwrap(), None);
        store
            .create_pair_code(u.id, "c2", Utc::now() - chrono::Duration::seconds(1))
            .await
            .unwrap();
        assert_eq!(store.redeem_pair_code("c2").await.unwrap(), None);
    }
}
