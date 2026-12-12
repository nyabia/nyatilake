mod local;
mod raster;
mod remote;

pub(in crate::server) use local::users_show;
pub(crate) use local::{assign, settings};
pub(crate) use remote::spawn_worker;

use super::{decode, extension_packages};
use crate::{
    extensions::{
        avatar_decorations::{Declaration, Preset, PRESENTATION_KEY},
        AVATAR_DECORATIONS,
    },
    server::{
        auth, config, db,
        federation::{network, policy},
        note_access::profile_media_visible,
        remote_cache,
        schema::{accounts, blocks, federation_actors, site_settings},
    },
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        extract::Path,
        http::{header, HeaderMap, HeaderValue, StatusCode},
        response::{IntoResponse, Response},
    },
};
use serde_json::Value;
use std::collections::HashSet;
use url::Url;

const NO_STORE: &str = "private, no-store";
const STORAGE_KEY: &str = "avatar-decoration-selection";

diesel::table! {
    avatar_decoration_refresh (account_id) {
        account_id -> Text,
        next_at -> Timestamptz,
        claim -> Text,
        version -> Nullable<Text>,
        asset_origins -> Array<Text>,
        actor_username -> Nullable<Text>,
    }
}

diesel::allow_tables_to_appear_in_same_query!(accounts, avatar_decoration_refresh);
diesel::allow_tables_to_appear_in_same_query!(federation_actors, avatar_decoration_refresh);
diesel::allow_tables_to_appear_in_same_query!(blocks, avatar_decoration_refresh);
diesel::allow_tables_to_appear_in_same_query!(site_settings, avatar_decoration_refresh);

#[derive(Default)]
struct Access {
    enabled: bool,
    presets: Vec<Preset>,
    peers: HashSet<String>,
}

async fn active(conn: &mut AsyncPgConnection) -> Result<Access, ServerFnError> {
    let rows = extension_packages::table
        .filter(extension_packages::enabled)
        .filter(extension_packages::approved.contains([AVATAR_DECORATIONS].as_slice()))
        .select(extension_packages::manifest)
        .load::<Value>(conn)
        .await
        .map_err(db::internal)?;
    let mut access = Access::default();
    for row in rows {
        let Some(Declaration { presets, peers }) = decode(row)?.avatar_decorations else {
            continue;
        };
        access.enabled = true;
        for preset in presets {
            if !access.presets.contains(&preset) {
                access.presets.push(preset);
            }
        }
        access
            .peers
            .extend(peers.into_iter().filter_map(|mut peer| {
                let scheme_len = "https://".len();
                peer.strip_prefix("https://")?;
                peer.replace_range(..scheme_len, "");
                Some(peer)
            }));
    }
    access.presets.sort_unstable_by_key(|preset| preset.id());
    Ok(access)
}

pub(in crate::server) fn project_local(stored: &Value) -> Option<String> {
    local::selection(stored).map(|selected| selected.preset.image_path())
}

pub(in crate::server) async fn project_remote<'a>(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    accounts: impl IntoIterator<Item = &'a mut crate::models::account::Account>,
) {
    if !config().federation_enabled {
        return;
    }
    let mut targets: Vec<_> = accounts
        .into_iter()
        .filter(|account| account.host.is_some())
        .collect();
    if targets.is_empty() {
        return;
    }
    let Ok(access) = active(conn).await else {
        return;
    };
    targets.retain(|account| {
        account
            .host
            .as_ref()
            .is_some_and(|host| access.peers.contains(host))
    });
    if targets.is_empty() {
        return;
    }

    let ids: Vec<_> = targets.iter().map(|account| account.id.as_str()).collect();
    let Ok(versions) = remote::versions(conn, viewer, &ids).await else {
        return;
    };
    for account in targets {
        if let Some(version) = versions.get(&account.id) {
            account.extension_properties.insert(
                PRESENTATION_KEY.to_owned(),
                Value::String(format!("/avatar-decoration/{}/{version}", account.id)),
            );
        }
    }
}

pub(in crate::server) async fn image(
    Path((account, version)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let mut response = image_response(&account, &version, &headers)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    response
}

async fn image_response(
    account: &str,
    version: &str,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    let denied = StatusCode::NOT_FOUND;
    let internal = StatusCode::SERVICE_UNAVAILABLE;
    if account == "preset" {
        let preset = Preset::from_id(version).ok_or(denied)?;
        let mut conn = db::connection().await.map_err(|_| internal)?;
        if !active(&mut conn)
            .await
            .map_err(|_| internal)?
            .presets
            .contains(&preset)
        {
            return Err(denied);
        }
        return Ok((
            [(header::CONTENT_TYPE, "image/webp")],
            raster::preset(preset)?,
        )
            .into_response());
    }
    if !config().federation_enabled
        || uuid::Uuid::parse_str(account).is_err()
        || !valid_version(version)
    {
        return Err(denied);
    }
    let viewer = auth::current_user_from_headers(headers)
        .await
        .map_err(|_| internal)?
        .map(|user| user.id);
    let mut conn = db::connection().await.map_err(|_| internal)?;
    let access = active(&mut conn).await.map_err(|_| internal)?;
    if access.peers.is_empty() {
        return Err(denied);
    }
    let Some(origins) =
        remote::visible_asset(&mut conn, &access, viewer.as_deref(), account, version)
            .await
            .map_err(|_| internal)?
    else {
        return Err(denied);
    };
    for origin in origins {
        let url = Url::parse(&origin).map_err(|_| internal)?;
        if !policy::allowed(&mut conn, &url, false)
            .await
            .map_err(|_| internal)?
        {
            return Err(denied);
        }
    }
    drop(conn);
    Ok(remote_cache::respond_public_cached(&scope(account), version, headers).await)
}

fn scope(account: &str) -> String {
    format!("avatar-decoration/{account}")
}

fn valid_version(version: &str) -> bool {
    version.len() == 64
        && version
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn username_allowed(username: &str) -> bool {
    !username.is_empty()
        && username.len() <= 64
        && username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
