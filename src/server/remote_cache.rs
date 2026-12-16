//! Managed read-through cache for sanitized remote imagery.
//!
//! Hash the scope and source rather than storing peer URLs. Stage each
//! new object for cleanup until the row pointing to it commits.

use super::{
    db,
    media::{
        self,
        note_attachment::{AttachmentRendition, ProcessedNoteAttachment},
    },
    schema::{emoji_object_cleanup, remote_cache},
};
use crate::models::note::download_name;
use diesel::{
    dsl::{now, IntervalDsl},
    prelude::*,
    sql_types::{BigInt, Bool, Interval, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{future::Future, time::Duration};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;

const MAX_OBJECTS: i64 = 128;
const MAX_BYTES: i64 = 512 * 1024 * 1024;
const MAX_SITE_ICONS: i64 = 64;
const MAX_SITE_ICON_TOTAL_BYTES: i64 = MAX_SITE_ICONS * SITE_ICON_MAX_BYTES as i64;
pub(in crate::server) const SITE_ICON_SCOPE: &str = "site-icons";
pub(in crate::server) const SITE_ICON_MAX_BYTES: usize = 32768;
const SITE_ICON_REFRESH_HOURS: i32 = 48;
const EXPIRY_BATCH_SIZE: i64 = 50;
const RECLAIM_GRACE_HOURS: i32 = 1;
const REFRESH_HORIZON_DAYS: i32 = 7;
const QUOTA_LOCK: i64 = 0x4e59_4341_4348_4501;

static WAITERS: Semaphore = Semaphore::const_new(32);
static FETCHES: Semaphore = Semaphore::const_new(2);
static IN_FLIGHT: [Mutex<()>; 64] = [const { Mutex::const_new(()) }; 64];

const PUBLIC_PREFIX: &str = "remote-cache/public/";
const SITE_ICON_PREFIX: &str = "remote-cache/public/site-icons/";

/// One readable cache entry, as of the call that returned it.
pub(in crate::server) struct Cached {
    viewer: Object,
    preview: Option<Object>,
    mime: String,
}

#[derive(Queryable)]
struct Object {
    key: String,
    size: i64,
}

impl Object {
    fn new(scope: &str, rendition: &AttachmentRendition) -> Result<Self, StatusCode> {
        if rendition.bytes.is_empty() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        if rendition.bytes.len() > super::federation::network::media::ATTACHMENT_BYTES {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        Ok(Self {
            key: object_key(scope, rendition.mime),
            size: rendition.bytes.len() as i64,
        })
    }

    async fn write(&self, rendition: AttachmentRendition) -> Result<(), StatusCode> {
        media::storage()
            .write_with(&self.key, rendition.bytes)
            .content_type(rendition.mime)
            .cache_control("public, max-age=300")
            .await
            .map(|_| ())
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    }
}

impl Cached {
    fn keys(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.viewer)
            .chain(&self.preview)
            .map(|object| object.key.as_str())
    }

    pub(in crate::server) async fn respond(
        &self,
        headers: &HeaderMap,
    ) -> Result<Response, StatusCode> {
        self.serve(&self.viewer, headers).await
    }

    pub(in crate::server) async fn respond_preview(
        &self,
        headers: &HeaderMap,
    ) -> Result<Response, StatusCode> {
        self.serve(self.preview.as_ref().unwrap_or(&self.viewer), headers)
            .await
    }

    async fn serve(&self, object: &Object, headers: &HeaderMap) -> Result<Response, StatusCode> {
        if let Some(response) =
            media::direct_redirect(&object.key).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        {
            return Ok(response);
        }
        if self.mime.starts_with("image/") {
            return media::revalidate::stored(&object.key, &self.mime, object.size as u64, headers)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE);
        }
        media::stream_body(&object.key, &self.mime, object.size as u64, headers)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    }

    pub(in crate::server) async fn download(
        &self,
        headers: &HeaderMap,
        id: &str,
    ) -> Result<Response, StatusCode> {
        let mut response = self.respond(headers).await?;
        if response.status().is_success() {
            let name = download_name(id, &self.mime);
            media::set_disposition(&mut response, "attachment", &name);
        }
        Ok(response)
    }
}

pub(in crate::server) async fn respond_public_cached(
    scope: &str,
    source: &str,
    headers: &HeaderMap,
) -> Response {
    let id = public_id(scope, source);
    match load(&id, 0).await {
        Ok(Some(entry)) if entry.fresh => {
            Cached::from(entry).respond(headers).await.into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(status) => status.into_response(),
    }
}

pub(in crate::server) fn public_id(scope: &str, source: &str) -> String {
    data_encoding::HEXLOWER.encode(&identity(scope, source))
}

pub(in crate::server) async fn fresh_ids(
    conn: &mut diesel_async::AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<std::collections::HashSet<String>> {
    fresh_ids_at(conn, ids, 0).await
}

pub(in crate::server) async fn current_site_icon_ids(
    conn: &mut diesel_async::AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<std::collections::HashSet<String>> {
    fresh_ids_at(conn, ids, SITE_ICON_REFRESH_HOURS).await
}

async fn fresh_ids_at(
    conn: &mut diesel_async::AsyncPgConnection,
    ids: &[&str],
    margin_hours: i32,
) -> QueryResult<std::collections::HashSet<String>> {
    if ids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    remote_cache::table
        .filter(remote_cache::id.eq_any(ids))
        .filter(remote_cache::mime.ne("image/gif"))
        .filter(
            remote_cache::refresh_after.gt(now.into_sql::<Timestamptz>() + margin_hours.hours()),
        )
        .select(remote_cache::id)
        .load(conn)
        .await
        .map(|rows: Vec<String>| rows.into_iter().collect())
}

/// On a miss or expiry, `fill` must recheck the source and sanitize the
/// bytes before publishing them. A failed refresh never serves stale bytes.
pub(in crate::server) async fn get_or_fill(
    scope: &str,
    source: &str,
    fill: impl Future<Output = Result<media::Upload, StatusCode>>,
) -> Result<Cached, StatusCode> {
    get_or_fill_with_margin(scope, source, None, 0, single(fill)).await
}

pub(in crate::server) async fn get_or_fill_attachment(
    scope: &str,
    source: &str,
    fill: impl Future<Output = Result<ProcessedNoteAttachment, StatusCode>>,
) -> Result<Cached, StatusCode> {
    get_or_fill_with_margin(scope, source, None, 0, fill).await
}

async fn single(
    fill: impl Future<Output = Result<media::Upload, StatusCode>>,
) -> Result<ProcessedNoteAttachment, StatusCode> {
    let upload = fill.await?;
    Ok(ProcessedNoteAttachment {
        viewer: AttachmentRendition {
            bytes: upload.bytes,
            mime: upload.mime,
            dimensions: upload.dimensions,
        },
        preview: None,
        blurhash: None,
    })
}

pub(in crate::server) async fn refresh_site_icon(
    peer: &str,
    source: &str,
    fill: impl Future<Output = Result<media::Upload, StatusCode>>,
) -> Result<Cached, StatusCode> {
    get_or_fill_with_margin(
        SITE_ICON_SCOPE,
        source,
        Some(peer),
        SITE_ICON_REFRESH_HOURS,
        single(fill),
    )
    .await
}

async fn get_or_fill_with_margin(
    scope: &str,
    source: &str,
    site_peer: Option<&str>,
    margin_hours: i32,
    fill: impl Future<Output = Result<ProcessedNoteAttachment, StatusCode>>,
) -> Result<Cached, StatusCode> {
    let digest = identity(scope, source);
    let id = data_encoding::HEXLOWER.encode(&digest);

    if let Some(entry) = fresh_hit(&id, margin_hours, source, site_peer).await? {
        return Ok(entry);
    }

    let _waiting = WAITERS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let lane = usize::from(digest[0]) % IN_FLIGHT.len();
    let _guard = tokio::time::timeout(Duration::from_secs(12), IN_FLIGHT[lane].lock())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    // A queued duplicate may have filled the entry while this request waited.
    if let Some(entry) = fresh_hit(&id, margin_hours, source, site_peer).await? {
        return Ok(entry);
    }

    let _permit = tokio::time::timeout(Duration::from_secs(12), FETCHES.acquire())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let ProcessedNoteAttachment {
        viewer, preview, ..
    } = fill.await?;
    if preview
        .as_ref()
        .is_some_and(|p| p.mime != viewer.mime || p.mime != "image/webp")
    {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let cached = Cached {
        viewer: Object::new(scope, &viewer)?,
        preview: preview
            .as_ref()
            .map(|p| Object::new(scope, p))
            .transpose()?,
        mime: viewer.mime.to_owned(),
    };
    stage(&cached).await?;
    tokio::time::timeout(Duration::from_secs(30), async {
        cached.viewer.write(viewer).await?;
        if let Some((object, rendition)) = cached.preview.as_ref().zip(preview) {
            object.write(rendition).await?;
        }
        Ok::<_, StatusCode>(())
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)??;

    // On an ambiguous commit the marker stays as the write put it; deleting a
    // possibly-referenced key here would be worse than a late reclaim.
    commit(&id, &cached, (scope, source, site_peer))
        .await
        .map_err(|error| {
            tracing::warn!(%error, "remote cache commit failed");
            StatusCode::SERVICE_UNAVAILABLE
        })?;
    Ok(cached)
}

async fn fresh_hit(
    id: &str,
    margin: i32,
    source: &str,
    site_peer: Option<&str>,
) -> Result<Option<Cached>, StatusCode> {
    let Some(entry) = load(id, margin).await?.filter(|entry| entry.fresh) else {
        return Ok(None);
    };
    // A second site's cache hit obtains a share without republishing bytes.
    if let Some(peer) = site_peer {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        conn.transaction::<_, anyhow::Error, _>(async |conn| {
            let owner = permitted_owner(conn, SITE_ICON_SCOPE, source, Some(peer)).await?;
            register_owner(conn, id, owner.as_deref()).await?;
            Ok(())
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    Ok(Some(entry.into()))
}

/// Retire entries past their horizon into the cleanup outbox.
pub(in crate::server) async fn cleanup() -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    #[expect(clippy::disallowed_methods, reason = "Transfer a bounded DELETE RETURNING batch into the reclaim outbox atomically")]
    diesel::sql_query(
        "WITH gone AS (
             DELETE FROM remote_cache
             WHERE now() >= refresh_after AND id IN (
                 SELECT id FROM remote_cache WHERE now() >= refresh_after ORDER BY refresh_after LIMIT $1
             )
             RETURNING storage_key
         )
         INSERT INTO emoji_object_cleanup(storage_key, remove_after)
         SELECT storage_key, now()+$2 FROM gone
         ON CONFLICT (storage_key) DO UPDATE SET remove_after=now()+$2",
    )
    .bind::<BigInt, _>(EXPIRY_BATCH_SIZE)
    .bind::<Interval, _>(RECLAIM_GRACE_HOURS.hours())
    .execute(&mut conn)
    .await?;
    Ok(())
}

fn identity(scope: &str, source: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    // Preserve existing cache IDs, including those used by cache-only readers.
    hasher.update(b"public\0");
    hasher.update((scope.len() as u64).to_be_bytes());
    hasher.update(scope.as_bytes());
    hasher.update((source.len() as u64).to_be_bytes());
    hasher.update(source.as_bytes());
    hasher.finalize().into()
}

fn object_key(scope: &str, mime: &str) -> String {
    let prefix = if scope == SITE_ICON_SCOPE {
        SITE_ICON_PREFIX
    } else {
        PUBLIC_PREFIX
    };
    let name = download_name(&Uuid::new_v4().simple().to_string(), mime);
    format!("{prefix}{name}")
}

#[derive(Queryable)]
struct EntryRow {
    viewer: Object,
    mime: String,
    preview_key: Option<String>,
    preview_size: Option<i64>,
    fresh: bool,
}

impl From<EntryRow> for Cached {
    fn from(entry: EntryRow) -> Self {
        Cached {
            viewer: entry.viewer,
            mime: entry.mime,
            preview: entry
                .preview_key
                .zip(entry.preview_size)
                .map(|(key, size)| Object { key, size }),
        }
    }
}

async fn load(id: &str, margin_hours: i32) -> Result<Option<EntryRow>, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    remote_cache::table
        .find(id)
        // Legacy GIF copies lost partial alpha. Only the peer source can restore it.
        .filter(remote_cache::mime.ne("image/gif"))
        .select((
            (remote_cache::storage_key, remote_cache::size_bytes),
            remote_cache::mime,
            remote_cache::preview_storage_key,
            remote_cache::preview_size_bytes,
            (now.into_sql::<Timestamptz>() + margin_hours.hours()).lt(remote_cache::refresh_after),
        ))
        .first::<EntryRow>(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

/// Stage both objects before either write, including on a cancelled fill.
async fn stage(cached: &Cached) -> Result<(), StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let due = now.into_sql::<Timestamptz>() + RECLAIM_GRACE_HOURS.hours();
    let markers = cached
        .keys()
        .map(|key| {
            (
                emoji_object_cleanup::storage_key.eq(key),
                emoji_object_cleanup::remove_after.eq(due),
            )
        })
        .collect::<Vec<_>>();
    diesel::insert_into(emoji_object_cleanup::table)
        .values(markers)
        .on_conflict(emoji_object_cleanup::storage_key)
        .do_update()
        .set(emoji_object_cleanup::remove_after.eq(due))
        .execute(&mut conn)
        .await
        .map(|_| ())
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

#[derive(QueryableByName)]
struct CachePeers {
    #[diesel(sql_type = Nullable<Text>)]
    authority: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    source_peer: Option<String>,
}

async fn permitted_owner(
    conn: &mut diesel_async::AsyncPgConnection,
    scope: &str,
    source: &str,
    site_peer: Option<&str>,
) -> anyhow::Result<Option<String>> {
    #[expect(clippy::disallowed_methods, reason = "Missing scope row is distinct from a local owner; resolve both authorities together")]
    let peers = diesel::sql_query("SELECT authority, federation_peer_uri_authority($2) AS source_peer FROM remote_cache_scope_peer($1, $3)")
        .bind::<Text,_>(scope)
        .bind::<Text,_>(source)
        .bind::<Nullable<Text>,_>(site_peer)
        .get_result::<CachePeers>(conn).await?;
    let mut locks = [peers.authority.as_deref(), peers.source_peer.as_deref()];
    locks.sort_unstable();
    for (i, peer) in locks.iter().enumerate() {
        if let Some(peer) = peer {
            if i == 0 || locks[i - 1] != Some(*peer) {
                anyhow::ensure!(
                    super::federation::retirement::lock_open(conn, peer).await?,
                    "retired cache peer"
                );
            }
        }
    }
    Ok(peers.authority)
}

diesel::table! {
    remote_cache_peers (authority, cache_id) {
        authority -> Text,
        cache_id -> Text,
    }
}

async fn register_owner(
    conn: &mut diesel_async::AsyncPgConnection,
    id: &str,
    owner: Option<&str>,
) -> QueryResult<()> {
    if let Some(authority) = owner {
        diesel::insert_into(remote_cache_peers::table)
            .values((
                remote_cache_peers::authority.eq(authority),
                remote_cache_peers::cache_id.eq(id),
            ))
            .on_conflict_do_nothing()
            .execute(conn)
            .await?;
    }
    Ok(())
}

/// Viewer keys are retired here; remote_cache_retire_preview does the same
/// for companions, including deletes and replacements by older workers.
async fn commit(
    id: &str,
    cached: &Cached,
    (scope, source, site_peer): (&str, &str, Option<&str>),
) -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    conn.transaction::<_, anyhow::Error, _>(async |conn| {
        let owner = permitted_owner(conn, scope, source, site_peer).await?;
        db::advisory_lock(conn, QUOTA_LOCK).await?;

        let due = now.into_sql::<Timestamptz>() + RECLAIM_GRACE_HOURS.hours();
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

        let site_icon = cached.viewer.key.starts_with(SITE_ICON_PREFIX);
        let objects = 1 + i64::from(cached.preview.is_some());
        let bytes = cached.viewer.size + cached.preview.as_ref().map_or(0, |p| p.size);
        let (max_objects, max_bytes) = if site_icon {
            (MAX_SITE_ICONS, MAX_SITE_ICON_TOTAL_BYTES)
        } else {
            (MAX_OBJECTS, MAX_BYTES)
        };
        #[expect(clippy::disallowed_methods, reason = "The ranked byte/count window and DELETE RETURNING feed one atomic reclaim statement")]
        diesel::sql_query(
            "WITH gone AS (
                 DELETE FROM remote_cache WHERE id IN (
                     SELECT id FROM (
                         SELECT id,
                                sum(1 + (preview_storage_key IS NOT NULL)::int) OVER w AS objects,
                                sum(size_bytes + coalesce(preview_size_bytes, 0)) OVER w AS bytes
                         FROM remote_cache
                         WHERE id<>$1 AND starts_with(storage_key, $5)=$6
                         WINDOW w AS (ORDER BY CASE WHEN now()<refresh_after THEN 0 ELSE 1 END, stored_at DESC, id)
                     ) ranked
                     WHERE objects>$2 OR bytes>$3
                 ) RETURNING storage_key
             )
             INSERT INTO emoji_object_cleanup(storage_key, remove_after)
             SELECT storage_key, now()+$4 FROM gone
             ON CONFLICT (storage_key) DO UPDATE SET remove_after=now()+$4",
        )
        .bind::<Text, _>(id)
        .bind::<BigInt, _>(max_objects - objects)
        .bind::<BigInt, _>(max_bytes - bytes)
        .bind::<Interval, _>(RECLAIM_GRACE_HOURS.hours())
        .bind::<Text, _>(SITE_ICON_PREFIX)
        .bind::<Bool, _>(site_icon)
        .execute(conn)
        .await?;

        let stamp = now.into_sql::<Timestamptz>();
        let fresh = stamp + REFRESH_HORIZON_DAYS.days();
        let version = (
            remote_cache::storage_key.eq(&cached.viewer.key),
            remote_cache::mime.eq(&cached.mime),
            remote_cache::size_bytes.eq(cached.viewer.size),
            remote_cache::preview_storage_key.eq(cached.preview.as_ref().map(|p| p.key.as_str())),
            remote_cache::preview_size_bytes.eq(cached.preview.as_ref().map(|p| p.size)),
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

        register_owner(conn, id, owner.as_deref()).await?;
        let released = diesel::delete(emoji_object_cleanup::table.filter(
            emoji_object_cleanup::storage_key.eq_any(cached.keys()),
        ))
        .execute(conn)
        .await?;
        anyhow::ensure!(released as i64 == objects, "cache staging marker expired");
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::dsl::exists;
    use dioxus::server::axum::http::header;

    #[test]
    fn identity_binds_scope_and_source() {
        let source = "https://peer.example/a.png";
        let id = identity("profile/1", source);
        assert_ne!(identity("note/1", source), id);
        assert_ne!(identity("profile/1", "https://peer.example/b.png"), id);
        assert_ne!(identity("ab", "c"), identity("a", "bc"));
        assert_ne!(identity("a|bc", "d"), identity("a", "bc|d"));
    }

    #[tokio::test]
    #[ignore = "requires isolated loopback NYATILAKE_TEST_DATABASE_URL"]
    async fn retirement_cache_publication_rechecks_owner_and_source_after_fetch() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let url = url::Url::parse(&database).unwrap();
        assert!(
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                && url.path().contains("_test")
        );
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = diesel_async::AsyncPgConnection::establish(&database)
            .await
            .unwrap();
        conn.begin_test_transaction().await.unwrap();
        use diesel_async::SimpleAsyncConnection;
        conn.batch_execute(
            "INSERT INTO accounts(id,username,host,display_name,password_hash) VALUES
            ('cache-retired','cacheret','cache-retired.example','peer','!')",
        )
        .await
        .unwrap();
        let cdn = "https://cdn.example/path";
        assert_eq!(
            permitted_owner(&mut conn, "profile/cache-retired", cdn, None)
                .await
                .unwrap()
                .as_deref(),
            Some("cache-retired.example")
        );
        conn.batch_execute(
            "INSERT INTO federation_retired_peers(authority) VALUES ('cache-retired.example')",
        )
        .await
        .unwrap();
        assert!(
            permitted_owner(&mut conn, "profile/cache-retired", cdn, None)
                .await
                .is_err()
        );
        assert!(permitted_owner(
            &mut conn,
            SITE_ICON_SCOPE,
            "https://cache-retired.example/old",
            Some("healthy.example")
        )
        .await
        .is_err());
        assert!(
            permitted_owner(&mut conn, SITE_ICON_SCOPE, cdn, Some("healthy.example"))
                .await
                .is_ok()
        );
        conn.batch_execute("DELETE FROM accounts WHERE id='cache-retired'")
            .await
            .unwrap();
        assert!(
            permitted_owner(&mut conn, "profile/cache-retired", cdn, None)
                .await
                .is_err()
        );
    }

    #[test]
    fn object_keys_are_immutable_and_leak_nothing() {
        for (scope, prefix) in [
            ("profile/1", PUBLIC_PREFIX),
            (SITE_ICON_SCOPE, SITE_ICON_PREFIX),
        ] {
            let key = object_key(scope, "image/webp");
            let uuid = key
                .strip_prefix(prefix)
                .unwrap()
                .strip_suffix(".webp")
                .unwrap();
            assert_eq!(uuid.len(), 32);
            assert_eq!(Uuid::parse_str(uuid).unwrap().get_version_num(), 4);
            assert_ne!(key, object_key(scope, "image/webp"));
        }
    }

    fn fixture(scope: &str, size: i64, preview_size: Option<i64>) -> Cached {
        let object = |size| Object {
            key: object_key(scope, "image/webp"),
            size,
        };
        Cached {
            viewer: object(size),
            preview: preview_size.map(object),
            mime: "image/webp".into(),
        }
    }

    async fn publish(id: &str, entry: &Cached) {
        stage(entry).await.unwrap();
        commit(id, entry, ("quota", "", None)).await.unwrap();
    }

    async fn isolated_cache() -> db::ConnectionHandle {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let url = url::Url::parse(&database).unwrap();
        assert!(
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                && url.path().contains("_test")
        );
        db::migrate(database.clone(), None).await.unwrap();
        db::init_pool(&database, 2).await.unwrap();
        db::connection().await.unwrap()
    }

    #[tokio::test]
    #[ignore = "requires a fresh isolated NYATILAKE_TEST_DATABASE_URL; run alone"]
    async fn site_icon_quota_does_not_evict_general_media_or_vice_versa() {
        let mut conn = isolated_cache().await;

        for (tag, prefix, max) in [
            ("ordinary", PUBLIC_PREFIX, MAX_OBJECTS),
            ("site", SITE_ICON_PREFIX, MAX_SITE_ICONS),
        ] {
            #[expect(clippy::disallowed_methods, reason = "Seed two at-capacity quota cohorts without writing object data")]
            diesel::sql_query(
                "INSERT INTO remote_cache (id, storage_key, mime, size_bytes, stored_at, refresh_after)
                 SELECT $1 || n, $2 || $1 || n, 'image/webp', 1,
                        now() - n * interval '1 minute', now() + interval '1 day'
                 FROM generate_series(1::bigint, $3) AS n",
            )
            .bind::<Text, _>(tag)
            .bind::<Text, _>(prefix)
            .bind::<BigInt, _>(max)
            .execute(&mut conn)
            .await
            .unwrap();
        }
        let ordinary_oldest = format!("ordinary{MAX_OBJECTS}");
        let site_oldest = format!("site{MAX_SITE_ICONS}");
        let site_survivor = format!("site{}", MAX_SITE_ICONS - 1);

        let site = fixture(SITE_ICON_SCOPE, 1, None);
        stage(&site).await.unwrap();
        commit(
            "site-new",
            &site,
            (
                SITE_ICON_SCOPE,
                "https://quota.example/icon",
                Some("quota.example"),
            ),
        )
        .await
        .unwrap();
        assert!(present(&mut conn, &ordinary_oldest).await);
        assert!(!present(&mut conn, &site_oldest).await);
        assert!(present(&mut conn, &site_survivor).await);

        let pair = fixture("quota", 2, Some(1));
        publish("ordinary-new", &pair).await;
        assert!(!present(&mut conn, &ordinary_oldest).await);
        assert!(!present(&mut conn, &format!("ordinary{}", MAX_OBJECTS - 1)).await);
        let oldest = format!("ordinary{}", MAX_OBJECTS - 2);
        assert!(present(&mut conn, &oldest).await);
        publish("single", &fixture("quota", 1, None)).await;
        assert!(!present(&mut conn, &oldest).await);

        diesel::update(remote_cache::table.find("ordinary-new"))
            .set(remote_cache::stored_at.eq(now.into_sql::<Timestamptz>() - 1.days()))
            .execute(&mut conn)
            .await
            .unwrap();
        publish("another", &fixture("quota", 1, None)).await;
        assert!(!present(&mut conn, "ordinary-new").await);
        for key in pair.keys() {
            assert!(outboxed(&mut conn, key).await);
        }
        assert!(present(&mut conn, &site_survivor).await);
    }

    #[tokio::test]
    #[ignore = "requires a fresh isolated NYATILAKE_TEST_DATABASE_URL; run alone"]
    async fn attachment_quota_counts_both_new_and_existing_preview_bytes() {
        let mut conn = isolated_cache().await;
        let mib = 1024 * 1024;
        publish("oldest", &fixture("quota", 28 * mib, None)).await;
        for n in 0..12 {
            publish(&format!("large{n}"), &fixture("quota", 40 * mib, None)).await;
        }

        // 508 MiB + a 4 MiB viewer fits exactly; its companion tips the balance.
        publish("pair", &fixture("quota", 4 * mib, Some(mib))).await;
        assert!(!present(&mut conn, "oldest").await);
        assert!(present(&mut conn, "large0").await);
        publish("recent", &fixture("quota", 28 * mib, None)).await;
        assert!(!present(&mut conn, "large0").await);
        assert!(present(&mut conn, "large1").await);
    }

    #[tokio::test]
    #[ignore = "requires a fresh isolated NYATILAKE_TEST_DATABASE_URL; run alone"]
    async fn attachment_pairs_publish_replace_and_expire_together() {
        let mut conn = isolated_cache().await;
        let id = public_id("quota", "");
        let hit = || get_or_fill_attachment("quota", "", async { panic!("unexpected refetch") });
        let first = fixture("quota", 2, Some(1));
        publish(&id, &first).await;
        let loaded = hit().await.unwrap();
        assert!(loaded.keys().eq(first.keys()));
        for key in first.keys() {
            assert!(!outboxed(&mut conn, key).await);
        }

        // A lost staging marker must not publish the remaining half.
        let aborted = fixture("quota", 3, Some(2));
        stage(&aborted).await.unwrap();
        for key in aborted.keys() {
            assert!(outboxed(&mut conn, key).await);
        }
        diesel::delete(emoji_object_cleanup::table.find(&aborted.preview.as_ref().unwrap().key))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(commit(&id, &aborted, ("quota", "", None)).await.is_err());
        assert!(outboxed(&mut conn, &aborted.viewer.key).await);
        assert_eq!(hit().await.unwrap().viewer.key, first.viewer.key);

        let single = fixture("quota", 2, None);
        publish(&id, &single).await;
        for key in first.keys() {
            assert!(outboxed(&mut conn, key).await);
        }
        let loaded = hit().await.unwrap();
        assert!(loaded.preview.is_none());
        assert_eq!(loaded.viewer.key, single.viewer.key);

        // A legacy writer replaces just the viewer.
        let next = fixture("quota", 4, Some(2));
        publish(&id, &next).await;
        let legacy = format!("{PUBLIC_PREFIX}{id}/{}.webp", Uuid::new_v4().simple());
        diesel::update(remote_cache::table.find(&id))
            .set(remote_cache::storage_key.eq(&legacy))
            .execute(&mut conn)
            .await
            .unwrap();
        let loaded = hit().await.unwrap();
        assert_eq!(loaded.viewer.key, legacy);
        assert!(loaded.preview.is_none());
        assert!(outboxed(&mut conn, &next.preview.unwrap().key).await);

        let expired = fixture("quota", 5, Some(3));
        publish(&id, &expired).await;
        assert!(outboxed(&mut conn, &legacy).await);
        diesel::update(remote_cache::table.find(&id))
            .set(remote_cache::refresh_after.eq(now.into_sql::<Timestamptz>() - 1.minute()))
            .execute(&mut conn)
            .await
            .unwrap();
        cleanup().await.unwrap();
        assert!(!present(&mut conn, &id).await);
        for key in expired.keys() {
            assert!(outboxed(&mut conn, key).await);
        }
    }

    async fn present(conn: &mut diesel_async::AsyncPgConnection, id: &str) -> bool {
        diesel::select(exists(remote_cache::table.find(id)))
            .get_result(conn)
            .await
            .unwrap()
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
    #[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and a live Silo via S3_*; run with and without S3_PUBLIC_BASE_URL"]
    async fn cached_media_serves_downloads_and_expires_through_one_operator() {
        use super::super::config::Config;
        use clap::Parser;

        let database =
            std::env::var("NYATILAKE_TEST_DATABASE_URL").expect("isolated test database");
        let public_base = std::env::var("S3_PUBLIC_BASE_URL").unwrap_or_default();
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

        let scope = "cache-test";
        let id = public_id(scope, &source);
        let mut legacy = fixture(scope, 1, None);
        legacy.mime = "image/gif".into();
        legacy.viewer.key = format!("{PUBLIC_PREFIX}{id}/{}.gif", Uuid::new_v4().simple());
        stage(&legacy).await.unwrap();
        commit(&id, &legacy, (scope, &source, None)).await.unwrap();
        let mut conn = db::connection().await.unwrap();
        assert!(fresh_ids(&mut conn, &[&id]).await.unwrap().is_empty());
        drop(conn);
        assert_eq!(
            respond_public_cached(scope, &source, &HeaderMap::new())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );

        let entry = get_or_fill(scope, &source, fill(png)).await.unwrap();
        assert_eq!(entry.mime, "image/webp");
        let mut conn = db::connection().await.unwrap();
        assert!(outboxed(&mut conn, &legacy.viewer.key).await);
        assert!(fresh_ids(&mut conn, &[&id]).await.unwrap().contains(&id));
        drop(conn);
        assert!(entry.viewer.key.starts_with("remote-cache/public/"));
        assert_eq!(
            media::storage()
                .read(&entry.viewer.key)
                .await
                .unwrap()
                .to_vec(),
            expected
        );

        let response = respond_public_cached(scope, &source, &HeaderMap::new()).await;
        let download = entry.download(&HeaderMap::new(), "file").await.unwrap();
        assert_eq!(download.status(), response.status());
        if public_base.is_empty() {
            assert!(download.headers()[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap()
                .contains("file.webp"));
            assert_eq!(response.status(), StatusCode::OK);
            assert!(response.headers().get(header::LOCATION).is_none());
            assert_eq!(response.headers()[header::CONTENT_TYPE], "image/webp");
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-cache"
            );

            let mut conditional = HeaderMap::new();
            conditional.insert(
                header::IF_NONE_MATCH,
                response.headers()[header::ETAG].clone(),
            );
            let reused = entry.respond(&conditional).await.unwrap();
            assert_eq!(reused.status(), StatusCode::NOT_MODIFIED);
            let preview = entry.respond_preview(&conditional).await.unwrap();
            assert_eq!(preview.status(), StatusCode::NOT_MODIFIED);
        } else {
            let canonical = entry.respond(&HeaderMap::new()).await.unwrap();
            assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
            let location = response.headers()[header::LOCATION].to_str().unwrap();
            assert!(!location.contains('?'), "{location}");
            assert!(location.starts_with(public_base.trim_end_matches('/')));
            assert_eq!(canonical.headers()[header::LOCATION], location);
            let preview = entry.respond_preview(&HeaderMap::new()).await.unwrap();
            assert_eq!(preview.headers()[header::LOCATION], location);
            assert_eq!(download.headers()[header::LOCATION], location);
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-store"
            );

            let fetched = reqwest::get(location)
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
        }

        let mut conn = db::connection().await.unwrap();
        diesel::update(remote_cache::table.find(&id))
            .set((
                remote_cache::stored_at.eq(now.into_sql::<Timestamptz>() - 3.days()),
                remote_cache::refresh_after.eq(remote_cache::refresh_after - 3.days()),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let reused = get_or_fill(scope, &source, poisoned()).await.unwrap();
        assert_eq!(reused.viewer.key, entry.viewer.key);

        diesel::update(remote_cache::table.find(&id))
            .set((
                remote_cache::stored_at.eq(remote_cache::stored_at - 5.days()),
                remote_cache::refresh_after.eq(remote_cache::refresh_after - 5.days()),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let expired = respond_public_cached(scope, &source, &HeaderMap::new()).await;
        assert_eq!(expired.status(), StatusCode::NOT_FOUND);

        cleanup().await.unwrap();
        assert!(!present(&mut conn, &id).await);
        assert!(outboxed(&mut conn, &entry.viewer.key).await);
        assert!(!outboxed(&mut conn, &keep).await);
        diesel::update(emoji_object_cleanup::table.find(&entry.viewer.key))
            .set(emoji_object_cleanup::remove_after.eq(now.into_sql::<Timestamptz>() - 1.minute()))
            .execute(&mut conn)
            .await
            .unwrap();
        super::super::emojis::cleanup_objects().await.unwrap();
        assert!(!media::storage().exists(&entry.viewer.key).await.unwrap());
        assert!(media::storage().exists(&keep).await.unwrap());
        media::storage().delete(&keep).await.unwrap();
    }
}
