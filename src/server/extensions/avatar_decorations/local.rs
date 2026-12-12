use super::{
    active, auth, config, db, profile_media_visible, username_allowed, Preset, ServerFnError,
    StatusCode, Value, STORAGE_KEY,
};
use crate::{
    extensions::avatar_decorations::Settings,
    models::account::Account,
    server::{accounts::UserRow, federation::outgoing, outbox, schema::accounts, sql::lower},
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::{
    body::to_bytes,
    extract::Request,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Selection {
    pub preset: Preset,
    pub published: bool,
}

pub(super) fn selection(stored: &Value) -> Option<Selection> {
    Selection::deserialize(stored.get(STORAGE_KEY)?).ok()
}

pub(crate) async fn settings(user: &UserRow) -> Result<Option<Settings>, ServerFnError> {
    let mut conn = db::connection().await?;
    let access = active(&mut conn).await?;
    if access.presets.is_empty() {
        return Ok(None);
    }
    let current = selection(&user.extension_properties)
        .filter(|value| access.presets.contains(&value.preset));
    Ok(Some(Settings {
        presets: access.presets,
        selected: current.map(|value| value.preset),
        published: current.is_some_and(|value| value.published),
    }))
}

pub(crate) async fn assign(
    user: &UserRow,
    expected: &str,
    preset: Option<Preset>,
    publish: bool,
) -> Result<Account, ServerFnError> {
    auth::ensure_local_actor(user)?;
    auth::require_expected_account(&user.id, Some(expected))?;
    let mut conn = db::connection().await?;
    let updated = (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            outbox::ensure_outbox_budget(conn).await?;
            let current = accounts::table
                .find(&user.id)
                .filter(accounts::is_suspended.eq(false))
                .select(UserRow::as_select())
                .for_update()
                .first::<UserRow>(conn)
                .await?;
            auth::ensure_local_actor(&current)?;
            super::super::lock_catalog(conn).await?;
            let access = active(conn).await?;
            if !access.enabled || preset.is_some_and(|value| !access.presets.contains(&value)) {
                return Err(auth::error(409, "사용할 수 없는 아바타 장식입니다.").into());
            }
            let next = preset.map(|preset| Selection {
                preset,
                published: publish,
            });
            let previous = selection(&current.extension_properties);
            if next == previous {
                return Ok(current);
            }

            let mut stored = current.extension_properties;
            let fields = stored
                .as_object_mut()
                .ok_or_else(|| db::internal("profile properties must be an object"))?;
            if let Some(next) = next {
                fields.insert(STORAGE_KEY.to_owned(), json!(next));
            } else {
                fields.remove(STORAGE_KEY);
            }
            let updated = diesel::update(accounts::table.find(&user.id))
                .set(accounts::extension_properties.eq(stored))
                .returning(UserRow::as_returning())
                .get_result::<UserRow>(conn)
                .await?;
            if next.is_some_and(|value| value.published)
                || previous.is_some_and(|value| value.published)
            {
                outgoing::enqueue_actor_updated(conn, &user.id).await?;
            }
            outbox::emit_event(
                conn,
                "settings.updated",
                &user.id,
                1,
                json!({"account_id": user.id}),
            )
            .await?;
            Ok(updated)
        })
        .await
        .map_err(|err| err.0)?;
    Ok(updated.account(false))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserLookup {
    username: String,
    host: Option<String>,
}

pub(in crate::server) async fn users_show(request: Request) -> Response {
    let mut response = lookup(request).await.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        dioxus::server::axum::http::HeaderValue::from_static(super::NO_STORE),
    );
    response
}

async fn lookup(request: Request) -> Result<Json<Value>, StatusCode> {
    let missing = StatusCode::NOT_FOUND;
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    if !config().federation_enabled {
        return Err(missing);
    }
    let mut conn = db::connection().await.map_err(|_| unavailable)?;
    let access = active(&mut conn).await.map_err(|_| unavailable)?;
    if access.presets.is_empty() {
        return Err(missing);
    }
    drop(conn);

    let json = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !json.is_some_and(|value| {
        value
            .split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let body = to_bytes(request.into_body(), 1024)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let UserLookup { username, host } =
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let username = username.trim();
    if host.is_some() || !username_allowed(username) {
        return Err(missing);
    }

    let mut conn = db::connection().await.map_err(|_| unavailable)?;
    let row = accounts::table
        .filter(accounts::host.is_null())
        .filter(lower(accounts::username).eq(username.to_ascii_lowercase()))
        .filter(profile_media_visible(None))
        .select((
            accounts::id,
            accounts::username,
            accounts::extension_properties,
        ))
        .first::<(String, String, Value)>(&mut conn)
        .await
        .optional()
        .map_err(|_| unavailable)?;
    let Some((id, username, stored)) = row else {
        return Err(missing);
    };
    let access = active(&mut conn).await.map_err(|_| unavailable)?;
    if access.presets.is_empty() {
        return Err(missing);
    }
    let decorations: Vec<_> = selection(&stored)
        .filter(|value| value.published && access.presets.contains(&value.preset))
        .and_then(|value| public_decoration(value.preset))
        .into_iter()
        .collect();
    Ok(Json(
        json!({"id": id, "username": username, "host": null, "avatarDecorations": decorations}),
    ))
}

fn public_decoration(preset: Preset) -> Option<Value> {
    let base = crate::server::federation::attachments::direct_https_url(&config().public_url)?;
    let url = base.join(&preset.image_path()).ok()?;
    Some(json!({"id": preset.id(), "url": url}))
}
