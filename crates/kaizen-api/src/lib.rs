//! The Kaizen HTTP API, version 1.
//!
//! - `/v1/info`: server name and how to sign up (no auth).
//! - `/v1/openapi.json`: the OpenAPI 3.1 description (no auth).
//! - `/v1/auth/*`: register, log in, log out.
//! - `/v1/me/*`: profile, password, devices and API keys; `/v1/admin/*`.
//! - `/v1/{collection}`: CRUD for every entity (`tasks`, `goals`, ...).
//! - `/v1/views/*`: Today, Inbox, Upcoming, habits and goals with computed state.
//! - `/v1/sync/push`, `/v1/sync/pull`: the sync protocol from `kaizen-sync`.
//! - `/v1/device/*`: a compact Today and toggle buttons for companion devices.
//!
//! Every write, whether from CRUD or sync, goes through the same store path,
//! so it gets a revision and reaches other devices.

mod auth;
mod device;
mod entities;
mod error;
mod openapi;
mod sync;
mod views;

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::get;
use kaizen_store::Store;
use serde::Serialize;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

pub use auth::{
    Auth, PairCode, hash_password, issue_pair_code, new_secret, normalize_pair_code, require_auth,
    secret_hash,
};
pub use error::ApiError;
pub use openapi::spec as openapi_spec;

/// Largest request body accepted (a full push of 500 mutations fits easily).
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// Shown to clients, e.g. "Kaizen at home".
    pub server_name: String,
    /// Anyone may register. Off by default: after the first user, new
    /// accounts need an invite from an admin.
    pub open_registration: bool,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            server_name: "Kaizen".into(),
            open_registration: false,
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub config: Arc<ApiConfig>,
}

impl AppState {
    pub fn new(store: Store, config: ApiConfig) -> Self {
        Self {
            store,
            config: Arc::new(config),
        }
    }
}

/// The full `/v1` API.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/info", get(info))
        .route("/v1/openapi.json", get(openapi::serve))
        .merge(auth::routes())
        .merge(sync::routes())
        .merge(views::routes())
        .merge(device::routes())
        .merge(entities::routes())
        .with_state(state)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
}

#[derive(Serialize)]
struct Info {
    name: String,
    product: &'static str,
    version: &'static str,
    api: &'static str,
    /// No account exists yet: the first to register becomes the admin.
    needs_setup: bool,
    registration: &'static str,
}

async fn info(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<axum::Json<Info>, ApiError> {
    let needs_setup = state.store.count_users().await? == 0;
    Ok(axum::Json(Info {
        name: state.config.server_name.clone(),
        product: "kaizen",
        version: env!("CARGO_PKG_VERSION"),
        api: "v1",
        needs_setup,
        registration: if needs_setup || state.config.open_registration {
            "open"
        } else {
            "invite"
        },
    }))
}
