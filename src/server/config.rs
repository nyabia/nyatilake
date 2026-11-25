use clap::{Parser, Subcommand, ValueEnum};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Role {
    #[default]
    All,
    Web,
    Worker,
}

#[derive(Parser)]
#[command(version, about = "NyatiLake fullstack server")]
pub struct Config {
    #[arg(
        long,
        env = "DATABASE_URL",
        default_value = "postgres://nyatilake:nyatilake@127.0.0.1:5432/nyatilake",
        hide_env_values = true
    )]
    pub database_url: String,
    #[arg(long, env = "PUBLIC_URL", default_value = "http://localhost:8080")]
    pub public_url: String,
    #[arg(
        long,
        env = "NATS_URL",
        default_value = "nats://127.0.0.1:4222",
        hide_env_values = true
    )]
    pub nats_url: String,
    #[arg(long, env = "NYATILAKE_ROLE", value_enum, default_value = "all")]
    pub role: Role,
    #[arg(long, env = "DB_POOL_SIZE", default_value_t = 8)]
    pub db_pool_size: usize,
    #[arg(long, env = "STORAGE", default_value = "s3")]
    pub storage: String,
    #[arg(long, env = "S3_BUCKET")]
    pub s3_bucket: Option<String>,
    #[arg(long, env = "S3_PREFIX", default_value = "")]
    pub s3_prefix: String,
    /// Direct mode requires a browser-reachable HTTPS endpoint (HTTP allowed on loopback).
    #[arg(long, env = "S3_ENDPOINT")]
    pub s3_endpoint: Option<String>,
    #[arg(long, env = "S3_REGION", default_value = "us-east-1")]
    pub s3_region: String,
    #[arg(long, env = "S3_ACCESS_KEY_ID", hide_env_values = true)]
    pub s3_access_key: Option<String>,
    #[arg(long, env = "S3_SECRET_ACCESS_KEY", hide_env_values = true)]
    pub s3_secret_key: Option<String>,
    #[arg(long, env = "MAX_UPLOAD_BYTES", default_value_t = 12 * 1024 * 1024)]
    pub upload_limit_bytes: u64,
    #[arg(long, env = "MEDIA_MAX_DIMENSION", default_value_t = 2560)]
    pub media_max_dimension: u32,
    #[arg(long, env = "MISSKEY_EMOJI_PROXY_PATH")]
    pub misskey_emoji_proxy_path: Option<String>,
    #[arg(long, env = "SESSION_DAYS", default_value_t = 30)]
    pub session_days: i64,
    #[arg(long = "default-quota-bytes", env = "MEDIA_QUOTA_BYTES", value_parser = clap::value_parser!(i64).range(0..), hide = true)]
    pub initial_media_quota_bytes: Option<i64>,
    #[arg(long, env = "OUTBOX_LIMIT", default_value_t = 10000)]
    pub outbox_limit: i64,
    #[arg(long, env = "FEDERATION_ENABLED", default_value_t = false)]
    pub federation_enabled: bool,
    /// Exact loopback origins for isolated federation fixtures only.
    #[arg(long, env = "FEDERATION_TEST_ORIGINS", value_delimiter = ',')]
    pub federation_test_origins: Vec<String>,
    /// Stream sanitized remote media via the app instead of redirecting public reads to S3.
    #[arg(long, env = "REMOTE_MEDIA_PROXY", default_value_t = false)]
    pub remote_media_proxy: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Publish a local custom emoji from an original GIF, PNG/APNG, JPEG or WebP.
    RegisterEmoji {
        name: String,
        file: std::path::PathBuf,
    },
    RestoreMisskeyMedia {
        root: std::path::PathBuf,
        #[arg(long)]
        check_only: bool,
    },
    /// Queue the current actor profile for this local account’s remote followers.
    RepublishProfile { username: String },
    /// Apply embedded PostgreSQL migrations.
    Migrate,
    /// Create a local account. Read its password from NYATILAKE_ACCOUNT_PASSWORD.
    CreateAccount {
        username: String,
        #[arg(long)]
        admin: bool,
        #[arg(long)]
        bot: bool,
    },
}

impl Config {
    pub fn validate(&self) -> anyhow::Result<()> {
        let public = url::Url::parse(&self.public_url)?;
        anyhow::ensure!(
            matches!(public.scheme(), "http" | "https") && public.host_str().is_some(),
            "PUBLIC_URL must be an HTTP(S) origin"
        );
        anyhow::ensure!(
            public.path() == "/"
                && public.query().is_none()
                && public.fragment().is_none()
                && public.username().is_empty()
                && public.password().is_none(),
            "PUBLIC_URL must have no path, query, fragment or credentials"
        );
        anyhow::ensure!(
            (1..=30).contains(&self.db_pool_size),
            "DB_POOL_SIZE must be between 1 and 30"
        );
        anyhow::ensure!(
            (1024..=64 * 1024 * 1024).contains(&self.upload_limit_bytes),
            "MAX_UPLOAD_BYTES must be between 1 KiB and 64 MiB"
        );
        anyhow::ensure!(
            (64..=4096).contains(&self.media_max_dimension),
            "MEDIA_MAX_DIMENSION must be between 64 and 4096"
        );
        anyhow::ensure!(
            (1..=365).contains(&self.session_days),
            "SESSION_DAYS must be between 1 and 365"
        );
        anyhow::ensure!(
            self.s3_prefix.is_empty()
                || self.s3_prefix.split('/').all(|part| !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))),
            "S3_PREFIX must be a relative object prefix with plain path segments"
        );
        anyhow::ensure!(self.outbox_limit > 0, "OUTBOX_LIMIT must be positive");
        if let Some(path) = &self.misskey_emoji_proxy_path {
            anyhow::ensure!(path.starts_with('/') && path[1..].split('/').all(|part|
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'))),
                "MISSKEY_EMOJI_PROXY_PATH must be an absolute path on this instance, such as /legacy-emoji-proxy");
        }
        if self.federation_enabled && self.federation_test_origins.is_empty() {
            anyhow::ensure!(
                public.scheme() == "https",
                "Federation requires an HTTPS PUBLIC_URL"
            );
        }
        for origin in &self.federation_test_origins {
            let fixture = url::Url::parse(origin)?;
            anyhow::ensure!(
                fixture.origin().ascii_serialization() == origin.trim_end_matches('/')
                    && fixture.username().is_empty()
                    && fixture.password().is_none()
                    && matches!(fixture.scheme(), "http" | "https")
                    && match fixture.host() {
                        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
                        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                        None => false,
                    },
                "FEDERATION_TEST_ORIGINS must contain exact loopback origins"
            );
        }
        anyhow::ensure!(
            self.storage == "s3",
            "STORAGE must be s3; copy existing attachment objects to the configured bucket before switching"
        );
        Ok(())
    }
}
