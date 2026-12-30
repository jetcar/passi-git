use crate::{
    AppState,
    auth::{require_admin, verify_csrf},
    error::AppError,
    git_ops, mirror_worker,
    store::{NewRepo, RepoMode, UpdateRepo, Visibility},
};
use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Deserialize)]
pub struct GitHubImportRequest {
    #[serde(default)]
    pub github_token: Option<String>,
    #[serde(default = "default_true")]
    pub include_private: bool,
    #[serde(default)]
    pub include_forks: bool,
    #[serde(default)]
    pub include_orgs: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub target_owner: Option<String>,
    #[serde(default = "default_true")]
    pub sync_now: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize, Debug, Clone)]
struct GitHubOwner {
    login: String,
}

#[derive(Deserialize, Debug, Clone)]
struct GitHubRepoItem {
    name: String,
    full_name: String,
    #[serde(default)]
    description: Option<String>,
    private: bool,
    #[serde(default)]
    fork: bool,
    #[serde(default)]
    archived: bool,
    clone_url: String,
    #[serde(default = "default_main")]
    default_branch: String,
    owner: GitHubOwner,
}

fn default_main() -> String {
    "main".to_owned()
}

#[derive(Serialize)]
pub struct DiscoveredRepo {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub visibility: Visibility,
    pub description: String,
    pub default_branch: String,
    pub fork: bool,
    pub archived: bool,
    pub clone_url: String,
    pub existing_mode: Option<RepoMode>,
}

#[derive(Serialize)]
pub struct ImportItemResult {
    pub owner: String,
    pub name: String,
    pub status: String, // "imported" | "updated" | "skipped_native" | "error"
    pub error: Option<String>,
}

#[derive(Serialize)]
pub struct GitHubImportResponse {
    pub dry_run: bool,
    pub discovered_count: usize,
    pub discovered: Vec<DiscoveredRepo>,
    pub imported: usize,
    pub updated: usize,
    pub skipped_native: usize,
    pub errors: usize,
    pub results: Vec<ImportItemResult>,
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/import/github", post(import_from_github))
}

async fn fetch_github_repos(
    state: &AppState,
    token: &str,
    include_orgs: bool,
) -> Result<Vec<GitHubRepoItem>, AppError> {
    let affiliation = if include_orgs {
        "owner,organization_member"
    } else {
        "owner"
    };
    let mut all = Vec::new();
    let mut page = 1u32;

    loop {
        let url = format!(
            "{}/user/repos?affiliation={affiliation}&per_page=100&page={page}&sort=full_name",
            state.config.github_api_base
        );
        let resp = state
            .http
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "passi-git/0.1")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| AppError::unprocessable(format!("Failed to reach GitHub API: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::unprocessable(format!(
                "GitHub API returned {status}: {}",
                text.chars().take(300).collect::<String>()
            )));
        }

        let batch: Vec<GitHubRepoItem> = resp
            .json()
            .await
            .map_err(|e| AppError::unprocessable(format!("Invalid GitHub API response: {e}")))?;
        let count = batch.len();
        all.extend(batch);
        if count < 100 || page >= 50 {
            break;
        }
        page += 1;
    }

    Ok(all)
}

async fn import_from_github(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<GitHubImportRequest>,
) -> Result<Json<GitHubImportResponse>, AppError> {
    let principal = require_admin(&state, &headers).await?;
    verify_csrf(&state, &headers, &principal)?;

    let token = req
        .github_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .or(state.config.github_token.as_deref())
        .ok_or_else(|| {
            AppError::bad_request(
                "GitHub token is required (provide github_token or configure PASSI_GIT_GITHUB_TOKEN)",
            )
        })?
        .to_owned();

    let target_owner_override = match req.target_owner.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(o) => Some(git_ops::validate_owner(o)?),
        None => None,
    };

    let raw_repos = fetch_github_repos(&state, &token, req.include_orgs).await?;
    let mut discovered = Vec::new();

    for item in raw_repos {
        if item.private && !req.include_private {
            continue;
        }
        if item.fork && !req.include_forks {
            continue;
        }
        let owner = target_owner_override
            .clone()
            .unwrap_or_else(|| item.owner.login.clone());
        let Ok(owner) = git_ops::validate_owner(&owner) else {
            continue;
        };
        let Ok(name) = git_ops::validate_repo_name(&item.name) else {
            continue;
        };
        let existing = state.store.get_repo_by_slug(&owner, &name).await?;
        discovered.push(DiscoveredRepo {
            owner,
            name,
            full_name: item.full_name,
            visibility: if item.private {
                Visibility::Private
            } else {
                Visibility::Public
            },
            description: item.description.unwrap_or_default(),
            default_branch: if item.default_branch.trim().is_empty() {
                "main".to_owned()
            } else {
                item.default_branch
            },
            fork: item.fork,
            archived: item.archived,
            clone_url: item.clone_url,
            existing_mode: existing.map(|r| r.mode),
        });
    }

    let discovered_count = discovered.len();
    if req.dry_run {
        return Ok(Json(GitHubImportResponse {
            dry_run: true,
            discovered_count,
            discovered,
            imported: 0,
            updated: 0,
            skipped_native: 0,
            errors: 0,
            results: Vec::new(),
        }));
    }

    let sem = Arc::new(Semaphore::new(3));
    let mut handles = Vec::with_capacity(discovered.len());

    for item in &discovered {
        let state = state.clone();
        let sem = Arc::clone(&sem);
        let owner = item.owner.clone();
        let name = item.name.clone();
        let visibility = item.visibility;
        let description = item.description.clone();
        let default_branch = item.default_branch.clone();
        let clone_url = item.clone_url.clone();
        let owner_email = principal.email.clone();
        let sync_now = req.sync_now;
        let token = token.clone();

        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            let existing = match state.store.get_repo_by_slug(&owner, &name).await {
                Ok(e) => e,
                Err(err) => {
                    return ImportItemResult {
                        owner,
                        name,
                        status: "error".to_owned(),
                        error: Some(format!("{err:?}")),
                    };
                }
            };

            let (repo, initial_status) = match existing {
                Some(r) if r.mode == RepoMode::Native => {
                    return ImportItemResult {
                        owner,
                        name,
                        status: "skipped_native".to_owned(),
                        error: None,
                    };
                }
                Some(r) => match state
                    .store
                    .update_repo(
                        r.id,
                        UpdateRepo {
                            description: Some(description),
                            visibility: Some(visibility),
                            default_branch: Some(default_branch),
                            mirror_enabled: Some(true),
                            mirror_interval_secs: None,
                        },
                    )
                    .await
                {
                    Ok(updated) => (updated, "updated"),
                    Err(err) => {
                        return ImportItemResult {
                            owner,
                            name,
                            status: "error".to_owned(),
                            error: Some(format!("{err:?}")),
                        };
                    }
                },
                None => match state
                    .store
                    .create_repo(NewRepo {
                        owner: owner.clone(),
                        name: name.clone(),
                        description,
                        visibility,
                        mode: RepoMode::Mirror,
                        default_branch,
                        mirror_url: Some(clone_url),
                        mirror_enabled: true,
                        mirror_interval_secs: state.config.default_mirror_interval_secs,
                        owner_email,
                    })
                    .await
                {
                    Ok(created) => (created, "imported"),
                    Err(err) => {
                        return ImportItemResult {
                            owner,
                            name,
                            status: "error".to_owned(),
                            error: Some(format!("{err:?}")),
                        };
                    }
                },
            };

            if sync_now
                && let Err(err) = mirror_worker::sync_repository(&state, &repo, Some(&token)).await
            {
                return ImportItemResult {
                    owner,
                    name,
                    status: "error".to_owned(),
                    error: Some(format!("{err:?}")),
                };
            }

            ImportItemResult {
                owner,
                name,
                status: initial_status.to_owned(),
                error: None,
            }
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    let (mut imported, mut updated, mut skipped_native, mut errors) = (0, 0, 0, 0);
    for handle in handles {
        match handle.await {
            Ok(res) => {
                match res.status.as_str() {
                    "imported" => imported += 1,
                    "updated" => updated += 1,
                    "skipped_native" => skipped_native += 1,
                    _ => errors += 1,
                }
                results.push(res);
            }
            Err(_) => errors += 1,
        }
    }

    Ok(Json(GitHubImportResponse {
        dry_run: false,
        discovered_count,
        discovered,
        imported,
        updated,
        skipped_native,
        errors,
        results,
    }))
}
