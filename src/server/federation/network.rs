//! Network boundary for remote ActivityPub requests.
//! The resolver returns the vetted addresses to the connector itself, avoiding
//! the check-then-resolve race. Fixture exceptions are exact loopback origins.
pub(in crate::server) mod media;

use async_trait::async_trait;
use dioxus::server::axum::http::Extensions;
use ipnet::IpNet;
use reqwest::{
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
    Request, Response, Url,
};
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware, Middleware, Next};
use std::{
    collections::HashSet,
    io,
    net::IpAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};

fn forbidden() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "federation destination is not allowed",
    )
}

// Conservatively reject IANA special-purpose ranges, including tunneling and
// translation ranges. Restrict IPv6 to the global unicast block before exclusions.
pub(super) fn public_unicast(ip: IpAddr) -> bool {
    static DENY: OnceLock<Vec<IpNet>> = OnceLock::new();
    static V6_GLOBAL: OnceLock<IpNet> = OnceLock::new();
    let denied = DENY.get_or_init(|| {
        [
            "0.0.0.0/8",
            "10.0.0.0/8",
            "100.64.0.0/10",
            "127.0.0.0/8",
            "169.254.0.0/16",
            "172.16.0.0/12",
            "192.0.0.0/24",
            "192.0.2.0/24",
            "192.88.99.0/24",
            "192.168.0.0/16",
            "198.18.0.0/15",
            "198.51.100.0/24",
            "203.0.113.0/24",
            "224.0.0.0/3",
            "2001::/23",
            "2001:db8::/32",
            "2002::/16",
            "3fff::/20",
        ]
        .iter()
        .map(|net| net.parse().expect("static IP network"))
        .collect()
    });

    if ip.is_ipv6()
        && !V6_GLOBAL
            .get_or_init(|| "2000::/3".parse().unwrap())
            .contains(&ip)
    {
        return false;
    }
    !denied.iter().any(|net| net.contains(&ip))
}

pub(super) fn allowed_url(url: &Url, is_fixture: impl FnOnce(&str) -> bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return false;
    }
    (url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && matches!(url.host(), Some(url::Host::Domain(host)) if !host.trim_end_matches('.').eq_ignore_ascii_case("localhost")))
        || is_fixture(&url.origin().ascii_serialization())
}

#[derive(Clone)]
struct DestinationPolicy {
    fixture_origins: Arc<HashSet<String>>,
}
impl DestinationPolicy {
    fn allows(&self, url: &Url) -> bool {
        allowed_url(url, |origin| self.fixture_origins.contains(origin))
    }
    fn permits_loopback_name(&self, host: &str) -> bool {
        host.eq_ignore_ascii_case("localhost") && !self.fixture_origins.is_empty()
    }
}

struct SafeResolver(DestinationPolicy);
impl Resolve for SafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let policy = self.0.clone();
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let fixture = policy.permits_loopback_name(&host);
            if addresses.is_empty()
                || addresses.iter().any(|a| {
                    if fixture {
                        !a.ip().is_loopback()
                    } else {
                        !public_unicast(a.ip())
                    }
                })
            {
                return Err(forbidden().into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[async_trait]
impl Middleware for DestinationPolicy {
    async fn handle(
        &self,
        request: Request,
        extensions: &mut Extensions,
        next: Next<'_>,
    ) -> reqwest_middleware::Result<Response> {
        if !self.allows(request.url()) {
            return Err(reqwest_middleware::Error::middleware(forbidden()));
        }
        next.run(request, extensions).await
    }
}

struct DomainModeration;

#[async_trait]
impl Middleware for DomainModeration {
    async fn handle(
        &self,
        request: Request,
        extensions: &mut Extensions,
        next: Next<'_>,
    ) -> reqwest_middleware::Result<Response> {
        let mut conn = super::db::connection()
            .await
            .map_err(|e| reqwest_middleware::Error::middleware(io::Error::other(e.to_string())))?;
        let delivery = request.method() == reqwest::Method::POST;
        let allowed = super::policy::allowed(&mut conn, request.url(), delivery)
            .await
            .map_err(reqwest_middleware::Error::middleware)?;
        if !allowed {
            return Err(reqwest_middleware::Error::middleware(forbidden()));
        }
        drop(conn);
        next.run(request, extensions).await
    }
}

/// Construct the only HTTP client allowed to contact remote federation servers.
/// Fixture origins use loopback and retain normal HTTPS certificate validation.
pub fn client(fixture_origins: &[String]) -> anyhow::Result<ClientWithMiddleware> {
    Ok(builder(fixture_origins)?.with(DomainModeration).build())
}

#[cfg(test)]
pub(super) fn transport_test_client(
    fixture_origins: &[String],
) -> anyhow::Result<ClientWithMiddleware> {
    Ok(builder(fixture_origins)?.build())
}

fn builder(fixture_origins: &[String]) -> anyhow::Result<ClientBuilder> {
    let mut origins = HashSet::new();
    for origin in fixture_origins {
        let url = Url::parse(origin)?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && (url.port().is_some() || url.scheme() == "https")
                && matches!(
                    url.host(),
                    Some(url::Host::Domain("localhost"))
                        | Some(url::Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
                        | Some(url::Host::Ipv6(std::net::Ipv6Addr::LOCALHOST))
                ),
            "fixture origin must be an explicit loopback origin"
        );
        origins.insert(url.origin().ascii_serialization());
    }

    let policy = DestinationPolicy {
        fixture_origins: Arc::new(origins),
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("NyatiLake/", env!("CARGO_PKG_VERSION")))
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .dns_resolver(Arc::new(SafeResolver(policy.clone())))
        .build()?;
    Ok(ClientBuilder::new(client).with(policy))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocks_ssrf_unspecified_and_mapped_addresses() {
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.169.254",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "3fff::1",
            "::",
            "2002:7f00:1::",
        ] {
            assert!(!public_unicast(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_unicast("1.1.1.1".parse().unwrap()));
        assert!(public_unicast("2606:4700:4700::1111".parse().unwrap()));
    }
}
