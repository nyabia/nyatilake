use super::{client, Url};
use dioxus::server::axum::http::{header, HeaderMap, StatusCode};
use std::time::Duration;

pub(in crate::server) const ATTACHMENT_BYTES: usize = 64 * 1024 * 1024;
pub(in crate::server) const AV_BYTES: usize = 128 * 1024 * 1024;
pub(in crate::server) const ICON_BYTES: usize = 16 * 1024 * 1024;

pub(in crate::server) async fn download_same_origin(
    url: Url,
    accept: &'static str,
    limit: usize,
) -> Result<Vec<u8>, StatusCode> {
    let client = client(&crate::server::config().federation_test_origins)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    fetch(&client, url, HeaderMap::new(), accept, limit, true)
        .await
        .map(|(bytes, _)| bytes)
}

pub(in crate::server) async fn download(
    url: Url,
    headers: HeaderMap,
    accept: &'static str,
    limit: usize,
) -> Result<(Vec<u8>, String), StatusCode> {
    let client = client(&crate::server::config().federation_test_origins)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    fetch(&client, url, headers, accept, limit, false).await
}

async fn fetch(
    client: &reqwest_middleware::ClientWithMiddleware,
    url: Url,
    headers: HeaderMap,
    accept: &'static str,
    limit: usize,
    same_origin: bool,
) -> Result<(Vec<u8>, String), StatusCode> {
    let request_origin = same_origin.then(|| url.origin());
    let mut request = client
        .get(url)
        .headers(headers)
        .header(header::ACCEPT, accept);
    let timeout = match limit {
        AV_BYTES => Duration::from_secs(90),
        ATTACHMENT_BYTES => Duration::from_secs(45),
        _ => Duration::from_secs(20),
    };
    let end = tokio::time::Instant::now() + timeout;

    for hop in 0..=3 {
        let mut response = tokio::time::timeout_at(end, request.timeout(timeout).send())
            .await
            .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        match response.status().as_u16() {
            301 | 302 | 303 | 307 | 308 if hop < 3 => {
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(StatusCode::BAD_GATEWAY)?;
                let next = response
                    .url()
                    .join(location)
                    .map_err(|_| StatusCode::BAD_GATEWAY)?;
                if request_origin
                    .as_ref()
                    .is_some_and(|origin| *origin != next.origin())
                {
                    return Err(StatusCode::BAD_GATEWAY);
                }
                // A new request passes moderation and the pinned resolver again. Do not forward credentials.
                request = client.get(next).header(header::ACCEPT, accept);
            }
            200 => {
                return tokio::time::timeout_at(end, body(&mut response, limit))
                    .await
                    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
            }
            401 | 403 | 404 | 410 => return Err(StatusCode::NOT_FOUND),
            _ => return Err(StatusCode::BAD_GATEWAY),
        }
    }
    Err(StatusCode::BAD_GATEWAY)
}

async fn body(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<(Vec<u8>, String), StatusCode> {
    let length = response.content_length();
    if length.is_some_and(|size| size > limit as u64) {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mut bytes = Vec::with_capacity(length.unwrap_or(0).min(64 * 1024) as usize);

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        // Don't let Vec's geometric growth nearly double the per-file memory budget.
        if bytes.len() + chunk.len() > bytes.capacity() && bytes.capacity() > limit / 2 {
            bytes.reserve_exact(limit - bytes.len());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() || length.is_some_and(|size| size != bytes.len() as u64) {
        return Err(StatusCode::BAD_GATEWAY);
    }
    Ok((bytes, mime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::{response::Redirect, routing::get, Router};

    #[tokio::test]
    async fn media_redirect_discards_credentials_and_preserves_byte_limit() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let routes = Router::new()
            .route("/emoji", get(|| async { Redirect::temporary("/file") }))
            .route(
                "/file",
                get(|headers: HeaderMap| async move {
                    if headers.contains_key("signature") {
                        return (StatusCode::FORBIDDEN, "unexpected signature");
                    }
                    (StatusCode::OK, "bytes")
                }),
            );
        let server =
            tokio::spawn(async { dioxus::server::axum::serve(listener, routes).await.unwrap() });
        let client = super::super::transport_test_client(std::slice::from_ref(&origin)).unwrap();
        let url = Url::parse(&format!("{origin}/emoji")).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("signature", "first-request-only".parse().unwrap());

        let (bytes, _) = fetch(&client, url.clone(), headers.clone(), "image/*", 5, false)
            .await
            .unwrap();
        assert_eq!(bytes, b"bytes");
        assert_eq!(
            fetch(&client, url, headers, "image/*", 4, false)
                .await
                .unwrap_err(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        server.abort();
    }

    #[tokio::test]
    async fn origin_pinned_download_rejects_cross_origin_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let routes = Router::new()
            .route("/local", get(|| async { Redirect::temporary("/data") }))
            .route(
                "/elsewhere",
                get(|| async { Redirect::temporary("http://127.0.0.1:1/data") }),
            )
            .route("/data", get(|| async { "metadata" }));
        let server =
            tokio::spawn(async { dioxus::server::axum::serve(listener, routes).await.unwrap() });
        let client = super::super::transport_test_client(std::slice::from_ref(&origin)).unwrap();
        let origin = Url::parse(&origin).unwrap();
        for (path, expected) in [
            ("/local", Ok(b"metadata".to_vec())),
            ("/elsewhere", Err(StatusCode::BAD_GATEWAY)),
        ] {
            let actual = fetch(
                &client,
                origin.join(path).unwrap(),
                HeaderMap::new(),
                "application/json",
                64,
                true,
            )
            .await
            .map(|(bytes, _)| bytes);
            assert_eq!(actual, expected);
        }
        server.abort();
    }
}
