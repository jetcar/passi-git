use crate::{
    AppState,
    auth::{random_token_url, require_principal, sha256_hex, verify_csrf},
    error::AppError,
    store::AccessTokenRecord,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get},
};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct CreateTokenRequest {
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub expires_in_days: Option<i64>,
}

#[derive(Serialize)]
pub struct CreateTokenResponse {
    pub token: String,
    pub record: AccessTokenRecord,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tokens", get(list_tokens).post(create_token))
        .route("/api/tokens/{id}", delete(revoke_token))
}

async fn list_tokens(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<AccessTokenRecord>>, AppError> {
    let principal = require_principal(&state, &headers).await?;
    let tokens = state.store.list_tokens_for_user(&principal.email).await?;
    Ok(Json(tokens))
}

async fn create_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateTokenRequest>,
) -> Result<(StatusCode, Json<CreateTokenResponse>), AppError> {
    let principal = require_principal(&state, &headers).await?;
    verify_csrf(&state, &headers, &principal)?;
    if !principal.has_scope("admin") {
        return Err(AppError::forbidden("Token creation requires session or admin scope"));
    }

    let name = req.name.trim().to_owned();
    if name.is_empty() || name.len() > 100 {
        return Err(AppError::bad_request("Token name must be 1..=100 characters"));
    }

    let mut scopes: Vec<String> = if req.scopes.is_empty() {
        vec!["read".to_owned(), "write".to_owned()]
    } else {
        req.scopes
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    };
    scopes.sort();
    scopes.dedup();

    for scope in &scopes {
        if !matches!(scope.as_str(), "read" | "write" | "admin") {
            return Err(AppError::bad_request(format!(
                "Unsupported token scope '{scope}'. Allowed: read, write, admin"
            )));
        }
        if scope == "admin" && !principal.is_admin {
            return Err(AppError::forbidden("Only admins can create admin-scoped tokens"));
        }
    }

    let now = Utc::now();
    let expires_at = match req.expires_in_days {
        Some(days) if days <= 0 || days > 3650 => {
            return Err(AppError::bad_request("expires_in_days must be between 1 and 3650"));
        }
        Some(days) => Some(now + Duration::days(days)),
        None => None,
    };

    let raw_secret = format!("pgit_{}", random_token_url()?);
    let prefix = raw_secret.chars().take(12).collect::<String>();
    let hash = sha256_hex(&raw_secret);

    let record = AccessTokenRecord {
        id: Uuid::new_v4(),
        user_email: principal.email,
        name,
        token_prefix: prefix,
        token_hash: hash,
        scopes,
        last_used_at: None,
        expires_at,
        revoked: false,
        created_at: now,
    };

    let saved = state.store.create_token(record).await?;
    Ok((
        StatusCode::CREATED,
        Json(CreateTokenResponse {
            token: raw_secret,
            record: saved,
        }),
    ))
}

async fn revoke_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let principal = require_principal(&state, &headers).await?;
    verify_csrf(&state, &headers, &principal)?;
    if !principal.has_scope("admin") {
        return Err(AppError::forbidden("Token revocation requires session or admin scope"));
    }
    state
        .store
        .revoke_token(id, &principal.email, principal.is_admin)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
