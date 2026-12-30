-- Passi Git initial schema (idempotent)
-- Future seams:
--   Phase 2 (OCI Container Registry): oci_blobs, oci_manifests, oci_tags
--   Phase 3 (CI/CD Pipelines):        pipeline_runs, pipeline_jobs, runners
--   Phase 4 (Vulnerability Scanning): security_scans, security_findings

CREATE TABLE IF NOT EXISTS repositories (
    id UUID PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL CHECK (visibility IN ('public', 'private')),
    mode TEXT NOT NULL CHECK (mode IN ('mirror', 'native')),
    default_branch TEXT NOT NULL DEFAULT 'main',
    mirror_url TEXT,
    mirror_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    mirror_interval_secs INTEGER NOT NULL DEFAULT 3600,
    last_synced_at TIMESTAMPTZ,
    last_sync_status TEXT,
    last_sync_error TEXT,
    owner_email TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_repositories_owner_name_lower
    ON repositories (LOWER(owner), LOWER(name));

CREATE INDEX IF NOT EXISTS idx_repositories_mirror_due
    ON repositories (mode, mirror_enabled, last_synced_at);

CREATE TABLE IF NOT EXISTS auth_sessions (
    sid TEXT PRIMARY KEY,
    user_sub TEXT NOT NULL,
    user_email TEXT NOT NULL,
    user_name TEXT NOT NULL DEFAULT '',
    expires_at TIMESTAMPTZ NOT NULL,
    revoked BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_auth_sessions_expires
    ON auth_sessions (expires_at);

CREATE TABLE IF NOT EXISTS access_tokens (
    id UUID PRIMARY KEY,
    user_email TEXT NOT NULL,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    scopes TEXT[] NOT NULL,
    last_used_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ,
    revoked BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_access_tokens_user_email
    ON access_tokens (user_email);

CREATE TABLE IF NOT EXISTS mirror_sync_logs (
    id BIGSERIAL PRIMARY KEY,
    repo_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    started_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    finished_at TIMESTAMPTZ,
    status TEXT NOT NULL,
    message TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_mirror_sync_logs_repo_started
    ON mirror_sync_logs (repo_id, started_at DESC);
