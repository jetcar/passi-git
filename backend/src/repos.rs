use crate::{
    AppState,
    auth::{Principal, require_principal, resolve_optional_principal, verify_csrf},
    error::AppError,
    git_ops, mirror_worker,
    store::{MirrorSyncLog, NewRepo, RepoFilter, RepoMode, Repository, UpdateRepo, Visibility},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Default)]
struct ListReposQuery {
    q: Option<String>,
    visibility: Option<String>,
    mode: Option<String>,
}

#[derive(Deserialize)]
struct CreateRepoRequest {
    owner: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_private")]
    visibility: Visibility,
    #[serde(default = "default_branch")]
    default_branch: String,
}

fn default_private() -> Visibility {
    Visibility::Private
}

fn default_branch() -> String {
    "main".to_owned()
}

#[derive(Deserialize)]
struct UpdateRepoRequest {
    description: Option<String>,
    visibility: Option<Visibility>,
    default_branch: Option<String>,
    mirror_enabled: Option<bool>,
    mirror_interval_secs: Option<i32>,
}

#[derive(Deserialize, Default)]
struct TreeQuery {
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize)]
struct BlobQuery {
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    path: String,
}

#[derive(Deserialize, Default)]
struct CommitsQuery {
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    limit: Option<usize>,
    skip: Option<usize>,
}

#[derive(Serialize)]
struct RepoView {
    #[serde(flatten)]
    repo: Repository,
    clone_url: String,
    can_manage: bool,
}

#[derive(Serialize)]
struct RepoDetailResponse {
    #[serde(flatten)]
    view: RepoView,
    sync_logs: Vec<MirrorSyncLog>,
}

#[derive(Serialize)]
struct TreeResponse {
    git_ref: String,
    path: String,
    entries: Vec<git_ops::TreeEntry>,
    readme: Option<git_ops::BlobContent>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/repos", get(list_repos).post(create_repo))
        .route(
            "/api/repos/{owner}/{name}",
            get(get_repo).patch(update_repo).delete(delete_repo),
        )
        .route("/api/repos/{owner}/{name}/sync", post(sync_repo))
        .route("/api/repos/{owner}/{name}/promote", post(promote_repo))
        .route("/api/repos/{owner}/{name}/refs", get(get_refs))
        .route("/api/repos/{owner}/{name}/tree", get(get_tree))
        .route("/api/repos/{owner}/{name}/blob", get(get_blob))
        .route("/api/repos/{owner}/{name}/commits", get(get_commits))
        .route("/api/repos/{owner}/{name}/commits/{sha}", get(get_commit))
}

fn can_read(repo: &Repository, principal: Option<&Principal>) -> bool {
    match repo.visibility {
        Visibility::Public => true,
        Visibility::Private => principal.is_some_and(|p| {
            p.has_scope("read") && (p.is_admin || p.email.eq_ignore_ascii_case(&repo.owner_email))
        }),
    }
}

fn can_manage(repo: &Repository, principal: Option<&Principal>) -> bool {
    principal.is_some_and(|p| {
        p.has_scope("write") && (p.is_admin || p.email.eq_ignore_ascii_case(&repo.owner_email))
    })
}

fn to_view(state: &AppState, repo: Repository, principal: Option<&Principal>) -> RepoView {
    let clone_url = format!("{}/{}/{}.git", state.config.public_url, repo.owner, repo.name);
    let manageable = can_manage(&repo, principal);
    RepoView {
        repo,
        clone_url,
        can_manage: manageable,
    }
}

async fn load_readable_repo(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    name: &str,
) -> Result<(Repository, Option<Principal>), AppError> {
    let owner = git_ops::validate_owner(owner)?;
    let name = git_ops::validate_repo_name(name)?;
    let principal = resolve_optional_principal(state, headers).await?;
    let Some(repo) = state.store.get_repo_by_slug(&owner, &name).await? else {
        return Err(AppError::not_found("Repository not found"));
    };
    if !can_read(&repo, principal.as_ref()) {
        if principal.is_none() {
            return Err(AppError::unauthorized("Authentication required"));
        }
        return Err(AppError::forbidden("Access denied"));
    }
    Ok((repo, principal))
}

async fn load_manageable_repo(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    name: &str,
) -> Result<(Repository, Principal), AppError> {
    let owner = git_ops::validate_owner(owner)?;
    let name = git_ops::validate_repo_name(name)?;
    let principal = require_principal(state, headers).await?;
    verify_csrf(state, headers, &principal)?;
    let Some(repo) = state.store.get_repo_by_slug(&owner, &name).await? else {
        return Err(AppError::not_found("Repository not found"));
    };
    if !can_manage(&repo, Some(&principal)) {
        return Err(AppError::forbidden("Insufficient permissions"));
    }
    Ok((repo, principal))
}

async fn list_repos(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListReposQuery>,
) -> Result<Json<Vec<RepoView>>, AppError> {
    let principal = resolve_optional_principal(&state, &headers).await?;
    let filter = RepoFilter {
        query: query.q,
        visibility: query.visibility.as_deref().and_then(Visibility::parse),
        mode: query.mode.as_deref().and_then(RepoMode::parse),
    };
    let repos = state
        .store
        .list_repos(
            principal.as_ref().map(|p| p.email.as_str()),
            principal.as_ref().is_some_and(|p| p.is_admin),
            &filter,
        )
        .await?;
    let views = repos
        .into_iter()
        .map(|r| to_view(&state, r, principal.as_ref()))
        .collect();
    Ok(Json(views))
}

async fn create_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateRepoRequest>,
) -> Result<(StatusCode, Json<RepoView>), AppError> {
    let principal = require_principal(&state, &headers).await?;
    verify_csrf(&state, &headers, &principal)?;
    if !principal.has_scope("write") {
        return Err(AppError::forbidden("Write scope required to create repositories"));
    }

    let owner_raw = req
        .owner
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&state.config.default_owner);
    let owner = git_ops::validate_owner(owner_raw)?;
    let name = git_ops::validate_repo_name(&req.name)?;
    let default_branch = git_ops::validate_git_ref(&req.default_branch)?.to_owned();

    let repo = state
        .store
        .create_repo(NewRepo {
            owner: owner.clone(),
            name: name.clone(),
            description: req.description.trim().to_owned(),
            visibility: req.visibility,
            mode: RepoMode::Native,
            default_branch: default_branch.clone(),
            mirror_url: None,
            mirror_enabled: false,
            mirror_interval_secs: state.config.default_mirror_interval_secs,
            owner_email: principal.email.clone(),
        })
        .await?;

    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    if let Err(err) = git_ops::init_bare_repo(&state.config.git_bin, &repo_path, &default_branch).await {
        let _ = state.store.delete_repo(repo.id).await;
        return Err(err);
    }

    Ok((StatusCode::CREATED, Json(to_view(&state, repo, Some(&principal)))))
}

async fn get_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<RepoDetailResponse>, AppError> {
    let (repo, principal) = load_readable_repo(&state, &headers, &owner, &name).await?;
    let sync_logs = state.store.list_sync_logs(repo.id, 10).await?;
    let view = to_view(&state, repo, principal.as_ref());
    Ok(Json(RepoDetailResponse { view, sync_logs }))
}

async fn update_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Json(req): Json<UpdateRepoRequest>,
) -> Result<Json<RepoView>, AppError> {
    let (repo, principal) = load_manageable_repo(&state, &headers, &owner, &name).await?;
    if let Some(interval) = req.mirror_interval_secs
        && !(60..=86_400 * 30).contains(&interval)
    {
        return Err(AppError::bad_request(
            "mirror_interval_secs must be between 60 and 2592000",
        ));
    }
    let default_branch = match req.default_branch {
        Some(b) => Some(git_ops::validate_git_ref(&b)?.to_owned()),
        None => None,
    };
    let mirror_enabled = if repo.mode == RepoMode::Native {
        Some(false)
    } else {
        req.mirror_enabled
    };
    let updated = state
        .store
        .update_repo(
            repo.id,
            UpdateRepo {
                description: req.description.map(|d| d.trim().to_owned()),
                visibility: req.visibility,
                default_branch,
                mirror_enabled,
                mirror_interval_secs: req.mirror_interval_secs,
            },
        )
        .await?;
    Ok(Json(to_view(&state, updated, Some(&principal))))
}

async fn delete_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let (repo, _principal) = load_manageable_repo(&state, &headers, &owner, &name).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    state.store.delete_repo(repo.id).await?;
    let _ = git_ops::delete_repo_dir(&repo_path).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn sync_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<RepoView>, AppError> {
    let (repo, principal) = load_manageable_repo(&state, &headers, &owner, &name).await?;
    let updated = mirror_worker::sync_repository(&state, &repo, None).await?;
    Ok(Json(to_view(&state, updated, Some(&principal))))
}

async fn promote_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<RepoView>, AppError> {
    let (repo, principal) = load_manageable_repo(&state, &headers, &owner, &name).await?;
    let lock = state.sync_locks.lock_for(repo.id).await;
    let _guard = lock.lock().await;

    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    git_ops::promote_mirror_to_native(&state.config.git_bin, &repo_path).await?;
    let updated = state.store.promote_to_native(repo.id).await?;
    Ok(Json(to_view(&state, updated, Some(&principal))))
}

async fn get_refs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<Vec<git_ops::RefInfo>>, AppError> {
    let (repo, _) = load_readable_repo(&state, &headers, &owner, &name).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    let refs = git_ops::list_refs(&state.config.git_bin, &repo_path).await?;
    Ok(Json(refs))
}

async fn get_tree(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(query): Query<TreeQuery>,
) -> Result<Json<TreeResponse>, AppError> {
    let (repo, _) = load_readable_repo(&state, &headers, &owner, &name).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    let git_ref = query
        .git_ref
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| repo.default_branch.clone());
    let path = query.path.unwrap_or_default();
    let entries = git_ops::list_tree(&state.config.git_bin, &repo_path, &git_ref, &path).await?;

    let readme = if path.trim().is_empty() {
        let readme_entry = entries.iter().find(|e| {
            e.kind == "blob"
                && matches!(
                    e.name.to_ascii_lowercase().as_str(),
                    "readme.md" | "readme" | "readme.txt"
                )
        });
        if let Some(entry) = readme_entry {
            git_ops::read_blob(&state.config.git_bin, &repo_path, &git_ref, &entry.path)
                .await
                .ok()
        } else {
            None
        }
    } else {
        None
    };

    Ok(Json(TreeResponse {
        git_ref,
        path,
        entries,
        readme,
    }))
}

async fn get_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(query): Query<BlobQuery>,
) -> Result<Json<git_ops::BlobContent>, AppError> {
    let (repo, _) = load_readable_repo(&state, &headers, &owner, &name).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    let git_ref = query
        .git_ref
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| repo.default_branch.clone());
    let blob = git_ops::read_blob(&state.config.git_bin, &repo_path, &git_ref, &query.path).await?;
    Ok(Json(blob))
}

async fn get_commits(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(query): Query<CommitsQuery>,
) -> Result<Json<Vec<git_ops::CommitSummary>>, AppError> {
    let (repo, _) = load_readable_repo(&state, &headers, &owner, &name).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    let git_ref = query
        .git_ref
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| repo.default_branch.clone());
    let commits = git_ops::list_commits(
        &state.config.git_bin,
        &repo_path,
        &git_ref,
        query.limit.unwrap_or(30),
        query.skip.unwrap_or(0),
    )
    .await?;
    Ok(Json(commits))
}

async fn get_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name, sha)): Path<(String, String, String)>,
) -> Result<Json<git_ops::CommitDetail>, AppError> {
    let (repo, _) = load_readable_repo(&state, &headers, &owner, &name).await?;
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    let detail = git_ops::show_commit(&state.config.git_bin, &repo_path, &sha).await?;
    Ok(Json(detail))
}
