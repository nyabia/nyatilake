use super::{
    actor::{self, Person},
    context,
    fetch::FetchBudget,
    network, peer, receive as domain,
    reference::{Missing, ReferenceKind, Resolution},
    signature,
};
use anyhow::{ensure, Context};
use dioxus::server::axum::{
    body::to_bytes,
    extract::Request,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::sync::LazyLock;
use tokio::sync::Semaphore;
use url::Url;

static ADMISSION: LazyLock<Semaphore> =
    LazyLock::new(|| Semaphore::new(crate::server::config().limits.inbox_concurrency));
#[derive(Debug)]
pub(crate) struct Retryable;
impl std::fmt::Display for Retryable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("temporary federation failure")
    }
}
impl std::error::Error for Retryable {}

pub(crate) fn is_retryable(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        if cause.is::<Retryable>() || cause.is::<super::fetch::Temporary>() {
            return true;
        }
        match cause.downcast_ref::<diesel::result::Error>() {
            Some(diesel::result::Error::NotFound) => false,
            Some(diesel::result::Error::DatabaseError(kind, _)) => !matches!(
                kind,
                diesel::result::DatabaseErrorKind::UniqueViolation
                    | diesel::result::DatabaseErrorKind::ForeignKeyViolation
                    | diesel::result::DatabaseErrorKind::RestrictViolation
                    | diesel::result::DatabaseErrorKind::NotNullViolation
                    | diesel::result::DatabaseErrorKind::CheckViolation
                    | diesel::result::DatabaseErrorKind::ExclusionViolation
            ),
            Some(_) => true,
            None => false,
        }
    })
}

pub async fn receive(request: Request) -> Response {
    if !super::super::config().federation_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(_permit) = ADMISSION.try_acquire() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut verified = None;
    let status = match tokio::time::timeout(
        std::time::Duration::from_secs(25),
        receive_inner(request, &mut verified),
    )
    .await
    {
        Ok(Ok(())) => StatusCode::ACCEPTED,
        Ok(Err(error)) if is_retryable(&error) => StatusCode::SERVICE_UNAVAILABLE,
        Ok(Err(_)) => StatusCode::BAD_REQUEST,
        Err(_) => StatusCode::REQUEST_TIMEOUT,
    };
    if let Some(peer) = verified {
        peer::received(peer, status).await;
    }
    status.into_response()
}
async fn receive_inner(
    request: Request,
    verified: &mut Option<peer::Authority>,
) -> anyhow::Result<()> {
    let (parts, body) = request.into_parts();
    let mime = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mime = mime.split(';').next().unwrap_or("").trim();
    ensure!(
        mime.eq_ignore_ascii_case("application/activity+json")
            || mime.eq_ignore_ascii_case("application/ld+json"),
        "invalid inbox media type"
    );

    let public = Url::parse(&super::origin())?;
    let authority = match public.port() {
        Some(p) => format!("{}:{p}", public.host_str().context("public host")?),
        None => public.host_str().context("public host")?.to_owned(),
    };
    ensure!(
        parts
            .headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|h| h.eq_ignore_ascii_case(&authority)),
        "incorrect host"
    );

    let bytes = to_bytes(body, context::MAX_DOCUMENT_BYTES)
        .await
        .context("reading inbox document")?;
    // Verify signed digest coverage before fetching any attacker-chosen URL.
    let sig = signature::prepare(&parts.headers, &parts.method, &parts.uri, &bytes)?;
    let activity = context::parse(&bytes)?;
    let actor_uri: Url = activity
        .get("actor")
        .and_then(serde_json::Value::as_str)
        .context("missing actor")?
        .parse()?;
    ensure!(
        actor_uri.origin() != public.origin(),
        "remote actor cannot be local"
    );

    let client = network::client(&super::super::config().federation_test_origins)?;
    let mut budget = FetchBudget::default();
    let signer = super::instance::InstanceActor::get().await?;
    let raw = budget.canonical(&client, &actor_uri, 0, signer).await?;
    let person = Person::deserialize(&raw)?;
    actor::verify_person(&person, &actor_uri)?;
    signature::verify(
        &sig,
        &person.public_key.id,
        &person.public_key.public_key_pem,
    )?;
    let authority = peer::Authority::from_url(&actor_uri).context("invalid verified authority")?;
    let _peer_slot = peer::Admission::acquire(verified.insert(authority)).ok_or(Retryable)?;

    let mut notes = Vec::new();
    let mut attempted = Vec::new();
    let mut authorization = None;
    loop {
        let resolution = Resolution {
            notes: &notes,
            attempted: &attempted,
            authorization: authorization.as_ref(),
        };
        let error = match domain::receive(&raw, &actor_uri, &activity, resolution).await {
            Ok(Some(actor)) => {
                let kind = activity["type"].as_str();
                let object = &activity["object"];
                let refresh = kind == Some("Update")
                    && matches!(
                        object["type"].as_str(),
                        Some("Person" | "Application" | "Service")
                    )
                    && object["id"].as_str() == Some(actor_uri.as_str());
                if refresh || matches!(kind, Some("Create" | "Follow" | "Accept" | "Announce")) {
                    if let Err(error) = super::featured::refresh(
                        &raw,
                        &actor,
                        refresh,
                        &client,
                        &mut budget,
                        signer,
                    )
                    .await
                    {
                        tracing::debug!(
                            retryable = is_retryable(&error),
                            "remote pins were not refreshed"
                        );
                    }
                }
                return Ok(());
            }
            Ok(None) => return Ok(()),
            Err(error) => error,
        };
        let Some(missing) = error.downcast_ref::<Missing>() else {
            return Err(error);
        };
        let kind = missing.kind();
        if !resolution.discover(kind) {
            return Err(error);
        }
        attempted.push(kind);
        if kind == ReferenceKind::QuoteAuthorization {
            let fetched = budget.canonical(&client, missing.uri(), 2, signer).await;
            // A response to our durable request must remain retryable on a temporary
            // issuer outage. Optional third-party card discovery can still fall back.
            authorization = if activity["type"] == "Accept" {
                Some(fetched?)
            } else {
                fetched.ok()
            };
        } else {
            match missing
                .fetch(&client, &mut budget, signer, &actor_uri, &notes)
                .await
            {
                Ok(fetched) => notes.push(fetched),
                Err(error) if !missing.optional() => return Err(error),
                Err(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn inbox_create_counts_the_entire_signed_http_envelope() {
        use clap::Parser;
        use dioxus::server::axum::{body::Body, http::Method};
        use serde_json::json;

        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = format!("{}/ap/inbox", super::super::origin());
        let actor = super::super::instance::uri();
        let keys = super::super::instance::KeyPair::generate().await.unwrap();
        let key_id = format!("{actor}#main-key");
        let public = "https://www.w3.org/ns/activitystreams#Public";
        let create = json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{actor}/long-create"), "type": "Create", "actor": actor, "to": [public],
            "object": { "id": format!("{actor}/long-note"), "type": "Note",
                "attributedTo": actor, "content": "<p>먼 곳의 긴 글</p>", "to": [public] }
        });

        for (over, expected) in [
            (0, "remote actor cannot be local"),
            (1, "reading inbox document"),
        ] {
            let mut bytes = serde_json::to_vec(&create).unwrap();
            bytes.pop();
            bytes.extend_from_slice(br#","extensionPadding":""#);
            bytes.resize(context::MAX_DOCUMENT_BYTES + over - 2, b'x');
            bytes.extend_from_slice(br#""}"#);
            let request = Request::<()>::builder()
                .method(Method::POST)
                .uri(url.as_str())
                .header(header::CONTENT_TYPE, "application/activity+json")
                .body(())
                .unwrap();
            let (mut parts, ()) = request.into_parts();
            signature::sign(
                &parts.method,
                &parts.uri,
                &mut parts.headers,
                &bytes,
                &key_id,
                &keys.private_key,
            )
            .unwrap();

            // The local actor guard is after body, digest and JSON checks, with no DB or GET.
            let error = receive_inner(Request::from_parts(parts, Body::from(bytes)), &mut None)
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn only_transient_failures_request_redelivery() {
        assert!(!is_retryable(&anyhow::anyhow!("unknown pending follow")));
        assert!(!is_retryable(&anyhow::Error::new(
            diesel::result::Error::NotFound
        )));
        assert!(is_retryable(&anyhow::Error::new(Retryable)));
        assert!(is_retryable(&anyhow::Error::new(
            diesel::result::Error::RollbackTransaction
        )));
    }
}
