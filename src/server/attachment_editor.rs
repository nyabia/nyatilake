use crate::extensions::separate_site;
use dioxus::prelude::*;
use dioxus::server::axum::{
    extract::Path,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
};
use url::Url;

use crate::ui::ATTACHMENT_EDITOR_BRIDGE as BRIDGE;

pub(super) async fn frame(
    Path((id, session)): Path<(String, String)>,
    headers: HeaderMap,
) -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        render_frame(&id, &session, &headers).await,
    )
}

async fn render_frame(
    id: &str,
    session: &str,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    let session = uuid::Uuid::parse_str(session).map_err(|_| StatusCode::NOT_FOUND)?;
    let user = super::auth::current_user_from_headers(headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    super::auth::ensure_local_actor(&user).map_err(|_| StatusCode::FORBIDDEN)?;

    let action = super::extensions::attachment_actions()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .into_iter()
        .find(|action| action.id == id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let editor = Url::parse(&action.url).map_err(|_| StatusCode::NOT_FOUND)?;
    let app =
        Url::parse(&super::config().public_url).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if !action.is_supported() || !separate_site(&app, &editor) {
        return Err(StatusCode::FORBIDDEN);
    }

    let nonce = uuid::Uuid::new_v4().simple();
    let policy = frame_policy(&editor, nonce).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let app_origin = app.origin().ascii_serialization();
    let body = frame_document(
        &action,
        &user.id,
        &app_origin,
        session,
        nonce,
        super::config().upload_limit_bytes,
    );
    Ok(([(header::CONTENT_SECURITY_POLICY, policy)], Html(body)).into_response())
}

fn frame_policy(
    editor: &Url,
    nonce: uuid::fmt::Simple,
) -> Result<HeaderValue, dioxus::server::axum::http::header::InvalidHeaderValue> {
    let origin = editor.origin().ascii_serialization();
    // Firefox applies frame-src to the editor's blob download as well as frame navigation.
    HeaderValue::from_str(&format!(
        "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'; frame-src {origin} blob:; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'"
    ))
}

fn frame_document(
    action: &crate::extensions::AttachmentAction,
    account_id: &str,
    app_origin: &str,
    session: uuid::Uuid,
    nonce: uuid::fmt::Simple,
    max: u64,
) -> String {
    let attribute = |value: &str| {
        value
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
    };
    let editor_url = attribute(&action.url);
    let protocol = attribute(&action.protocol);
    let action_id = attribute(&action.id);
    let account_id = attribute(account_id);
    format!(
        r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta name="referrer" content="no-referrer"><title>외부 그림 편집기</title><style nonce="{nonce}">html,body,iframe{{display:block;width:100%;height:100%;margin:0;border:0;background:#25252a}}</style></head>
<body data-editor-url="{editor_url}" data-editor-protocol="{protocol}" data-action-id="{action_id}" data-account-id="{account_id}" data-app-origin="{app_origin}" data-session="{}" data-max-bytes="{max}"><iframe id="nyatilake-editor-frame" title="외부 그림 편집기" sandbox="allow-scripts allow-same-origin allow-downloads" referrerpolicy="no-referrer"></iframe><script nonce="{nonce}" src="{BRIDGE}"></script></body></html>"#,
        session.simple()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_policy_allows_the_selected_network_origin_and_blob_exports() {
        let editor = Url::parse("https://drawing.example.org:8443/tools/editor").unwrap();
        let value = frame_policy(&editor, uuid::Uuid::nil().simple()).unwrap();
        let directives = value.to_str().unwrap().split(';').map(str::trim);
        assert_eq!(
            directives
                .filter(|directive| directive.starts_with("frame-src"))
                .collect::<Vec<_>>(),
            ["frame-src https://drawing.example.org:8443 blob:"],
        );
    }
}
