use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use kaizen_sync::Record;
use serde_json::json;

/// An error as the API reports it:
/// `{"error": {"code": "...", "message": "...", "field": "..."}}`.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("authentication required")]
    Unauthorized,
    #[error("{0}")]
    Forbidden(&'static str),
    #[error("not found")]
    NotFound,
    #[error("{message}")]
    Invalid {
        field: Option<String>,
        message: String,
    },
    #[error("{0}")]
    Exists(String),
    /// The record changed since the version the client sent.
    #[error("version conflict")]
    Conflict(Box<Record>),
    #[error("internal error")]
    Internal(String),
}

impl ApiError {
    pub fn invalid(message: impl Into<String>) -> Self {
        ApiError::Invalid {
            field: None,
            message: message.into(),
        }
    }

    pub fn invalid_field(field: &str, message: impl Into<String>) -> Self {
        ApiError::Invalid {
            field: Some(field.to_owned()),
            message: message.into(),
        }
    }

    /// Parses a store rejection like `title: must not be empty`.
    pub(crate) fn rejected(error: Option<String>) -> Self {
        let error = error.unwrap_or_else(|| "rejected".into());
        match error.split_once(": ") {
            Some((field, msg)) if !field.contains(' ') => ApiError::invalid_field(field, msg),
            _ => ApiError::invalid(error),
        }
    }
}

impl From<kaizen_store::Error> for ApiError {
    fn from(e: kaizen_store::Error) -> Self {
        match e {
            kaizen_store::Error::NotFound => ApiError::NotFound,
            kaizen_store::Error::Conflict(what) => {
                ApiError::Exists(format!("{what} already exists"))
            }
            other => ApiError::Internal(other.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            ApiError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ApiError::Invalid { .. } => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
            ApiError::Exists(_) => (StatusCode::CONFLICT, "exists"),
            ApiError::Conflict(_) => (StatusCode::CONFLICT, "version_conflict"),
            ApiError::Internal(detail) => {
                tracing::error!(%detail, "internal error");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal")
            }
        };
        let mut body = json!({ "error": { "code": code, "message": self.to_string() } });
        match self {
            ApiError::Invalid { field: Some(f), .. } => body["error"]["field"] = json!(f),
            ApiError::Conflict(record) => {
                body["error"]["current"] = crate::entities::record_json(&record);
            }
            _ => {}
        }
        (status, Json(body)).into_response()
    }
}
