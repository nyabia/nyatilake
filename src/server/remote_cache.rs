//! Managed read-through cache for sanitized remote imagery.
//!
//! Rows are keyed by a length-delimited SHA-256 of `(visibility, scope,
//! source)`, so the peer URL and private scope text stay out of the
//! database and object keys, and public and restricted copies of one pair
//! never share a row or object. Public objects nest under
//! [`PUBLIC_PREFIX`] so a bucket read policy can cover only that cohort and
//! get a permanent unsigned link; every object is staged in
//! `emoji_object_cleanup` around its publish transaction, so a crash leaves
//! a due cleanup marker rather than an orphan, and the existing drain does
//! the rest.

use super::{
    db, media,
    schema::{emoji_object_cleanup, remote_cache},
};
use diesel::{
    dsl::{now, IntervalDsl},
    prelude::*,
    sql_types::{BigInt, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{future::Future, time::Duration};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;

const MAX_OBJECTS: i64 = 128;
const MAX_BYTES: i64 = 512 * 1024 * 1024;
const QUOTA_LOCK: i64 = 0x4e59_4341_4348_4501;

static WAITERS: Semaphore = Semaphore::const_new(32);
static FETCHES: Semaphore = Semaphore::const_new(2);
static IN_FLIGHT: [Mutex<()>; 64] = [const { Mutex::const_new(()) }; 64];

/// Which audience a cache entry may be published to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum Visibility {
    /// Object written under the public cohort, linkable to browsers.
    Public,
    /// Object streamed through the app only.
    Restricted,
}

/// Public cohort of the remote prefix: a bucket read policy may expose
/// exactly this subtree to anonymous requests.
const PUBLIC_PREFIX: &str = "remote-cache/public/";
/// Restricted cohort; identical to the pre-cohort layout, so existing rows
/// and objects stay readable without migration.
const PRIVATE_PREFIX: &str = "remote-cache/";

/// One readable cache entry, as of the call that returned it.
pub(in crate::server) struct Cached {
    key: String,
    mime: String,
    size: u64,
}

impl Cached {
    /// Serve the entry. `direct` issues a 307 to the object's permanent
    /// unsigned public link for a public-cohort key; restricted keys stream
    /// whatever the caller passes, so authorization is never bypassed by a
    /// link. The redirect stays `no-store`: the route is policy-checked.
    pub(in crate::server) async fn respond(
        &self,
        headers: &HeaderMap,
        direct: bool,
    ) -> Result<Response, StatusCode> {
        if direct && self.key.starts_with(PUBLIC_PREFIX) {
            let location =
                media::public_object_url(&self.key).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            return Ok((
                StatusCode::TEMPORARY_REDIRECT,
                [
                    (header::LOCATION, location.to_string()),
                    (header::CACHE_CONTROL, "private, no-store".to_owned()),
                ],
            )
                .into_response());
        }
        if self.key.starts_with(PUBLIC_PREFIX) && self.mime.starts_with("image/") {
            return media::revalidate::stored(&self.key, &self.mime, self.size, headers)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE);
        }
        media::stream_body(&self.key, &self.mime, self.size, headers)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    }

    pub(in crate::server) async fn download(
        &self,
        headers: &HeaderMap,
        id: &str,
    ) -> Result<Response, StatusCode> {
        let mut response = media::stream_body(&self.key, &self.mime, self.size, headers)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let name = media::download_name(id, &self.mime);
        media::set_disposition(&mut response, "attachment", &name);
        Ok(response)
    }
}

#[derive(serde::Deserialize)]
pub(in crate::server) struct LocalMedia {
    #[serde(default)]
    pub local: bool,
}

pub(in crate::server) async fn respond_public_cached(
    scope: &str,
    source: &str,
    headers: &HeaderMap,
) -> Response {
    let id = public_id(scope, source);
    match load(&id).await {
        Ok(Some(entry)) if entry.fresh => Cached::from(entry)
            .respond(headers, false)
            .await
            .into_response(),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(status) => status.into_response(),
    }
}

pub(in crate::server) fn public_id(scope: &str, source: &str) -> String {
    data_encoding::HEXLOWER.encode(&identity(scope, source, Visibility::Public))
}

pub(in crate::server) async fn fresh_ids(
    conn: &mut diesel_async::AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<std::collections::HashSet<String>> {
    if ids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    remote_cache::table
        .filter(remote_cache::id.eq_any(ids))
        .filter(remote_cache::refresh_after.gt(now.into_sql::<Timestamptz>()))
        .select(remote_cache::id)
        .load(conn)
        .await
        .map(|rows: Vec<String>| rows.into_iter().collect())
}

/// Read-through access to the one sanitized copy of `source` under `scope`
/// for `visibility`.
///
/// `fill` runs only on a miss or a past-horizon refresh; its `Upload` must
/// already be sanitized and the stored content type is `Upload::mime`. A
/// [`Visibility::Public`] fill is an anonymous publication: the caller must
/// have decided — and, if the fill itself is slow, re-decided before the
/// `Upload` is returned — that the bytes may be world-readable. Any fill
/// error or store failure propagates as-is, so a 401/403/404 origin never
/// yields an out-of-date body.
pub(in crate::server) async fn get_or_fill(
    scope: &str,
    source: &str,
    visibility: Visibility,
    fill: impl Future<Output = Result<media::Upload, StatusCode>>,
) -> Result<Cached, StatusCode> {
    let digest = identity(scope, source, visibility);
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
    if size == 0 || size > super::federation::network::media::ATTACHMENT_BYTES as i64 {
        return Err(if size == 0 {
            StatusCode::BAD_GATEWAY
        } else {
            StatusCode::PAYLOAD_TOO_LARGE
        });
    }

    let key = object_key(visibility, &id);
    let cache_control = match visibility {
        // Browser-side TTL independent of the row horizon below.
        Visibility::Public => "public, max-age=300",
        Visibility::Restricted => "private, no-store",
    };
    stage(&key).await?;
    let written = tokio::time::timeout(
        Duration::from_secs(30),
        media::storage()
            .write_with(&key, upload.bytes)
            .content_type(&mime)
            .cache_control(cache_control),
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
    #[expect(clippy::disallowed_methods, reason = "Transfer a bounded DELETE RETURNING batch into the reclaim outbox atomically")]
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

// Untagged identities keep existing restricted entries readable after upgrade.
fn identity(scope: &str, source: &str, visibility: Visibility) -> [u8; 32] {
    let mut hasher = Sha256::new();
    if visibility == Visibility::Public {
        hasher.update(b"public\0");
    }
    hasher.update((scope.len() as u64).to_be_bytes());
    hasher.update(scope.as_bytes());
    hasher.update((source.len() as u64).to_be_bytes());
    hasher.update(source.as_bytes());
    hasher.finalize().into()
}

fn object_key(visibility: Visibility, id: &str) -> String {
    let prefix = match visibility {
        Visibility::Public => PUBLIC_PREFIX,
        Visibility::Restricted => PRIVATE_PREFIX,
    };
    format!("{prefix}{id}/{}", Uuid::new_v4().simple())
}

#[derive(Queryable)]
struct EntryRow {
    storage_key: String,
    mime: String,
    size_bytes: i64,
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
    remote_cache::table
        .find(id)
        .select((
            remote_cache::storage_key,
            remote_cache::mime,
            remote_cache::size_bytes,
            diesel::dsl::now
                .into_sql::<diesel::sql_types::Timestamptz>()
                .lt(remote_cache::refresh_after),
        ))
        .first::<EntryRow>(&mut conn)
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
    let due = now.into_sql::<Timestamptz>() + 1.hour();
    diesel::insert_into(emoji_object_cleanup::table)
        .values((
            emoji_object_cleanup::storage_key.eq(key),
            emoji_object_cleanup::remove_after.eq(due),
        ))
        .on_conflict(emoji_object_cleanup::storage_key)
        .do_update()
        .set(emoji_object_cleanup::remove_after.eq(due))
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
        db::advisory_lock(conn, QUOTA_LOCK).await?;

        let due = now.into_sql::<Timestamptz>() + 1.hour();
        remote_cache::table
            .find(id)
            .select((remote_cache::storage_key, due))
            .insert_into(emoji_object_cleanup::table)
            .into_columns((emoji_object_cleanup::storage_key, emoji_object_cleanup::remove_after))
            .on_conflict(emoji_object_cleanup::storage_key)
            .do_update()
            .set(emoji_object_cleanup::remove_after.eq(due))
            .execute(conn)
            .await?;

        #[expect(clippy::disallowed_methods, reason = "The ranked byte/count window and DELETE RETURNING feed one atomic reclaim statement")]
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

        let stamp = now.into_sql::<Timestamptz>();
        let fresh = stamp + 7.days();
        let version = (
            remote_cache::storage_key.eq(key),
            remote_cache::mime.eq(mime),
            remote_cache::size_bytes.eq(size),
            remote_cache::stored_at.eq(stamp),
            remote_cache::refresh_after.eq(fresh),
        );
        diesel::insert_into(remote_cache::table)
            .values((remote_cache::id.eq(id), version))
            .on_conflict(remote_cache::id)
            .do_update()
            .set(version)
            .execute(conn)
            .await?;

        diesel::delete(emoji_object_cleanup::table.find(key))
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::dsl::exists;

    #[test]
    fn identity_binds_visibility_scope_and_source() {
        let source = "https://peer.example/a.png";
        let id = identity("profile/1", source, Visibility::Public);
        assert_ne!(identity("note/1", source, Visibility::Public), id);
        assert_ne!(
            identity(
                "profile/1",
                "https://peer.example/b.png",
                Visibility::Public
            ),
            id
        );
        // Public and restricted never share a row, object or URL.
        assert_ne!(identity("profile/1", source, Visibility::Restricted), id);
        // Byte lengths are hashed in, so a delimiter inside either text
        // cannot shift the boundary onto an unrelated scope/source pair.
        assert_ne!(
            identity("ab", "c", Visibility::Public),
            identity("a", "bc", Visibility::Public)
        );
        assert_ne!(
            identity("a|bc", "d", Visibility::Public),
            identity("a", "bc|d", Visibility::Public)
        );
    }

    #[test]
    fn object_keys_are_immutable_and_leak_nothing() {
        let id = data_encoding::HEXLOWER.encode(&identity(
            "profile/1",
            "https://secret.peer.example/private/path.png",
            Visibility::Public,
        ));
        let public = object_key(Visibility::Public, &id);
        assert!(public.starts_with(&format!("remote-cache/public/{id}/")));
        assert_ne!(public, object_key(Visibility::Public, &id));
        let restricted = object_key(Visibility::Restricted, &id);
        assert!(restricted.starts_with(&format!("remote-cache/{id}/")));
        assert!(!restricted.starts_with("remote-cache/public/"));
        for key in [public, restricted] {
            assert!(!key.contains("http") && !key.contains("peer.example"));
        }
    }

    async fn fill(png: Vec<u8>) -> Result<media::Upload, StatusCode> {
        tokio::task::spawn_blocking(move || media::process_upload(png, 2560, 12 << 20))
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?
            .map_err(|_| StatusCode::BAD_GATEWAY)
    }

    async fn poisoned() -> Result<media::Upload, StatusCode> {
        Err(StatusCode::BAD_GATEWAY)
    }

    async fn outboxed(conn: &mut diesel_async::AsyncPgConnection, key: &str) -> bool {
        diesel::select(exists(emoji_object_cleanup::table.find(key)))
            .get_result(conn)
            .await
            .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and a live Silo via S3_* and S3_PUBLIC_BASE_URL (see Config)"]
    async fn cohorts_serve_publish_and_expire_through_one_operator() {
        use super::super::config::Config;
        use clap::Parser;

        let database =
            std::env::var("NYATILAKE_TEST_DATABASE_URL").expect("isolated test database");
        let public_base =
            std::env::var("S3_PUBLIC_BASE_URL").expect("public base for direct-mode assertions");
        let config = Config::parse_from(["test", "--database-url", &database]);
        let _ = super::super::CONFIG.set(config);
        let configured = super::super::config();
        db::migrate(configured.database_url.clone(), None)
            .await
            .unwrap();
        db::init_pool(&configured.database_url, 2).await.unwrap();
        media::initialize().await.unwrap();

        // A local key proves expiry drains only remote entries.
        let keep = format!("attachments/{}.webp", Uuid::new_v4());
        media::storage().write(&keep, vec![1u8]).await.unwrap();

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

        let entry = get_or_fill("profile/1", &source, Visibility::Public, fill(png.clone()))
            .await
            .unwrap();
        assert!(entry.key.starts_with("remote-cache/public/"));
        assert_eq!(
            media::storage().read(&entry.key).await.unwrap().to_vec(),
            expected
        );

        let proxied = respond_public_cached("profile/1", &source, &HeaderMap::new()).await;
        assert_eq!(proxied.status(), StatusCode::OK);
        assert!(proxied.headers().get(header::LOCATION).is_none());
        assert_eq!(proxied.headers()[header::CONTENT_TYPE], "image/webp");
        assert_eq!(proxied.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(
            proxied.headers()[header::CACHE_CONTROL],
            "private, no-cache"
        );
        let mut conditional = HeaderMap::new();
        conditional.insert(
            header::IF_NONE_MATCH,
            proxied.headers()[header::ETAG].clone(),
        );
        let reused = entry.respond(&conditional, false).await.unwrap();
        assert_eq!(reused.status(), StatusCode::NOT_MODIFIED);

        // Direct mode: query-free plain link, identical across calls.
        let first = entry.respond(&HeaderMap::new(), true).await.unwrap();
        let second = entry.respond(&HeaderMap::new(), true).await.unwrap();
        assert_eq!(first.status(), StatusCode::TEMPORARY_REDIRECT);
        let location = first.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .to_owned();
        assert!(!location.contains('?'), "{location}");
        assert!(location.starts_with(public_base.trim_end_matches('/')));
        assert_eq!(
            second.headers()[header::LOCATION].to_str().unwrap(),
            location
        );
        assert_eq!(first.headers()[header::CACHE_CONTROL], "private, no-store");
        let fetched = reqwest::get(&location)
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(fetched.headers()[header::CONTENT_TYPE], "image/webp");
        assert_eq!(
            fetched.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        assert_eq!(fetched.bytes().await.unwrap().as_ref(), expected);

        let restricted = get_or_fill(
            "profile/1",
            &source,
            Visibility::Restricted,
            fill(png.clone()),
        )
        .await
        .unwrap();
        assert!(restricted.key.starts_with("remote-cache/"));
        assert!(!restricted.key.starts_with("remote-cache/public/"));
        assert_ne!(restricted.key, entry.key);
        // Restricted keys get no link even in direct mode.
        let guarded = restricted.respond(&HeaderMap::new(), true).await.unwrap();
        assert_eq!(guarded.status(), StatusCode::OK);
        assert!(guarded.headers().get(header::LOCATION).is_none());
        assert_eq!(
            guarded.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );

        let ids = [
            data_encoding::HEXLOWER.encode(&identity("profile/1", &source, Visibility::Public)),
            data_encoding::HEXLOWER.encode(&identity("profile/1", &source, Visibility::Restricted)),
        ];
        let mut conn = db::connection().await.unwrap();

        // Three days old, still inside the seven-day horizon: the stored
        // object is reused and a fill is not even attempted.
        for id in ids {
            diesel::update(remote_cache::table.find(id))
                .set((
                    remote_cache::stored_at.eq(now.into_sql::<Timestamptz>() - 3.days()),
                    remote_cache::refresh_after.eq(remote_cache::refresh_after - 3.days()),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        let reused = get_or_fill("profile/1", &source, Visibility::Public, poisoned())
            .await
            .unwrap();
        assert_eq!(reused.key, entry.key);

        // Past the horizon: both cohorts retire to the outbox and the drain
        // deletes their objects, leaving the local key alone.
        for key in [&entry.key, &restricted.key] {
            diesel::update(remote_cache::table.filter(remote_cache::storage_key.eq(key)))
                .set((
                    remote_cache::stored_at.eq(remote_cache::stored_at - 5.days()),
                    remote_cache::refresh_after.eq(remote_cache::refresh_after - 5.days()),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        let expired = respond_public_cached("profile/1", &source, &HeaderMap::new()).await;
        assert_eq!(expired.status(), StatusCode::NOT_FOUND);

        cleanup().await.unwrap();
        for key in [&entry.key, &restricted.key] {
            assert!(outboxed(&mut conn, key).await, "{key}");
            diesel::update(emoji_object_cleanup::table.find(key))
                .set(
                    emoji_object_cleanup::remove_after
                        .eq(now.into_sql::<Timestamptz>() - 1.minute()),
                )
                .execute(&mut conn)
                .await
                .unwrap();
            let still_there = diesel::select(exists(
                remote_cache::table.filter(remote_cache::storage_key.eq(key)),
            ))
            .get_result::<bool>(&mut conn)
            .await
            .unwrap();
            assert!(!still_there, "{key} row survived expiry");
        }
        assert!(!outboxed(&mut conn, &keep).await);
        super::super::emojis::cleanup_objects().await.unwrap();
        for key in [&entry.key, &restricted.key] {
            assert!(!media::storage().exists(key).await.unwrap(), "{key} leaked");
        }
        assert!(media::storage().exists(&keep).await.unwrap());
        media::storage().delete(&keep).await.unwrap();
    }
}
