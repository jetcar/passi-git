# Passi Git (`git.passi.cloud`)

Minimal, hardened Rust Git hosting and GitHub Pull-Mirror server integrated with Passi OIDC (`https://passi.cloud/openidc`) and `passi-infra`.

## Features (Phase 1)
- **Git Smart HTTP(S)** (`info/refs`, `git-upload-pack`, `git-receive-pack`) with streaming I/O, gzip support, and Git Protocol v2.
- **Passi OIDC Authentication**: Authorization Code + PKCE (`S256`), RS256 JWKS verification, `HttpOnly; Secure; SameSite=Lax` PostgreSQL-backed sessions, and `/auth/slo` single logout.
- **Public & Private Repositories** + **Personal Access Tokens (`pgit_...`)** scoped to `read`, `write`, and `admin` for `git clone` / `git push` over HTTPS.
- **Combined GitHub Pull-Mirror + Native Mode**:
  - Bulk import all GitHub repositories (public & private) via Web UI (`GitHub Import`) or `scripts/import-github.ps1`.
  - Background mirror sync loop (`git fetch --prune`) with per-repo locking and sync history logs. GitHub PAT is passed transiently via process env and never stored in `.git/config`.
  - Mirror repositories reject `git push` until promoted.
  - **One-click Promote to Native** detaches the upstream mirror and unlocks direct `git push`.
- **Vue 3 Web UI**: Repository search/filter, branch/tag switcher, file tree & blob viewer, README preview, commit history & diff viewer, PAT management, and GitHub import wizard.

## Future Roadmap Seams
- **Phase 2 — OCI Container Registry**: `/v2/*` is already reserved (`501` with `Docker-Distribution-Api-Version: registry/2.0`) on the root of `git.passi.cloud` and shares the same PAT auth model.
- **Phase 3 — CI/CD Pipelines**: `git_http::emit_push_event` provides the post-receive hook seam for enqueueing jobs to WireGuard-connected runners.
- **Phase 4 — Vulnerability Scanning**: Push and OCI manifest hooks feed `trivy` / `cargo-audit` / `osv-scanner` workers storing findings in PostgreSQL.

## Local Development

```powershell
# 1. Build web UI
Set-Location web
npm install
npm run build

# 2. Run backend locally (in-memory store, auth disabled)
Set-Location ..\backend
$env:PASSI_GIT_MEMORY_STORE = "1"
$env:PASSI_GIT_AUTH_ENABLED = "0"
$env:PASSI_GIT_DATA_DIR = "..\data"
$env:PASSI_GIT_WWWROOT = "..\web\dist"
cargo run
```

Open `http://127.0.0.1:5094`.

## Production Deployment

See `passi-infra/docs/git.md` for full host bootstrap, PostgreSQL setup, Passi OIDC client registration, `git-egress` setup, DNS/Certbot, and HAProxy configuration.
