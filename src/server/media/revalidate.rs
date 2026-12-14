use super::{storage, stream_body_with_etag};
use crate::server::db;
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        http::{header, HeaderMap, HeaderValue, StatusCode},
        response::{IntoResponse, Response},
    },
};
use sha2::{Digest, Sha256};

pub(in crate::server) fn matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|value| value == "*" || value.strip_prefix("W/").unwrap_or(value) == etag)
}

/// A version-specific object key supplies a validator without exposing the path.
pub(in crate::server) async fn stored(
    key: &str,
    mime: &str,
    size: u64,
    headers: &HeaderMap,
) -> Result<Response, ServerFnError> {
    let mut tag = [b'"'; 66];
    data_encoding::HEXLOWER.encode_mut(&Sha256::digest(key.as_bytes()), &mut tag[1..65]);
    let etag = std::str::from_utf8(&tag).expect("quoted hex digest");
    let mut response = if matches(headers, etag) {
        storage().stat(key).await.map_err(db::internal)?;
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        stream_body_with_etag(key, mime, size, headers, Some(etag)).await?
    };
    let values = response.headers_mut();
    values.insert(
        header::ETAG,
        HeaderValue::from_bytes(&tag).expect("quoted hex digest"),
    );
    values.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    Ok(response)
}
