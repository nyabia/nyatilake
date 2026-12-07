use super::fetch::{destination_denied, retryable_status, supported_content_type, Temporary};
use anyhow::{ensure, Context};
use reqwest::{
    header::{ACCEPT, CONTENT_TYPE},
    StatusCode,
};
use reqwest_middleware::ClientWithMiddleware;
use serde::Deserialize;
use url::{Position, Url};

#[derive(Deserialize)]
struct Descriptor {
    subject: String,
    #[serde(default)]
    aliases: Vec<String>,
    links: Vec<Link>,
}

#[derive(Deserialize)]
struct Link {
    rel: String,
    #[serde(rename = "type")]
    mime: Option<String>,
    href: Option<Url>,
}

impl Link {
    fn is_activitypub_self(&self) -> bool {
        self.rel == "self" && self.mime.as_deref().is_some_and(supported_content_type)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WebFingerFailure {
    NotFound,
    Denied,
}

impl std::fmt::Display for WebFingerFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotFound => "WebFinger account not found",
            Self::Denied => "WebFinger destination rejected",
        })
    }
}

impl std::error::Error for WebFingerFailure {}

fn check_status(status: StatusCode) -> anyhow::Result<()> {
    match status {
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(WebFingerFailure::NotFound.into()),
        status if retryable_status(status) => Err(Temporary.into()),
        status if status.is_success() => Ok(()),
        _ => anyhow::bail!("invalid discovery response status"),
    }
}

#[derive(Eq, Hash, PartialEq)]
pub(super) struct Handle {
    pub(super) name: String,
    pub(super) origin: Url,
}

pub(super) fn authority(url: &Url) -> &str {
    &url[Position::BeforeHost..Position::AfterPort]
}

impl Handle {
    pub(super) fn parse(input: &str, fixture_origins: &[String]) -> anyhow::Result<Self> {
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
                    .any(|c| c.is_whitespace() || c.is_control() || "/?#:@".contains(c)),
            "invalid account name"
        );
        ensure!(
            !host.is_empty()
                && !host
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "/?#@\\%".contains(c)),
            "invalid account host"
        );
        let mut origin = Url::parse(&format!("https://{host}"))?;
        if !fixture_origins.is_empty() {
            let plain = format!("http://{}", authority(&origin));
            if fixture_origins.contains(&plain) {
                origin = Url::parse(&plain)?;
            }
        }
        // Preserve username spelling: some peers serve distinct case variants.
        Ok(Self {
            name: name.to_owned(),
            origin,
        })
    }

    fn resource(&self) -> String {
        acct(&self.name, &self.origin)
    }

    pub(super) fn claimed_by(&self, value: &serde_json::Value) -> bool {
        value
            .get("webfinger")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|claim| same_alias(claim, &self.resource()))
    }

    pub(super) async fn actor_url(&self, client: &ClientWithMiddleware) -> anyhow::Result<Url> {
        let resource = self.resource();
        let doc = webfinger(client, &self.origin, &resource).await?;
        ensure!(
            doc.subject.eq_ignore_ascii_case(&resource),
            "discovery subject differs"
        );
        doc.actor_url().context("missing ActivityPub actor")
    }

    pub(super) async fn confirm_alias(
        &self,
        client: &ClientWithMiddleware,
        actor_url: &Url,
        actor_name: &str,
    ) -> anyhow::Result<()> {
        let canonical = acct(actor_name, actor_url);
        let doc = webfinger(client, actor_url, &canonical).await?;
        ensure!(
            doc.confirms_alias(&canonical, &self.resource(), actor_url),
            "actor origin did not confirm alias"
        );
        Ok(())
    }
}

fn acct(name: &str, url: &Url) -> String {
    format!("acct:{name}@{}", authority(url))
}

async fn webfinger(
    client: &ClientWithMiddleware,
    origin: &Url,
    resource: &str,
) -> anyhow::Result<Descriptor> {
    let mut url = origin.clone();
    url.set_query(None);
    url.set_path("/.well-known/webfinger");
    url.query_pairs_mut().append_pair("resource", resource);

    let mut r = client
        .get(url)
        .header(ACCEPT, "application/jrd+json, application/json")
        .send()
        .await
        .map_err(|error| {
            if destination_denied(&error) {
                anyhow::Error::new(WebFingerFailure::Denied)
            } else {
                anyhow::Error::new(Temporary)
            }
        })?;
    check_status(r.status())?;
    ensure!(
        matches!(
            r.headers()
                .get(CONTENT_TYPE)
                .and_then(|h| h.to_str().ok())
                .map(|s| s.split(';').next().unwrap_or("").trim()),
            Some("application/jrd+json" | "application/json")
        ),
        "invalid discovery response"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|_| Temporary)? {
        ensure!(
            bytes.len().saturating_add(chunk.len()) <= 64 * 1024,
            "discovery document too large"
        );
        bytes.extend_from_slice(&chunk);
    }

    Ok(serde_json::from_slice(&bytes)?)
}

impl Descriptor {
    fn actor_url(self) -> Option<Url> {
        self.links
            .into_iter()
            .filter(Link::is_activitypub_self)
            .find_map(|link| link.href)
    }

    fn confirms_alias(&self, canonical: &str, requested: &str, actor_url: &Url) -> bool {
        // A canonical self link by itself says nothing about the foreign handle.
        self.links
            .iter()
            .filter(|link| link.is_activitypub_self())
            .find_map(|link| link.href.as_ref())
            == Some(actor_url)
            && (same_alias(&self.subject, requested)
                || (self.subject.eq_ignore_ascii_case(canonical)
                    && self
                        .aliases
                        .iter()
                        .any(|alias| same_alias(alias, requested))))
    }
}

// Preserve the requested local part for cross-origin proof. The actor's
// authority over the handle must not depend on another case variant.
fn same_alias(left: &str, right: &str) -> bool {
    match (left.rsplit_once('@'), right.rsplit_once('@')) {
        (Some((left_name, left_host)), Some((right_name, right_host))) => {
            left_name == right_name && left_host.eq_ignore_ascii_case(right_host)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn actor_lookup_cross_origin_alias_requires_backlink_to_exact_handle_and_actor() {
        use dioxus::server::axum::{extract::OriginalUri, routing::get, Json, Router};
        use serde_json::json;
        use std::sync::{
            atomic::{AtomicU8, Ordering},
            Arc,
        };

        let names = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let actors = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alias_origin = format!("http://{}", names.local_addr().unwrap());
        let ap_origin = format!("http://{}", actors.local_addr().unwrap());
        let handle = Handle::parse(
            &format!("alice@{}", names.local_addr().unwrap()),
            std::slice::from_ref(&alias_origin),
        )
        .unwrap();
        let actor_id: Url = format!("{ap_origin}/users/alice").parse().unwrap();
        let mode = Arc::new(AtomicU8::new(0));

        let resource = handle.resource();
        let self_link =
            |url: &Url| json!({"rel":"self", "type":"application/activity+json", "href":url});
        let alias_doc = json!({"subject":resource, "links":[self_link(&actor_id)]});
        let name_server = Router::new().route(
            "/.well-known/webfinger",
            get(move || {
                let doc = alias_doc.clone();
                async move { Json(doc) }
            }),
        );
        let actor_server = Router::new().route("/.well-known/webfinger", get({
            let mode = Arc::clone(&mode);
            let actor_id = actor_id.clone();
            move |OriginalUri(request): OriginalUri| {
                let mut self_url = actor_id.clone();
                let canonical = acct("alice", &actor_id);
                let mut doc = match mode.load(Ordering::SeqCst) {
                    0 => json!({"subject":canonical}),
                    1 => json!({"subject":canonical, "aliases":[resource.replace("alice@", "Alice@")]}),
                    2 => {
                        self_url.set_path("/users/other");
                        json!({"subject":resource})
                    }
                    _ => json!({"subject":canonical, "aliases":[resource]}),
                };
                doc["links"] = json!([self_link(&self_url)]);
                let target = request.query().and_then(|query| {
                    url::form_urlencoded::parse(query.as_bytes())
                        .find_map(|(key, value)| (key == "resource").then_some(value))
                });
                assert_eq!(target.as_deref(), Some(canonical.as_str()));
                async move { Json(doc) }
            }
        }));
        let name_server = tokio::spawn(async move {
            dioxus::server::axum::serve(names, name_server)
                .await
                .unwrap()
        });
        let actor_server = tokio::spawn(async move {
            dioxus::server::axum::serve(actors, actor_server)
                .await
                .unwrap()
        });
        let client =
            super::super::network::transport_test_client(&[alias_origin, ap_origin]).unwrap();
        assert_eq!(handle.actor_url(&client).await.unwrap(), actor_id);
        for invalid_mode in [0, 1, 2] {
            mode.store(invalid_mode, Ordering::SeqCst);
            assert!(handle
                .confirm_alias(&client, &actor_id, "alice")
                .await
                .is_err());
        }
        mode.store(3, Ordering::SeqCst);
        assert!(handle
            .confirm_alias(&client, &actor_id, "alice")
            .await
            .is_ok());
        assert!(handle.claimed_by(&json!({"webfinger": handle.resource()})));
        assert!(!handle.claimed_by(&json!({"webfinger": "acct:alice@unrelated.example"})));
        name_server.abort();
        actor_server.abort();
    }

    #[test]
    fn webfinger_missing_is_separate_from_temporary_and_other_failures() {
        for status in [StatusCode::NOT_FOUND, StatusCode::GONE] {
            assert_eq!(
                check_status(status)
                    .unwrap_err()
                    .downcast_ref::<WebFingerFailure>(),
                Some(&WebFingerFailure::NotFound),
            );
        }
        for status in [StatusCode::TOO_MANY_REQUESTS, StatusCode::BAD_GATEWAY] {
            assert!(check_status(status).unwrap_err().is::<Temporary>());
        }
        assert!(!check_status(StatusCode::FORBIDDEN)
            .unwrap_err()
            .is::<WebFingerFailure>());
    }
}
