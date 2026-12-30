use crate::{AppState, error::AppError, store::AuthSession};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD},
};
use chrono::{Duration as ChronoDuration, Utc};
use hmac::{Hmac, Mac};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{Jwk, JwkSet, KeyAlgorithm, KeyOperations, PublicKeyUse},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub const SESSION_COOKIE_NAME: &str = "passi_git_session";
pub const LOGGED_OUT_COOKIE_NAME: &str = "passi_git_logged_out";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthSource {
    LocalDev,
    Session,
    Pat { scopes: Vec<String> },
}

#[derive(Clone, Debug)]
pub struct Principal {
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub source: AuthSource,
}

impl Principal {
    pub fn has_scope(&self, required: &str) -> bool {
        match &self.source {
            AuthSource::LocalDev | AuthSource::Session => true,
            AuthSource::Pat { scopes } => match required {
                "read" => scopes.iter().any(|s| matches!(s.as_str(), "read" | "write" | "admin")),
                "write" => scopes.iter().any(|s| matches!(s.as_str(), "write" | "admin")),
                "admin" => scopes.iter().any(|s| s == "admin"),
                other => scopes.iter().any(|s| s == other),
            },
        }
    }

    pub fn is_browser_session(&self) -> bool {
        matches!(self.source, AuthSource::Session)
    }
}

struct PendingLogin {
    verifier: String,
    nonce: String,
    return_url: String,
    expires: Instant,
}

struct CachedKeys {
    jwks: JwkSet,
    expires: Instant,
}

#[derive(Default)]
pub struct AuthState {
    pending: Mutex<HashMap<String, PendingLogin>>,
    keys: Mutex<Option<CachedKeys>>,
    last_refresh: Mutex<Option<Instant>>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Clone, Deserialize)]
struct IdTokenClaims {
    sub: String,
    iss: String,
    aud: Audience,
    exp: i64,
    #[serde(default)]
    nbf: Option<i64>,
    iat: i64,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    id_token: Option<String>,
}

#[derive(Default, Deserialize)]
pub struct LoginQuery {
    #[serde(default)]
    pub return_url: String,
    #[serde(default)]
    pub prompt: Option<String>,
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

#[derive(Default, Deserialize)]
pub struct SloQuery {
    #[serde(default)]
    pub return_url: String,
}

#[derive(Serialize)]
pub struct MeResponse {
    pub authenticated: bool,
    pub auth_enabled: bool,
    pub email: Option<String>,
    pub name: Option<String>,
    pub is_admin: bool,
    pub default_owner: String,
    pub public_url: String,
}

pub fn random_token_url() -> Result<String, AppError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| AppError::internal("OS RNG unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn safe_return_url(value: &str) -> &str {
    if value.starts_with('/') && !value.starts_with("//") && !value.contains(['\\', '\r', '\n']) {
        value
    } else {
        "/"
    }
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|part| {
            let (k, v) = part.trim().split_once('=')?;
            (k == name).then(|| v.trim_matches('"').to_owned())
        })
}

fn session_id_hash(secret: &str, raw_token: &str) -> Result<String, AppError> {
    let key = if secret.is_empty() {
        "local-dev-secret-not-for-prod"
    } else {
        secret
    };
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes())
        .map_err(|_| AppError::internal("HMAC init failed"))?;
    mac.update(raw_token.as_bytes());
    Ok(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

fn build_session_cookie(raw_token: &str, max_age_secs: i64, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE_NAME}={raw_token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}{secure_attr}"
    )
}

fn clear_session_cookie(secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure_attr}")
}

fn build_logged_out_cookie(secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "{LOGGED_OUT_COOKIE_NAME}=1; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400{secure_attr}"
    )
}

fn clear_logged_out_cookie(secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!("{LOGGED_OUT_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure_attr}")
}

/// Validates CSRF for mutating browser-session requests (bypassed for PAT `Authorization` header).
pub fn verify_csrf(state: &AppState, headers: &HeaderMap, principal: &Principal) -> Result<(), AppError> {
    if !principal.is_browser_session() {
        return Ok(());
    }
    if headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("cross-site"))
    {
        return Err(AppError::forbidden("Cross-site request blocked"));
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && origin.trim_end_matches('/') != state.config.public_url
    {
        return Err(AppError::forbidden("Origin mismatch"));
    }
    Ok(())
}

/// Resolves an optional authenticated user from Authorization header (PAT) or session cookie.
/// Returns `Ok(None)` when anonymous; returns `Err` when explicit credentials are invalid.
pub async fn resolve_optional_principal(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<Principal>, AppError> {
    // 1. Explicit Authorization header (PAT via Basic or Bearer)
    if headers.contains_key(header::AUTHORIZATION) {
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
            return Err(AppError::unauthorized("Duplicate Authorization header"));
        }
        let raw = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| AppError::unauthorized("Invalid Authorization header"))?;
        let token = extract_pat_from_authorization(raw)
            .ok_or_else(|| AppError::unauthorized("Invalid credentials"))?;
        let hash = sha256_hex(&token);
        let record = state
            .store
            .find_active_token_by_hash(&hash)
            .await?
            .ok_or_else(|| AppError::unauthorized("Invalid or revoked access token"))?;
        if state.config.auth_enabled && !state.config.is_email_allowed(&record.user_email) {
            return Err(AppError::forbidden("Account not allowed"));
        }
        let _ = state.store.touch_token_used(record.id).await;
        let is_admin = state.config.is_admin(&record.user_email);
        return Ok(Some(Principal {
            email: record.user_email.clone(),
            name: record.user_email,
            is_admin,
            source: AuthSource::Pat {
                scopes: record.scopes,
            },
        }));
    }

    // 2. Local dev bypass when auth is disabled
    if !state.config.auth_enabled {
        return Ok(Some(Principal {
            email: state.config.local_owner_email.clone(),
            name: "Local Dev".to_owned(),
            is_admin: true,
            source: AuthSource::LocalDev,
        }));
    }

    // 3. Browser session cookie
    let Some(raw_cookie) = extract_cookie(headers, SESSION_COOKIE_NAME) else {
        return Ok(None);
    };
    if raw_cookie.is_empty() {
        return Ok(None);
    }
    let sid = session_id_hash(&state.config.session_secret, &raw_cookie)?;
    let Some(session) = state.store.get_active_session(&sid).await? else {
        return Ok(None);
    };
    if !state.config.is_email_allowed(&session.user_email) {
        return Ok(None);
    }
    let is_admin = state.config.is_admin(&session.user_email);
    Ok(Some(Principal {
        email: session.user_email,
        name: session.user_name,
        is_admin,
        source: AuthSource::Session,
    }))
}

pub async fn require_principal(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Principal, AppError> {
    resolve_optional_principal(state, headers)
        .await?
        .ok_or_else(|| AppError::unauthorized("Authentication required"))
}

pub async fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<Principal, AppError> {
    let principal = require_principal(state, headers).await?;
    if !principal.is_admin || !principal.has_scope("admin") {
        return Err(AppError::forbidden("Admin privileges required"));
    }
    Ok(principal)
}

fn extract_pat_from_authorization(raw: &str) -> Option<String> {
    let (scheme, value) = raw.trim().split_once(' ')?;
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(value.to_owned());
    }
    if scheme.eq_ignore_ascii_case("basic") {
        let decoded = BASE64_STANDARD.decode(value).ok()?;
        let text = String::from_utf8(decoded).ok()?;
        let (user, pass) = text.split_once(':')?;
        if !pass.is_empty() {
            return Some(pass.to_owned());
        }
        if user.starts_with("pgit_") {
            return Some(user.to_owned());
        }
    }
    None
}

async fn cached_jwk(state: &AppState, kid: &str, grace: Duration) -> Option<Jwk> {
    state
        .auth
        .keys
        .lock()
        .await
        .as_ref()
        .filter(|c| c.expires + grace > Instant::now())
        .and_then(|c| c.jwks.find(kid))
        .cloned()
}

async fn fetch_signing_key(state: &AppState, kid: &str) -> Result<Jwk, AppError> {
    if let Some(k) = cached_jwk(state, kid, Duration::ZERO).await {
        return Ok(k);
    }
    let mut last_refresh = state.auth.last_refresh.lock().await;
    if let Some(k) = cached_jwk(state, kid, Duration::ZERO).await {
        return Ok(k);
    }
    if last_refresh.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
        return cached_jwk(state, kid, Duration::from_secs(3600))
            .await
            .ok_or_else(|| AppError::unauthorized("Unknown OIDC signing key"));
    }
    *last_refresh = Some(Instant::now());

    let fetched = state
        .http
        .get(&state.config.oidc_jwks_endpoint)
        .timeout(Duration::from_secs(15))
        .send()
        .await;

    let jwks = match fetched {
        Ok(resp) => match resp.error_for_status() {
            Ok(ok) => ok
                .json::<JwkSet>()
                .await
                .map_err(|_| AppError::unauthorized("Invalid OIDC JWKS payload"))?,
            Err(_) => {
                return cached_jwk(state, kid, Duration::from_secs(3600))
                    .await
                    .ok_or_else(|| AppError::unauthorized("OIDC JWKS unavailable"));
            }
        },
        Err(_) => {
            return cached_jwk(state, kid, Duration::from_secs(3600))
                .await
                .ok_or_else(|| AppError::unauthorized("OIDC JWKS unreachable"));
        }
    };

    let key = jwks.find(kid).cloned();
    *state.auth.keys.lock().await = Some(CachedKeys {
        jwks,
        expires: Instant::now() + Duration::from_secs(300),
    });
    key.ok_or_else(|| AppError::unauthorized("OIDC signing key not found"))
}

async fn verify_id_token(
    state: &AppState,
    token: &str,
    expected_nonce: &str,
) -> Result<(String, String, String), AppError> {
    if token.len() > 16_384 {
        return Err(AppError::unauthorized("ID token too large"));
    }
    let header = decode_header(token).map_err(|_| AppError::unauthorized("Invalid ID token"))?;
    if header.alg != Algorithm::RS256 {
        return Err(AppError::unauthorized("Unsupported ID token algorithm"));
    }
    let kid = header
        .kid
        .filter(|k| !k.is_empty() && k.len() <= 200)
        .ok_or_else(|| AppError::unauthorized("Missing ID token kid"))?;

    let jwk = fetch_signing_key(state, &kid).await?;
    if jwk
        .common
        .public_key_use
        .as_ref()
        .is_some_and(|u| *u != PublicKeyUse::Signature)
        || jwk
            .common
            .key_algorithm
            .is_some_and(|a| a != KeyAlgorithm::RS256)
        || jwk
            .common
            .key_operations
            .as_ref()
            .is_some_and(|ops| !ops.contains(&KeyOperations::Verify))
    {
        return Err(AppError::unauthorized("OIDC key not valid for RS256 signature"));
    }

    let key = DecodingKey::from_jwk(&jwk).map_err(|_| AppError::unauthorized("Invalid JWK"))?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.validate_nbf = true;
    validation.leeway = 30;
    validation.set_issuer(&[&state.config.oidc_issuer]);
    validation.set_audience(&[&state.config.oidc_client_id]);
    validation.set_required_spec_claims(&["sub", "iss", "aud", "exp", "iat"]);

    let claims = decode::<IdTokenClaims>(token, &key, &validation)
        .map_err(|_| AppError::unauthorized("ID token verification failed"))?
        .claims;

    let aud_ok = match &claims.aud {
        Audience::One(a) => a == &state.config.oidc_client_id,
        Audience::Many(list) => list.iter().any(|a| a == &state.config.oidc_client_id),
    };
    if !aud_ok || claims.sub.trim().is_empty() {
        return Err(AppError::unauthorized("Invalid ID token audience or subject"));
    }
    if claims.nonce.as_deref() != Some(expected_nonce) {
        return Err(AppError::unauthorized("OIDC nonce mismatch"));
    }

    let email = claims
        .email
        .or(claims.preferred_username)
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or_else(|| AppError::unauthorized("ID token missing email claim"))?;
    if !state.config.is_email_allowed(&email) {
        return Err(AppError::forbidden("This Passi account is not allowed"));
    }
    let name = claims
        .name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| email.clone());

    Ok((claims.sub, email, name))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/logout", post(logout))
        .route("/auth/slo", get(slo).post(slo))
        .route("/api/me", get(me))
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<MeResponse>, AppError> {
    let principal = resolve_optional_principal(&state, &headers)
        .await
        .unwrap_or_default();
    Ok(Json(MeResponse {
        authenticated: principal.is_some(),
        auth_enabled: state.config.auth_enabled,
        email: principal.as_ref().map(|p| p.email.clone()),
        name: principal.as_ref().map(|p| p.name.clone()),
        is_admin: principal.as_ref().is_some_and(|p| p.is_admin),
        default_owner: state.config.default_owner.clone(),
        public_url: state.config.public_url.clone(),
    }))
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LoginQuery>,
) -> Result<Response, AppError> {
    let return_url = safe_return_url(&query.return_url).to_owned();
    if !state.config.auth_enabled {
        return Ok(Redirect::to(&return_url).into_response());
    }

    let state_param = random_token_url()?;
    let verifier = random_token_url()?;
    let nonce = random_token_url()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    {
        let mut pending = state.auth.pending.lock().await;
        let now = Instant::now();
        pending.retain(|_, v| v.expires > now);
        if pending.len() > 1024 {
            return Err(AppError::bad_request("Too many pending login attempts"));
        }
        pending.insert(
            state_param.clone(),
            PendingLogin {
                verifier,
                nonce: nonce.clone(),
                return_url,
                expires: now + Duration::from_secs(600),
            },
        );
    }

    let enc = |v: &str| utf8_percent_encode(v, NON_ALPHANUMERIC).to_string();
    let mut url = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
        state.config.oidc_authorization_endpoint,
        enc(&state.config.oidc_client_id),
        enc(&state.config.oidc_redirect_uri),
        enc("openid profile email"),
        enc(&state_param),
        enc(&nonce),
        enc(&challenge),
    );
    let effective_prompt = query
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .or_else(|| {
            (extract_cookie(&headers, LOGGED_OUT_COOKIE_NAME).as_deref() == Some("1"))
                .then_some("login")
        });
    if let Some(prompt) = effective_prompt {
        url.push_str("&prompt=");
        url.push_str(&enc(prompt));
    }

    Ok(Redirect::temporary(&url).into_response())
}

async fn callback(
    State(state): State<AppState>,
    Query(query): Query<CallbackQuery>,
) -> Result<Response, AppError> {
    if !state.config.auth_enabled {
        return Ok(Redirect::to("/").into_response());
    }
    if let Some(err) = query.error {
        let desc = query.error_description.unwrap_or(err);
        return Err(AppError::unauthorized(format!("OIDC login failed: {desc}")));
    }
    let code = query
        .code
        .filter(|c| !c.is_empty())
        .ok_or_else(|| AppError::bad_request("Missing authorization code"))?;
    let state_param = query
        .state
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::bad_request("Missing OIDC state"))?;

    let pending = {
        let mut map = state.auth.pending.lock().await;
        map.remove(&state_param)
    }
    .filter(|p| p.expires > Instant::now())
    .ok_or_else(|| AppError::unauthorized("Expired or unknown OIDC login state"))?;

    let mut form = vec![
        ("grant_type", "authorization_code".to_owned()),
        ("code", code),
        ("redirect_uri", state.config.oidc_redirect_uri.clone()),
        ("client_id", state.config.oidc_client_id.clone()),
        ("code_verifier", pending.verifier),
    ];
    if !state.config.oidc_client_secret.is_empty() {
        form.push(("client_secret", state.config.oidc_client_secret.clone()));
    }

    let token_resp = state
        .http
        .post(&state.config.oidc_token_endpoint)
        .timeout(Duration::from_secs(15))
        .form(&form)
        .send()
        .await
        .map_err(|_| AppError::unauthorized("Failed to contact Passi OIDC token endpoint"))?
        .error_for_status()
        .map_err(|_| AppError::unauthorized("Passi OIDC token exchange rejected"))?
        .json::<TokenEndpointResponse>()
        .await
        .map_err(|_| AppError::unauthorized("Invalid token endpoint response"))?;

    let id_token = token_resp
        .id_token
        .filter(|t| !t.is_empty())
        .ok_or_else(|| AppError::unauthorized("OIDC response missing id_token"))?;

    let (sub, email, name) = verify_id_token(&state, &id_token, &pending.nonce).await?;

    let raw_session = random_token_url()?;
    let sid = session_id_hash(&state.config.session_secret, &raw_session)?;
    let now = Utc::now();
    let expires_at = now + ChronoDuration::seconds(state.config.session_max_age_secs);

    state
        .store
        .create_session(AuthSession {
            sid,
            user_sub: sub,
            user_email: email,
            user_name: name,
            expires_at,
            revoked: false,
            created_at: now,
        })
        .await?;

    let cookie = build_session_cookie(
        &raw_session,
        state.config.session_max_age_secs,
        state.config.is_https(),
    );
    let mut response = Redirect::to(&pending.return_url).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, val);
    }
    if let Ok(val) = HeaderValue::from_str(&clear_logged_out_cookie(state.config.is_https())) {
        response.headers_mut().append(header::SET_COOKIE, val);
    }
    Ok(response)
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, AppError> {
    if let Some(principal) = resolve_optional_principal(&state, &headers).await? {
        verify_csrf(&state, &headers, &principal)?;
    }
    revoke_cookie_session(&state, &headers).await;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(val) = HeaderValue::from_str(&clear_session_cookie(state.config.is_https())) {
        response.headers_mut().append(header::SET_COOKIE, val);
    }
    if let Ok(val) = HeaderValue::from_str(&build_logged_out_cookie(state.config.is_https())) {
        response.headers_mut().append(header::SET_COOKIE, val);
    }
    Ok(response)
}

async fn slo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SloQuery>,
) -> Response {
    revoke_cookie_session(&state, &headers).await;
    let return_url = safe_return_url(&query.return_url);
    let mut response = Redirect::to(return_url).into_response();
    if let Ok(val) = HeaderValue::from_str(&clear_session_cookie(state.config.is_https())) {
        response.headers_mut().append(header::SET_COOKIE, val);
    }
    if let Ok(val) = HeaderValue::from_str(&build_logged_out_cookie(state.config.is_https())) {
        response.headers_mut().append(header::SET_COOKIE, val);
    }
    response
}

async fn revoke_cookie_session(state: &AppState, headers: &HeaderMap) {
    if let Some(raw_cookie) = extract_cookie(headers, SESSION_COOKIE_NAME)
        && let Ok(sid) = session_id_hash(&state.config.session_secret, &raw_cookie)
    {
        let _ = state.store.revoke_session(&sid).await;
    }
}
