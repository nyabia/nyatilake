use clap::{Parser, Subcommand, ValueEnum};

mod smtp;
pub(super) use smtp::bare_address;
use smtp::SmtpConfig;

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
    /// Public bucket or CDN root. Leave empty to serve media through the app.
    #[arg(long, env = "S3_PUBLIC_BASE_URL", default_value = "")]
    pub s3_public_base_url: MediaBase,
    /// S3 API endpoint used by the application.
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
    /// Opt-in high-quality note attachment viewer long edge.
    #[arg(long, env = "NOTE_ATTACHMENT_HQ_MAX_EDGE", default_value_t = 8192)]
    pub note_attachment_hq_max_edge: u32,
    /// Opt-in high-quality note attachment viewer output cap.
    #[arg(long, env = "NOTE_ATTACHMENT_HQ_MAX_BYTES", default_value_t = 12 * 1024 * 1024)]
    pub note_attachment_hq_max_bytes: u64,
    /// Timeline preview long edge for every note attachment.
    #[arg(long, env = "NOTE_ATTACHMENT_PREVIEW_EDGE", default_value_t = 960)]
    pub note_attachment_preview_edge: u32,
    /// Timeline preview output cap for every note attachment.
    #[arg(long, env = "NOTE_ATTACHMENT_PREVIEW_MAX_BYTES", default_value_t = 512 * 1024)]
    pub note_attachment_preview_max_bytes: u64,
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
    /// Dedicated cross-site origin serving only signup CAPTCHA widgets.
    #[arg(long, env = "NYATILAKE_CAPTCHA_WIDGET_ORIGIN")]
    pub captcha_widget_origin: Option<url::Url>,
    #[arg(long, env = "NYATILAKE_RECAPTCHA_SECRET", hide_env_values = true)]
    pub recaptcha_secret: Option<String>,
    #[arg(long, env = "NYATILAKE_HCAPTCHA_SECRET", hide_env_values = true)]
    pub hcaptcha_secret: Option<String>,
    #[arg(long, env = "NYATILAKE_SIGNUP_EMAIL_REQUIRED", default_value_t = false)]
    pub signup_email_required: bool,
    #[command(flatten)]
    pub(super) smtp: SmtpConfig,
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
    /// Recheck the target of one delivered public or home quote by its canonical URI.
    RepairQuote { uri: String },
    /// Apply embedded PostgreSQL migrations.
    Migrate,
    /// Manage packages shared by all server replicas.
    #[command(subcommand)]
    Extensions(ExtensionCommand),
    /// Create a local account. Read its password from NYATILAKE_ACCOUNT_PASSWORD.
    CreateAccount {
        username: String,
        #[arg(long)]
        admin: bool,
        #[arg(long)]
        bot: bool,
    },
}

#[derive(Subcommand)]
pub enum ExtensionCommand {
    /// Install and activate a directory containing manifest.json.
    Install {
        directory: std::path::PathBuf,
        /// Approve the listed groups. admin-page must be explicit: its code can act as the signed-in admin.
        #[arg(long, value_delimiter = ',')]
        approve: Vec<String>,
    },
    /// Replace an installed package without changing its enabled state.
    Update {
        directory: std::path::PathBuf,
        /// Approve groups newly requested by this version.
        #[arg(long)]
        approve_new_capabilities: bool,
        /// Approve a new or changed attachment editor destination for this package.
        #[arg(long)]
        approve_editor_destination: bool,
    },
    /// Enable the specified installed digest without changing its approvals.
    Enable { id: String, digest: String },
    /// Disable the specified installed digest.
    Disable { id: String, digest: String },
    /// Uninstall this exact installed package; keep its immutable version pins.
    Uninstall { id: String, digest: String },
    /// Print installed versions and digests.
    List,
}

#[derive(Clone, Debug)]
pub struct MediaBase(pub Option<url::Url>);

impl std::str::FromStr for MediaBase {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> anyhow::Result<Self> {
        if value.is_empty() {
            return Ok(Self(None));
        }
        let url = url::Url::parse(value)?;
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
            None => false,
        };
        anyhow::ensure!(
            (url.scheme() == "https" || url.scheme() == "http" && loopback)
                && url.host().is_some() && url.username().is_empty() && url.password().is_none()
                && url.query().is_none() && url.fragment().is_none(),
            "expected an HTTPS bucket URL without credentials, query or fragment (HTTP allowed on loopback)"
        );
        Ok(Self(Some(url)))
    }
}

impl Config {
    pub fn uses_public_media(&self) -> bool {
        self.s3_public_base_url.0.is_some()
    }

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
        self.smtp.validate(&public, self.signup_email_required)?;
        if let Some(widget) = &self.captcha_widget_origin {
            super::signup_captcha::validate_origin(&public, widget)?;
        }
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
            (64..=16_384).contains(&self.note_attachment_hq_max_edge),
            "NOTE_ATTACHMENT_HQ_MAX_EDGE must be between 64 and 16384"
        );
        anyhow::ensure!(
            (1024..=64 * 1024 * 1024).contains(&self.note_attachment_hq_max_bytes),
            "NOTE_ATTACHMENT_HQ_MAX_BYTES must be between 1 KiB and 64 MiB"
        );
        anyhow::ensure!(
            (64..=4096).contains(&self.note_attachment_preview_edge),
            "NOTE_ATTACHMENT_PREVIEW_EDGE must be between 64 and 4096"
        );
        anyhow::ensure!(
            (1024..=16 * 1024 * 1024).contains(&self.note_attachment_preview_max_bytes),
            "NOTE_ATTACHMENT_PREVIEW_MAX_BYTES must be between 1 KiB and 16 MiB"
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

#[cfg(test)]
mod tests {
    use super::MediaBase;

    #[test]
    fn db_pool_size_accepts_only_configured_range() {
        use clap::Parser;

        for size in ["1", "30"] {
            let config = super::Config::parse_from(["test", "--db-pool-size", size]);
            assert!(config.validate().is_ok(), "rejected {size}");
        }
        for size in ["0", "31"] {
            let config = super::Config::parse_from(["test", "--db-pool-size", size]);
            assert!(config.validate().is_err(), "accepted {size}");
        }
    }

    #[test]
    fn note_attachment_limits_default_and_validate() {
        use clap::Parser;
        let config = super::Config::parse_from(["test"]);
        assert_eq!(config.note_attachment_hq_max_edge, 8192);
        assert_eq!(config.note_attachment_hq_max_bytes, 12 * 1024 * 1024);
        assert_eq!(config.note_attachment_preview_edge, 960);
        assert_eq!(config.note_attachment_preview_max_bytes, 512 * 1024);
        assert!(config.validate().is_ok());

        let too_wide =
            super::Config::parse_from(["test", "--note-attachment-hq-max-edge", "16385"]);
        assert!(too_wide.validate().is_err());

        let huge_preview =
            super::Config::parse_from(["test", "--note-attachment-preview-edge", "4097"]);
        assert!(huge_preview.validate().is_err());

        let empty_preview_cap =
            super::Config::parse_from(["test", "--note-attachment-preview-max-bytes", "512"]);
        assert!(empty_preview_cap.validate().is_err());
    }

    #[test]
    fn public_base_knob_and_rejected_inputs() {
        assert!("".parse::<MediaBase>().unwrap().0.is_none());
        for bad in [
            "https://media.example.org?X-Amz-Signature=1",
            "https://media.example.org/#p",
            "https://key:secret@media.example.org",
            "http://media.example.org",
            "http://silo:9000/nyatilake",
            "s3://bucket/prefix",
            "not a url",
        ] {
            assert!(bad.parse::<MediaBase>().is_err(), "accepted {bad}");
        }
    }
}
