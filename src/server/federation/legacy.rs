use super::{db, identity, origin, public};
use crate::server::{
    auth,
    posts::thread,
    schema::{accounts, notes},
};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
    Json,
};
use serde_json::json;

const HTML: &str = "text/html";
const ACTIVITY: &str = "application/activity+json; charset=utf-8";
const LD: &str =
    "application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"; charset=utf-8";

fn preferred(headers: &HeaderMap) -> Option<String> {
    let values = headers
        .get_all(header::ACCEPT)
        .iter()
        .map(|v| v.to_str().unwrap_or(""))
        .collect::<Vec<_>>();
    let field = (!values.is_empty()).then(|| values.join(","));
    negotiator::preferred_media_types(field.as_deref(), Some(&[HTML, ACTIVITY, LD]))
        .into_iter()
        .next()
}

async fn user(id: &str) -> Result<Option<(String, String)>, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    identity::imported_user(&mut conn, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn note_id(id: &str) -> Result<String, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    notes::table
        .filter(notes::misskey_id.eq(id))
        .select(notes::id)
        .first(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)
}

async fn profile_id(name: &str) -> Result<String, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    accounts::table
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .filter(accounts::username.eq(name.to_ascii_lowercase()))
        .select(accounts::id)
        .first(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)
}

async fn html_note(id: &str, req: Request, next: Next) -> Result<Response, StatusCode> {
    let mut headers = HeaderMap::new();
    for cookie in req.headers().get_all(header::COOKIE).iter() {
        headers.append(header::COOKIE, cookie.clone());
    }
    let response = next.run(req).await;
    if response.status() != StatusCode::NOT_FOUND {
        return Ok(response);
    }

    let viewer = auth::current_user_from_headers(&headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let target = thread::redraft_destination(id, viewer.as_ref().map(|u| u.id.as_str()))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(match target {
        Some(path) => Redirect::temporary(&format!("/notes/{path}")).into_response(),
        None => response,
    })
}

pub async fn negotiate(
    State(federation_enabled): State<bool>,
    req: Request,
    next: Next,
) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return next.run(req).await;
    }
    let path = req.uri().path().to_owned();
    let user_id = identity::path_id(&path, "", "/users/");
    let note = identity::path_id(&path, "", "/notes/");
    let handle = identity::path_id(&path, "", "/@");
    if user_id.is_none() && note.is_none() && handle.is_none() {
        return next.run(req).await;
    }

    let format = preferred(req.headers());
    let response = async {
        let Some(mime) = format.as_deref() else {
            return Err(StatusCode::NOT_ACCEPTABLE);
        };
        if mime == HTML {
            if let Some(id) = note {
                return html_note(id, req, next).await;
            }
            if let Some(id) = user_id {
                if let Some((_, name)) = user(id).await? {
                    return Ok(Redirect::temporary(&format!("/@{name}")).into_response());
                }
            }
            return Ok(next.run(req).await);
        }

        if !federation_enabled {
            return Err(StatusCode::NOT_FOUND);
        }
        let mut result = if let Some(id) = note {
            public::web_note(id).await
        } else {
            let id = if let Some(id) = user_id {
                user(id).await?.ok_or(StatusCode::NOT_FOUND)?.0
            } else {
                profile_id(handle.unwrap_or_default()).await?
            };
            super::actor(Path(id)).await
        };

        if result.status().is_success() || (note.is_some() && result.status() == StatusCode::GONE) {
            result.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(if mime == LD { LD } else { ACTIVITY }),
            );
        }
        Ok(result)
    }
    .await;
    let mut response = response.unwrap_or_else(StatusCode::into_response);
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static("Accept"));
    if note.is_some() {
        if format.as_deref() == Some(HTML) {
            response
                .headers_mut()
                .append(header::VARY, HeaderValue::from_static("Cookie"));
        }
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    response
}

pub async fn create(Path(id): Path<String>) -> Result<Response, StatusCode> {
    Ok(public::create_activity(Path(note_id(&id).await?)).await)
}

pub async fn followers(Path(id): Path<String>) -> Result<Response, StatusCode> {
    Ok(public::followers(Path(user(&id).await?.ok_or(StatusCode::NOT_FOUND)?.0)).await)
}

pub async fn outbox(
    Path(id): Path<String>,
    query: Query<public::Page>,
) -> Result<Response, StatusCode> {
    Ok(public::outbox(
        Path(user(&id).await?.ok_or(StatusCode::NOT_FOUND)?.0),
        query,
    )
    .await)
}

pub async fn key(Path(id): Path<String>) -> Result<Response, StatusCode> {
    let (account_id, _) = user(&id).await?.ok_or(StatusCode::NOT_FOUND)?;
    let owner = format!("{}/users/{id}", origin());
    Ok((
        [(header::CONTENT_TYPE, ACTIVITY)],
        Json(json!({
            "@context":["https://www.w3.org/ns/activitystreams","https://w3id.org/security/v1"],
            "id":format!("{owner}/publickey"),"type":"Key","owner":owner,
            "publicKeyPem":super::public_key(&account_id).await?
        })),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn representation_follows_browser_and_activitystreams_preferences() {
        let mut headers = HeaderMap::new();
        assert_eq!(preferred(&headers).as_deref(), Some(HTML));
        for (accept, result) in [
            ("*/*", Some(HTML)),
            ("text/html, application/activity+json;q=0.7", Some(HTML)),
            ("application/activity+json, text/html;q=0.1", Some(ACTIVITY)),
            (
                "application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"",
                Some(LD),
            ),
            ("application/activity+json; charset=utf-8", Some(ACTIVITY)),
            ("image/png", None),
        ] {
            headers.insert(header::ACCEPT, accept.parse().unwrap());
            assert_eq!(preferred(&headers).as_deref(), result);
        }
    }
}
