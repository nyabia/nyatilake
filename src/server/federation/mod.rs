pub mod actor;
pub(in crate::server) mod attachment_format;
pub mod attachments;
pub mod context;
pub mod delivery;
mod discovery;
pub(in crate::server) mod featured;
pub mod fetch;
mod identity;
pub(super) use identity::source_urls;
pub mod inbox;
pub mod instance;
pub mod legacy;
pub mod network;
pub mod nodeinfo;
mod note_content;
pub mod outgoing;
mod parent_lookup;
pub(in crate::server) mod peer;
pub(super) mod policy;
mod profile_fields;
pub(super) mod properties;
pub mod public;
mod question;
mod quote_handshake;
pub mod quotes;
pub mod receive;
mod reference;
pub(crate) mod retirement;
pub mod signature;
pub(crate) mod site_profile;

use super::{
    db,
    schema::{accounts, federation_local_keys},
};

use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    extract::{Path, Query},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::OnceLock;
use tokio::sync::Semaphore;

// RSA generation is CPU intensive. A public actor lookup must not start an
// unbounded number of key-generation tasks.
static KEY_GENERATION: OnceLock<Semaphore> = OnceLock::new();

async fn public_key(account_id: &str) -> Result<String, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    public_key_in(&mut conn, account_id).await
}

async fn public_key_in(
    conn: &mut diesel_async::AsyncPgConnection,
    account_id: &str,
) -> Result<String, StatusCode> {
    let lookup = || {
        federation_local_keys::table
            .filter(federation_local_keys::account_id.eq(account_id))
            .select(federation_local_keys::public_key)
    };
    if let Some(public_key) = lookup()
        .first::<String>(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Ok(public_key);
    }

    let _permit = KEY_GENERATION
        .get_or_init(|| Semaphore::new(1))
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // Recheck after acquiring the permit; another request may have inserted it.
    if let Some(public_key) = lookup()
        .first::<String>(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Ok(public_key);
    }
    let pair = instance::KeyPair::generate()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    diesel::insert_into(federation_local_keys::table)
        .values((
            federation_local_keys::account_id.eq(account_id),
            federation_local_keys::public_key.eq(pair.public_key.as_str()),
            federation_local_keys::private_key.eq(pair.private_key.as_str()),
        ))
        .on_conflict(federation_local_keys::account_id)
        .do_nothing()
        .execute(conn)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    lookup()
        .first::<String>(conn)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub(super) fn origin() -> String {
    super::config().public_url.trim_end_matches('/').to_owned()
}

/// The URL this instance declares to peers for a local media row. With a
/// configured public base that is the plain unsigned bucket address of the
/// row's true storage key: no signature and no expiry, so a link delivered
/// in one activity stays retrievable and a later dereference of the same
/// object hands out the identical address. Without a public base the
/// canonical app route `/media/{id}` remains the only address, as it has
/// been for every note shared so far. Under a public base a stored key that
/// cannot address a bucket object is reported, not papered over with the
/// fallback route: the fallback would claim proxy mode while the operator
/// asked for direct serving.
pub(super) fn ap_media_url(id: &str, storage_key: &str) -> anyhow::Result<String> {
    Ok(super::media::direct_object_url(storage_key)?
        .map(String::from)
        .unwrap_or_else(|| format!("{}/media/{}", origin(), id)))
}
async fn person(
    conn: &mut diesel_async::AsyncPgConnection,
    id: &str,
) -> Result<serde_json::Value, StatusCode> {
    let user = accounts::table
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .find(id)
        .select((
            accounts::username,
            accounts::display_name,
            accounts::bio,
            accounts::extension_properties,
            accounts::avatar_media_id,
            accounts::banner_media_id,
            accounts::profile_fields,
        ))
        .first::<(
            String,
            String,
            String,
            serde_json::Value,
            Option<String>,
            Option<String>,
            serde_json::Value,
        )>(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let identity = identity::actor(conn, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let locked = super::relationships::follow_approval_required(conn, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    use super::schema::media;
    let slots = [user.4.as_deref(), user.5.as_deref()];
    let images = media::table
        .filter(media::owner_id.eq(id))
        .filter(media::sensitive.eq(false))
        .filter(media::note_id.is_null())
        .filter(media::id.eq_any(slots.into_iter().flatten()))
        .select((media::id, media::mime_type, media::storage_key))
        .load::<(String, String, String)>(conn)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let public_key = public_key_in(conn, id).await?;
    let uri = identity.uri;
    let bio = nyatilake_mfm::parse(&user.2);

    let mut person = json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "id": uri, "type": "Person", "preferredUsername": user.0, "manuallyApprovesFollowers": locked,
        "name": user.1, "summary": nyatilake_mfm::to_html(&bio), "url": format!("{}/@{}", origin(), user.0),
        "inbox": format!("{uri}/inbox"), "outbox": format!("{uri}/outbox"),
        "followers": format!("{uri}/followers"),
        "endpoints": {"sharedInbox": format!("{}/inbox", origin())},
        "publicKey": {"id": identity.key, "owner": uri, "publicKeyPem": public_key}
    });
    featured::advertise(&mut person, &uri);
    if user.3.as_object().is_some_and(|fields| !fields.is_empty()) {
        let declared = properties::active(conn)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        properties::emit(&mut person, &user.3, &declared);
    }
    for (media_id, mime, key) in images {
        let url = ap_media_url(&media_id, &key).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        for (slot, selected) in ["icon", "image"].into_iter().zip(slots) {
            if selected == Some(media_id.as_str()) {
                person[slot] = json!({"type":"Image","mediaType":mime,"url":url});
            }
        }
    }
    let fields = serde_json::from_value(user.6).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    profile_fields::emit(&mut person, fields);

    super::emojis::add_profile_tags(conn, &user.1, &user.2, &bio, &mut person)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(person)
}
pub async fn actor(Path(id): Path<String>) -> Response {
    let result = async {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        person(&mut conn, &id).await
    }
    .await;
    match result {
        Ok(value) => (
            [(header::CONTENT_TYPE, "application/activity+json")],
            Json(value),
        )
            .into_response(),
        Err(status) => status.into_response(),
    }
}

#[derive(Deserialize)]
pub struct WebfingerQuery {
    resource: String,
}

pub async fn webfinger(Query(query): Query<WebfingerQuery>) -> Response {
    let result = async {
        let acct = query
            .resource
            .strip_prefix("acct:")
            .ok_or(StatusCode::BAD_REQUEST)?;
        let (username, host) = acct.rsplit_once('@').ok_or(StatusCode::BAD_REQUEST)?;
        let url = url::Url::parse(&origin()).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let authority = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };

        if !host.eq_ignore_ascii_case(&authority) {
            return Err(StatusCode::NOT_FOUND);
        }
        if username == instance::USERNAME {
            return Ok(json!({
                "subject": format!("acct:{username}@{authority}"),
                "links": [{"rel":"self", "type":"application/activity+json", "href":instance::uri()}]
            }));
        }
        let username = username.to_ascii_lowercase();
        if username.is_empty() || username.len() > 128 {
            return Err(StatusCode::NOT_FOUND);
        }

        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let id = accounts::table
            .filter(accounts::host.is_null())
            .filter(accounts::is_suspended.eq(false))
            .filter(accounts::username.eq(&username))
            .select(accounts::id)
            .first::<String>(&mut conn)
            .await
            .optional()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .ok_or(StatusCode::NOT_FOUND)?;
        let identity = identity::actor(&mut conn, &id).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_, StatusCode>(json!({"subject": format!("acct:{username}@{authority}"),
            "links": [{"rel":"self", "type":"application/activity+json", "href":identity.uri}]}))
    }
    .await;
    match result {
        Ok(value) => (
            [(header::CONTENT_TYPE, "application/jrd+json")],
            Json(value),
        )
            .into_response(),
        Err(status) => status.into_response(),
    }
}
