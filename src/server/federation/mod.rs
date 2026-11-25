pub mod actor;
pub(in crate::server) mod attachment_format;
pub mod attachments;
pub mod context;
pub mod delivery;
mod discovery;
pub mod fetch;
mod identity;
pub(super) use identity::source_urls;
pub mod inbox;
pub mod instance;
pub mod legacy;
pub mod network;
mod note_content;
pub mod outgoing;
pub(super) mod policy;
pub(crate) mod private_media;
pub mod public;
mod question;
pub mod quotes;
pub mod receive;
mod reference;
pub mod signature;
pub(crate) mod site_profile;

use super::{db, schema::accounts};

use diesel::{prelude::*, sql_types::Text};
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

#[derive(QueryableByName)]
struct PublicKey {
    #[diesel(sql_type = Text)]
    public_key: String,
}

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
        diesel::sql_query("SELECT public_key FROM federation_local_keys WHERE account_id = $1")
            .bind::<Text, _>(account_id.to_owned())
    };
    if let Some(row) = lookup()
        .get_result::<PublicKey>(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Ok(row.public_key);
    }

    let _permit = KEY_GENERATION
        .get_or_init(|| Semaphore::new(1))
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // Recheck after acquiring the permit; another request may have inserted it.
    if let Some(row) = lookup()
        .get_result::<PublicKey>(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Ok(row.public_key);
    }
    let pair = instance::KeyPair::generate()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    diesel::sql_query("INSERT INTO federation_local_keys (account_id, public_key, private_key) VALUES ($1, $2, $3) ON CONFLICT (account_id) DO NOTHING")
        .bind::<Text, _>(account_id).bind::<Text, _>(&pair.public_key).bind::<Text, _>(&pair.private_key)
        .execute(conn).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let row = lookup()
        .get_result::<PublicKey>(conn)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(row.public_key)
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
    Ok(super::media::local_object_url(storage_key)?
        .unwrap_or_else(|| format!("{}/media/{}", origin(), id)))
}
async fn person(
    conn: &mut diesel_async::AsyncPgConnection,
    id: &str,
) -> Result<serde_json::Value, StatusCode> {
    let user = accounts::table
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "host IS NULL AND NOT is_suspended",
        ))
        .find(id)
        .select((accounts::username, accounts::display_name, accounts::bio))
        .first::<(String, String, String)>(conn)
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

    #[derive(diesel::QueryableByName)]
    struct Image {
        #[diesel(sql_type=diesel::sql_types::Text)]
        slot: String,
        #[diesel(sql_type=diesel::sql_types::Text)]
        id: String,
        #[diesel(sql_type=diesel::sql_types::Text)]
        mime_type: String,
        #[diesel(sql_type=diesel::sql_types::Text)]
        storage_key: String,
    }
    let images=diesel::sql_query("SELECT s.slot,m.id,m.mime_type,m.storage_key FROM accounts a CROSS JOIN LATERAL (VALUES('icon',a.avatar_media_id),('image',a.banner_media_id)) s(slot,id) JOIN media m ON m.id=s.id AND m.owner_id=a.id WHERE a.id=$1 AND NOT m.sensitive AND m.note_id IS NULL")
            .bind::<diesel::sql_types::Text,_>(id).load::<Image>(conn).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    let public_key = public_key_in(conn, id).await?;
    let uri = identity.uri;

    let mut person = json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "id": uri, "type": "Person", "preferredUsername": user.0, "manuallyApprovesFollowers": locked,
        "name": user.1, "summary": nyatilake_mfm::to_html(&nyatilake_mfm::parse(&user.2)), "url": format!("{}/@{}", origin(), user.0),
        "inbox": format!("{uri}/inbox"), "outbox": format!("{uri}/outbox"),
        "followers": format!("{uri}/followers"),
        "endpoints": {"sharedInbox": format!("{}/inbox", origin())},
        "publicKey": {"id": identity.key, "owner": uri, "publicKeyPem": public_key}
    });
    for image in images {
        let url = ap_media_url(&image.id, &image.storage_key)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        person[image.slot] = json!({"type":"Image","mediaType":image.mime_type,"url":url});
    }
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
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "host IS NULL AND NOT is_suspended",
            ))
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
