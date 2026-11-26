use super::super::{auth, config, db, media, posts, remote_cache};
use super::{
    actor::local_signing_key, attachment_format, instance::InstanceActor, network, signature,
};
use crate::models::Attachment;
use crate::server::schema::remote_attachments;
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        extract::Path,
        http::{header, HeaderMap, Method, StatusCode},
        response::Response,
    },
};
use sha2::{digest::Digest as _, Sha256};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::Semaphore;
use url::Url;

fn byte_limit(mime: &str) -> usize {
    if mime.starts_with("image/") {
        4 * 1024 * 1024
    } else {
        (config().upload_limit_bytes as usize).min(16 * 1024 * 1024)
    }
}
static FETCHES: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));
static WAITERS: Semaphore = Semaphore::const_new(32);

/// Public HTTPS URL check for a stored peer media address before this
/// server fetches it itself. Shared by the profile-image and name-emoji
/// workers; no mode ever hands a peer address to a browser, so this gates
/// backend reads, not what a client may contact.
///
/// Rejects raw whitespace, control characters, and backslashes before a
/// single parse, then requires https, empty userinfo, and a host naming a
/// public internet origin: IP literals must be public unicast; a DNS trailing
/// dot is kept in the serialized URL but trimmed for these checks, and
/// domain names are not resolved here — the fetching client's resolver
/// performs the connect-time public-unicast check for every federation
/// request, including fixture loopback exceptions.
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
    let rows = diesel::sql_query(
        "SELECT r.id,r.note_id,r.alt,r.declared_mime,(remote_image_sensitive(o.raw_json,r.position) OR r.imported_sensitive IS TRUE) AS sensitive,
         n.visibility IN ('followers','specified') AS restricted
         FROM remote_attachments r JOIN notes n ON n.id=r.note_id
         JOIN federation_objects o ON o.note_id=n.id
         WHERE r.note_id=ANY($1) AND r.source_url IS NOT NULL ORDER BY r.note_id,r.position",
    )
    .bind::<Array<Text>, _>(ids)
    .load::<Preview>(conn)
    .await
    .map_err(db::internal)?;
    // Every mode projects only our own checked route; the peer address stays
    // server-side. With the proxy off a restricted note's peer URL may carry
    // recipient-bound proof and is never fetched at all, so its attachment
    // renders as an inaccessible placeholder.
    let unavailable_all = !config().federation_enabled;
    let proxy = !config().uses_public_media();
    for row in rows {
        notes.entry(row.note_id).or_default().push(Attachment {
            url: format!("/remote-media/{}", row.id),
            id: row.id,
            mime_type: attachment_format::normalized(&row.declared_mime).to_owned(),
            sensitive: row.sensitive,
            size_bytes: None,
            width: None,
            height: None,
            unavailable: unavailable_all || (row.restricted && !proxy),
            alt: row.alt,
        });
    }
    Ok(())
}

#[derive(Clone, QueryableByName)]
struct Source {
    #[diesel(sql_type=Text)]
    note_id: String,
    #[diesel(sql_type=Text)]
    source_url: String,
    #[diesel(sql_type=Text)]
    actor_uri: String,
    #[diesel(sql_type=Text)]
    declared_mime: String,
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
        "SELECT r.note_id,r.source_url,f.actor_uri,r.declared_mime,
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
        attachment_format::accept(&source.declared_mime),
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

/// Fetches the peer's bytes and puts them through the shared sanitizer, so
/// only our own re-encode (or a structurally parsed AV container) reaches
/// storage. A public note signs with the instance actor; a restricted note
/// signs with the viewing account, which is why restricted fills re-run this
/// on every request instead of trusting a stored copy.
async fn fetch(source: Source, viewer: Option<&str>) -> Result<media::Upload, StatusCode> {
    let permit = tokio::time::timeout(Duration::from_secs(12), FETCHES.clone().acquire_owned())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (input, http) = download(&source, viewer).await?;
    let declared = source.declared_mime.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        attachment_format::sanitize(
            input,
            &declared,
            &http,
            config().media_max_dimension,
            byte_limit(&declared),
        )
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

fn digest(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(Sha256::digest(bytes).as_slice())
}

pub async fn serve(Path(id): Path<String>, headers: HeaderMap) -> Result<Response, StatusCode> {
    if !config().federation_enabled {
        return Err(StatusCode::NOT_FOUND);
    }
    let _waiting = WAITERS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (source, viewer) = readable(&id, &headers).await?;
    let proxy = !config().uses_public_media();
    let source_url = source.source_url.clone();
    let cached = if source.restricted {
        // A direct URL cannot enforce recipient rights.
        if !proxy {
            return Err(StatusCode::NOT_FOUND);
        }
        // A cached private copy never substitutes for the signed upstream permission check.
        let viewer = viewer.as_deref().ok_or(StatusCode::NOT_FOUND)?;
        let upload = fetch(source.clone(), Some(viewer)).await?;
        let scope = format!(
            "restricted/{viewer}/attachments/{id}/{}",
            digest(&upload.bytes)
        );
        remote_cache::get_or_fill(
            &scope,
            &source_url,
            remote_cache::Visibility::Restricted,
            async { Ok(upload) },
        )
        .await?
    } else {
        let fill = async {
            let upload = fetch(source.clone(), None).await?;
            let (current, _) = readable(&id, &headers).await?;
            if current.restricted || current.source_url != source_url {
                return Err(StatusCode::NOT_FOUND);
            }
            Ok(upload)
        };
        remote_cache::get_or_fill(
            &format!("attachments/{id}"),
            &source_url,
            remote_cache::Visibility::Public,
            fill,
        )
        .await?
    };
    // Recheck before responding: a refresh during the fill may have moved the
    // peer URL — the stored bytes are then about a different origin — or
    // changed the note's visibility, or revoked this viewer's access.
    let (current, current_viewer) = readable(&id, &headers).await?;
    if current.source_url != source_url
        || current.restricted != source.restricted
        || current_viewer != viewer
    {
        return Err(StatusCode::NOT_FOUND);
    }
    // Only a public shared copy may be redirected to its public link.
    cached.respond(&headers, !source.restricted && !proxy).await
}

pub async fn cleanup() -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    let doomed = remote_attachments::table
        .select(remote_attachments::id)
        .filter(remote_attachments::source_url.is_null())
        .filter(remote_attachments::cache_reserved_at.is_null())
        .limit(50)
        .into_boxed();
    diesel::delete(
        remote_attachments::table.filter(remote_attachments::id.eq_any(doomed)),
    )
    .execute(&mut conn)
    .await?;
    // Drain the per-attachment proxy objects the old inline cache wrote,
    // including orphans whose rows are already gone, capped per run.
    let listing = tokio::time::timeout(
        Duration::from_secs(10),
        media::storage().list("remote-attachments/"),
    )
    .await??;
    let mut drained = 0usize;
    let mut undrained = false;
    for entry in listing {
        if !entry.metadata().is_file() {
            continue;
        }
        if drained >= 100 {
            undrained = true;
            break;
        }
        tokio::time::timeout(
            Duration::from_secs(5),
            media::storage().delete(entry.path()),
        )
        .await??;
        drained += 1;
    }
    if !undrained {
        // Legacy rows stopped being cache authorities the moment the shared
        // remote cache took over; once no old object survives, erase their
        // reservations and bookkeeping so nothing half-written resurfaces.
        diesel::update(
            remote_attachments::table.filter(
                remote_attachments::cache_reserved_at
                    .is_not_null()
                    .or(remote_attachments::cached_mime.is_not_null())
                    .or(remote_attachments::cache_bytes.ne(0_i64)),
            ),
        )
        .set((
            remote_attachments::cache_reserved_at
                .eq(None::<chrono::DateTime<chrono::Utc>>),
            remote_attachments::cache_bytes.eq(0_i64),
            remote_attachments::cached_mime.eq(None::<String>),
        ))
        .execute(&mut conn)
        .await?;
    }
    drop(conn);
    remote_cache::cleanup().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_urls_stay_public_https() {
        for url in [
            "https://cdn.peer.example/a.png",
            "https://peer.example:8443/a.webp?sig=opaque",
            "https://93.184.216.34/a.jpg",
            "https://[2606:2800:220:1:248:1893:25c8:1946]/a.jpg",
            "https://cdn.peer.example/a.png#frag",
        ] {
            assert!(direct_https_url(url).is_some(), "{url}");
        }
        // The checked form is the parsed one, exactly what a backend read uses.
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

    #[test]
    fn digests_pin_restricted_copies_to_their_exact_bytes() {
        let base = digest(b"sanitized-bytes");
        assert_eq!(base.len(), 64);
        assert_eq!(base, digest(b"sanitized-bytes"));
        assert_ne!(base, digest(b"sanitized-bytes!"));
    }
}
