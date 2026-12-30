use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use passi_git::{
    AppState, auth, build_router,
    config::Config,
    git_ops, mirror_worker,
    store::{AccessTokenRecord, NewRepo, RepoMode, Store, Visibility},
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::Path,
    process::Command as StdCommand,
};
use tempfile::TempDir;
use tokio::net::TcpListener;
use uuid::Uuid;

struct TestServer {
    base_url: String,
    state: AppState,
    _data_dir: TempDir,
    _shutdown: tokio::sync::oneshot::Sender<()>,
}

async fn spawn_test_server(auth_enabled: bool) -> TestServer {
    let data_dir = TempDir::new().expect("create tempdir");
    std::fs::create_dir_all(data_dir.path().join("repos")).expect("create repos dir");

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://127.0.0.1:{}", addr.port());

    let mut admins = BTreeSet::new();
    admins.insert("admin@passi.cloud".to_owned());

    let config = Config {
        listen: addr.to_string(),
        public_url: base_url.clone(),
        data_dir: data_dir.path().to_path_buf(),
        wwwroot: None,
        postgres_url: None,
        memory_store: true,
        auth_enabled,
        local_owner_email: "admin@passi.cloud".to_owned(),
        oidc_issuer: "https://passi.cloud/openidc".to_owned(),
        oidc_authorization_endpoint: "https://passi.cloud/openidc/login".to_owned(),
        oidc_token_endpoint: "https://passi.cloud/openidc/connect/token".to_owned(),
        oidc_jwks_endpoint: "https://passi.cloud/openidc/.well-known/jwks".to_owned(),
        oidc_client_id: "test-client".to_owned(),
        oidc_client_secret: "test-secret".to_owned(),
        oidc_redirect_uri: format!("{base_url}/auth/callback"),
        session_secret: "0123456789abcdef0123456789abcdef".to_owned(),
        session_max_age_secs: 3600,
        allowed_emails: admins.clone(),
        allow_any_passi_user: false,
        admin_emails: admins,
        default_owner: "jetcar".to_owned(),
        github_token: None,
        github_api_base: "https://api.github.com".to_owned(),
        github_git_base: "https://github.com".to_owned(),
        mirror_poll_secs: 0,
        default_mirror_interval_secs: 3600,
        git_bin: "git".to_owned(),
    };

    let store = Store::memory();
    let state = AppState::new(config, store).expect("state");
    let app = build_router(state.clone());

    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = rx.await;
            })
            .await;
    });

    TestServer {
        base_url,
        state,
        _data_dir: data_dir,
        _shutdown: tx,
    }
}

async fn seed_pat(state: &AppState, email: &str, scopes: &[&str]) -> String {
    let raw = format!("pgit_{}", Uuid::new_v4().simple());
    let record = AccessTokenRecord {
        id: Uuid::new_v4(),
        user_email: email.to_owned(),
        name: "test-pat".to_owned(),
        token_prefix: raw.chars().take(12).collect(),
        token_hash: auth::sha256_hex(&raw),
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        last_used_at: None,
        expires_at: None,
        revoked: false,
        created_at: chrono::Utc::now(),
    };
    state.store.create_token(record).await.expect("seed pat");
    raw
}

fn run_git(cwd: &Path, args: &[&str]) -> std::process::Output {
    StdCommand::new("git")
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("GCM_INTERACTIVE", "never")
        .arg("-c")
        .arg("credential.helper=")
        .args(args)
        .output()
        .expect("run git")
}

fn run_git_with_pat(cwd: &Path, pat: &str, args: &[&str]) -> std::process::Output {
    let header_val = format!(
        "AUTHORIZATION: basic {}",
        BASE64_STANDARD.encode(format!("passi:{pat}"))
    );
    StdCommand::new("git")
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "http.extraHeader")
        .env("GIT_CONFIG_VALUE_0", header_val)
        .arg("-c")
        .arg("credential.helper=")
        .args(args)
        .output()
        .expect("run git with pat")
}

fn create_local_repo_with_commit(dir: &Path, filename: &str, content: &str, msg: &str) {
    assert!(run_git(dir, &["init", "-b", "main"]).status.success());
    assert!(
        run_git(dir, &["config", "user.email", "admin@passi.cloud"])
            .status
            .success()
    );
    assert!(
        run_git(dir, &["config", "user.name", "Passi Admin"])
            .status
            .success()
    );
    std::fs::write(dir.join(filename), content).expect("write file");
    assert!(run_git(dir, &["add", "."]).status.success());
    assert!(run_git(dir, &["commit", "-m", msg]).status.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smart_http_public_private_pat_and_browse_roundtrip() {
    let srv = spawn_test_server(true).await;
    let client = reqwest::Client::new();

    let read_pat = seed_pat(&srv.state, "admin@passi.cloud", &["read"]).await;
    let write_pat = seed_pat(&srv.state, "admin@passi.cloud", &["write"]).await;

    // 1. Create a private native repo via API using write PAT
    let create_resp = client
        .post(format!("{}/api/repos", srv.base_url))
        .bearer_auth(&write_pat)
        .json(&serde_json::json!({
            "owner": "jetcar",
            "name": "secret-project",
            "description": "Private test repo",
            "visibility": "private",
            "default_branch": "main"
        }))
        .send()
        .await
        .expect("create repo");
    assert_eq!(create_resp.status(), 201);

    // 2. Anonymous git info/refs on private repo MUST return 401 + WWW-Authenticate: Basic
    let anon_refs = client
        .get(format!(
            "{}/jetcar/secret-project.git/info/refs?service=git-upload-pack",
            srv.base_url
        ))
        .send()
        .await
        .expect("anon refs");
    assert_eq!(anon_refs.status(), 401);
    assert!(
        anon_refs
            .headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("Basic "))
    );

    // 3. Push a commit to private repo: read PAT must fail, write PAT must succeed
    let work_dir = TempDir::new().expect("work dir");
    create_local_repo_with_commit(
        work_dir.path(),
        "README.md",
        "# Secret Project\nHello Passi Git!\n",
        "Initial commit",
    );
    let remote_url = format!("{}/jetcar/secret-project.git", srv.base_url);
    assert!(
        run_git(work_dir.path(), &["remote", "add", "origin", &remote_url])
            .status
            .success()
    );

    let push_read_only = run_git_with_pat(work_dir.path(), &read_pat, &["push", "-u", "origin", "main"]);
    assert!(
        !push_read_only.status.success(),
        "read-only PAT must not be allowed to push"
    );

    let push_write = run_git_with_pat(work_dir.path(), &write_pat, &["push", "-u", "origin", "main"]);
    assert!(
        push_write.status.success(),
        "write PAT push failed: {}",
        String::from_utf8_lossy(&push_write.stderr)
    );

    // 4. Clone private repo anonymously -> must fail; with read PAT -> must succeed
    let clone_parent = TempDir::new().expect("clone dir");
    let anon_clone = run_git(clone_parent.path(), &["clone", &remote_url, "anon"]);
    assert!(!anon_clone.status.success(), "anonymous clone of private repo must fail");

    let auth_clone = run_git_with_pat(clone_parent.path(), &read_pat, &["clone", &remote_url, "authed"]);
    assert!(
        auth_clone.status.success(),
        "read PAT clone failed: {}",
        String::from_utf8_lossy(&auth_clone.stderr)
    );
    let cloned_readme = std::fs::read_to_string(clone_parent.path().join("authed/README.md"))
        .expect("read cloned README");
    assert!(cloned_readme.contains("Hello Passi Git!"));

    // 5. Browse API: tree, blob, commits, commit detail
    let tree: Value = client
        .get(format!("{}/api/repos/jetcar/secret-project/tree", srv.base_url))
        .bearer_auth(&read_pat)
        .send()
        .await
        .expect("tree")
        .json()
        .await
        .expect("tree json");
    assert_eq!(tree["entries"].as_array().expect("entries").len(), 1);
    assert_eq!(tree["entries"][0]["name"], "README.md");
    assert!(tree["readme"]["content"].as_str().unwrap().contains("Hello Passi Git!"));

    let blob: Value = client
        .get(format!(
            "{}/api/repos/jetcar/secret-project/blob?path=README.md",
            srv.base_url
        ))
        .bearer_auth(&read_pat)
        .send()
        .await
        .expect("blob")
        .json()
        .await
        .expect("blob json");
    assert_eq!(blob["is_binary"], false);
    assert!(blob["content"].as_str().unwrap().contains("Secret Project"));

    let commits: Value = client
        .get(format!("{}/api/repos/jetcar/secret-project/commits", srv.base_url))
        .bearer_auth(&read_pat)
        .send()
        .await
        .expect("commits")
        .json()
        .await
        .expect("commits json");
    let sha = commits[0]["oid"].as_str().expect("commit oid");
    assert_eq!(commits[0]["subject"], "Initial commit");

    let detail: Value = client
        .get(format!(
            "{}/api/repos/jetcar/secret-project/commits/{sha}",
            srv.base_url
        ))
        .bearer_auth(&read_pat)
        .send()
        .await
        .expect("commit detail")
        .json()
        .await
        .expect("commit detail json");
    assert!(detail["diff"].as_str().unwrap().contains("Hello Passi Git!"));

    // 6. Toggle visibility to public -> anonymous clone now succeeds
    let patch_resp = client
        .patch(format!("{}/api/repos/jetcar/secret-project", srv.base_url))
        .bearer_auth(&write_pat)
        .json(&serde_json::json!({ "visibility": "public" }))
        .send()
        .await
        .expect("patch visibility");
    assert_eq!(patch_resp.status(), 200);

    let public_clone = run_git(clone_parent.path(), &["clone", &remote_url, "public-clone"]);
    assert!(
        public_clone.status.success(),
        "anonymous clone of public repo failed: {}",
        String::from_utf8_lossy(&public_clone.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mirror_sync_blocks_push_until_promoted_to_native() {
    let srv = spawn_test_server(true).await;
    let client = reqwest::Client::new();
    let write_pat = seed_pat(&srv.state, "admin@passi.cloud", &["write"]).await;

    // Create a local upstream repo simulating GitHub
    let upstream_dir = TempDir::new().expect("upstream");
    create_local_repo_with_commit(
        upstream_dir.path(),
        "hello.txt",
        "from github mirror\n",
        "Upstream commit",
    );
    let upstream_url = upstream_dir.path().to_string_lossy().into_owned();

    // Seed mirror repo in store
    let mirror_repo = srv
        .state
        .store
        .create_repo(NewRepo {
            owner: "jetcar".to_owned(),
            name: "mirrored-app".to_owned(),
            description: "Mirrored from GitHub".to_owned(),
            visibility: Visibility::Public,
            mode: RepoMode::Mirror,
            default_branch: "main".to_owned(),
            mirror_url: Some(upstream_url.clone()),
            mirror_enabled: true,
            mirror_interval_secs: 3600,
            owner_email: "admin@passi.cloud".to_owned(),
        })
        .await
        .expect("create mirror repo");

    // Run mirror sync with a fake token to also verify token is NEVER persisted in .git/config
    let synced = mirror_worker::sync_repository(&srv.state, &mirror_repo, Some("ghp_super_secret_token_123"))
        .await
        .expect("mirror sync");
    assert_eq!(synced.last_sync_status.as_deref(), Some("ok"));

    let bare_config_path = git_ops::repo_disk_path(&srv.state.config.data_dir, "jetcar", "mirrored-app")
        .unwrap()
        .join("config");
    let bare_config = std::fs::read_to_string(&bare_config_path).expect("read bare config");
    assert!(
        !bare_config.contains("ghp_super_secret_token_123"),
        "GitHub token must never be written into .git/config"
    );

    let logs = srv
        .state
        .store
        .list_sync_logs(mirror_repo.id, 10)
        .await
        .expect("sync logs");
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].status, "ok");

    // Clone the mirror, try to push -> MUST be rejected with 403 while in mirror mode
    let work = TempDir::new().expect("work");
    let remote_url = format!("{}/jetcar/mirrored-app.git", srv.base_url);
    let clone_out = run_git(work.path(), &["clone", &remote_url, "wc"]);
    assert!(clone_out.status.success());
    let wc = work.path().join("wc");
    assert_eq!(
        std::fs::read_to_string(wc.join("hello.txt")).unwrap().trim(),
        "from github mirror"
    );
    assert!(run_git(&wc, &["config", "user.email", "admin@passi.cloud"]).status.success());
    assert!(run_git(&wc, &["config", "user.name", "Passi Admin"]).status.success());
    std::fs::write(wc.join("local.txt"), "new local commit\n").unwrap();
    assert!(run_git(&wc, &["add", "."]).status.success());
    assert!(run_git(&wc, &["commit", "-m", "Local change"]).status.success());

    let push_blocked = run_git_with_pat(&wc, &write_pat, &["push", "origin", "main"]);
    assert!(
        !push_blocked.status.success(),
        "push to mirror repo must be rejected"
    );

    // Promote mirror -> native via one-click API
    let promote_resp = client
        .post(format!("{}/api/repos/jetcar/mirrored-app/promote", srv.base_url))
        .bearer_auth(&write_pat)
        .send()
        .await
        .expect("promote");
    assert_eq!(promote_resp.status(), 200);
    let promoted: Value = promote_resp.json().await.expect("promote json");
    assert_eq!(promoted["mode"], "native");
    assert_eq!(promoted["mirror_enabled"], false);

    // Push now MUST succeed!
    let push_ok = run_git_with_pat(&wc, &write_pat, &["push", "origin", "main"]);
    assert!(
        push_ok.status.success(),
        "push after promote failed: {}",
        String::from_utf8_lossy(&push_ok.stderr)
    );
}

#[tokio::test]
async fn security_boundaries_and_oci_v2_reservation() {
    let srv = spawn_test_server(false).await;
    let client = reqwest::Client::new();

    // /v2/ reserved for Phase 2 OCI Container Registry
    let v2 = client
        .get(format!("{}/v2/", srv.base_url))
        .send()
        .await
        .expect("v2");
    assert_eq!(v2.status(), 501);
    assert_eq!(
        v2.headers()
            .get("docker-distribution-api-version")
            .and_then(|v| v.to_str().ok()),
        Some("registry/2.0")
    );

    // Path traversal & git flag injection rejected
    let bad_owner = client
        .post(format!("{}/api/repos", srv.base_url))
        .json(&serde_json::json!({
            "owner": "..",
            "name": "evil",
            "visibility": "public"
        }))
        .send()
        .await
        .expect("bad owner");
    assert_eq!(bad_owner.status(), 400);

    let bad_flag_ref = client
        .get(format!(
            "{}/api/repos/jetcar/demo/commits?ref=--upload-pack=evil",
            srv.base_url
        ))
        .send()
        .await
        .expect("bad ref");
    assert!(bad_flag_ref.status() == 400 || bad_flag_ref.status() == 404);

    assert!(git_ops::validate_git_ref("--exec=whoami").is_err());
    assert!(git_ops::validate_repo_subpath("../etc/passwd").is_err());
    assert!(git_ops::validate_owner("v2").is_err());
    assert!(git_ops::validate_owner("api").is_err());
}

#[tokio::test]
async fn logout_sets_logged_out_cookie_and_forces_prompt_login() {
    let srv = spawn_test_server(true).await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("client");

    // 1. POST /auth/logout returns 204 and sets passi_git_logged_out=1 + clears session
    let logout_resp = client
        .post(format!("{}/auth/logout", srv.base_url))
        .send()
        .await
        .expect("logout");
    assert_eq!(logout_resp.status(), 204);
    let set_cookies: Vec<String> = logout_resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    assert!(set_cookies.iter().any(|c| c.starts_with("passi_git_session=;")));
    assert!(set_cookies.iter().any(|c| c.starts_with("passi_git_logged_out=1;")));

    // 2. GET /auth/login WITH passi_git_logged_out=1 MUST append prompt=login
    let login_after_logout = client
        .get(format!("{}/auth/login?return_url=/", srv.base_url))
        .header("cookie", "passi_git_logged_out=1")
        .send()
        .await
        .expect("login after logout");
    assert_eq!(login_after_logout.status(), 307);
    let loc = login_after_logout
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("location");
    assert!(
        loc.contains("prompt=login"),
        "expected prompt=login in redirect: {loc}"
    );

    // 3. GET /auth/login WITHOUT passi_git_logged_out does NOT force prompt=login
    let login_normal = client
        .get(format!("{}/auth/login?return_url=/", srv.base_url))
        .send()
        .await
        .expect("normal login");
    assert_eq!(login_normal.status(), 307);
    let loc_normal = login_normal
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("location");
    assert!(
        !loc_normal.contains("prompt=login"),
        "unexpected prompt=login in normal redirect: {loc_normal}"
    );
}
