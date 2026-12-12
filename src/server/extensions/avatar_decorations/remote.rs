use super::{
    active, avatar_decoration_refresh as refresh, config, db, network, policy,
    profile_media_visible, raster, remote_cache, scope, username_allowed, Access,
    AsyncPgConnection, StatusCode, Url,
};
use crate::server::{
    federation::attachments::direct_https_url,
    media,
    schema::{accounts, federation_actors},
};
use chrono::{Duration, Utc};
use diesel::{dsl::now, prelude::*};
use diesel_async::{AsyncConnection, RunQueryDsl};
use image::RgbaImage;
use reqwest::{header, Response};
use reqwest_middleware::ClientWithMiddleware;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    time::Duration as WallTime,
};
use uuid::Uuid;

const MAX_LAYERS: usize = 4;
const MAX_LOOKUP_BYTES: usize = 256 * 1024;
const MAX_ASSET_BYTES: usize = 1024 * 1024;
const LOOKUP_TIMEOUT: WallTime = WallTime::from_secs(25);
const CLAIM_LEASE: Duration = Duration::minutes(2);
const REFRESH_AFTER: Duration = Duration::hours(12);
const RETRY_AFTER: Duration = Duration::hours(1);
const POLL: WallTime = WallTime::from_secs(10);

#[derive(Clone, Debug, serde::Serialize)]
struct Layer {
    url: Url,
    transform: raster::Transform,
}

struct Job {
    account: String,
    actor: Url,
    username: String,
    claim: String,
}

impl Access {
    fn permits(&self, actor: &Url) -> bool {
        actor.scheme() == "https"
            && self.peers.contains(actor.authority())
            && Url::parse(&config().public_url).is_ok_and(|local| local.origin() != actor.origin())
    }

    fn peer_hosts(&self) -> Vec<Option<String>> {
        let local = Url::parse(&config().public_url).ok();
        self.peers
            .iter()
            .filter(|host| {
                local
                    .as_ref()
                    .is_none_or(|local| local.authority() != host.as_str())
            })
            .map(|host| Some(host.clone()))
            .collect()
    }
}

pub(crate) fn spawn_worker() {
    if !config().federation_enabled {
        return;
    }
    tokio::spawn(async {
        let mut timer = tokio::time::interval(POLL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(error) = tick().await {
                tracing::warn!(%error, "avatar decoration refresh failed");
            }
        }
    });
}

async fn tick() -> anyhow::Result<()> {
    let mut conn = db::connection()
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let access = active(&mut conn)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let hosts = access.peer_hosts();
    if hosts.is_empty() {
        return Ok(());
    }
    let Some(job) = claim(&mut conn, &hosts).await? else {
        return Ok(());
    };
    drop(conn);

    let result = tokio::time::timeout(LOOKUP_TIMEOUT, refresh(&job)).await;
    let (version, origins, delay) = match result {
        Ok(Ok(Some((version, origins)))) => (Some(version), origins, REFRESH_AFTER),
        Ok(Ok(None)) => (None, Vec::new(), REFRESH_AFTER),
        _ => (None, Vec::new(), RETRY_AFTER),
    };
    let mut conn = db::connection()
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    diesel::update(
        refresh::table
            .find(&job.account)
            .filter(refresh::claim.eq(&job.claim)),
    )
    .set((
        refresh::next_at.eq(Utc::now() + delay),
        refresh::version.eq(version),
        refresh::asset_origins.eq(origins),
        refresh::actor_username.eq(Some(&job.username)),
    ))
    .execute(&mut conn)
    .await?;
    Ok(())
}

async fn claim(
    conn: &mut AsyncPgConnection,
    hosts: &[Option<String>],
) -> anyhow::Result<Option<Job>> {
    conn.transaction::<_, anyhow::Error, _>(async |conn| {
        // A shared reservation, not an in-process lock, limits overlapping replica work.
        super::super::lock_catalog(conn)
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let raw_name = federation_actors::raw_json.retrieve_as_text("preferredUsername");
        let row = federation_actors::table
            .inner_join(accounts::table)
            .filter(accounts::host.eq_any(hosts))
            .filter(profile_media_visible(None))
            .filter(
                federation_actors::account_id.ne_all(
                    refresh::table
                        .filter(
                            refresh::next_at.gt(now.into_sql::<diesel::sql_types::Timestamptz>()),
                        )
                        .select(refresh::account_id),
                ),
            )
            .order((
                federation_actors::fetched_at.desc(),
                federation_actors::account_id,
            ))
            .select((
                federation_actors::account_id,
                federation_actors::actor_uri,
                raw_name.nullable(),
            ))
            .for_update()
            .skip_locked()
            .first::<(String, String, Option<String>)>(conn)
            .await
            .optional()?;
        let Some((account, actor, username)) = row else {
            return Ok(None);
        };
        let claim = Uuid::now_v7().to_string();
        let lease = Utc::now() + CLAIM_LEASE;
        let reservation = diesel::insert_into(refresh::table)
            .values((
                refresh::account_id.eq(&account),
                refresh::next_at.eq(lease),
                refresh::claim.eq(&claim),
            ))
            .on_conflict(refresh::account_id)
            .do_update()
            .set((refresh::next_at.eq(lease), refresh::claim.eq(&claim)));
        let claimed = diesel::query_dsl::methods::FilterDsl::filter(
            reservation,
            refresh::next_at.le(now.into_sql::<diesel::sql_types::Timestamptz>()),
        )
        .execute(conn)
        .await?;
        if claimed == 0 {
            return Ok(None);
        }

        let actor = Url::parse(&actor)?;
        let username = username.unwrap_or_default();
        Ok(Some(Job {
            account,
            actor,
            username,
            claim,
        }))
    })
    .await
}

async fn refresh(job: &Job) -> Result<Option<(String, Vec<String>)>, StatusCode> {
    let fail = StatusCode::BAD_GATEWAY;
    if !username_allowed(&job.username) {
        return Ok(None);
    }
    if !still_public(job).await? {
        return Ok(None);
    }
    let client = network::client(&config().federation_test_origins).map_err(|_| fail)?;
    let endpoint = job.actor.join("/api/users/show").map_err(|_| fail)?;
    let response = client
        .post(endpoint)
        .header(header::CONTENT_TYPE, "application/json")
        .body(json!({"username": job.username}).to_string())
        .send()
        .await
        .map_err(|_| fail)?;
    if mime(&response) != "application/json" {
        return Err(fail);
    }
    let body: Value =
        serde_json::from_slice(&bounded(response, MAX_LOOKUP_BYTES).await?).map_err(|_| fail)?;
    let layers = decode(&body, &job.actor, &job.username).ok_or(fail)?;
    if layers.is_empty() {
        return Ok(None);
    }

    let key = serde_json::to_vec(&layers).map_err(|_| fail)?;
    let version = data_encoding::HEXLOWER.encode(&Sha256::digest(key));
    let origins = layers
        .iter()
        .map(|layer| layer.url.origin().ascii_serialization())
        .collect::<BTreeSet<_>>();
    if !asset_origins_allowed(&origins).await? {
        return Err(fail);
    }
    let fill = async {
        let upload = mirror(client, layers).await?;
        if !still_public(job).await? || !asset_origins_allowed(&origins).await? {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(upload)
    };
    remote_cache::get_or_fill(
        &scope(&job.account),
        &version,
        remote_cache::Visibility::Public,
        fill,
    )
    .await?;
    Ok(Some((version, origins.into_iter().collect())))
}

async fn still_public(job: &Job) -> Result<bool, StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let mut conn = db::connection().await.map_err(|_| unavailable)?;
    if !active(&mut conn)
        .await
        .map_err(|_| unavailable)?
        .permits(&job.actor)
        || !policy::allowed(&mut conn, &job.actor, false)
            .await
            .map_err(|_| unavailable)?
    {
        return Ok(false);
    }
    let raw_name = federation_actors::raw_json.retrieve_as_text("preferredUsername");
    federation_actors::table
        .inner_join(accounts::table)
        .filter(federation_actors::account_id.eq(&job.account))
        .filter(federation_actors::actor_uri.eq(job.actor.as_str()))
        .filter(raw_name.eq(&job.username))
        .filter(profile_media_visible(None))
        .select(accounts::id)
        .first::<String>(&mut conn)
        .await
        .optional()
        .map(|row| row.is_some())
        .map_err(|_| unavailable)
}

async fn asset_origins_allowed(origins: &BTreeSet<String>) -> Result<bool, StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let mut conn = db::connection().await.map_err(|_| unavailable)?;
    for origin in origins {
        let url = Url::parse(origin).map_err(|_| unavailable)?;
        if !policy::allowed(&mut conn, &url, false)
            .await
            .map_err(|_| unavailable)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn mirror(
    client: ClientWithMiddleware,
    layers: Vec<Layer>,
) -> Result<media::Upload, StatusCode> {
    let mut canvas = RgbaImage::new(raster::SIDE, raster::SIDE);
    for layer in layers {
        let response = client
            .get(layer.url)
            .header(header::ACCEPT, "image/png,image/webp,image/jpeg")
            .send()
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        let declared = mime(&response).to_owned();
        let bytes = bounded(response, MAX_ASSET_BYTES).await?;
        canvas = tokio::task::spawn_blocking(move || {
            let format =
                image::guess_format(&bytes).map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
            if !declared.is_empty()
                && declared != "application/octet-stream"
                && declared != format.to_mime_type()
            {
                return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
            }
            raster::composite(&mut canvas, &bytes, format, layer.transform)?;
            Ok(canvas)
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)??;
    }
    let bytes = tokio::task::spawn_blocking(move || raster::encode(canvas))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)??;
    Ok(media::Upload::webp(
        bytes,
        Some((raster::SIDE, raster::SIDE)),
    ))
}

fn mime(response: &Response) -> &str {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
}

async fn bounded(mut response: Response, limit: usize) -> Result<Vec<u8>, StatusCode> {
    if !response.status().is_success() {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let length = response.content_length().unwrap_or(0);
    if length > limit as u64 {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mut body = Vec::with_capacity(length as usize);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?
    {
        if chunk.len() > limit - body.len() {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn decode(body: &Value, actor: &Url, username: &str) -> Option<Vec<Layer>> {
    if body
        .get("requireSigninToViewContents")
        .is_some_and(|value| value != &Value::Bool(false))
    {
        return None;
    }
    if !body
        .get("username")?
        .as_str()?
        .eq_ignore_ascii_case(username)
        || body.get("host")? != &Value::Null
    {
        return None;
    }
    if let Some(uri) = body.get("uri").filter(|value| !value.is_null()) {
        if uri.as_str()? != actor.as_str() {
            return None;
        }
    }
    let items = body.get("avatarDecorations")?.as_array()?;
    if items.len() > MAX_LAYERS {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let id = item.get("id")?.as_str()?;
            let raw_url = item.get("url")?.as_str()?;
            if id.is_empty() || id.len() > 128 || raw_url.len() > 1024 {
                return None;
            }
            let mut url = direct_https_url(raw_url)?;
            url.set_fragment(None);
            let value = |key, min, max, default| {
                item.get(key)
                    .and_then(Value::as_f64)
                    .map_or(default, |n| n.clamp(min, max))
            };
            let transform = raster::Transform {
                turns: value("angle", -0.5, 0.5, 0.0),
                flip: item.get("flipH").and_then(Value::as_bool).unwrap_or(false),
                x: value("offsetX", -0.25, 0.25, 0.0),
                y: value("offsetY", -0.25, 0.25, 0.0),
                scale: value("scale", 0.5, 1.5, 1.0),
                opacity: value("opacity", 0.1, 1.0, 1.0),
            };
            Some(Layer { url, transform })
        })
        .collect()
}

pub(super) async fn versions(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    ids: &[&str],
) -> QueryResult<HashMap<String, String>> {
    let rows = federation_actors::table
        .inner_join(accounts::table)
        .inner_join(refresh::table.on(refresh::account_id.eq(accounts::id)))
        .filter(accounts::id.eq_any(ids))
        .filter(
            refresh::actor_username.eq(federation_actors::raw_json
                .retrieve_as_text("preferredUsername")
                .nullable()),
        )
        .filter(profile_media_visible(viewer))
        .filter(refresh::version.is_not_null())
        .select((accounts::id, refresh::version.assume_not_null()))
        .load::<(String, String)>(conn)
        .await?;
    let keys: Vec<_> = rows
        .iter()
        .map(|(id, version)| remote_cache::public_id(&scope(id), version))
        .collect();
    let refs: Vec<_> = keys.iter().map(String::as_str).collect();
    let fresh = remote_cache::fresh_ids(conn, &refs).await?;
    Ok(rows
        .into_iter()
        .zip(keys)
        .filter(|(_, key)| fresh.contains(key))
        .map(|(row, _)| row)
        .collect())
}

pub(super) async fn visible_asset(
    conn: &mut AsyncPgConnection,
    access: &Access,
    viewer: Option<&str>,
    account: &str,
    version: &str,
) -> QueryResult<Option<Vec<String>>> {
    let row = federation_actors::table
        .inner_join(accounts::table)
        .inner_join(refresh::table.on(refresh::account_id.eq(accounts::id)))
        .filter(accounts::id.eq(account))
        .filter(refresh::version.eq(Some(version)))
        .filter(
            refresh::actor_username.eq(federation_actors::raw_json
                .retrieve_as_text("preferredUsername")
                .nullable()),
        )
        .filter(profile_media_visible(viewer))
        .select((federation_actors::actor_uri, refresh::asset_origins))
        .first::<(String, Vec<String>)>(conn)
        .await
        .optional()?;
    if let Some((actor, mut origins)) = row {
        if let Ok(actor) = Url::parse(&actor) {
            if access.permits(&actor) {
                origins.push(actor.origin().ascii_serialization());
                return Ok(Some(origins));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_canonical_local_username_can_supply_layers() {
        let actor = Url::parse("https://peer.example/users/u").unwrap();
        let mut body = json!({"username":"Alice", "host":null, "avatarDecorations":[{
            "id":"frame-1", "url":"https://cdn.example/frame.png", "angle":2, "flipH":true,
            "offsetX":-1, "scale":2, "opacity":0
        }]});
        let layers = decode(&body, &actor, "alice").unwrap();
        let transform = layers[0].transform;
        assert_eq!(
            (
                transform.turns,
                transform.x,
                transform.scale,
                transform.opacity
            ),
            (0.5, -0.25, 1.5, 0.1)
        );
        assert!(transform.flip);
        body["host"] = json!("unrelated.example");
        assert!(decode(&body, &actor, "alice").is_none());
        body["host"] = Value::Null;
        body["requireSigninToViewContents"] = json!(true);
        assert!(decode(&body, &actor, "alice").is_none());
        body["requireSigninToViewContents"] = json!(false);
        body["uri"] = json!("https://peer.example/users/someone-else");
        assert!(decode(&body, &actor, "alice").is_none());
        body["uri"] = json!(actor.as_str());
        body["avatarDecorations"][0]["url"] = json!("https://127.0.0.1/frame.png");
        assert!(decode(&body, &actor, "alice").is_none());
        body["avatarDecorations"] = json!([]);
        assert!(decode(&body, &actor, "alice").unwrap().is_empty());
    }
}
