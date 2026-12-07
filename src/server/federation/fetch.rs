//! Bounded, canonical ActivityPub document retrieval; no automatic redirects.
use anyhow::{bail, ensure, Context};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest_middleware::ClientWithMiddleware;
use serde_json::Value;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use url::Url;

const MAX_FETCHES: usize = 6;
const MAX_DEPTH: usize = 2;
use super::context::MAX_DOCUMENT_BYTES;
/// Sender, reply and quote objects, their owners, and quote authorization
/// share the existing aggregate wire cap.
const MAX_TOTAL_BYTES: usize = 4 * MAX_DOCUMENT_BYTES;
const MAX_ELAPSED: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub(crate) struct Temporary;
impl std::fmt::Display for Temporary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("temporary federation fetch failure")
    }
}
impl std::error::Error for Temporary {}

pub(super) fn destination_denied(error: &reqwest_middleware::Error) -> bool {
    use std::error::Error;
    let mut current: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(source) = current {
        if source
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
        {
            return true;
        }
        current = source.source();
    }
    matches!(error, reqwest_middleware::Error::Middleware(cause) if cause.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied))
}

pub struct FetchBudget {
    visited: HashSet<Url>,
    consumed_bytes: usize,
    started: Instant,
}
impl Default for FetchBudget {
    fn default() -> Self {
        Self {
            visited: HashSet::new(),
            consumed_bytes: 0,
            started: Instant::now(),
        }
    }
}
pub(super) fn retryable_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || matches!(status.as_u16(), 408 | 429)
}
pub(super) fn supported_content_type(value: &str) -> bool {
    let mut parts = value.split(';');
    let mime = parts.next().unwrap_or("").trim();
    if mime.eq_ignore_ascii_case("application/activity+json") {
        return true;
    }
    if !mime.eq_ignore_ascii_case("application/ld+json") {
        return false;
    }
    parts.any(|part| {
        let Some((key, value)) = part.trim().split_once('=') else {
            return false;
        };
        key.trim().eq_ignore_ascii_case("profile")
            && value
                .trim()
                .trim_matches('"')
                .split_ascii_whitespace()
                .any(|profile| profile == "https://www.w3.org/ns/activitystreams")
    })
}
impl FetchBudget {
    /// A canonical object ID is fetched exactly once without redirects. Each
    /// nested reference must share this same budget and increase `depth`.
    pub(super) async fn canonical(
        &mut self,
        client: &ClientWithMiddleware,
        url: &Url,
        depth: usize,
        signer: &super::instance::InstanceActor,
    ) -> anyhow::Result<Value> {
        self.canonical_within(client, url, depth, signer, MAX_FETCHES, MAX_DEPTH)
            .await
    }

    pub(super) async fn canonical_featured(
        &mut self,
        client: &ClientWithMiddleware,
        url: &Url,
        depth: usize,
        signer: &super::instance::InstanceActor,
    ) -> anyhow::Result<Value> {
        // Actor, collection, optional first page, and five canonical posts.
        if self.visited.len() >= MAX_FETCHES + 2 || self.consumed_bytes >= MAX_TOTAL_BYTES {
            return Err(Temporary.into());
        }
        self.canonical_within(client, url, depth, signer, MAX_FETCHES + 2, MAX_DEPTH + 1)
            .await
    }

    async fn canonical_within(
        &mut self,
        client: &ClientWithMiddleware,
        url: &Url,
        depth: usize,
        signer: &super::instance::InstanceActor,
        fetches: usize,
        depth_limit: usize,
    ) -> anyhow::Result<Value> {
        ensure!(
            depth <= depth_limit
                && self.visited.len() < fetches
                && self.consumed_bytes < MAX_TOTAL_BYTES,
            "federation fetch budget exceeded"
        );
        ensure!(
            url.fragment().is_none() && self.visited.insert(url.clone()),
            "federation reference cycle or invalid id"
        );
        let remaining = MAX_ELAPSED
            .checked_sub(self.started.elapsed())
            .ok_or(Temporary)?;
        let fetch = async {
            let mut response = client.get(url.clone()).headers(signer.sign_get(url)?).header(ACCEPT, "application/activity+json, application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"").send().await.map_err(|error| if destination_denied(&error) { anyhow::anyhow!("federation destination rejected") } else { anyhow::Error::new(Temporary) })?;
            if retryable_status(response.status()) {
                return Err(anyhow::Error::new(Temporary));
            }
            ensure!(
                response.status().is_success(),
                "federation fetch failed with HTTP {}",
                response.status()
            );
            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            ensure!(
                supported_content_type(content_type),
                "unsupported federation content type"
            );
            if response.content_length().is_some_and(|size| {
                size > MAX_DOCUMENT_BYTES as u64
                    || size > (MAX_TOTAL_BYTES - self.consumed_bytes) as u64
            }) {
                bail!("federation document too large");
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Temporary)? {
                self.consumed_bytes = self
                    .consumed_bytes
                    .checked_add(chunk.len())
                    .context("federation byte budget exceeded")?;
                ensure!(
                    body.len() + chunk.len() <= MAX_DOCUMENT_BYTES
                        && self.consumed_bytes <= MAX_TOTAL_BYTES,
                    "federation byte budget exceeded"
                );
                body.extend_from_slice(&chunk);
            }
            let value = super::context::parse(&body)?;
            let id: Url = value
                .get("id")
                .and_then(Value::as_str)
                .context("document id missing")?
                .parse()?;
            ensure!(&id == url, "canonical id differs from fetched URL");
            Ok(value)
        };
        tokio::time::timeout(remaining, fetch)
            .await
            .map_err(|_| Temporary)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::{
        http::{header, StatusCode},
        response::IntoResponse,
        routing::get,
        Router,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[test]
    fn reference_budget_includes_quote_resolution_without_raising_the_wire_cap() {
        assert_eq!(MAX_FETCHES, 6);
        assert_eq!(MAX_TOTAL_BYTES, 40 * 1024 * 1024);
        assert!(MAX_DOCUMENT_BYTES >= 10 * 1024 * 1024);
    }

    #[test]
    fn retry_only_transient_http_statuses() {
        assert!(retryable_status(StatusCode::SERVICE_UNAVAILABLE));
        assert!(retryable_status(StatusCode::TOO_MANY_REQUESTS));
        assert!(!retryable_status(StatusCode::NOT_FOUND));
        assert!(!retryable_status(StatusCode::FOUND));
    }
    #[test]
    fn requires_activitystreams_media_type_not_upload_json() {
        for mime in [
            "application/json",
            "text/plain",
            "application/ld+json",
            "application/ld+json; profile=\"https://attacker.example/profile\"",
        ] {
            assert!(!supported_content_type(mime), "{mime}");
        }
        for mime in [
            "application/activity+json; charset=utf-8",
            "application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"",
        ] {
            assert!(supported_content_type(mime), "{mime}");
        }
    }

    #[tokio::test]
    async fn canonical_fetch_rejects_redirect_and_forged_identity() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let destination_hits = Arc::new(AtomicUsize::new(0));
        let hits = destination_hits.clone();
        let destination_id = format!("{origin}/destination");
        let app = Router::new()
            .route("/redirect", get(|| async { (StatusCode::FOUND, [(header::LOCATION, "/destination")]) }))
            .route("/destination", get(move || {
                let hits = hits.clone();
                let id = destination_id.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    ([(header::CONTENT_TYPE, "application/activity+json")], serde_json::json!({"@context":"https://www.w3.org/ns/activitystreams","id":id}).to_string()).into_response()
                }
            }))
            .route("/forged", get(|| async {
                ([(header::CONTENT_TYPE, "application/activity+json")], r#"{"@context":"https://www.w3.org/ns/activitystreams","id":"https://victim.example/note"}"#)
            }));

        let server =
            tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await.unwrap() });
        let client =
            super::super::network::transport_test_client(std::slice::from_ref(&origin)).unwrap();
        let signer = super::super::instance::InstanceActor {
            key_id: format!("{origin}/instance#main-key"),
            keys: super::super::instance::KeyPair::generate().await.unwrap(),
        };
        for path in ["redirect", "forged"] {
            let url = format!("{origin}/{path}").parse().unwrap();
            assert!(FetchBudget::default()
                .canonical(&client, &url, 0, &signer)
                .await
                .is_err());
        }
        assert_eq!(destination_hits.load(Ordering::SeqCst), 0);
        let url = format!("{origin}/destination").parse().unwrap();
        assert!(FetchBudget::default()
            .canonical(&client, &url, 0, &signer)
            .await
            .is_ok());
        server.abort();
    }
}
