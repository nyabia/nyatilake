use super::fetch::supported_content_type;
use anyhow::{ensure, Context};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest_middleware::ClientWithMiddleware;
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
struct Descriptor {
    subject: String,
    links: Vec<Link>,
}

#[derive(Deserialize)]
struct Link {
    rel: String,
    #[serde(rename = "type")]
    mime: Option<String>,
    href: Option<Url>,
}

pub(super) async fn actor_url(
    input: &str,
    client: &ClientWithMiddleware,
) -> anyhow::Result<(Url, Option<String>)> {
    let input = input.trim();
    if input.starts_with("https://") || input.starts_with("http://") {
        return Ok((Url::parse(input)?, None));
    }
    let (name, host) = input
        .strip_prefix('@')
        .unwrap_or(input)
        .split_once('@')
        .context("expected a handle")?;
    ensure!(
        !name.is_empty()
            && name.len() <= 100
            && !name
                .chars()
                .any(|c| c.is_whitespace() || "/?#:@".contains(c)),
        "invalid account name"
    );
    ensure!(
        !host.is_empty()
            && !host
                .chars()
                .any(|c| c.is_whitespace() || "/?#@\\%".contains(c)),
        "invalid account host"
    );

    let mut url = Url::parse(&format!("https://{host}"))?;
    let origin = url.origin().ascii_serialization();
    let plain = origin.replacen("https:", "http:", 1);
    if super::super::config()
        .federation_test_origins
        .contains(&plain)
    {
        url.set_scheme("http")
            .map_err(|_| anyhow::anyhow!("invalid fixture URL"))?;
    }
    ensure!(
        url.origin() != Url::parse(&super::origin())?.origin(),
        "account must be remote"
    );
    let handle = format!("acct:{name}@{host}");
    url.set_path("/.well-known/webfinger");
    url.query_pairs_mut().append_pair("resource", &handle);

    let mut r = client
        .get(url)
        .header(ACCEPT, "application/jrd+json, application/json")
        .send()
        .await?;
    ensure!(
        r.status().is_success()
            && matches!(
                r.headers()
                    .get(CONTENT_TYPE)
                    .and_then(|h| h.to_str().ok())
                    .map(|s| s.split(';').next().unwrap_or("").trim()),
                Some("application/jrd+json" | "application/json")
            ),
        "invalid discovery response"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = r.chunk().await? {
        ensure!(
            bytes.len().saturating_add(chunk.len()) <= 64 * 1024,
            "discovery document too large"
        );
        bytes.extend_from_slice(&chunk);
    }

    let doc: Descriptor = serde_json::from_slice(&bytes)?;
    ensure!(
        doc.subject.eq_ignore_ascii_case(&handle),
        "discovery subject differs"
    );
    let uri = doc
        .links
        .into_iter()
        .find_map(|link| {
            (link.rel == "self" && link.mime.as_deref().is_some_and(supported_content_type))
                .then_some(link.href)
                .flatten()
        })
        .context("missing ActivityPub actor")?;
    Ok((uri, Some(name.to_owned())))
}
