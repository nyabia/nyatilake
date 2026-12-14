use super::super::{config, db, media, remote_cache};
use super::{attachment_format, instance::InstanceActor, network};
use crate::models::{media_blurhash::valid_media_blurhash, note::Attachment};
use crate::server::schema::{federation_actors, notes as note_rows, remote_attachments};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        extract::Path,
        http::{HeaderMap, StatusCode},
        response::Response,
    },
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::Semaphore;
use url::Url;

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
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    note_id: String,
    #[diesel(sql_type = Text)]
    alt: String,
    #[diesel(sql_type = Bool)]
    sensitive: bool,
    #[diesel(sql_type = Text)]
    declared_mime: String,
    #[diesel(sql_type = Nullable<Text>)]
    blurhash: Option<String>,
}

pub async fn append(
    conn: &mut AsyncPgConnection,
    ids: Vec<&str>,
    notes: &mut HashMap<String, Vec<Attachment>>,
) -> Result<(), ServerFnError> {
    if ids.is_empty() {
        return Ok(());
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "project JSONB once per selected note and extract bounded metadata by original attachment ordinal"
    )]
    let rows = diesel::sql_query(include_str!("attachment_previews.sql"))
        .bind::<Array<Text>, _>(ids)
        .load::<Preview>(conn)
        .await
        .map_err(db::internal)?;
    // Project only our own route; the peer address stays server-side.
    let cfg = config();
    let unavailable = !cfg.federation_enabled;
    let public_media = cfg.uses_public_media();
    for row in rows {
        let url = format!("/remote-media/{}", row.id);
        let download_url = if public_media {
            url.clone()
        } else {
            format!("{url}/download")
        };
        notes.entry(row.note_id).or_default().push(Attachment {
            url,
            download_url: Some(download_url),
            preview_url: None,
            id: row.id,
            mime_type: attachment_format::normalized(&row.declared_mime).to_owned(),
            sensitive: row.sensitive,
            size_bytes: None,
            width: None,
            height: None,
            unavailable,
            alt: row.alt,
            blurhash: row.blurhash.filter(|hash| valid_media_blurhash(hash)),
        });
    }
    Ok(())
}

#[derive(PartialEq, Eq, Queryable)]
struct Source {
    note_id: String,
    source_url: String,
    actor_uri: String,
    declared_mime: String,
}

async fn live_source(id: &str) -> Result<Source, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    use remote_attachments as r;

    let source = r::table
        .inner_join(note_rows::table)
        .inner_join(
            federation_actors::table.on(federation_actors::account_id.eq(note_rows::author_id)),
        )
        .filter(r::id.eq(id))
        .filter(r::source_url.is_not_null())
        .filter(note_rows::deleted_at.is_null())
        .select((
            r::note_id,
            r::source_url.assume_not_null(),
            federation_actors::actor_uri,
            r::declared_mime,
        ))
        .get_result::<Source>(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;

    let destination = Url::parse(&source.source_url).map_err(|_| StatusCode::NOT_FOUND)?;
    if !super::policy::allowed(&mut conn, &destination, false)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(source)
}

async fn require_current(id: &str, source: &Source) -> Result<(), StatusCode> {
    if &live_source(id).await? != source {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(())
}

async fn signing_headers(url: &Url, actor: &Url) -> Result<HeaderMap, StatusCode> {
    if url.origin() != actor.origin() {
        return Ok(HeaderMap::new());
    }
    let mut headers = InstanceActor::get()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .sign_get(url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    if let Some(signature) = headers.get_mut("signature") {
        signature.set_sensitive(true);
    }
    Ok(headers)
}

async fn download(source: &Source) -> Result<(Vec<u8>, String), StatusCode> {
    let url = Url::parse(&source.source_url).map_err(|_| StatusCode::BAD_GATEWAY)?;
    let actor = Url::parse(&source.actor_uri).map_err(|_| StatusCode::BAD_GATEWAY)?;
    let headers = signing_headers(&url, &actor).await?;

    network::media::download(
        url,
        headers,
        attachment_format::accept(&source.declared_mime),
        network::media::ATTACHMENT_BYTES,
    )
    .await
}

/// Fetches the peer's bytes and puts them through the shared sanitizer, so
/// only our own re-encode (or a structurally parsed AV container) reaches
/// storage. The stored URL can include a peer-issued credential, and only
/// same-origin requests are signed, as the instance actor.
async fn fetch(source: &Source) -> Result<media::Upload, StatusCode> {
    let permit = tokio::time::timeout(Duration::from_secs(12), FETCHES.clone().acquire_owned())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (input, http) = download(source).await?;
    let declared = source.declared_mime.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        attachment_format::sanitize(
            input,
            &declared,
            &http,
            config().media_max_dimension,
            network::media::ATTACHMENT_BYTES,
        )
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

pub async fn serve(Path(id): Path<String>, headers: HeaderMap) -> Result<Response, StatusCode> {
    response(id, headers, false).await
}

pub async fn serve_download(
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    response(id, headers, true).await
}

async fn response(id: String, headers: HeaderMap, download: bool) -> Result<Response, StatusCode> {
    if !config().federation_enabled || !media::valid_media_id(&id) {
        return Err(StatusCode::NOT_FOUND);
    }
    let _waiting = WAITERS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let source = live_source(&id).await?;
    let fill = async {
        let upload = fetch(&source).await?;
        require_current(&id, &source).await?;
        Ok(upload)
    };
    let cached =
        remote_cache::get_or_fill(&format!("attachments/{id}"), &source.source_url, fill).await?;
    // The note or its source may have changed while reading or filling the cache.
    require_current(&id, &source).await?;
    if download {
        cached.download(&headers, &id).await
    } else {
        cached.respond(&headers).await
    }
}

pub async fn cleanup() -> anyhow::Result<()> {
    let doomed = remote_attachments::table
        .select(remote_attachments::id)
        .filter(remote_attachments::source_url.is_null())
        .filter(remote_attachments::cache_reserved_at.is_null())
        .limit(50)
        .into_boxed();
    diesel::delete(remote_attachments::table.filter(remote_attachments::id.eq_any(doomed)))
        .execute(&mut db::connection().await?)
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
            remote_attachments::cache_reserved_at.eq(None::<chrono::DateTime<chrono::Utc>>),
            remote_attachments::cache_bytes.eq(0_i64),
            remote_attachments::cached_mime.eq(None::<String>),
        ))
        .execute(&mut db::connection().await?)
        .await?;
    }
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
            assert!(signing_headers(&url, &actor).await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    #[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and S3_*; run alone with and without S3_PUBLIC_BASE_URL"]
    async fn anonymous_remote_attachments_use_verified_storage_for_every_visibility() {
        use crate::server::{
            config::Config,
            note_access,
            schema::{accounts, federation_objects as objects},
            CONFIG,
        };
        use clap::Parser;
        use dioxus::server::axum::{
            body::{to_bytes, Bytes},
            http::{header, Uri},
            routing::get,
            Router,
        };
        use image::{DynamicImage, ImageFormat, RgbImage};
        use serde_json::json;
        use std::{
            io::Cursor,
            sync::atomic::{AtomicUsize, Ordering},
        };
        use uuid::Uuid;

        const PROOF: &str = "proof=fixture-peer-only-token";
        const INSTANCE: &str = "https://attachments-local.example";

        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = format!("http://{}", listener.local_addr().unwrap());
        let cfg = Config::parse_from([
            "test",
            "--database-url",
            &database,
            "--public-url",
            INSTANCE,
            "--federation-enabled",
            "--federation-test-origins",
            &peer,
        ]);
        cfg.validate().unwrap();

        let public = cfg.s3_public_base_url.0.clone();
        assert!(CONFIG.set(cfg).is_ok(), "run this test alone");
        db::migrate(database.clone(), None).await.unwrap();
        db::init_pool(&database, 4).await.unwrap();
        media::initialize().await.unwrap();

        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_pixel(3, 2, image::Rgb([1, 2, 3])))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let png = Bytes::from(png.into_inner());
        let hits = Arc::new(AtomicUsize::new(0));
        let origin_hits = Arc::clone(&hits);
        let upstream = Router::new().route(
            "/protected.png",
            get(move |uri: Uri, headers: HeaderMap| {
                let png = png.clone();
                origin_hits.fetch_add(1, Ordering::Relaxed);
                async move {
                    let instance = headers
                        .get("signature")
                        .and_then(|value| value.to_str().ok())
                        .is_some_and(|value| {
                            value.contains(&format!("{INSTANCE}/ap/instance#main-key"))
                        });
                    if uri.query() != Some(PROOF)
                        || !instance
                        || headers.contains_key(header::COOKIE)
                        || headers.contains_key(header::AUTHORIZATION)
                    {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    Ok(([(header::CONTENT_TYPE, "image/png")], png))
                }
            }),
        );
        let server = tokio::spawn(async move {
            dioxus::server::axum::serve(listener, upstream)
                .await
                .unwrap();
        });

        let source = format!("{peer}/protected.png?{PROOF}");
        let author = Uuid::new_v4().simple().to_string();
        let mut conn = db::connection().await.unwrap();
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(&author),
                accounts::username.eq(&author),
                accounts::display_name.eq("Media peer"),
                accounts::password_hash.eq("!"),
                accounts::host.eq(peer.strip_prefix("http://").unwrap()),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_actors::table)
            .values((
                federation_actors::account_id.eq(&author),
                federation_actors::actor_uri.eq(format!("{peer}/actor")),
                federation_actors::inbox_uri.eq(format!("{peer}/inbox")),
                federation_actors::raw_json.eq(json!({})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        for visibility in ["followers", "specified"] {
            let note = Uuid::new_v4().simple().to_string();
            let object_uri = format!("{peer}/notes/{note}");
            diesel::insert_into(note_rows::table)
                .values((
                    note_rows::id.eq(&note),
                    note_rows::author_id.eq(&author),
                    note_rows::audience_id.eq(&author),
                    note_rows::text.eq("restricted"),
                    note_rows::visibility.eq(visibility),
                    note_rows::request_id.eq(&note),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
            diesel::insert_into(objects::table)
                .values((
                    objects::object_uri.eq(&object_uri),
                    objects::actor_id.eq(&author),
                    objects::note_id.eq(&note),
                    objects::raw_json.eq(json!({})),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
            diesel::insert_into(remote_attachments::table)
                .values((
                    remote_attachments::note_id.eq(&note),
                    remote_attachments::position.eq(1_i16),
                    remote_attachments::source_url.eq(&source),
                    remote_attachments::alt.eq(""),
                    remote_attachments::declared_mime.eq("image/png"),
                ))
                .execute(&mut conn)
                .await
                .unwrap();

            assert!(!note_access::can_view_note_with(&mut conn, None, &note)
                .await
                .unwrap());
            let mut projected = HashMap::new();
            append(&mut conn, vec![&note], &mut projected)
                .await
                .unwrap();
            let [file] = projected[&note].as_slice() else {
                panic!("missing attachment for {visibility} note");
            };
            assert!(!file.unavailable);
            assert_eq!(file.url, format!("/remote-media/{}", file.id));
            let download_url = if public.is_some() {
                file.url.clone()
            } else {
                format!("{}/download", file.url)
            };
            assert_eq!(file.download_url.as_deref(), Some(download_url.as_str()));

            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, "fixture=not-a-session".parse().unwrap());
            headers.insert(
                header::AUTHORIZATION,
                "Bearer browser-only".parse().unwrap(),
            );
            let first = serve(Path(file.id.clone()), headers).await.unwrap();
            let cached = serve(Path(file.id.clone()), HeaderMap::new())
                .await
                .unwrap();
            let bytes = if let Some(base) = &public {
                assert_eq!(first.status(), StatusCode::TEMPORARY_REDIRECT);
                assert_eq!(cached.status(), StatusCode::TEMPORARY_REDIRECT);
                assert_eq!(
                    cached.headers()[header::LOCATION],
                    first.headers()[header::LOCATION]
                );
                let location = first.headers()[header::LOCATION].to_str().unwrap();
                let url = Url::parse(location).unwrap();
                assert!(location.starts_with(&format!("{}/", base.as_str().trim_end_matches('/'))));
                assert!(url.query().is_none());
                assert!(!location.contains(&peer) && !location.contains("fixture-peer-only-token"));

                let download = serve_download(Path(file.id.clone()), HeaderMap::new())
                    .await
                    .unwrap();
                assert_eq!(download.status(), StatusCode::TEMPORARY_REDIRECT);
                assert_eq!(download.headers()[header::LOCATION], location);

                let object = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .unwrap()
                    .get(url)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(object.status(), StatusCode::OK);
                assert_eq!(object.headers()[header::CONTENT_TYPE], "image/webp");
                object.bytes().await.unwrap()
            } else {
                for response in [&first, &cached] {
                    assert_eq!(response.status(), StatusCode::OK);
                    assert!(!response.headers().contains_key(header::LOCATION));
                    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/webp");
                }
                let downloaded = serve_download(Path(file.id.clone()), HeaderMap::new())
                    .await
                    .unwrap();
                assert_eq!(downloaded.status(), StatusCode::OK);
                assert!(downloaded.headers()[header::CONTENT_DISPOSITION]
                    .to_str()
                    .unwrap()
                    .starts_with("attachment;"));
                let bytes = to_bytes(cached.into_body(), 4096).await.unwrap();
                assert_eq!(bytes, to_bytes(first.into_body(), 4096).await.unwrap());
                assert_eq!(bytes, to_bytes(downloaded.into_body(), 4096).await.unwrap());
                bytes
            };
            let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::WebP).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (3, 2));

            if visibility == "followers" {
                diesel::update(remote_attachments::table.find(&file.id))
                    .set(remote_attachments::source_url.eq(format!("{peer}/removed.png")))
                    .execute(&mut conn)
                    .await
                    .unwrap();
            } else {
                diesel::update(note_rows::table.find(&note))
                    .set(note_rows::deleted_at.eq(chrono::Utc::now()))
                    .execute(&mut conn)
                    .await
                    .unwrap();
            }
            assert_eq!(
                serve(Path(file.id.clone()), HeaderMap::new())
                    .await
                    .unwrap_err(),
                StatusCode::NOT_FOUND
            );
        }
        assert_eq!(
            AtomicUsize::load(&hits, Ordering::Relaxed),
            2,
            "cached reads refetched the peer"
        );
        server.abort();
    }
}
