use std::{collections::BTreeSet, env, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub listen: String,
    pub public_url: String,
    pub data_dir: PathBuf,
    pub wwwroot: Option<PathBuf>,
    pub postgres_url: Option<String>,
    pub memory_store: bool,
    pub auth_enabled: bool,
    pub local_owner_email: String,
    pub oidc_issuer: String,
    pub oidc_authorization_endpoint: String,
    pub oidc_token_endpoint: String,
    pub oidc_jwks_endpoint: String,
    pub oidc_client_id: String,
    pub oidc_client_secret: String,
    pub oidc_redirect_uri: String,
    pub session_secret: String,
    pub session_max_age_secs: i64,
    pub allowed_emails: BTreeSet<String>,
    pub allow_any_passi_user: bool,
    pub admin_emails: BTreeSet<String>,
    pub default_owner: String,
    pub github_token: Option<String>,
    pub github_api_base: String,
    pub github_git_base: String,
    pub mirror_poll_secs: u64,
    pub default_mirror_interval_secs: i32,
    pub git_bin: String,
}

fn env_or(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn env_opt(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn env_bool(name: &str, default: bool) -> bool {
    match env_opt(name).map(|v| v.to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

fn parse_email_set(raw: &str) -> BTreeSet<String> {
    raw.split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let listen = env_or("PASSI_GIT_LISTEN", "127.0.0.1:5094");
        let public_url = env_or("PASSI_GIT_PUBLIC_URL", "http://127.0.0.1:5094")
            .trim_end_matches('/')
            .to_owned();
        let parsed_public =
            url::Url::parse(&public_url).map_err(|_| "Invalid PASSI_GIT_PUBLIC_URL")?;
        if !matches!(parsed_public.scheme(), "http" | "https")
            || parsed_public.host_str().is_none()
            || !parsed_public.username().is_empty()
            || parsed_public.password().is_some()
            || parsed_public.path() != "/"
            || parsed_public.query().is_some()
            || parsed_public.fragment().is_some()
        {
            return Err("PASSI_GIT_PUBLIC_URL must be a clean HTTP(S) origin".into());
        }

        let data_dir = PathBuf::from(env_or("PASSI_GIT_DATA_DIR", "./data"));
        let wwwroot = env_opt("PASSI_GIT_WWWROOT")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from("../web/dist")));

        let memory_store = env_bool("PASSI_GIT_MEMORY_STORE", false);
        let postgres_url = env_opt("PASSI_GIT_POSTGRES_URL");
        if !memory_store && postgres_url.is_none() {
            return Err(
                "PASSI_GIT_POSTGRES_URL is required unless PASSI_GIT_MEMORY_STORE=1".into(),
            );
        }

        let auth_enabled = env_bool("PASSI_GIT_AUTH_ENABLED", true);
        let local_owner_email =
            env_or("PASSI_GIT_LOCAL_OWNER_EMAIL", "local@passi.cloud").to_ascii_lowercase();

        let oidc_issuer = env_or("PASSI_OIDC_ISSUER", "https://passi.cloud/openidc")
            .trim_end_matches('/')
            .to_owned();
        let oidc_authorization_endpoint = env_or(
            "PASSI_OIDC_AUTHORIZATION_ENDPOINT",
            &format!("{oidc_issuer}/login"),
        );
        let oidc_token_endpoint = env_or(
            "PASSI_OIDC_TOKEN_ENDPOINT",
            &format!("{oidc_issuer}/connect/token"),
        );
        let oidc_jwks_endpoint = env_or(
            "PASSI_OIDC_JWKS_ENDPOINT",
            &format!("{oidc_issuer}/.well-known/jwks"),
        );
        let oidc_client_id = env_or("PASSI_OIDC_CLIENT_ID", "");
        let oidc_client_secret = env_or("PASSI_OIDC_CLIENT_SECRET", "");
        let oidc_redirect_uri = env_or(
            "PASSI_OIDC_REDIRECT_URI",
            &format!("{public_url}/auth/callback"),
        );

        let session_secret = env_or("PASSI_GIT_SESSION_SECRET", "");
        let session_max_age_secs = env_or("PASSI_GIT_SESSION_MAX_AGE_SECONDS", "1209600")
            .parse::<i64>()
            .map_err(|_| "Invalid PASSI_GIT_SESSION_MAX_AGE_SECONDS")?;
        if session_max_age_secs <= 0 {
            return Err("PASSI_GIT_SESSION_MAX_AGE_SECONDS must be positive".into());
        }

        let allowed_emails = parse_email_set(&env_or("PASSI_GIT_ALLOWED_EMAILS", ""));
        let allow_any_passi_user = env_bool("PASSI_GIT_ALLOW_ANY_PASSI_USER", false);
        let mut admin_emails = parse_email_set(&env_or("PASSI_GIT_ADMIN_EMAILS", ""));
        if !auth_enabled {
            admin_emails.insert(local_owner_email.clone());
        }

        if auth_enabled {
            if oidc_client_id.is_empty() {
                return Err("PASSI_OIDC_CLIENT_ID is required when PASSI_GIT_AUTH_ENABLED=1".into());
            }
            if session_secret.len() < 16 {
                return Err(
                    "PASSI_GIT_SESSION_SECRET (min 16 chars) is required when PASSI_GIT_AUTH_ENABLED=1"
                        .into(),
                );
            }
            if !allow_any_passi_user && allowed_emails.is_empty() && admin_emails.is_empty() {
                return Err(
                    "Set PASSI_GIT_ALLOWED_EMAILS, PASSI_GIT_ADMIN_EMAILS, or PASSI_GIT_ALLOW_ANY_PASSI_USER=1"
                        .into(),
                );
            }
        }

        let github_token = env_opt("PASSI_GIT_GITHUB_TOKEN").or_else(|| {
            env_opt("PASSI_GIT_GITHUB_TOKEN_FILE")
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });

        let github_api_base = env_or("PASSI_GIT_GITHUB_API_BASE", "https://api.github.com")
            .trim_end_matches('/')
            .to_owned();
        let github_git_base = env_or("PASSI_GIT_GITHUB_GIT_BASE", "https://github.com")
            .trim_end_matches('/')
            .to_owned();

        let mirror_poll_secs = env_or("PASSI_GIT_MIRROR_POLL_SECONDS", "60")
            .parse::<u64>()
            .map_err(|_| "Invalid PASSI_GIT_MIRROR_POLL_SECONDS")?;
        let default_mirror_interval_secs =
            env_or("PASSI_GIT_DEFAULT_MIRROR_INTERVAL_SECONDS", "3600")
                .parse::<i32>()
                .map_err(|_| "Invalid PASSI_GIT_DEFAULT_MIRROR_INTERVAL_SECONDS")?;
        if default_mirror_interval_secs < 60 {
            return Err("PASSI_GIT_DEFAULT_MIRROR_INTERVAL_SECONDS must be >= 60".into());
        }

        let default_owner = env_or("PASSI_GIT_DEFAULT_OWNER", "jetcar");
        let git_bin = env_or("PASSI_GIT_BIN", "git");

        Ok(Self {
            listen,
            public_url,
            data_dir,
            wwwroot,
            postgres_url,
            memory_store,
            auth_enabled,
            local_owner_email,
            oidc_issuer,
            oidc_authorization_endpoint,
            oidc_token_endpoint,
            oidc_jwks_endpoint,
            oidc_client_id,
            oidc_client_secret,
            oidc_redirect_uri,
            session_secret,
            session_max_age_secs,
            allowed_emails,
            allow_any_passi_user,
            admin_emails,
            default_owner,
            github_token,
            github_api_base,
            github_git_base,
            mirror_poll_secs,
            default_mirror_interval_secs,
            git_bin,
        })
    }

    pub fn is_https(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    pub fn is_admin(&self, email: &str) -> bool {
        let lower = email.trim().to_ascii_lowercase();
        self.admin_emails.contains(&lower)
    }

    pub fn is_email_allowed(&self, email: &str) -> bool {
        let lower = email.trim().to_ascii_lowercase();
        if self.admin_emails.contains(&lower) || self.allowed_emails.contains(&lower) {
            return true;
        }
        self.allow_any_passi_user
    }

    pub fn rewrite_github_git_url(&self, clean_url: &str) -> String {
        if self.github_git_base == "https://github.com" {
            return clean_url.to_owned();
        }
        if let Some(rest) = clean_url.strip_prefix("https://github.com") {
            return format!("{}{}", self.github_git_base, rest);
        }
        clean_url.to_owned()
    }
}
