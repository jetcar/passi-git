use crate::AppState;
use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::path::{Component, Path, PathBuf};

fn content_type_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn safe_join(root: &Path, req_path: &str) -> Option<PathBuf> {
    let trimmed = req_path.trim_start_matches('/');
    let mut target = root.to_path_buf();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => target.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(target)
}

pub async fn fallback_handler(State(state): State<AppState>, req: Request) -> Response {
    let path = req.uri().path();
    // Never serve SPA HTML for API, auth, OCI registry, or .git paths
    if path.starts_with("/api/")
        || path == "/api"
        || path.starts_with("/auth/")
        || path == "/auth"
        || path.starts_with("/v2/")
        || path == "/v2"
        || path.contains(".git/")
        || path.ends_with(".git")
    {
        return StatusCode::NOT_FOUND.into_response();
    }

    let Some(root) = &state.config.wwwroot else {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "Passi Git API is running (web UI not configured)",
        )
            .into_response();
    };

    if !root.exists() {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "Passi Git API is running (build web UI with `npm run build` in web/)",
        )
            .into_response();
    }

    if path != "/"
        && let Some(candidate) = safe_join(root, path)
        && candidate.is_file()
        && let Ok(bytes) = tokio::fs::read(&candidate).await
    {
        let mime = content_type_for(&candidate);
        let mut resp = (StatusCode::OK, bytes).into_response();
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        if path.starts_with("/assets/") {
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
        }
        return resp;
    }

    // SPA fallback to index.html
    let index = root.join("index.html");
    match tokio::fs::read(&index).await {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
