use crate::{db::PgPool, error::AppError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Private,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "public" => Some(Self::Public),
            "private" => Some(Self::Private),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepoMode {
    Mirror,
    Native,
}

impl RepoMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mirror => "mirror",
            Self::Native => "native",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mirror" => Some(Self::Mirror),
            "native" => Some(Self::Native),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Repository {
    pub id: Uuid,
    pub owner: String,
    pub name: String,
    pub description: String,
    pub visibility: Visibility,
    pub mode: RepoMode,
    pub default_branch: String,
    pub mirror_url: Option<String>,
    pub mirror_enabled: bool,
    pub mirror_interval_secs: i32,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub last_sync_status: Option<String>,
    pub last_sync_error: Option<String>,
    pub owner_email: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct NewRepo {
    pub owner: String,
    pub name: String,
    pub description: String,
    pub visibility: Visibility,
    pub mode: RepoMode,
    pub default_branch: String,
    pub mirror_url: Option<String>,
    pub mirror_enabled: bool,
    pub mirror_interval_secs: i32,
    pub owner_email: String,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateRepo {
    pub description: Option<String>,
    pub visibility: Option<Visibility>,
    pub default_branch: Option<String>,
    pub mirror_enabled: Option<bool>,
    pub mirror_interval_secs: Option<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct RepoFilter {
    pub query: Option<String>,
    pub visibility: Option<Visibility>,
    pub mode: Option<RepoMode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthSession {
    pub sid: String,
    pub user_sub: String,
    pub user_email: String,
    pub user_name: String,
    pub expires_at: DateTime<Utc>,
    pub revoked: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccessTokenRecord {
    pub id: Uuid,
    pub user_email: String,
    pub name: String,
    pub token_prefix: String,
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MirrorSyncLog {
    pub id: i64,
    pub repo_id: Uuid,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub status: String,
    pub message: String,
}

#[derive(Clone)]
pub enum Store {
    Pg(PgStore),
    Memory(MemoryStore),
}

#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
}

#[derive(Default)]
struct MemoryInner {
    repos: HashMap<Uuid, Repository>,
    sessions: HashMap<String, AuthSession>,
    tokens: HashMap<Uuid, AccessTokenRecord>,
    sync_logs: Vec<MirrorSyncLog>,
    next_log_id: i64,
}

#[derive(Clone, Default)]
pub struct MemoryStore {
    inner: Arc<RwLock<MemoryInner>>,
}

impl Store {
    pub async fn connect_postgres(url: String) -> Result<Self, AppError> {
        let pool = PgPool::connect(url).await?;
        let client = pool.get().await?;
        client
            .batch_execute(include_str!("../migrations/001_init.sql"))
            .await?;
        Ok(Self::Pg(PgStore { pool }))
    }

    pub fn memory() -> Self {
        Self::Memory(MemoryStore::default())
    }

    pub async fn health_check(&self) -> Result<(), AppError> {
        match self {
            Self::Pg(pg) => {
                pg.pool.health_check().await?;
                Ok(())
            }
            Self::Memory(_) => Ok(()),
        }
    }

    // --- Repositories ---

    pub async fn list_repos(
        &self,
        viewer_email: Option<&str>,
        is_admin: bool,
        filter: &RepoFilter,
    ) -> Result<Vec<Repository>, AppError> {
        let mut repos = match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let rows = client
                    .query(
                        "SELECT id, owner, name, description, visibility, mode, default_branch,
                                mirror_url, mirror_enabled, mirror_interval_secs,
                                last_synced_at, last_sync_status, last_sync_error,
                                owner_email, created_at, updated_at
                         FROM repositories
                         ORDER BY LOWER(owner), LOWER(name)",
                        &[],
                    )
                    .await?;
                rows.into_iter().map(row_to_repo).collect::<Result<Vec<_>, _>>()?
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                let mut list: Vec<_> = guard.repos.values().cloned().collect();
                list.sort_by(|a, b| {
                    a.owner
                        .to_ascii_lowercase()
                        .cmp(&b.owner.to_ascii_lowercase())
                        .then_with(|| {
                            a.name
                                .to_ascii_lowercase()
                                .cmp(&b.name.to_ascii_lowercase())
                        })
                });
                list
            }
        };

        let query_lower = filter
            .query
            .as_deref()
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());

        repos.retain(|r| {
            let can_see = match r.visibility {
                Visibility::Public => true,
                Visibility::Private => {
                    is_admin
                        || viewer_email
                            .is_some_and(|e| e.eq_ignore_ascii_case(&r.owner_email))
                }
            };
            if !can_see {
                return false;
            }
            if let Some(vis) = filter.visibility
                && r.visibility != vis
            {
                return false;
            }
            if let Some(mode) = filter.mode
                && r.mode != mode
            {
                return false;
            }
            if let Some(q) = &query_lower {
                let matches = r.name.to_ascii_lowercase().contains(q)
                    || r.owner.to_ascii_lowercase().contains(q)
                    || r.description.to_ascii_lowercase().contains(q);
                if !matches {
                    return false;
                }
            }
            true
        });

        Ok(repos)
    }

    pub async fn get_repo_by_slug(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<Option<Repository>, AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let row = client
                    .query_opt(
                        "SELECT id, owner, name, description, visibility, mode, default_branch,
                                mirror_url, mirror_enabled, mirror_interval_secs,
                                last_synced_at, last_sync_status, last_sync_error,
                                owner_email, created_at, updated_at
                         FROM repositories
                         WHERE LOWER(owner) = LOWER($1) AND LOWER(name) = LOWER($2)",
                        &[&owner, &name],
                    )
                    .await?;
                row.map(row_to_repo).transpose()
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                Ok(guard
                    .repos
                    .values()
                    .find(|r| {
                        r.owner.eq_ignore_ascii_case(owner) && r.name.eq_ignore_ascii_case(name)
                    })
                    .cloned())
            }
        }
    }

    pub async fn create_repo(&self, new_repo: NewRepo) -> Result<Repository, AppError> {
        let now = Utc::now();
        let repo = Repository {
            id: Uuid::new_v4(),
            owner: new_repo.owner,
            name: new_repo.name,
            description: new_repo.description,
            visibility: new_repo.visibility,
            mode: new_repo.mode,
            default_branch: new_repo.default_branch,
            mirror_url: new_repo.mirror_url,
            mirror_enabled: new_repo.mirror_enabled,
            mirror_interval_secs: new_repo.mirror_interval_secs,
            last_synced_at: None,
            last_sync_status: None,
            last_sync_error: None,
            owner_email: new_repo.owner_email.to_ascii_lowercase(),
            created_at: now,
            updated_at: now,
        };

        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let res = client
                    .execute(
                        "INSERT INTO repositories (
                            id, owner, name, description, visibility, mode, default_branch,
                            mirror_url, mirror_enabled, mirror_interval_secs,
                            owner_email, created_at, updated_at
                         ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
                        &[
                            &repo.id,
                            &repo.owner,
                            &repo.name,
                            &repo.description,
                            &repo.visibility.as_str(),
                            &repo.mode.as_str(),
                            &repo.default_branch,
                            &repo.mirror_url,
                            &repo.mirror_enabled,
                            &repo.mirror_interval_secs,
                            &repo.owner_email,
                            &repo.created_at,
                            &repo.updated_at,
                        ],
                    )
                    .await;
                if let Err(err) = res {
                    if err
                        .code()
                        .is_some_and(|c| c == &tokio_postgres::error::SqlState::UNIQUE_VIOLATION)
                    {
                        return Err(AppError::conflict("Repository already exists"));
                    }
                    return Err(err.into());
                }
                Ok(repo)
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                let dup = guard.repos.values().any(|r| {
                    r.owner.eq_ignore_ascii_case(&repo.owner)
                        && r.name.eq_ignore_ascii_case(&repo.name)
                });
                if dup {
                    return Err(AppError::conflict("Repository already exists"));
                }
                guard.repos.insert(repo.id, repo.clone());
                Ok(repo)
            }
        }
    }

    pub async fn update_repo(
        &self,
        id: Uuid,
        patch: UpdateRepo,
    ) -> Result<Repository, AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let vis_str = patch.visibility.map(Visibility::as_str);
                let row = client
                    .query_opt(
                        "UPDATE repositories
                         SET description = COALESCE($2, description),
                             visibility = COALESCE($3, visibility),
                             default_branch = COALESCE($4, default_branch),
                             mirror_enabled = COALESCE($5, mirror_enabled),
                             mirror_interval_secs = COALESCE($6, mirror_interval_secs),
                             updated_at = $7
                         WHERE id = $1
                         RETURNING id, owner, name, description, visibility, mode, default_branch,
                                   mirror_url, mirror_enabled, mirror_interval_secs,
                                   last_synced_at, last_sync_status, last_sync_error,
                                   owner_email, created_at, updated_at",
                        &[
                            &id,
                            &patch.description,
                            &vis_str,
                            &patch.default_branch,
                            &patch.mirror_enabled,
                            &patch.mirror_interval_secs,
                            &now,
                        ],
                    )
                    .await?
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                row_to_repo(row)
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                let repo = guard
                    .repos
                    .get_mut(&id)
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                if let Some(d) = patch.description {
                    repo.description = d;
                }
                if let Some(v) = patch.visibility {
                    repo.visibility = v;
                }
                if let Some(b) = patch.default_branch {
                    repo.default_branch = b;
                }
                if let Some(e) = patch.mirror_enabled {
                    repo.mirror_enabled = e;
                }
                if let Some(i) = patch.mirror_interval_secs {
                    repo.mirror_interval_secs = i;
                }
                repo.updated_at = now;
                Ok(repo.clone())
            }
        }
    }

    pub async fn promote_to_native(&self, id: Uuid) -> Result<Repository, AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let row = client
                    .query_opt(
                        "UPDATE repositories
                         SET mode = 'native',
                             mirror_enabled = FALSE,
                             updated_at = $2
                         WHERE id = $1
                         RETURNING id, owner, name, description, visibility, mode, default_branch,
                                   mirror_url, mirror_enabled, mirror_interval_secs,
                                   last_synced_at, last_sync_status, last_sync_error,
                                   owner_email, created_at, updated_at",
                        &[&id, &now],
                    )
                    .await?
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                row_to_repo(row)
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                let repo = guard
                    .repos
                    .get_mut(&id)
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                repo.mode = RepoMode::Native;
                repo.mirror_enabled = false;
                repo.updated_at = now;
                Ok(repo.clone())
            }
        }
    }

    pub async fn record_sync_result(
        &self,
        id: Uuid,
        started_at: DateTime<Utc>,
        status: &str,
        error_msg: Option<&str>,
        detected_default_branch: Option<&str>,
    ) -> Result<Repository, AppError> {
        let now = Utc::now();
        let message = error_msg.unwrap_or("Synced successfully").to_owned();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                client
                    .execute(
                        "INSERT INTO mirror_sync_logs (repo_id, started_at, finished_at, status, message)
                         VALUES ($1, $2, $3, $4, $5)",
                        &[&id, &started_at, &now, &status, &message],
                    )
                    .await?;
                let row = client
                    .query_opt(
                        "UPDATE repositories
                         SET last_synced_at = $2,
                             last_sync_status = $3,
                             last_sync_error = $4,
                             default_branch = COALESCE($5, default_branch),
                             updated_at = $2
                         WHERE id = $1
                         RETURNING id, owner, name, description, visibility, mode, default_branch,
                                   mirror_url, mirror_enabled, mirror_interval_secs,
                                   last_synced_at, last_sync_status, last_sync_error,
                                   owner_email, created_at, updated_at",
                        &[&id, &now, &status, &error_msg, &detected_default_branch],
                    )
                    .await?
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                row_to_repo(row)
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                guard.next_log_id += 1;
                let log_id = guard.next_log_id;
                guard.sync_logs.push(MirrorSyncLog {
                    id: log_id,
                    repo_id: id,
                    started_at,
                    finished_at: Some(now),
                    status: status.to_owned(),
                    message,
                });
                let repo = guard
                    .repos
                    .get_mut(&id)
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                repo.last_synced_at = Some(now);
                repo.last_sync_status = Some(status.to_owned());
                repo.last_sync_error = error_msg.map(str::to_owned);
                if let Some(b) = detected_default_branch {
                    repo.default_branch = b.to_owned();
                }
                repo.updated_at = now;
                Ok(repo.clone())
            }
        }
    }

    pub async fn touch_repo_pushed(
        &self,
        id: Uuid,
        detected_default_branch: Option<&str>,
    ) -> Result<(), AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                client
                    .execute(
                        "UPDATE repositories
                         SET updated_at = $2,
                             default_branch = COALESCE($3, default_branch)
                         WHERE id = $1",
                        &[&id, &now, &detected_default_branch],
                    )
                    .await?;
                Ok(())
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                if let Some(repo) = guard.repos.get_mut(&id) {
                    repo.updated_at = now;
                    if let Some(b) = detected_default_branch {
                        repo.default_branch = b.to_owned();
                    }
                }
                Ok(())
            }
        }
    }

    pub async fn delete_repo(&self, id: Uuid) -> Result<(), AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let affected = client
                    .execute("DELETE FROM repositories WHERE id = $1", &[&id])
                    .await?;
                if affected == 0 {
                    return Err(AppError::not_found("Repository not found"));
                }
                Ok(())
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                guard
                    .repos
                    .remove(&id)
                    .ok_or_else(|| AppError::not_found("Repository not found"))?;
                guard.sync_logs.retain(|l| l.repo_id != id);
                Ok(())
            }
        }
    }

    pub async fn list_due_mirrors(&self) -> Result<Vec<Repository>, AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let rows = client
                    .query(
                        "SELECT id, owner, name, description, visibility, mode, default_branch,
                                mirror_url, mirror_enabled, mirror_interval_secs,
                                last_synced_at, last_sync_status, last_sync_error,
                                owner_email, created_at, updated_at
                         FROM repositories
                         WHERE mode = 'mirror'
                           AND mirror_enabled = TRUE
                           AND mirror_url IS NOT NULL
                           AND (
                               last_synced_at IS NULL
                               OR last_synced_at + (mirror_interval_secs * INTERVAL '1 second') <= $1
                           )
                         ORDER BY COALESCE(last_synced_at, to_timestamp(0)) ASC
                         LIMIT 20",
                        &[&now],
                    )
                    .await?;
                rows.into_iter().map(row_to_repo).collect()
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                let mut due: Vec<_> = guard
                    .repos
                    .values()
                    .filter(|r| {
                        r.mode == RepoMode::Mirror
                            && r.mirror_enabled
                            && r.mirror_url.is_some()
                            && match r.last_synced_at {
                                None => true,
                                Some(last) => {
                                    last + chrono::Duration::seconds(i64::from(r.mirror_interval_secs))
                                        <= now
                                }
                            }
                    })
                    .cloned()
                    .collect();
                due.sort_by_key(|r| r.last_synced_at);
                due.truncate(20);
                Ok(due)
            }
        }
    }

    pub async fn list_sync_logs(
        &self,
        repo_id: Uuid,
        limit: i64,
    ) -> Result<Vec<MirrorSyncLog>, AppError> {
        let limit = limit.clamp(1, 50);
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let rows = client
                    .query(
                        "SELECT id, repo_id, started_at, finished_at, status, message
                         FROM mirror_sync_logs
                         WHERE repo_id = $1
                         ORDER BY started_at DESC
                         LIMIT $2",
                        &[&repo_id, &limit],
                    )
                    .await?;
                Ok(rows
                    .into_iter()
                    .map(|row| MirrorSyncLog {
                        id: row.get(0),
                        repo_id: row.get(1),
                        started_at: row.get(2),
                        finished_at: row.get(3),
                        status: row.get(4),
                        message: row.get(5),
                    })
                    .collect())
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                let mut logs: Vec<_> = guard
                    .sync_logs
                    .iter()
                    .filter(|l| l.repo_id == repo_id)
                    .cloned()
                    .collect();
                logs.sort_by(|a, b| b.started_at.cmp(&a.started_at).then_with(|| b.id.cmp(&a.id)));
                logs.truncate(limit as usize);
                Ok(logs)
            }
        }
    }

    // --- Auth sessions ---

    pub async fn create_session(&self, session: AuthSession) -> Result<(), AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                client
                    .execute(
                        "INSERT INTO auth_sessions (sid, user_sub, user_email, user_name, expires_at, revoked, created_at)
                         VALUES ($1, $2, $3, $4, $5, $6, $7)",
                        &[
                            &session.sid,
                            &session.user_sub,
                            &session.user_email,
                            &session.user_name,
                            &session.expires_at,
                            &session.revoked,
                            &session.created_at,
                        ],
                    )
                    .await?;
                Ok(())
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                guard.sessions.insert(session.sid.clone(), session);
                Ok(())
            }
        }
    }

    pub async fn get_active_session(&self, sid: &str) -> Result<Option<AuthSession>, AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let row = client
                    .query_opt(
                        "SELECT sid, user_sub, user_email, user_name, expires_at, revoked, created_at
                         FROM auth_sessions
                         WHERE sid = $1 AND revoked = FALSE AND expires_at > $2",
                        &[&sid, &now],
                    )
                    .await?;
                Ok(row.map(|r| AuthSession {
                    sid: r.get(0),
                    user_sub: r.get(1),
                    user_email: r.get(2),
                    user_name: r.get(3),
                    expires_at: r.get(4),
                    revoked: r.get(5),
                    created_at: r.get(6),
                }))
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                Ok(guard
                    .sessions
                    .get(sid)
                    .filter(|s| !s.revoked && s.expires_at > now)
                    .cloned())
            }
        }
    }

    pub async fn revoke_session(&self, sid: &str) -> Result<(), AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                client
                    .execute(
                        "UPDATE auth_sessions SET revoked = TRUE WHERE sid = $1",
                        &[&sid],
                    )
                    .await?;
                Ok(())
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                if let Some(s) = guard.sessions.get_mut(sid) {
                    s.revoked = true;
                }
                Ok(())
            }
        }
    }

    // --- Personal Access Tokens ---

    pub async fn create_token(&self, record: AccessTokenRecord) -> Result<AccessTokenRecord, AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                client
                    .execute(
                        "INSERT INTO access_tokens (
                            id, user_email, name, token_prefix, token_hash, scopes,
                            last_used_at, expires_at, revoked, created_at
                         ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
                        &[
                            &record.id,
                            &record.user_email,
                            &record.name,
                            &record.token_prefix,
                            &record.token_hash,
                            &record.scopes,
                            &record.last_used_at,
                            &record.expires_at,
                            &record.revoked,
                            &record.created_at,
                        ],
                    )
                    .await?;
                Ok(record)
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                guard.tokens.insert(record.id, record.clone());
                Ok(record)
            }
        }
    }

    pub async fn list_tokens_for_user(
        &self,
        user_email: &str,
    ) -> Result<Vec<AccessTokenRecord>, AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let rows = client
                    .query(
                        "SELECT id, user_email, name, token_prefix, token_hash, scopes,
                                last_used_at, expires_at, revoked, created_at
                         FROM access_tokens
                         WHERE LOWER(user_email) = LOWER($1) AND revoked = FALSE
                         ORDER BY created_at DESC",
                        &[&user_email],
                    )
                    .await?;
                Ok(rows.into_iter().map(row_to_token).collect())
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                let mut list: Vec<_> = guard
                    .tokens
                    .values()
                    .filter(|t| !t.revoked && t.user_email.eq_ignore_ascii_case(user_email))
                    .cloned()
                    .collect();
                list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
                Ok(list)
            }
        }
    }

    pub async fn find_active_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<AccessTokenRecord>, AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let row = client
                    .query_opt(
                        "SELECT id, user_email, name, token_prefix, token_hash, scopes,
                                last_used_at, expires_at, revoked, created_at
                         FROM access_tokens
                         WHERE token_hash = $1
                           AND revoked = FALSE
                           AND (expires_at IS NULL OR expires_at > $2)",
                        &[&token_hash, &now],
                    )
                    .await?;
                Ok(row.map(row_to_token))
            }
            Self::Memory(mem) => {
                let guard = mem.inner.read().await;
                Ok(guard
                    .tokens
                    .values()
                    .find(|t| {
                        !t.revoked
                            && t.token_hash == token_hash
                            && t.expires_at.is_none_or(|exp| exp > now)
                    })
                    .cloned())
            }
        }
    }

    pub async fn touch_token_used(&self, id: Uuid) -> Result<(), AppError> {
        let now = Utc::now();
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let _ = client
                    .execute(
                        "UPDATE access_tokens SET last_used_at = $2 WHERE id = $1",
                        &[&id, &now],
                    )
                    .await;
                Ok(())
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                if let Some(t) = guard.tokens.get_mut(&id) {
                    t.last_used_at = Some(now);
                }
                Ok(())
            }
        }
    }

    pub async fn revoke_token(
        &self,
        id: Uuid,
        user_email: &str,
        is_admin: bool,
    ) -> Result<(), AppError> {
        match self {
            Self::Pg(pg) => {
                let client = pg.pool.get().await?;
                let affected = if is_admin {
                    client
                        .execute(
                            "UPDATE access_tokens SET revoked = TRUE WHERE id = $1 AND revoked = FALSE",
                            &[&id],
                        )
                        .await?
                } else {
                    client
                        .execute(
                            "UPDATE access_tokens SET revoked = TRUE WHERE id = $1 AND LOWER(user_email) = LOWER($2) AND revoked = FALSE",
                            &[&id, &user_email],
                        )
                        .await?
                };
                if affected == 0 {
                    return Err(AppError::not_found("Token not found"));
                }
                Ok(())
            }
            Self::Memory(mem) => {
                let mut guard = mem.inner.write().await;
                let token = guard
                    .tokens
                    .get_mut(&id)
                    .filter(|t| {
                        !t.revoked && (is_admin || t.user_email.eq_ignore_ascii_case(user_email))
                    })
                    .ok_or_else(|| AppError::not_found("Token not found"))?;
                token.revoked = true;
                Ok(())
            }
        }
    }
}

fn row_to_repo(row: tokio_postgres::Row) -> Result<Repository, AppError> {
    let vis_raw: String = row.get(4);
    let mode_raw: String = row.get(5);
    Ok(Repository {
        id: row.get(0),
        owner: row.get(1),
        name: row.get(2),
        description: row.get(3),
        visibility: Visibility::parse(&vis_raw)
            .ok_or_else(|| AppError::internal(format!("invalid visibility in db: {vis_raw}")))?,
        mode: RepoMode::parse(&mode_raw)
            .ok_or_else(|| AppError::internal(format!("invalid mode in db: {mode_raw}")))?,
        default_branch: row.get(6),
        mirror_url: row.get(7),
        mirror_enabled: row.get(8),
        mirror_interval_secs: row.get(9),
        last_synced_at: row.get(10),
        last_sync_status: row.get(11),
        last_sync_error: row.get(12),
        owner_email: row.get(13),
        created_at: row.get(14),
        updated_at: row.get(15),
    })
}

fn row_to_token(row: tokio_postgres::Row) -> AccessTokenRecord {
    AccessTokenRecord {
        id: row.get(0),
        user_email: row.get(1),
        name: row.get(2),
        token_prefix: row.get(3),
        token_hash: row.get(4),
        scopes: row.get(5),
        last_used_at: row.get(6),
        expires_at: row.get(7),
        revoked: row.get(8),
        created_at: row.get(9),
    }
}
