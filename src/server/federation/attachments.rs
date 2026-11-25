use super::super::{auth, config, db, media, posts};
use super::{actor::local_signing_key, instance::InstanceActor, network, signature};
use crate::models::Attachment;
use diesel::{
    prelude::*,
    sql_types::{Array, BigInt, Bool, Nullable, Text},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        body::Bytes,
        extract::Path,
        http::{header, HeaderMap, Method, StatusCode},
        response::Response,
    },
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};
use url::Url;
use uuid::Uuid;

fn byte_limit(mime: &str) -> usize {
    if mime.starts_with("image/") {
        4 * 1024 * 1024
    } else {
        (config().upload_limit_bytes as usize).min(16 * 1024 * 1024)
    }
}
static FETCHES: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));
static WAITERS: Semaphore = Semaphore::const_new(32);
static IN_FLIGHT: [Mutex<()>; 64] = [const { Mutex::const_new(()) }; 64];

/// Public HTTPS media URL a browser may contact directly while the proxy is
/// off. Shared by remote attachment projection and remote profile imagery.
///
/// Rejects raw whitespace, control characters, and backslashes before a
/// single parse, then requires https, empty userinfo, and a host naming a
/// public internet origin: IP literals must be public unicast; a DNS trailing
/// dot is kept in the serialized URL but trimmed for these checks, and
/// domain names are not resolved, so off mode performs no DNS and no
/// server-side fetch. The returned parsed form is what callers must display
/// so the browser sees exactly the checked URL.
pub(in crate::server) fn direct_https_url(source: &str) -> Option<Url> {
    if source.chars().any(|c| c.is_control() || c.is_whitespace()) || source.contains('\\') {
        return None;
    }
    let url = Url::parse(source).ok().filter(|url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
    })?;
    match url.host()? {
        url::Host::Ipv4(host) => super::network::public_unicast(IpAddr::V4(host)).then_some(url),
        url::Host::Ipv6(host) => super::network::public_unicast(IpAddr::V6(host)).then_some(url),
        url::Host::Domain(host) => {
            let host = host.trim_end_matches('.');
            let internal = host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || host.ends_with(".internal")
                || !host.contains('.');
            (!internal).then_some(url)
        }
    }
}

#[derive(QueryableByName)]
struct Preview {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    note_id: String,
    #[diesel(sql_type=Text)]
    alt: String,
    #[diesel(sql_type=Bool)]
    sensitive: bool,
    #[diesel(sql_type=Text)]
    declared_mime: String,
    #[diesel(sql_type=Nullable<Text>)]
    cached_mime: Option<String>,
    #[diesel(sql_type=Text)]
    source_url: String,
    #[diesel(sql_type=Bool)]
    restricted: bool,
}

pub async fn append(
    conn: &mut AsyncPgConnection,
    ids: Vec<&str>,
    notes: &mut HashMap<String, Vec<Attachment>>,
) -> Result<(), ServerFnError> {
    if ids.is_empty() {
        return Ok(());
    }
    let proxy = config().remote_media_proxy;
    let rows = diesel::sql_query(
        "SELECT r.id,r.note_id,r.alt,r.declared_mime,r.cached_mime,(remote_image_sensitive(o.raw_json,r.position) OR r.imported_sensitive IS TRUE) AS sensitive,
         r.source_url,n.visibility IN ('followers','specified') AS restricted
         FROM remote_attachments r JOIN notes n ON n.id=r.note_id
         JOIN federation_objects o ON o.note_id=n.id
         WHERE r.note_id=ANY($1) AND r.source_url IS NOT NULL ORDER BY r.note_id,r.position",
    )
    .bind::<Array<Text>, _>(ids)
    .load::<Preview>(conn)
    .await
    .map_err(db::internal)?;
    let mut hosted: HashMap<String, bool> = HashMap::new();
    for row in rows {
        // With the proxy off no remote bytes are served from this instance,
        // so only a public note may show the peer's own URL. A restricted
        // note's URL may be a recipient-bound proof and is never
        // redistributed: the row keeps the route URL as an inaccessible
        // placeholder and renders as unavailable.
        let mut unavailable = !config().federation_enabled;
        let mut url = format!("/remote-media/{}", row.id);
        if !proxy {
            match direct_https_url(&row.source_url).filter(|_| !row.restricted) {
                Some(candidate) => {
                    let host =
                        candidate[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
                    let allowed = match hosted.get(&host) {
                        Some(allowed) => *allowed,
                        None => {
                            let allowed = super::policy::allowed(conn, &candidate, false)
                                .await
                                .map_err(db::internal)?;
                            hosted.insert(host, allowed);
                            allowed
                        }
                    };
                    if allowed {
                        url = candidate.as_str().to_owned();
                    } else {
                        unavailable = true;
                    }
                }
                None => unavailable = true,
            }
        }
        let mime = match &row.cached_mime {
            Some(cached) if proxy => cached,
            _ => &row.declared_mime,
        };
        notes.entry(row.note_id).or_default().push(Attachment {
            url,
            id: row.id,
            mime_type: super::attachment_format::normalized(mime).to_owned(),
            sensitive: row.sensitive,
            size_bytes: None,
            width: None,
            height: None,
            unavailable,
            alt: row.alt,
        });
    }
    Ok(())
}

#[derive(QueryableByName)]
struct Source {
    #[diesel(sql_type=Text)]
    note_id: String,
    #[diesel(sql_type=Text)]
    source_url: String,
    #[diesel(sql_type=Text)]
    actor_uri: String,
    #[diesel(sql_type=Text)]
    declared_mime: String,
    #[diesel(sql_type=Nullable<Text>)]
    cached_mime: Option<String>,
    #[diesel(sql_type=Bool)]
    reserved: bool,
    #[diesel(sql_type=Bool)]
    restricted: bool,
}

async fn readable(id: &str, headers: &HeaderMap) -> Result<(Source, Option<String>), StatusCode> {
    let viewer = auth::current_user_from_headers(headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map(|user| user.id);
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let source = diesel::sql_query(
        "SELECT r.note_id,r.source_url,f.actor_uri,r.declared_mime,r.cached_mime,r.cache_reserved_at IS NOT NULL AS reserved,
        n.visibility IN ('followers','specified') AS restricted
        FROM remote_attachments r JOIN notes n ON n.id=r.note_id
        JOIN federation_actors f ON f.account_id=n.author_id
        WHERE r.id=$1 AND r.source_url IS NOT NULL AND n.deleted_at IS NULL",
    )
    .bind::<Text, _>(id)
    .get_result::<Source>(&mut conn)
    .await
    .optional()
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .ok_or(StatusCode::NOT_FOUND)?;

    if !posts::can_view_note_with(&mut conn, viewer.as_deref(), &source.note_id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::NOT_FOUND);
    }

    let destination = Url::parse(&source.source_url).map_err(|_| StatusCode::NOT_FOUND)?;
    if !super::policy::allowed(&mut conn, &destination, false)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok((source, viewer))
}

async fn cached(key: &str, source: &Source, headers: &HeaderMap) -> Option<Response> {
    let mime = source.cached_mime.as_deref()?;
    let size = media::storage().stat(key).await.ok()?.content_length();
    if size == 0 || size > byte_limit(&source.declared_mime) as u64 {
        return None;
    }
    media::stream_body(media::MediaBody::Object(key), mime, size, headers)
        .await
        .ok()
}

async fn signing_headers(
    url: &Url,
    actor: &Url,
    restricted: bool,
    viewer: Option<&str>,
) -> Result<HeaderMap, StatusCode> {
    if url.origin() != actor.origin() {
        return Ok(HeaderMap::new());
    }
    let mut headers = if restricted {
        let viewer = viewer.ok_or(StatusCode::NOT_FOUND)?;
        let key = local_signing_key(viewer)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let uri = url.as_str().parse().map_err(|_| StatusCode::BAD_GATEWAY)?;
        let mut headers = HeaderMap::new();
        signature::sign(
            &Method::GET,
            &uri,
            &mut headers,
            &[],
            &key.id,
            &key.private_pem,
        )
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        headers
    } else {
        InstanceActor::get()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .sign_get(url)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    };

    if let Some(signature) = headers.get_mut("signature") {
        signature.set_sensitive(true);
    }
    Ok(headers)
}

async fn download(source: &Source, viewer: Option<&str>) -> Result<(Vec<u8>, String), StatusCode> {
    let limit = byte_limit(&source.declared_mime);
    let url = Url::parse(&source.source_url).map_err(|_| StatusCode::BAD_GATEWAY)?;
    let actor = Url::parse(&source.actor_uri).map_err(|_| StatusCode::BAD_GATEWAY)?;
    let client = network::client(&config().federation_test_origins)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let headers = signing_headers(&url, &actor, source.restricted, viewer).await?;

    let request = client.get(url).headers(headers).header(
        header::ACCEPT,
        super::attachment_format::accept(&source.declared_mime),
    );
    let mut reply = request.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    if source.restricted && matches!(reply.status().as_u16(), 401 | 403 | 404 | 410) {
        return Err(StatusCode::NOT_FOUND);
    }

    let expected = reply.content_length();
    let mime = reply
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if reply.status() != StatusCode::OK
        || reply
            .content_length()
            .is_some_and(|len| len > limit as u64 || len == 0)
    {
        return Err(StatusCode::BAD_GATEWAY);
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| StatusCode::BAD_GATEWAY)? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(StatusCode::BAD_GATEWAY);
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() || expected.is_some_and(|n| n != bytes.len() as u64) {
        return Err(StatusCode::BAD_GATEWAY);
    }
    Ok((bytes, mime))
}

#[derive(QueryableByName)]
struct CacheId {
    #[diesel(sql_type=Text)]
    id: String,
}

async fn cache(
    id: &str,
    key: &str,
    source_url: &str,
    bytes: Bytes,
    mime: &str,
) -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    let reserved = conn.transaction::<_, anyhow::Error, _>(async |conn| {
        diesel::sql_query("SELECT pg_advisory_xact_lock(564365314525311)").execute(conn).await?;
        Ok(diesel::sql_query("UPDATE remote_attachments r SET cache_reserved_at=now(), cache_bytes=$2, cached_mime=NULL
             WHERE id=$1 AND source_url=$3 AND EXISTS(SELECT FROM notes n WHERE n.id=r.note_id AND n.deleted_at IS NULL AND n.visibility IN ('public','home'))
             AND (SELECT count(*)<128 AND coalesce(sum(cache_bytes),0)+$2<=536870912
                  FROM remote_attachments WHERE cache_reserved_at IS NOT NULL AND id<>$1)")
            .bind::<Text,_>(id).bind::<BigInt,_>(bytes.len() as i64).bind::<Text,_>(source_url).execute(conn).await? == 1)
    }).await?;
    if reserved {
        conn.transaction::<_, anyhow::Error, _>(async |conn| {
            let row = diesel::sql_query("SELECT r.id FROM remote_attachments r JOIN notes n ON n.id=r.note_id WHERE r.id=$1 AND r.source_url=$3 AND r.cache_reserved_at IS NOT NULL AND r.cache_bytes=$2 AND n.visibility IN ('public','home') AND n.deleted_at IS NULL FOR UPDATE OF r")
                .bind::<Text,_>(id).bind::<BigInt,_>(bytes.len() as i64).bind::<Text,_>(source_url).get_result::<CacheId>(conn).await.optional()?;
            if row.is_some() {
                tokio::time::timeout(Duration::from_secs(5),media::storage().write(key,bytes)).await??;
                diesel::sql_query("UPDATE remote_attachments SET cached_mime=$2 WHERE id=$1").bind::<Text,_>(id).bind::<Text,_>(mime).execute(conn).await?;
            }
            Ok(())
        }).await?;
    }
    Ok(())
}

pub async fn serve(Path(id): Path<String>, headers: HeaderMap) -> Result<Response, StatusCode> {
    if !config().federation_enabled {
        return Err(StatusCode::NOT_FOUND);
    }
    if !config().remote_media_proxy {
        // Off: this route serves no remote bytes at all, previously cached
        // copies included; projections no longer point here.
        return Err(StatusCode::NOT_FOUND);
    }
    let uuid = Uuid::parse_str(&id).map_err(|_| StatusCode::NOT_FOUND)?;
    let (source, _) = readable(&id, &headers).await?;
    let key = format!("remote-attachments/{id}.webp");
    if !source.restricted && source.reserved {
        if let Some(hit) = cached(&key, &source, &headers).await {
            let current = readable(&id, &headers).await?.0;
            if !current.restricted
                && current.source_url == source.source_url
                && current.cached_mime == source.cached_mime
            {
                return Ok(hit);
            }
        }
    }

    let _waiting = WAITERS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let lane = usize::from(uuid.as_bytes()[15]) % IN_FLIGHT.len();
    let _guard = tokio::time::timeout(Duration::from_secs(12), IN_FLIGHT[lane].lock())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let (source, _) = readable(&id, &headers).await?;
    if !source.restricted && source.reserved {
        if let Some(hit) = cached(&key, &source, &headers).await {
            let current = readable(&id, &headers).await?.0;
            if !current.restricted
                && current.source_url == source.source_url
                && current.cached_mime == source.cached_mime
            {
                return Ok(hit);
            }
        }
    }

    let permit = tokio::time::timeout(Duration::from_secs(12), FETCHES.clone().acquire_owned())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (source, viewer) = readable(&id, &headers).await?;

    let (input, http) = download(&source, viewer.as_deref()).await?;
    let declared = source.declared_mime.clone();
    let (upload, _permit) = tokio::task::spawn_blocking(move || {
        (
            super::attachment_format::validate(
                input,
                &declared,
                &http,
                config().media_max_dimension,
                byte_limit(&declared),
            ),
            permit,
        )
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let upload = upload?;
    let mime = upload.mime;
    let bytes = Bytes::from(upload.bytes);
    if !source.restricted
        && cache(&id, &key, &source.source_url, bytes.clone(), mime)
            .await
            .is_err()
    {
        tracing::warn!("Remote attachment cache write failed");
    }
    let (current, current_viewer) = readable(&id, &headers).await?;
    if current.source_url != source.source_url
        || current.restricted && (!source.restricted || current_viewer != viewer)
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let size = bytes.len() as u64;
    media::stream_body(media::MediaBody::Bytes(bytes), mime, size, &headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

pub async fn cleanup() -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    diesel::sql_query("DELETE FROM remote_attachments WHERE id IN (SELECT id FROM remote_attachments WHERE source_url IS NULL AND cache_reserved_at IS NULL LIMIT 50)").execute(&mut conn).await?;
    for _ in 0..4 {
        let removed = conn.transaction::<_, anyhow::Error, _>(async |conn| {
            let row = diesel::sql_query("SELECT id FROM remote_attachments WHERE cache_reserved_at IS NOT NULL AND (source_url IS NULL OR cache_reserved_at<now()-interval '1 day')
                ORDER BY cache_reserved_at LIMIT 1 FOR UPDATE SKIP LOCKED").get_result::<CacheId>(conn).await.optional()?;
            let Some(row) = row else { return Ok(false) };
            let key = format!("remote-attachments/{}.webp",row.id);
            tokio::time::timeout(Duration::from_secs(5),media::storage().delete(&key)).await??;
            diesel::sql_query("UPDATE remote_attachments SET cache_reserved_at=NULL, cache_bytes=0, cached_mime=NULL WHERE id=$1").bind::<Text,_>(&row.id).execute(conn).await?;
            Ok(true)
        }).await?;
        if !removed {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_media_urls_stay_public_https() {
        for url in [
            "https://cdn.peer.example/a.png",
            "https://peer.example:8443/a.webp?sig=opaque",
            "https://93.184.216.34/a.jpg",
            "https://[2606:2800:220:1:248:1893:25c8:1946]/a.jpg",
            "https://cdn.peer.example/a.png#frag",
        ] {
            assert!(direct_https_url(url).is_some(), "{url}");
        }
        // The projected href is the parsed form, exactly what was checked.
        assert_eq!(
            direct_https_url("https://cdn.peer.example/a.png?token=abc")
                .unwrap()
                .as_str(),
            "https://cdn.peer.example/a.png?token=abc"
        );
        // A DNS trailing dot survives serialization; only the deny
        // comparison normalizes it.
        assert_eq!(
            direct_https_url("https://peer.example./a.png")
                .unwrap()
                .as_str(),
            "https://peer.example./a.png"
        );
        for url in [
            "http://cdn.peer.example/a.png",
            "https://user:pass@peer.example/a.png",
            "https://token@peer.example/a.png",
            "https://cdn.peer.example/a b.png",
            "https://cdn.peer.example/a\\b.png",
            "https://cdn peer.example/a.png",
            "https://localhost/a.png",
            "https://localhost./a.png",
            "https://api.internal/a.png",
            "https://intranet./a.png",
            "https://host.local/a.png",
            "https://host.localhost/a.png",
            "https://127.0.0.1/a.png",
            "https://10.0.0.5/a.png",
            "https://172.16.0.9/a.png",
            "https://169.254.1.1/a.png",
            "https://100.64.0.1/a.png",
            "https://0.0.0.0/a.png",
            "https://240.0.0.1/a.png",
            "https://[::1]/a.png",
            "https://[fc00::1]/a.png",
            "https://[fe80::1]/a.png",
            "https://[::ffff:127.0.0.1]/a.png",
        ] {
            assert!(direct_https_url(url).is_none(), "{url}");
        }
    }

    #[tokio::test]
    async fn attachment_signature_stays_on_the_actor_origin() {
        let actor = Url::parse("https://peer.example/users/author").unwrap();
        for source in [
            "https://cdn.peer.example/file",
            "https://peer.example:8443/file",
            "http://peer.example/file",
        ] {
            let url = Url::parse(source).unwrap();
            for restricted in [false, true] {
                assert!(signing_headers(&url, &actor, restricted, Some("reader"))
                    .await
                    .unwrap()
                    .is_empty());
            }
        }
        let protected = Url::parse("https://peer.example/file").unwrap();
        assert_eq!(
            signing_headers(&protected, &actor, true, None)
                .await
                .unwrap_err(),
            StatusCode::NOT_FOUND
        );
    }
}
