use crate::{
    AppState,
    error::AppError,
    git_ops,
    store::{RepoMode, Repository},
};
use chrono::Utc;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(Clone, Default)]
pub struct SyncLocks {
    inner: Arc<Mutex<HashMap<Uuid, Arc<Mutex<()>>>>>,
}

impl SyncLocks {
    pub async fn lock_for(&self, repo_id: Uuid) -> Arc<Mutex<()>> {
        let mut map = self.inner.lock().await;
        Arc::clone(map.entry(repo_id).or_insert_with(|| Arc::new(Mutex::new(()))))
    }
}

pub async fn sync_repository(
    state: &AppState,
    repo: &Repository,
    token_override: Option<&str>,
) -> Result<Repository, AppError> {
    if repo.mode != RepoMode::Mirror {
        return Err(AppError::conflict(
            "Repository is in native mode and is no longer a GitHub mirror",
        ));
    }
    let clean_url = repo
        .mirror_url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| AppError::bad_request("Repository has no mirror_url configured"))?;

    let repo_lock = state.sync_locks.lock_for(repo.id).await;
    let _guard = repo_lock.lock().await;

    let started_at = Utc::now();
    let repo_path = git_ops::repo_disk_path(&state.config.data_dir, &repo.owner, &repo.name)?;
    let effective_url = state.config.rewrite_github_git_url(clean_url);
    let token = token_override.or(state.config.github_token.as_deref());

    match git_ops::setup_and_fetch_mirror(
        &state.config.git_bin,
        &repo_path,
        clean_url,
        &effective_url,
        token,
        &repo.default_branch,
    )
    .await
    {
        Ok(detected_branch) => {
            state
                .store
                .record_sync_result(
                    repo.id,
                    started_at,
                    "ok",
                    None,
                    detected_branch.as_deref(),
                )
                .await
        }
        Err(err) => {
            let msg = match &err {
                AppError::Unprocessable(m)
                | AppError::BadRequest(m)
                | AppError::Internal(m)
                | AppError::Forbidden(m)
                | AppError::Unauthorized(m)
                | AppError::UnauthorizedBasic(m)
                | AppError::NotFound(m)
                | AppError::Conflict(m) => m.clone(),
            };
            let _ = state
                .store
                .record_sync_result(repo.id, started_at, "error", Some(&msg), None)
                .await;
            Err(err)
        }
    }
}

pub fn spawn_background_worker(state: AppState) {
    let poll_secs = state.config.mirror_poll_secs;
    if poll_secs == 0 {
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(poll_secs));
        // Skip immediate tick so startup stays snappy
        interval.tick().await;
        loop {
            interval.tick().await;
            match state.store.list_due_mirrors().await {
                Ok(due) => {
                    for repo in due {
                        if let Err(err) = sync_repository(&state, &repo, None).await {
                            eprintln!(
                                "[passi-git] mirror sync failed for {}/{}: {:?}",
                                repo.owner, repo.name, err
                            );
                        }
                    }
                }
                Err(err) => {
                    eprintln!("[passi-git] failed to list due mirrors: {:?}", err);
                }
            }
        }
    });
}
