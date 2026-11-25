//! Managed read-through cache for sanitized remote imagery.
//!
//! Rows are keyed by a length-delimited SHA-256 of `(scope, source)`, so
//! neither the peer URL nor caller-private scope text reaches the database or
//! an object key. Every object is pre-staged in `emoji_object_cleanup` before
//! its write and de-staged in the transaction that publishes the row, so a
//! crash at any point leaves a due cleanup marker rather than a permanent
//! orphan. `emoji_object_cleanup`'s existing drain deletes any key it is
//! given, so no extra worker or bucket scan is needed.

use super::{db, media};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Text},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{future::Future, time::Duration};
use tokio::sync::{Mutex, Semaphore};
use url::Url;
use uuid::Uuid;

const MAX_OBJECTS: i64 = 128;
const MAX_BYTES: i64 = 512 * 1024 * 1024;
const MAX_OBJECT_BYTES: i64 = 16 * 1024 * 1024;
const QUOTA_LOCK: i64 = 0x4e59_4341_4348_4501;
const PRESIGN_TTL: Duration = Duration::from_secs(60);

static WAITERS: Semaphore = Semaphore::const_new(32);
static FETCHES: Semaphore = Semaphore::const_new(2);
static IN_FLIGHT: [Mutex<()>; 64] = [const { Mutex::const_new(()) }; 64];

/// One readable cache entry, as of the call that returned it.
pub(in crate::server) struct Cached {
    key: String,
    mime: String,
    size: u64,
}

impl Cached {
    /// Serve the entry. `direct` issues a 307 to a short-lived presigned GET
    /// and only succeeds for a browser-reachable endpoint (see
    /// [`browser_reachable`]), failing closed otherwise rather than leaking
    /// bytes through a host the browser cannot resolve. `false` always
    /// streams the object through the app.
    pub(in crate::server) async fn respond(
        &self,
        headers: &HeaderMap,
        direct: bool,
    ) -> Result<Response, StatusCode> {
        if direct {
            let presigned = media::storage()
                .presign_read(&self.key, PRESIGN_TTL)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let location = presigned.uri().to_string();
            if !browser_reachable(&location) {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            return Ok((
                StatusCode::TEMPORARY_REDIRECT,
                [
                    (header::LOCATION, location),
                    (header::CACHE_CONTROL, "private, no-store".to_owned()),
                ],
            )
                .into_response());
        }
        media::stream_body(&self.key, &self.mime, self.size, headers)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    }
}

/// Read-through access to the one sanitized copy of `source` under `scope`.
///
/// `fill` runs only on a miss or a past-horizon refresh; its `Upload` must
/// already be sanitized and the stored content type is `Upload::mime`. Any
/// fill error or store failure propagates as-is, so a 401/403/404 origin
/// never yields an out-of-date body.
pub(in crate::server) async fn get_or_fill(
    scope: &str,
    source: &str,
    fill: impl Future<Output = Result<media::Upload, StatusCode>>,
) -> Result<Cached, StatusCode> {
    let digest = identity(scope, source);
    let id = data_encoding::HEXLOWER.encode(&digest);

    if let Some(entry) = load(&id).await? {
        if entry.fresh {
            return Ok(Cached::from(entry));
        }
    }

    let _waiting = WAITERS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let lane = usize::from(digest[0]) % IN_FLIGHT.len();
    let _guard = tokio::time::timeout(Duration::from_secs(12), IN_FLIGHT[lane].lock())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    // A queued duplicate may have filled the entry while this request waited.
    if let Some(entry) = load(&id).await? {
        if entry.fresh {
            return Ok(Cached::from(entry));
        }
    }

    let _permit = tokio::time::timeout(Duration::from_secs(12), FETCHES.acquire())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let upload = fill.await?;
    let mime = upload.mime.to_owned();
    let size = upload.bytes.len() as i64;
    if size == 0 || size > MAX_OBJECT_BYTES {
        return Err(if size == 0 {
            StatusCode::BAD_GATEWAY
        } else {
            StatusCode::PAYLOAD_TOO_LARGE
        });
    }

    let key = object_key(&id);
    stage(&key).await?;
    let written = tokio::time::timeout(
        Duration::from_secs(30),
        media::storage()
            .write_with(&key, upload.bytes)
            .content_type(&mime)
            .cache_control("private, no-store"),
    )
    .await;
    if !matches!(written, Ok(Ok(_))) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }

    // On an ambiguous commit the marker stays as the write put it; deleting a
    // possibly-referenced key here would be worse than a late reclaim.
    commit(&id, &key, &mime, size).await.map_err(|error| {
        tracing::warn!(%error, "remote cache commit failed");
        StatusCode::SERVICE_UNAVAILABLE
    })?;
    Ok(Cached {
        key,
        mime,
        size: size as u64,
    })
}

/// Retire entries past their horizon into the cleanup outbox.
pub(in crate::server) async fn cleanup() -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    diesel::sql_query(
        "WITH gone AS (
             DELETE FROM remote_cache
             WHERE id IN (SELECT id FROM remote_cache WHERE now()>refresh_after ORDER BY refresh_after LIMIT 50)
             RETURNING storage_key
         )
         INSERT INTO emoji_object_cleanup(storage_key, remove_after)
         SELECT storage_key, now()+interval '1 hour' FROM gone
         ON CONFLICT (storage_key) DO UPDATE SET remove_after=now()+interval '1 hour'",
    )
    .execute(&mut conn)
    .await?;
    Ok(())
}

/// True when a browser may be sent to this URL: any HTTPS origin, or plain
/// HTTP limited to loopback, so a private host (e.g. `silo:9000`) fails
/// closed into a 503 instead of an unreachable redirect.
fn browser_reachable(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    match parsed.scheme() {
        "https" => true,
        "http" => match parsed.host() {
            Some(url::Host::Ipv4(host)) => host.is_loopback(),
            Some(url::Host::Ipv6(host)) => host.is_loopback(),
            Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
            None => false,
        },
        _ => false,
    }
}

/// Scope and source hashed with their byte lengths, so no delimiter inside
/// either text can shift the boundary and merge two unrelated identities.
fn identity(scope: &str, source: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update((scope.len() as u64).to_be_bytes());
    hasher.update(scope.as_bytes());
    hasher.update((source.len() as u64).to_be_bytes());
    hasher.update(source.as_bytes());
    hasher.finalize().into()
}

fn object_key(id: &str) -> String {
    format!("remote-cache/{id}/{}", Uuid::new_v4().simple())
}

#[derive(QueryableByName)]
struct EntryRow {
    #[diesel(sql_type = Text)]
    storage_key: String,
    #[diesel(sql_type = Text)]
    mime: String,
    #[diesel(sql_type = BigInt)]
    size_bytes: i64,
    #[diesel(sql_type = Bool)]
    fresh: bool,
}

impl From<EntryRow> for Cached {
    fn from(entry: EntryRow) -> Self {
        Cached {
            key: entry.storage_key,
            mime: entry.mime,
            size: entry.size_bytes as u64,
        }
    }
}

async fn load(id: &str) -> Result<Option<EntryRow>, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    diesel::sql_query(
        "SELECT storage_key,mime,size_bytes,now()<refresh_after AS fresh
         FROM remote_cache WHERE id=$1",
    )
    .bind::<Text, _>(id)
    .get_result::<EntryRow>(&mut conn)
    .await
    .optional()
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

/// Register a key for reclaim before writing it, so a write that never
/// publishes is still collected once its grace lapses.
async fn stage(key: &str) -> Result<(), StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    diesel::sql_query(
        "INSERT INTO emoji_object_cleanup(storage_key, remove_after)
         VALUES ($1, now()+interval '1 hour')
         ON CONFLICT (storage_key) DO UPDATE SET remove_after=now()+interval '1 hour'",
    )
    .bind::<Text, _>(key)
    .execute(&mut conn)
    .await
    .map(|_| ())
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

/// Point the row at the new version under a cluster-wide lock: the previous
/// object is retired, quota is freed the same way, and the write-time marker
/// is removed now that the object is durably referenced.
async fn commit(id: &str, key: &str, mime: &str, size: i64) -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    conn.transaction::<_, anyhow::Error, _>(async |conn| {
        diesel::sql_query("SELECT pg_advisory_xact_lock($1)")
            .bind::<BigInt, _>(QUOTA_LOCK)
            .execute(conn)
            .await?;

        // One-hour grace so a just-issued presigned GET still resolves.
        diesel::sql_query(
            "INSERT INTO emoji_object_cleanup(storage_key, remove_after)
             SELECT storage_key, now()+interval '1 hour' FROM remote_cache WHERE id=$1
             ON CONFLICT (storage_key) DO UPDATE SET remove_after=now()+interval '1 hour'",
        )
        .bind::<Text, _>(id)
        .execute(conn)
        .await?;

        diesel::sql_query(
            "WITH gone AS (
                 DELETE FROM remote_cache WHERE id IN (
                     SELECT id FROM (
                         SELECT id,
                                row_number() OVER w AS rank,
                                sum(size_bytes) OVER w AS ahead
                         FROM remote_cache
                         WHERE id<>$1
                         WINDOW w AS (ORDER BY CASE WHEN now()<refresh_after THEN 0 ELSE 1 END, stored_at DESC)
                     ) ranked
                     WHERE rank>=$2 OR ahead>$3
                 ) RETURNING storage_key
             )
             INSERT INTO emoji_object_cleanup(storage_key, remove_after)
             SELECT storage_key, now()+interval '1 hour' FROM gone
             ON CONFLICT (storage_key) DO UPDATE SET remove_after=now()+interval '1 hour'",
        )
        .bind::<Text, _>(id)
        .bind::<BigInt, _>(MAX_OBJECTS)
        .bind::<BigInt, _>(MAX_BYTES - size)
        .execute(conn)
        .await?;

        diesel::sql_query(
            "INSERT INTO remote_cache (id,storage_key,mime,size_bytes,refresh_after)
             VALUES ($1,$2,$3,$4, now()+interval '24 hours')
             ON CONFLICT (id) DO UPDATE SET
                 storage_key=EXCLUDED.storage_key,
                 mime=EXCLUDED.mime,
                 size_bytes=EXCLUDED.size_bytes,
                 stored_at=now(),
                 refresh_after=now()+interval '24 hours'",
        )
        .bind::<Text, _>(id)
        .bind::<Text, _>(key)
        .bind::<Text, _>(mime)
        .bind::<BigInt, _>(size)
        .execute(conn)
        .await?;

        diesel::sql_query("DELETE FROM emoji_object_cleanup WHERE storage_key=$1")
            .bind::<Text, _>(key)
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_binds_scope_and_source() {
        let source = "https://peer.example/a.png";
        let id = identity("profile/1", source);
        assert_ne!(identity("note/1", source), id);
        assert_ne!(identity("profile/1", "https://peer.example/b.png"), id);

        // Byte lengths are hashed in, so a delimiter inside either text
        // cannot shift the boundary onto an unrelated scope/source pair.
        assert_ne!(identity("ab", "c"), identity("a", "bc"));
        assert_ne!(identity("a|bc", "d"), identity("a", "bc|d"));
    }

    #[test]
    fn object_keys_are_immutable_and_leak_nothing() {
        let id = data_encoding::HEXLOWER.encode(&identity(
            "profile/1",
            "https://secret.peer.example/private/path.png",
        ));
        let first = object_key(&id);
        assert!(first.starts_with(&format!("remote-cache/{id}/")));
        assert_ne!(first, object_key(&id));
        assert!(!first.contains("http") && !first.contains("peer.example"));
    }

    #[test]
    fn direct_reads_reach_browsers_only() {
        for url in [
            "https://s3.example/b/remote-cache/k?X-Amz-Signature=abc",
            "https://bucket.example.org/k",
            "http://127.0.0.1:9000/nyatilake/k?X-Amz-Signature=abc",
            "http://localhost:9000/k",
            "http://[::1]/k",
        ] {
            assert!(browser_reachable(url), "{url}");
        }
        for url in [
            "http://silo:9000/nyatilake/k",
            "http://minio.internal:9000/k",
            "http://nyatilake.example/k",
            "ftp://s3.example/k",
            "s3://bucket/k",
            "",
            "not a url",
        ] {
            assert!(!browser_reachable(url), "{url}");
        }
    }

    fn fill(png: Vec<u8>) -> impl Future<Output = Result<media::Upload, StatusCode>> {
        async move {
            tokio::task::spawn_blocking(move || media::process_upload(png, 2560, 12 << 20))
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?
                .map_err(|_| StatusCode::BAD_GATEWAY)
        }
    }

    #[tokio::test]
    #[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and a live Silo via S3_* environment (see Config)"]
    async fn read_through_cache_serves_sanitized_bytes_and_expires() {
        use super::super::config::Config;
        use clap::Parser;

        let database =
            std::env::var("NYATILAKE_TEST_DATABASE_URL").expect("isolated test database");
        let config = Config::parse_from(["test", "--database-url", &database]);
        let _ = super::super::CONFIG.set(config);
        let configured = super::super::config();
        db::migrate(configured.database_url.clone(), None)
            .await
            .unwrap();
        db::init_pool(&configured.database_url, 2).await.unwrap();
        media::initialize().await.unwrap();

        let png = {
            use image::{DynamicImage, ImageFormat, RgbImage};
            use std::io::Cursor;
            let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(4, 4, image::Rgb([9, 9, 9])));
            let mut cursor = Cursor::new(Vec::new());
            image.write_to(&mut cursor, ImageFormat::Png).unwrap();
            cursor.into_inner()
        };
        let expected = media::process_upload(png.clone(), 2560, 12 << 20)
            .unwrap()
            .bytes;
        let source = format!("https://origin.example/{}.png", Uuid::new_v4());
        let entry = get_or_fill("profile/1", &source, fill(png)).await.unwrap();
        assert_eq!(
            media::storage().read(&entry.key).await.unwrap().to_vec(),
            expected
        );

        let proxied = entry.respond(&HeaderMap::new(), false).await.unwrap();
        assert_eq!(proxied.status(), StatusCode::OK);
        assert_eq!(proxied.headers()[header::CONTENT_TYPE], "image/webp");
        assert_eq!(proxied.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

        let direct = entry.respond(&HeaderMap::new(), true).await.unwrap();
        assert_eq!(direct.status(), StatusCode::TEMPORARY_REDIRECT);
        let location = direct.headers()[header::LOCATION].to_str().unwrap();
        let fetched = reqwest::get(location)
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(fetched.headers()[header::CONTENT_TYPE], "image/webp");
        assert_eq!(fetched.bytes().await.unwrap().as_ref(), expected);

        // Past the horizon the row is retired and its object outboxed.
        let id = data_encoding::HEXLOWER.encode(&identity("profile/1", &source));
        let mut conn = db::connection().await.unwrap();
        diesel::sql_query(
            "UPDATE remote_cache SET refresh_after=now()-interval '1 minute' WHERE id=$1",
        )
        .bind::<Text, _>(&id)
        .execute(&mut conn)
        .await
        .unwrap();
        cleanup().await.unwrap();
        let outboxed = diesel::sql_query(
            "SELECT EXISTS(SELECT FROM emoji_object_cleanup WHERE storage_key=$1) AS hit",
        )
        .bind::<Text, _>(&entry.key)
        .get_result::<Hit>(&mut conn)
        .await
        .unwrap()
        .hit;
        assert!(outboxed);
    }

    #[derive(QueryableByName)]
    struct Hit {
        #[diesel(sql_type = Bool)]
        hit: bool,
    }
}
