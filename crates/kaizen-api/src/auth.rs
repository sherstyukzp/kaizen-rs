//! Accounts and tokens.
//!
//! Every client authenticates with `Authorization: Bearer kz_...`. A token is
//! either a device session (from login) or an API key (for scripts and MCP).
//! Only the SHA-256 of a token is stored; the token itself is shown once.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode, header};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use kaizen_store::{NewToken, Token, TokenKind, User};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{ApiError, AppState};

const MIN_PASSWORD_CHARS: usize = 8;
const MAX_PASSWORD_CHARS: usize = 256;
/// API keys with only this scope can read but not write.
pub const SCOPE_READ: &str = "read";
/// A key for a companion device (e.g. an e-ink display): only `/v1/device/*`.
pub const SCOPE_DEVICE: &str = "device";

/// A new random secret, e.g. a token `kz_...` or an invite code.
pub fn new_secret(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))
}

const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A pairing code a person can also type: 12 Crockford base32 characters
/// (60 bits) shown as `XXXX-XXXX-XXXX`.
pub fn new_pair_code() -> String {
    let mut bytes = [0u8; 12];
    rand::fill(&mut bytes);
    let chars: Vec<char> = bytes
        .iter()
        .map(|b| CROCKFORD[usize::from(b & 31)] as char)
        .collect();
    chars
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

/// Canonical form of a typed pairing code: no separators, upper case, and
/// the look-alikes O, I, L read as 0, 1, 1.
pub fn normalize_pair_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// How long a pairing code works.
pub const PAIR_CODE_MINUTES: i64 = 10;

/// How secrets are stored: SHA-256, hex. Tokens have 256 bits of entropy, so
/// a fast hash is enough.
pub fn secret_hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Argon2id hash of a password, as a PHC string. CPU heavy: call from a
/// blocking thread.
pub fn hash_password(password: &str) -> Result<String, ApiError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| ApiError::Internal(format!("hash password: {e}")))
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))
}

fn check_password(password: &str) -> Result<(), ApiError> {
    let n = password.chars().count();
    if n < MIN_PASSWORD_CHARS {
        return Err(ApiError::invalid_field(
            "password",
            format!("must be at least {MIN_PASSWORD_CHARS} characters"),
        ));
    }
    if n > MAX_PASSWORD_CHARS {
        return Err(ApiError::invalid_field("password", "is too long"));
    }
    Ok(())
}

fn check_email(email: &str) -> Result<(), ApiError> {
    let email = email.trim();
    let valid = email.len() <= 254
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());
    if !valid {
        return Err(ApiError::invalid_field("email", "is not a valid email"));
    }
    Ok(())
}

/// The authenticated caller.
#[derive(Debug, Clone)]
pub struct Auth {
    pub user_id: Uuid,
    pub token: Token,
}

impl Auth {
    pub fn author(&self) -> kaizen_store::Author {
        kaizen_store::Author {
            user_id: self.user_id,
            device_id: Some(self.token.id),
        }
    }

    pub fn read_only(&self) -> bool {
        self.token.kind == TokenKind::ApiKey && self.token.scopes == [SCOPE_READ]
    }

    /// A companion-device key, limited to the `/v1/device/*` routes.
    pub fn device_only(&self) -> bool {
        self.token.kind == TokenKind::ApiKey && self.token.scopes == [SCOPE_DEVICE]
    }
}

impl Auth {
    /// Checks the bearer token without looking at the HTTP method.
    async fn from_token(parts: &Parts, state: &AppState) -> Result<Self, ApiError> {
        let secret = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(ApiError::Unauthorized)?;
        let token = state
            .store
            .authenticate_token(&secret_hash(secret.trim()))
            .await?
            .ok_or(ApiError::Unauthorized)?;
        Ok(Auth {
            user_id: token.user_id,
            token,
        })
    }
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let auth = Auth::from_token(parts, state).await?;
        if auth.device_only() && !parts.uri.path().starts_with("/v1/device/") {
            return Err(ApiError::Forbidden("this key only works for /v1/device"));
        }
        if auth.read_only() && !matches!(parts.method, Method::GET | Method::HEAD) {
            return Err(ApiError::Forbidden("this API key is read-only"));
        }
        Ok(auth)
    }
}

/// Middleware for routes outside this crate (e.g. `/mcp`): rejects requests
/// without a valid token and puts the [`Auth`] into the request extensions.
/// Read-only keys pass for any method; the route must check
/// [`Auth::read_only`] before writing.
pub async fn require_auth(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (mut parts, body) = request.into_parts();
    match Auth::from_token(&parts, &state).await {
        Ok(auth) if auth.device_only() => {
            ApiError::Forbidden("this key only works for /v1/device").into_response()
        }
        Ok(auth) => {
            parts.extensions.insert(auth);
            next.run(axum::extract::Request::from_parts(parts, body))
                .await
        }
        Err(e) => e.into_response(),
    }
}

/// An authenticated admin.
pub struct Admin(pub Auth);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let auth = Auth::from_request_parts(parts, state).await?;
        if !state.store.user(auth.user_id).await?.is_admin {
            return Err(ApiError::Forbidden("admins only"));
        }
        Ok(Admin(auth))
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/auth/pair", post(pair))
        .route("/v1/me/pair-codes", post(create_pair_code))
        .route("/v1/me", get(me))
        .route("/v1/me/password", post(change_password))
        .route("/v1/me/tokens", get(list_tokens))
        .route("/v1/me/tokens/{id}", delete(revoke_token))
        .route("/v1/me/api-keys", post(create_api_key))
        .route("/v1/admin/invites", post(create_invite))
        .route("/v1/admin/users", get(list_users))
}

#[derive(Deserialize)]
struct RegisterBody {
    email: String,
    password: String,
    display_name: Option<String>,
    invite_code: Option<String>,
    /// Shown in the list of signed-in devices, e.g. "Yaroslav's iPhone".
    device_name: Option<String>,
}

#[derive(Deserialize)]
struct LoginBody {
    email: String,
    password: String,
    device_name: Option<String>,
}

#[derive(Serialize)]
struct Session {
    /// Send as `Authorization: Bearer <token>`. Shown only once.
    token: String,
    token_id: Uuid,
    user: User,
}

async fn issue_device_token(
    state: &AppState,
    user: User,
    device_name: Option<String>,
) -> Result<Session, ApiError> {
    let secret = new_secret("kz_");
    let token = state
        .store
        .create_token(NewToken {
            user_id: user.id,
            kind: TokenKind::Device,
            name: device_name.as_deref().unwrap_or("device").trim(),
            secret_hash: &secret_hash(&secret),
            scopes: &[],
            expires_at: None,
        })
        .await?;
    Ok(Session {
        token: secret,
        token_id: token.id,
        user,
    })
}

async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterBody>,
) -> Result<(StatusCode, Json<Session>), ApiError> {
    check_email(&body.email)?;
    check_password(&body.password)?;
    let first = state.store.count_users().await? == 0;
    let invite_hash = body.invite_code.as_deref().map(|c| secret_hash(c.trim()));
    if !first && !state.config.open_registration {
        let valid = match &invite_hash {
            Some(h) => state.store.invite_is_valid(h).await?,
            None => false,
        };
        if !valid {
            return Err(ApiError::Forbidden(
                "registration needs a valid invite code",
            ));
        }
    }
    let password = body.password.clone();
    let hash = blocking(move || hash_password(&password)).await??;
    let user = state
        .store
        .create_user(&body.email, &hash, body.display_name.as_deref(), first)
        .await
        .map_err(|e| match e {
            kaizen_store::Error::Conflict(_) => {
                ApiError::Exists("an account with this email already exists".into())
            }
            other => other.into(),
        })?;
    if let Some(h) = &invite_hash
        && !first
        && !state.store.redeem_invite(h, user.id).await?
        && !state.config.open_registration
    {
        // Someone else used the invite in the meantime.
        state.store.delete_user(user.id).await?;
        return Err(ApiError::Forbidden(
            "registration needs a valid invite code",
        ));
    }
    let session = issue_device_token(&state, user, body.device_name).await?;
    Ok((StatusCode::CREATED, Json(session)))
}

/// A valid hash of a random password, so unknown emails cost as much time as
/// wrong passwords.
static DUMMY_HASH: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| hash_password(&new_secret("")).unwrap_or_default());

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginBody>,
) -> Result<Json<Session>, ApiError> {
    let user = state.store.user_by_email(&body.email).await?;
    let hash = user
        .as_ref()
        .map_or_else(|| DUMMY_HASH.clone(), |u| u.password_hash.clone());
    let password = body.password;
    let ok = blocking(move || verify_password(&password, &hash)).await?;
    match user {
        Some(user) if ok => Ok(Json(
            issue_device_token(&state, user, body.device_name).await?,
        )),
        _ => Err(ApiError::Unauthorized),
    }
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
    device_name: Option<String>,
}

/// Signs a new device in with a code from `kaizen-server pair` or another
/// signed-in device.
async fn pair(
    State(state): State<AppState>,
    Json(body): Json<PairBody>,
) -> Result<(StatusCode, Json<Session>), ApiError> {
    let hash = secret_hash(&normalize_pair_code(&body.code));
    let user_id = state
        .store
        .redeem_pair_code(&hash)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let user = state.store.user(user_id).await?;
    Ok((
        StatusCode::CREATED,
        Json(issue_device_token(&state, user, body.device_name).await?),
    ))
}

#[derive(Serialize)]
pub struct PairCode {
    pub code: String,
    pub expires_at: DateTime<Utc>,
}

/// Creates a pairing code for `user_id` and stores its hash.
pub async fn issue_pair_code(
    store: &kaizen_store::Store,
    user_id: Uuid,
) -> Result<PairCode, ApiError> {
    let code = new_pair_code();
    let expires_at = Utc::now() + Duration::minutes(PAIR_CODE_MINUTES);
    store
        .create_pair_code(
            user_id,
            &secret_hash(&normalize_pair_code(&code)),
            expires_at,
        )
        .await?;
    Ok(PairCode { code, expires_at })
}

async fn create_pair_code(
    State(state): State<AppState>,
    auth: Auth,
) -> Result<(StatusCode, Json<PairCode>), ApiError> {
    if auth.token.kind != TokenKind::Device {
        return Err(ApiError::Forbidden(
            "pairing codes can only be created from a signed-in device",
        ));
    }
    Ok((
        StatusCode::CREATED,
        Json(issue_pair_code(&state.store, auth.user_id).await?),
    ))
}

async fn logout(State(state): State<AppState>, auth: Auth) -> Result<StatusCode, ApiError> {
    state
        .store
        .revoke_token(auth.user_id, auth.token.id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(State(state): State<AppState>, auth: Auth) -> Result<Json<User>, ApiError> {
    Ok(Json(state.store.user(auth.user_id).await?))
}

#[derive(Deserialize)]
struct PasswordBody {
    current_password: String,
    new_password: String,
}

async fn change_password(
    State(state): State<AppState>,
    auth: Auth,
    Json(body): Json<PasswordBody>,
) -> Result<StatusCode, ApiError> {
    check_password(&body.new_password)?;
    let user = state.store.user(auth.user_id).await?;
    let new = body.new_password;
    let current = body.current_password;
    let hash = blocking(move || {
        if verify_password(&current, &user.password_hash) {
            hash_password(&new).map(Some)
        } else {
            Ok(None)
        }
    })
    .await??;
    let Some(hash) = hash else {
        return Err(ApiError::invalid_field("current_password", "is wrong"));
    };
    state.store.set_password(auth.user_id, &hash).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct TokenInfo {
    #[serde(flatten)]
    token: Token,
    current: bool,
}

async fn list_tokens(
    State(state): State<AppState>,
    auth: Auth,
) -> Result<Json<Vec<TokenInfo>>, ApiError> {
    let tokens = state.store.list_tokens(auth.user_id).await?;
    Ok(Json(
        tokens
            .into_iter()
            .map(|t| TokenInfo {
                current: t.id == auth.token.id,
                token: t,
            })
            .collect(),
    ))
}

async fn revoke_token(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    state.store.revoke_token(auth.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ApiKeyBody {
    name: String,
    /// `["read"]` for a read-only key, `["device"]` for a companion device
    /// (only `/v1/device/*`); empty or absent for full access.
    #[serde(default)]
    scopes: Vec<String>,
    expires_in_days: Option<u32>,
}

#[derive(Serialize)]
struct NewApiKey {
    /// Shown only once.
    key: String,
    #[serde(flatten)]
    token: Token,
}

async fn create_api_key(
    State(state): State<AppState>,
    auth: Auth,
    Json(body): Json<ApiKeyBody>,
) -> Result<(StatusCode, Json<NewApiKey>), ApiError> {
    if auth.token.kind != TokenKind::Device {
        return Err(ApiError::Forbidden(
            "API keys can only be created from a signed-in device",
        ));
    }
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::invalid_field(
            "name",
            "must be 1 to 120 characters",
        ));
    }
    let known = body
        .scopes
        .iter()
        .all(|s| s == SCOPE_READ || s == SCOPE_DEVICE);
    if !known || body.scopes.len() > 1 {
        return Err(ApiError::invalid_field(
            "scopes",
            "must be [], [\"read\"] or [\"device\"]",
        ));
    }
    let key = new_secret("kz_");
    let expires_at: Option<DateTime<Utc>> = body
        .expires_in_days
        .map(|d| Utc::now() + Duration::days(i64::from(d)));
    let token = state
        .store
        .create_token(NewToken {
            user_id: auth.user_id,
            kind: TokenKind::ApiKey,
            name,
            secret_hash: &secret_hash(&key),
            scopes: &body.scopes,
            expires_at,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(NewApiKey { key, token })))
}

#[derive(Deserialize)]
struct InviteBody {
    #[serde(default = "default_invite_days")]
    expires_in_days: u32,
}

fn default_invite_days() -> u32 {
    7
}

#[derive(Serialize)]
struct NewInvite {
    code: String,
    expires_at: DateTime<Utc>,
}

async fn create_invite(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Json(body): Json<InviteBody>,
) -> Result<(StatusCode, Json<NewInvite>), ApiError> {
    let days = body.expires_in_days.clamp(1, 90);
    let code = new_secret("inv_");
    let expires_at = Utc::now() + Duration::days(i64::from(days));
    state
        .store
        .create_invite(auth.user_id, &secret_hash(&code), expires_at)
        .await?;
    Ok((StatusCode::CREATED, Json(NewInvite { code, expires_at })))
}

async fn list_users(
    State(state): State<AppState>,
    _admin: Admin,
) -> Result<Json<Vec<User>>, ApiError> {
    Ok(Json(state.store.list_users().await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_unique_and_hash_stably() {
        let a = new_secret("kz_");
        assert!(a.starts_with("kz_"));
        assert_ne!(a, new_secret("kz_"));
        assert_eq!(secret_hash("x"), secret_hash("x"));
        assert_eq!(secret_hash("x").len(), 64);
    }

    #[test]
    fn pair_codes_survive_typing() {
        let code = new_pair_code();
        assert_eq!(code.len(), 14);
        let typed = code
            .to_lowercase()
            .replace('-', " ")
            .replace('0', "o")
            .replace('1', "l");
        assert_eq!(normalize_pair_code(&typed), normalize_pair_code(&code));
    }

    #[test]
    fn passwords_round_trip() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
    }
}
