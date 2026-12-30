use crate::error::AppError;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tokio::process::Command;

const RESERVED_OWNERS: &[&str] = &[
    "api",
    "auth",
    "v2",
    "health",
    "assets",
    ".well-known",
    "tokens",
    "import",
    "repos",
];

const MAX_BLOB_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIFF_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct RefInfo {
    pub name: String,
    pub full_name: String,
    pub kind: String, // "branch" | "tag"
    pub oid: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TreeEntry {
    pub mode: String,
    pub kind: String, // "blob" | "tree" | "commit"
    pub oid: String,
    pub size: Option<u64>,
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BlobContent {
    pub path: String,
    pub git_ref: String,
    pub size: usize,
    pub is_binary: bool,
    pub truncated: bool,
    pub content: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommitSummary {
    pub oid: String,
    pub short_oid: String,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub subject: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommitDetail {
    pub oid: String,
    pub short_oid: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub subject: String,
    pub body: String,
    pub diff: String,
    pub diff_truncated: bool,
}

pub fn validate_owner(owner: &str) -> Result<String, AppError> {
    let trimmed = owner.trim();
    validate_slug_common(trimmed, "owner")?;
    let lower = trimmed.to_ascii_lowercase();
    if RESERVED_OWNERS.contains(&lower.as_str()) {
        return Err(AppError::bad_request(format!(
            "Owner name '{trimmed}' is reserved"
        )));
    }
    Ok(trimmed.to_owned())
}

pub fn validate_repo_name(name: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    let stripped = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    validate_slug_common(stripped, "repository name")?;
    Ok(stripped.to_owned())
}

fn validate_slug_common(value: &str, label: &str) -> Result<(), AppError> {
    if value.is_empty() || value.len() > 100 {
        return Err(AppError::bad_request(format!(
            "Invalid {label}: must be 1..=100 characters"
        )));
    }
    if value == "." || value == ".." || value.contains("..") {
        return Err(AppError::bad_request(format!("Invalid {label}")));
    }
    if value.starts_with('.') || value.ends_with('.') || value.starts_with('-') {
        return Err(AppError::bad_request(format!(
            "Invalid {label}: cannot start with '.' or '-' or end with '.'"
        )));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(AppError::bad_request(format!(
            "Invalid {label}: only ASCII letters, digits, '.', '_', '-' allowed"
        )));
    }
    Ok(())
}

pub fn validate_git_ref(git_ref: &str) -> Result<&str, AppError> {
    let trimmed = git_ref.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.contains('\\')
        || trimmed.contains(' ')
        || trimmed.contains("~")
        || trimmed.contains('^')
        || trimmed.contains(':')
    {
        return Err(AppError::bad_request("Invalid git ref"));
    }
    Ok(trimmed)
}

pub fn validate_repo_subpath(subpath: &str) -> Result<String, AppError> {
    let trimmed = subpath.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 1024 || trimmed.contains('\0') || trimmed.contains('\\') {
        return Err(AppError::bad_request("Invalid path"));
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(AppError::bad_request("Invalid path segment"));
        }
    }
    Ok(trimmed.to_owned())
}

pub fn validate_commit_sha(sha: &str) -> Result<&str, AppError> {
    let trimmed = sha.trim();
    if !(7..=64).contains(&trimmed.len()) || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::bad_request("Invalid commit SHA"));
    }
    Ok(trimmed)
}

pub fn repo_disk_path(data_dir: &Path, owner: &str, name: &str) -> Result<PathBuf, AppError> {
    let owner = validate_owner(owner)?;
    let name = validate_repo_name(name)?;
    let repos_root = data_dir.join("repos");
    let target = repos_root
        .join(owner.to_ascii_lowercase())
        .join(format!("{}.git", name.to_ascii_lowercase()));
    if !target.starts_with(&repos_root) {
        return Err(AppError::bad_request("Invalid repository path"));
    }
    Ok(target)
}

fn git_cmd(git_bin: &str) -> Command {
    let mut cmd = Command::new(git_bin);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_ASKPASS", "true");
    cmd
}

pub async fn init_bare_repo(
    git_bin: &str,
    repo_path: &Path,
    default_branch: &str,
) -> Result<(), AppError> {
    let branch = validate_git_ref(default_branch)?;
    if let Some(parent) = repo_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let output = git_cmd(git_bin)
        .arg("init")
        .arg("--bare")
        .arg("-b")
        .arg(branch)
        .arg(repo_path)
        .output()
        .await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::internal(format!("git init failed: {stderr}")));
    }
    Ok(())
}

/// Initializes a bare repo if needed, configures a clean mirror remote (without secrets),
/// and fetches all refs from `effective_fetch_url` with transient HTTP auth header if a token is given.
pub async fn setup_and_fetch_mirror(
    git_bin: &str,
    repo_path: &Path,
    clean_remote_url: &str,
    effective_fetch_url: &str,
    github_token: Option<&str>,
    default_branch: &str,
) -> Result<Option<String>, AppError> {
    if !repo_path.exists() {
        init_bare_repo(git_bin, repo_path, default_branch).await?;
    }

    // Store ONLY the clean URL (never credentials) in .git/config
    let _ = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["config", "remote.origin.url", clean_remote_url])
        .output()
        .await?;
    let _ = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["config", "remote.origin.fetch", "+refs/*:refs/*"])
        .output()
        .await?;
    let _ = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["config", "remote.origin.mirror", "true"])
        .output()
        .await?;

    let mut fetch = git_cmd(git_bin);
    fetch
        .arg("--git-dir")
        .arg(repo_path)
        .arg("fetch")
        .arg("--prune")
        .arg("--no-tags")
        .arg("--force")
        .arg(effective_fetch_url)
        .arg("+refs/heads/*:refs/heads/*")
        .arg("+refs/tags/*:refs/tags/*");

    if let Some(token) = github_token.filter(|t| !t.trim().is_empty()) {
        let encoded = BASE64_STANDARD.encode(format!("x-access-token:{token}"));
        fetch.env("GIT_CONFIG_COUNT", "1");
        fetch.env("GIT_CONFIG_KEY_0", "http.extraHeader");
        fetch.env("GIT_CONFIG_VALUE_0", format!("AUTHORIZATION: basic {encoded}"));
    }

    let output = fetch.output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // Redact anything looking like a token just in case
        let sanitized = if let Some(tok) = github_token {
            stderr.replace(tok, "***")
        } else {
            stderr
        };
        return Err(AppError::unprocessable(format!(
            "Mirror fetch failed: {sanitized}"
        )));
    }

    // Ensure HEAD points to a valid branch if one exists
    let detected = sync_head_branch(git_bin, repo_path, default_branch).await?;
    Ok(detected)
}

async fn sync_head_branch(
    git_bin: &str,
    repo_path: &Path,
    preferred: &str,
) -> Result<Option<String>, AppError> {
    let refs = list_refs(git_bin, repo_path).await?;
    let branches: Vec<&RefInfo> = refs.iter().filter(|r| r.kind == "branch").collect();
    if branches.is_empty() {
        return Ok(None);
    }
    let chosen = branches
        .iter()
        .find(|b| b.name == preferred)
        .or_else(|| branches.iter().find(|b| b.name == "main"))
        .or_else(|| branches.iter().find(|b| b.name == "master"))
        .or_else(|| branches.first())
        .map(|b| b.name.clone());

    if let Some(branch) = &chosen {
        let _ = git_cmd(git_bin)
            .arg("--git-dir")
            .arg(repo_path)
            .args(["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")])
            .output()
            .await;
    }
    Ok(chosen)
}

pub async fn promote_mirror_to_native(git_bin: &str, repo_path: &Path) -> Result<(), AppError> {
    if !repo_path.exists() {
        return Ok(());
    }
    let _ = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["remote", "remove", "origin"])
        .output()
        .await;
    Ok(())
}

pub async fn delete_repo_dir(repo_path: &Path) -> Result<(), AppError> {
    if repo_path.exists() {
        tokio::fs::remove_dir_all(repo_path).await?;
    }
    Ok(())
}

pub async fn detect_default_branch(git_bin: &str, repo_path: &Path) -> Result<Option<String>, AppError> {
    if !repo_path.exists() {
        return Ok(None);
    }
    let out = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .await?;
    if out.status.success() {
        let head = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !head.is_empty() {
            // Verify the branch actually has commits
            let verify = git_cmd(git_bin)
                .arg("--git-dir")
                .arg(repo_path)
                .args(["rev-parse", "--verify", &format!("refs/heads/{head}")])
                .output()
                .await?;
            if verify.status.success() {
                return Ok(Some(head));
            }
        }
    }
    let refs = list_refs(git_bin, repo_path).await?;
    Ok(refs.into_iter().find(|r| r.kind == "branch").map(|r| r.name))
}

pub async fn list_refs(git_bin: &str, repo_path: &Path) -> Result<Vec<RefInfo>, AppError> {
    if !repo_path.exists() {
        return Ok(Vec::new());
    }
    let output = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(objectname)",
            "refs/heads",
            "refs/tags",
        ])
        .output()
        .await?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut result = Vec::new();
    for line in stdout.lines() {
        let Some((full_name, oid)) = line.split_once('\t') else {
            continue;
        };
        if let Some(short) = full_name.strip_prefix("refs/heads/") {
            result.push(RefInfo {
                name: short.to_owned(),
                full_name: full_name.to_owned(),
                kind: "branch".to_owned(),
                oid: oid.to_owned(),
            });
        } else if let Some(short) = full_name.strip_prefix("refs/tags/") {
            result.push(RefInfo {
                name: short.to_owned(),
                full_name: full_name.to_owned(),
                kind: "tag".to_owned(),
                oid: oid.to_owned(),
            });
        }
    }
    Ok(result)
}

pub async fn list_tree(
    git_bin: &str,
    repo_path: &Path,
    git_ref: &str,
    subpath: &str,
) -> Result<Vec<TreeEntry>, AppError> {
    let git_ref = validate_git_ref(git_ref)?;
    let subpath = validate_repo_subpath(subpath)?;
    if !repo_path.exists() {
        return Ok(Vec::new());
    }

    let rev_spec = if subpath.is_empty() {
        git_ref.to_owned()
    } else {
        format!("{git_ref}:{subpath}")
    };

    let output = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["ls-tree", "-l", "-z", &rev_spec])
        .output()
        .await?;
    if !output.status.success() {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();
    for record in output.stdout.split(|&b| b == 0) {
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        let Some((meta, name)) = text.split_once('\t') else {
            continue;
        };
        let parts: Vec<&str> = meta.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let mode = parts[0].to_owned();
        let kind = parts[1].to_owned();
        let oid = parts[2].to_owned();
        let size = parts[3].parse::<u64>().ok();
        let full_path = if subpath.is_empty() {
            name.to_owned()
        } else {
            format!("{subpath}/{name}")
        };
        entries.push(TreeEntry {
            mode,
            kind,
            oid,
            size,
            name: name.to_owned(),
            path: full_path,
        });
    }

    // Directories first, then alphabetical
    entries.sort_by(|a, b| {
        let a_dir = a.kind == "tree";
        let b_dir = b.kind == "tree";
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    Ok(entries)
}

pub async fn read_blob(
    git_bin: &str,
    repo_path: &Path,
    git_ref: &str,
    file_path: &str,
) -> Result<BlobContent, AppError> {
    let git_ref = validate_git_ref(git_ref)?;
    let file_path = validate_repo_subpath(file_path)?;
    if file_path.is_empty() {
        return Err(AppError::bad_request("File path is required"));
    }
    let spec = format!("{git_ref}:{file_path}");
    let output = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["show", &spec])
        .output()
        .await?;
    if !output.status.success() {
        return Err(AppError::not_found("File not found in repository"));
    }
    let total_size = output.stdout.len();
    let truncated = total_size > MAX_BLOB_BYTES;
    let slice = if truncated {
        &output.stdout[..MAX_BLOB_BYTES]
    } else {
        &output.stdout[..]
    };
    let is_binary = slice.iter().take(8192).any(|&b| b == 0) || std::str::from_utf8(slice).is_err();
    let content = if is_binary {
        None
    } else {
        Some(String::from_utf8_lossy(slice).into_owned())
    };
    Ok(BlobContent {
        path: file_path,
        git_ref: git_ref.to_owned(),
        size: total_size,
        is_binary,
        truncated,
        content,
    })
}

pub async fn list_commits(
    git_bin: &str,
    repo_path: &Path,
    git_ref: &str,
    limit: usize,
    skip: usize,
) -> Result<Vec<CommitSummary>, AppError> {
    let git_ref = validate_git_ref(git_ref)?;
    let limit = limit.clamp(1, 100);
    if !repo_path.exists() {
        return Ok(Vec::new());
    }
    let output = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .arg("log")
        .arg(format!("--max-count={limit}"))
        .arg(format!("--skip={skip}"))
        .arg("--format=%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%s%x1e")
        .arg(git_ref)
        .arg("--")
        .output()
        .await?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut commits = Vec::new();
    for rec in stdout.split('\x1e') {
        let rec = rec.trim_start_matches(['\r', '\n']);
        if rec.is_empty() {
            continue;
        }
        let parts: Vec<&str> = rec.split('\x1f').collect();
        if parts.len() < 6 {
            continue;
        }
        commits.push(CommitSummary {
            oid: parts[0].to_owned(),
            short_oid: parts[1].to_owned(),
            author_name: parts[2].to_owned(),
            author_email: parts[3].to_owned(),
            authored_at: parts[4].to_owned(),
            subject: parts[5].to_owned(),
        });
    }
    Ok(commits)
}

pub async fn show_commit(
    git_bin: &str,
    repo_path: &Path,
    sha: &str,
) -> Result<CommitDetail, AppError> {
    let sha = validate_commit_sha(sha)?;
    let meta_out = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args([
            "show",
            "-s",
            "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%b",
            sha,
            "--",
        ])
        .output()
        .await?;
    if !meta_out.status.success() {
        return Err(AppError::not_found("Commit not found"));
    }
    let meta_text = String::from_utf8_lossy(&meta_out.stdout);
    let parts: Vec<&str> = meta_text.splitn(8, '\x1f').collect();
    if parts.len() < 8 {
        return Err(AppError::not_found("Commit not found"));
    }
    let parents: Vec<String> = parts[2]
        .split_whitespace()
        .map(str::to_owned)
        .collect();

    let diff_out = git_cmd(git_bin)
        .arg("--git-dir")
        .arg(repo_path)
        .args(["show", "--format=", "--stat", "--patch", sha, "--"])
        .output()
        .await?;
    let diff_bytes = diff_out.stdout;
    let diff_truncated = diff_bytes.len() > MAX_DIFF_BYTES;
    let diff_slice = if diff_truncated {
        &diff_bytes[..MAX_DIFF_BYTES]
    } else {
        &diff_bytes[..]
    };

    Ok(CommitDetail {
        oid: parts[0].to_owned(),
        short_oid: parts[1].to_owned(),
        parents,
        author_name: parts[3].to_owned(),
        author_email: parts[4].to_owned(),
        authored_at: parts[5].to_owned(),
        subject: parts[6].to_owned(),
        body: parts[7].trim().to_owned(),
        diff: String::from_utf8_lossy(diff_slice).into_owned(),
        diff_truncated,
    })
}
