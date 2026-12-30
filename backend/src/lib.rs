pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod git_http;
pub mod git_ops;
pub mod github_import;
pub mod http_static;
pub mod mirror_worker;
pub mod repos;
pub mod store;
pub mod tokens;

use auth::AuthState;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use config::Config;
use mirror_worker::SyncLocks;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use store::Store;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub store: Store,
    pub http: reqwest::Client,
    pub auth: Arc<AuthState>,
    pub sync_locks: SyncLocks,
}

impl AppState {
    pub fn new(config: Config, store: Store) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to construct HTTP client: {e}"))?;
        Ok(Self {
            config,
            store,
            http,
            auth: Arc::new(AuthState::default()),
            sync_locks: SyncLocks::default(),
        })
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .merge(auth::routes())
        .merge(tokens::routes())
        .merge(repos::routes())
        .merge(github_import::routes())
        .merge(git_http::routes())
        .fallback(http_static::fallback_handler)
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Response {
    match state.store.health_check().await {
        Ok(()) => (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "degraded" })),
        )
            .into_response(),
    }
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "referrer-policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    resp
}
