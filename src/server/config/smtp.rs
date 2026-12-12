use clap::{Args, ValueEnum};
use lettre::{
    message::Mailbox, transport::smtp::authentication::Credentials, AsyncSmtpTransport,
    Tokio1Executor,
};
use std::{net::IpAddr, sync::OnceLock, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
enum Mode {
    #[default]
    Tls,
    Starttls,
    LoopbackTest,
}

const SMTP_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Args)]
pub(in crate::server) struct SmtpConfig {
    #[arg(long, env = "NYATILAKE_SMTP_HOST")]
    host: Option<String>,
    #[arg(long, env = "NYATILAKE_SMTP_PORT")]
    port: Option<String>,
    #[arg(long, env = "NYATILAKE_SMTP_MODE")]
    mode: Option<String>,
    #[arg(long, env = "NYATILAKE_SMTP_FROM", hide_env_values = true)]
    from: Option<String>,
    #[arg(skip)]
    mailer: OnceLock<Mailer>,
}

pub(in crate::server) struct Mailer {
    pub from: Mailbox,
    pub transport: AsyncSmtpTransport<Tokio1Executor>,
    pub timeout: Duration,
}

impl SmtpConfig {
    pub(in crate::server) fn mailer(&self) -> Option<&Mailer> {
        self.mailer.get()
    }

    pub(super) fn validate(&self, public: &url::Url, signup_required: bool) -> anyhow::Result<()> {
        let username = credential("NYATILAKE_SMTP_USERNAME")?;
        let password = credential("NYATILAKE_SMTP_PASSWORD")?;
        if let Some(mailer) = self.build(public, signup_required, username, password)? {
            let _ = self.mailer.set(mailer);
        }
        Ok(())
    }

    fn build(
        &self,
        public: &url::Url,
        signup_required: bool,
        username: Option<String>,
        password: Option<String>,
    ) -> anyhow::Result<Option<Mailer>> {
        let credentials = match (username, password) {
            (None, None) => None,
            (Some(name), Some(password)) => Some(Credentials::new(name, password)),
            _ => anyhow::bail!(
                "Set both NYATILAKE_SMTP_USERNAME and NYATILAKE_SMTP_PASSWORD, or neither"
            ),
        };
        let host = nonempty(self.host.as_deref());
        let from = nonempty(self.from.as_deref());
        let port = nonempty(self.port.as_deref());
        let mode = nonempty(self.mode.as_deref());
        let Some((host, from)) = host.zip(from) else {
            anyhow::ensure!(
                host.is_none() && from.is_none() && port.is_none() && mode.is_none()
                    && credentials.is_none() && !signup_required,
                "SMTP and required signup email need both NYATILAKE_SMTP_HOST and NYATILAKE_SMTP_FROM"
            );
            return Ok(None);
        };
        let literal_ip = host.parse::<IpAddr>().ok();
        anyhow::ensure!(
            literal_ip.is_some()
                || (!host.is_empty() && host.len() <= 253 && host.split('.').all(dns_label)),
            "NYATILAKE_SMTP_HOST must be a DNS name or IP address, not a URL"
        );
        let mode = mode
            .map(|value| Mode::from_str(value, false))
            .transpose()
            .map_err(|_| {
                anyhow::anyhow!("NYATILAKE_SMTP_MODE must be tls, starttls or loopback-test")
            })?
            .unwrap_or_default();
        let port = port
            .map(|value| {
                value
                    .parse::<u16>()
                    .ok()
                    .filter(|port| *port > 0)
                    .ok_or_else(|| {
                        anyhow::anyhow!("NYATILAKE_SMTP_PORT must be between 1 and 65535")
                    })
            })
            .transpose()?;
        let (transport, default_port) = match mode {
            Mode::Tls => (AsyncSmtpTransport::<Tokio1Executor>::relay(host), 465),
            Mode::Starttls => (
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
                587,
            ),
            Mode::LoopbackTest => {
                anyhow::ensure!(
                    literal_ip.is_some_and(|ip| ip.is_loopback())
                        && credentials.is_none()
                        && public_is_loopback(public),
                    "loopback-test requires a literal loopback SMTP address, a loopback PUBLIC_URL and no SMTP credentials"
                );
                (
                    Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(
                        host,
                    )),
                    1025,
                )
            }
        };
        anyhow::ensure!(
            mode == Mode::LoopbackTest || public.scheme() == "https",
            "SMTP with TLS requires an HTTPS PUBLIC_URL"
        );
        let mut builder = transport
            .map_err(|_| anyhow::anyhow!("Could not configure SMTP TLS"))?
            .port(port.unwrap_or(default_port))
            .timeout(Some(SMTP_TIMEOUT));
        if let Some(credentials) = credentials {
            builder = builder.credentials(credentials);
        }
        let from = bare_address(from).ok_or_else(|| {
            anyhow::anyhow!("NYATILAKE_SMTP_FROM must be a single bare email address")
        })?;
        Ok(Some(Mailer {
            from: Mailbox::new(None, from),
            transport: builder.build(),
            timeout: SMTP_TIMEOUT,
        }))
    }
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

fn credential(name: &str) -> anyhow::Result<Option<String>> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(None);
    };
    let value = value
        .into_string()
        .ok()
        .filter(|value| !value.contains(['\r', '\n', '\0']))
        .ok_or_else(|| anyhow::anyhow!("{name} must be UTF-8 without line breaks"))?;
    Ok((!value.is_empty()).then_some(value))
}

fn public_is_loopback(public: &url::Url) -> bool {
    match public.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(host)) => host == "localhost",
        None => false,
    }
}

fn dns_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
}

pub(in crate::server) fn bare_address(value: &str) -> Option<lettre::Address> {
    use crate::contracts::auth::EMAIL_ADDRESS_MAX_BYTES;

    if value.len() > EMAIL_ADDRESS_MAX_BYTES || !value.is_ascii() {
        return None;
    }
    let (local, domain) = value.split_once('@')?;
    if local.len() > 64
        || !local.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&ch))
        })
        || !domain.contains('.')
        || !domain.split('.').all(dns_label)
    {
        return None;
    }
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(host: &str, mode: Mode) -> SmtpConfig {
        SmtpConfig {
            host: Some(host.to_owned()),
            port: None,
            mode: Some(mode.to_possible_value().unwrap().get_name().to_owned()),
            from: Some("fixture@example.test".to_owned()),
            mailer: OnceLock::new(),
        }
    }

    #[test]
    fn test_transport_cannot_use_dns_external_origins_or_credentials() {
        let local = url::Url::parse("http://127.0.0.1:8080").unwrap();
        let remote = url::Url::parse("https://example.test").unwrap();
        let loopback = fixture("127.0.0.1", Mode::LoopbackTest);
        assert!(loopback.build(&local, true, None, None).is_ok());
        assert!(loopback.build(&remote, true, None, None).is_err());
        assert!(loopback
            .build(&local, true, Some("user".into()), Some("pass".into()))
            .is_err());
        assert!(fixture("localhost", Mode::LoopbackTest)
            .build(&local, true, None, None)
            .is_err());
        assert!(fixture("192.0.2.1", Mode::LoopbackTest)
            .build(&local, true, None, None)
            .is_err());
    }

    #[test]
    fn empty_compose_values_disable_mail_but_partial_configuration_fails() {
        let local = url::Url::parse("http://localhost:8080").unwrap();
        let mut settings = SmtpConfig {
            host: Some(String::new()),
            port: Some(String::new()),
            mode: Some(String::new()),
            from: Some(String::new()),
            mailer: OnceLock::new(),
        };
        assert!(settings.build(&local, false, None, None).unwrap().is_none());
        assert!(settings.build(&local, true, None, None).is_err());
        settings.host = Some("smtp.example.test".into());
        assert!(settings.build(&local, false, None, None).is_err());
        settings.from = Some("fixture@example.test".into());
        assert!(settings.build(&local, false, None, None).is_err());
    }

    #[test]
    fn smtp_rejects_ambiguous_mailbox_syntax() {
        assert!(bare_address("Some.Name+tag@Example.test").is_some());
        for malformed in [
            "Name <name@example.test>",
            "\"a b\"@example.test",
            "a..b@example.test",
            "a@example.test\r\n",
            "a@example.test,b@example.test",
            "a@bad-.test",
            "a@b@c.test",
        ] {
            assert!(bare_address(malformed).is_none(), "accepted {malformed:?}");
        }
    }
}
