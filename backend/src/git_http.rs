use crate::{
    AppState,
    auth::{Principal, resolve_optional_principal},
    error::AppError,
    git_ops,
    store::{RepoMode, Repository, Visibility},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::{io::Read, process::Stdio};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct PushEvent {
    pub repo_id: Uuid,
    pub owner: String,
    pub name: String,
    pub pusher_email: String,
}

/// Extension seam for Phase 3 (CI/CD pipeline trigger) and Phase 4 (vulnerability scanning).
fn emit_push_event(event: PushEvent) {
    eprintln!(
        "[passi-git] push event: repo={}/{} id={} pusher={}",
        event.owner, event.name, event.repo_id, event.pusher_email
    );
}

#[derive(Deserialize)]
struct InfoRefsQuery {
    service: Option<String>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        // Reserve OCI Container Registry v2 namespace (Phase 2)
        .route("/v2", any(oci_v2_placeholder))
        .route("/v2/", any(oci_v2_placeholder))
        .route("/v2/{*rest}", any(oci_v2_placeholder))
        // Git Smart HTTP endpoints (both /{owner}/{repo}.git/... and /{owner}/{repo}/...)
        .route("/{owner}/{repo_seg}/info/refs", get(info_refs))
        .route(
            "/{owner}/{repo_seg}/git-upload-pack",
            post(git_upload_pack).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/{owner}/{repo_seg}/git-receive-pack",
            post(git_receive_pack).layer(DefaultBodyLimit::disable()),
        )
}

async fn oci_v2_placeholder() -> Response {
    let mut resp = (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "errors": [{
                "code": "UNSUPPORTED",
                "message": "OCI Container Registry is reserved for Phase 2"
            }]
        })),
    )
        .into_response();
    resp.headers_mut().insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static("registry/2.0"),
    );
    resp
}

fn can_read_repo(repo: &Repository, principal: Option<&Principal>) -> bool {
    match repo.visibility {
        Visibility::Public => true,
        Visibility::Private => principal.is_some_and(|p| {
            p.has_scope("read")
                && (p.is_admin || p.email.eq_ignore_ascii_case(&repo.owner_email))
        }),
    }
}

fn can_write_repo(repo: &Repository, principal: Option<&Principal>) -> bool {
    principal.is_some_and(|p| {
        p.has_scope("write") && (p.is_admin || p.email.eq_ignore_ascii_case(&repo.owner_email))
    })
}

async fn authorize_git_access(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_seg: &str,
    is_write: bool,
) -> Result<(Repository, Option<Principal>), AppError> {
    let owner = git_ops::validate_owner(owner)?;
    let repo_name = git_ops::validate_repo_name(repo_seg)?;

    let principal = match resolve_optional_principal(state, headers).await {
        Ok(p) => p,
        Err(_) => {
            return Err(AppError::unauthorized_basic(
                "Invalid Passi Git credentials",
            ));
        }
    };

    let Some(repo) = state.store.get_repo_by_slug(&owner, &repo_name).await? else {
        // For unauthenticated requests, prompt for credentials instead of leaking private repo existence
        if principal.is_none() {
            return Err(AppError::unauthorized_basic("Authentication required"));
        }
        return Err(AppError::not_found("Repository not found"));
    };

    if is_write {
        if principal.is_none() {
            return Err(AppError::unauthorized_basic(
                "Authentication required to push",
            ));
        }
        if !can_write_repo(&repo, principal.as_ref()) {
            return Err(AppError::forbidden(
                "Insufficient permissions to push to this repository",
            ));
        }
        if repo.mode == RepoMode::Mirror {
            return Err(AppError::forbidden(
                "Repository is a read-only GitHub mirror. Promote it to native mode in the web UI before pushing.",
            ));
        }
    } else if !can_read_repo(&repo, principal.as_ref()) {
        if principal.is_none() {
            return Err(AppError::unauthorized_basic(
                "Authentication required to access private repository",
            ));
        }
        return Err(AppError::forbidden(
            "Insufficient permissions to read this repository",
        ));
    }

    Ok((repo, principal))
}

fn pkt_line(data: &str) -> Vec<u8> {
    let len = data.len() + 4;
    let mut out = format!("{len:04x}").into_bytes();
    out.extend_from_slice(data.as_bytes());
    out
}

async fn info_refs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_seg)): Path<(String, String)>,
    Query(query): Query<InfoRefsQuery>,
) -> Result<Response, AppError> {
    let service = query
        .service
        .as_deref()
        .ok_or_else(|| AppError::bad_request("Missing git service parameter"))?;
    let (subcmd, is_write) = match service {
        "git-upload-pack" => ("upload-pack", false),
        "git-receive-pack" => ("receive-pack", true),
        _ => return Err(AppError::bad_request("Unsupported git service")),
    };

    let (repo, _principal) =
        authorize_git_access(&state, &headers, &owner, &repo_seg, is_write).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    if !repo_path.exists() {
        git_ops::init_bare_repo(&state.config.git_bin, &repo_path, &repo.default_branch).await?;
    }

    let mut cmd = Command::new(&state.config.git_bin);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(proto) = headers.get("git-protocol").and_then(|v| v.to_str().ok()) {
        cmd.env("GIT_PROTOCOL", proto);
    }
    let output = cmd
        .arg(subcmd)
        .arg("--stateless-rpc")
        .arg("--advertise-refs")
        .arg(&repo_path)
        .output()
        .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::internal(format!(
            "git {subcmd} --advertise-refs failed: {stderr}"
        )));
    }

    let mut body = pkt_line(&format!("# service={service}\n"));
    body.extend_from_slice(b"0000");
    body.extend_from_slice(&output.stdout);

    let content_type = format!("application/x-{service}-advertisement");
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type).map_err(|_| AppError::internal("bad content-type"))?,
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(resp)
}

async fn git_upload_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_seg)): Path<(String, String)>,
    body: Body,
) -> Result<Response, AppError> {
    handle_rpc(&state, &headers, &owner, &repo_seg, body, false).await
}

async fn git_receive_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_seg)): Path<(String, String)>,
    body: Body,
) -> Result<Response, AppError> {
    handle_rpc(&state, &headers, &owner, &repo_seg, body, true).await
}

async fn handle_rpc(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_seg: &str,
    body: Body,
    is_write: bool,
) -> Result<Response, AppError> {
    let (service, subcmd) = if is_write {
        ("git-receive-pack", "receive-pack")
    } else {
        ("git-upload-pack", "upload-pack")
    };

    let (repo, principal) =
        authorize_git_access(state, headers, owner, repo_seg, is_write).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    if !repo_path.exists() {
        git_ops::init_bare_repo(&state.config.git_bin, &repo_path, &repo.default_branch).await?;
    }

    let is_gzip = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("gzip"));

    let mut cmd = Command::new(&state.config.git_bin);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(proto) = headers.get("git-protocol").and_then(|v| v.to_str().ok()) {
        cmd.env("GIT_PROTOCOL", proto);
    }
    cmd.arg(subcmd)
        .arg("--stateless-rpc")
        .arg(&repo_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| AppError::internal("failed to open git stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::internal("failed to open git stdout"))?;

    if is_gzip {
        // Buffer compressed request and gunzip before writing to git stdin
        let mut compressed = Vec::new();
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| AppError::bad_request(format!("body read error: {e}")))?;
            compressed.extend_from_slice(&bytes);
        }
        let decompressed = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, std::io::Error> {
            let mut decoder = GzDecoder::new(&compressed[..]);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out)?;
            Ok(out)
        })
        .await
        .map_err(|_| AppError::internal("gzip task failed"))?
        .map_err(|_| AppError::bad_request("Invalid gzip request body"))?;
        stdin.write_all(&decompressed).await?;
        let _ = stdin.shutdown().await;
        drop(stdin);
    } else {
        // Stream body chunks directly into child stdin concurrently while streaming stdout
        tokio::spawn(async move {
            let mut stream = body.into_data_stream();
            while let Some(Ok(chunk)) = stream.next().await {
                if stdin.write_all(&chunk).await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });
    }

    if is_write {
        // For receive-pack, wait for git process completion so we can run post-push hooks reliably
        let mut out_bytes = Vec::new();
        let mut reader = stdout;
        tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut out_bytes).await?;
        let status = child.wait().await?;
        if status.success() {
            let detected =
                git_ops::detect_default_branch(&state.config.git_bin, &repo_path).await.ok().flatten();
            let _ = state
                .store
                .touch_repo_pushed(repo.id, detected.as_deref())
                .await;
            emit_push_event(PushEvent {
                repo_id: repo.id,
                owner: repo.owner,
                name: repo.name,
                pusher_email: principal.map(|p| p.email).unwrap_or_default(),
            });
        }
        let content_type = format!("application/x-{service}-result");
        let mut resp = (StatusCode::OK, out_bytes).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_str(&content_type)
                .map_err(|_| AppError::internal("bad content-type"))?,
        );
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return Ok(resp);
    }

    // For upload-pack, stream stdout directly back to client and reap child in background
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    let stream = ReaderStream::new(stdout);
    let content_type = format!("application/x-{service}-result");
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(stream))
        .map_err(|_| AppError::internal("failed to build streaming response"))?;
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(resp)
}
