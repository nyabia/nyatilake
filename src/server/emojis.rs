pub(super) mod body;
pub(super) mod name;

use super::{auth, db, media, schema::custom_emojis};
use crate::models::{is_emoji_name, EmojiPage};
use diesel::{
    dsl::exists,
    prelude::*,
    sql_types::{Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        extract::{Path, Query},
        http::{header, HeaderMap, HeaderValue, StatusCode},
        response::{IntoResponse, Response},
        Json,
    },
};
use serde_json::{json, Value};
use std::{io::Read, path::Path as FilePath};
use url::Url;

pub const EMOJI_CONTEXT: &str = "http://joinmastodon.org/ns#";

fn available() -> diesel::expression::SqlLiteral<diesel::sql_types::Bool> {
    diesel::dsl::sql("(archive_override OR NOT EXISTS(SELECT FROM misskey_emoji_assets e WHERE e.host IS NULL AND e.name=custom_emojis.name)
         OR EXISTS(SELECT FROM misskey_public_emojis p WHERE p.name=custom_emojis.name))")
}

pub async fn list(after: Option<String>, q: Option<String>) -> Result<EmojiPage, ServerFnError> {
    const PAGE_SIZE: usize = 32;
    let mut query = custom_emojis::table
        .filter(available())
        .filter(custom_emojis::name.gt(after.unwrap_or_default()))
        .into_boxed();

    if let Some(term) = q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if term.chars().count() > 100 {
            return Ok(EmojiPage {
                names: vec![],
                categories: Default::default(),
                next_cursor: None,
            });
        }
        query = query.filter(
            diesel::dsl::sql::<diesel::sql_types::Bool>("(strpos(lower(custom_emojis.name), lower(")
                .bind::<Text, _>(term)
                .sql(")) > 0 OR EXISTS (SELECT FROM misskey_emoji_assets e, unnest(e.aliases) AS a(alias)
                       WHERE NOT custom_emojis.archive_override AND e.host IS NULL AND e.name=custom_emojis.name
                       AND strpos(lower(a.alias), lower(")
                .bind::<Text, _>(term)
                .sql(")) > 0))"),
        );
    }

    let category = diesel::dsl::sql::<Nullable<Text>>(
        "coalesce(custom_emojis.category,
          (SELECT nullif(btrim(e.category),'') FROM misskey_emoji_assets e
           JOIN misskey_public_emojis p USING(name)
           WHERE e.host IS NULL AND e.name=custom_emojis.name))",
    );

    let mut rows = query
        .order(custom_emojis::name.asc())
        .select((custom_emojis::name, category))
        .limit(PAGE_SIZE as i64 + 1)
        .load::<(String, Option<String>)>(&mut db::connection().await?)
        .await
        .map_err(db::internal)?;

    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|(name, _)| name.clone())
    } else {
        None
    };

    let mut categories = std::collections::BTreeMap::new();
    let names = rows
        .into_iter()
        .map(|(name, category)| {
            if let Some(category) = category {
                categories.insert(name.clone(), category);
            }
            name
        })
        .collect();

    Ok(EmojiPage {
        names,
        categories,
        next_cursor,
    })
}

pub async fn matching_names(
    conn: &mut AsyncPgConnection,
    names: &[&str],
) -> QueryResult<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    custom_emojis::table
        .filter(available())
        .filter(custom_emojis::name.eq_any(names))
        .order(custom_emojis::name.asc())
        .select(custom_emojis::name)
        .load(conn)
        .await
}

pub async fn find_matches(names: String) -> Result<Vec<String>, ServerFnError> {
    if names.len() > 5000 {
        return Err(super::auth::error(400, "이모지 이름 목록이 너무 깁니다."));
    }
    let mut names: Vec<_> = names
        .split(',')
        .filter(|name| is_emoji_name(name))
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut conn = db::connection().await?;
    matching_names(&mut conn, &names)
        .await
        .map_err(db::internal)
}

pub async fn registered(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<bool> {
    diesel::select(exists(custom_emojis::table.find(name).filter(available())))
        .get_result(conn)
        .await
}

pub async fn register(name: &str, file: &FilePath) -> anyhow::Result<()> {
    anyhow::ensure!(
        is_emoji_name(name),
        "Use 1–100 letters, digits or underscores for the shortcode"
    );
    let limit = super::config().upload_limit_bytes as usize;
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= limit, "Emoji exceeds MAX_UPLOAD_BYTES");
    let mime = media::emoji_mime(&bytes)?;
    install(name, None, bytes, mime).await?;
    Ok(())
}

pub async fn upload(
    name: String,
    category: Option<String>,
    file: dioxus::fullstack::FileStream,
) -> Result<(), ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지를 등록할 수 있습니다."));
    }
    if !is_emoji_name(&name) {
        return Err(auth::error(
            400,
            "이름은 영문자·숫자·밑줄 1~100자로 입력해 주세요.",
        ));
    }
    let category = category.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if category.is_some_and(|s| s.chars().count() > 100 || s.chars().any(char::is_control)) {
        return Err(auth::error(
            400,
            "분류는 제어 문자 없이 100자 이내로 입력해 주세요.",
        ));
    }
    let (bytes, permit) = media::read_upload(file).await?;
    let (bytes, mime, _permit) = tokio::task::spawn_blocking(move || {
        let mime = media::emoji_mime(&bytes)?;
        Ok::<_, ServerFnError>((bytes, mime, permit))
    })
    .await
    .map_err(db::internal)??;
    install(&name, category, bytes, mime).await
}

async fn install(
    name: &str,
    category: Option<&str>,
    bytes: Vec<u8>,
    mime: &str,
) -> Result<(), ServerFnError> {
    let key = format!("emojis/originals/{}", uuid::Uuid::new_v4());
    let mut conn = db::connection().await?;
    diesel::sql_query("INSERT INTO emoji_object_cleanup(storage_key) VALUES($1)")
        .bind::<Text, _>(&key)
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        // On rollback the reservation survives, so the worker can remove an interrupted write.
        let claimed = diesel::sql_query("DELETE FROM emoji_object_cleanup WHERE storage_key=$1")
            .bind::<Text,_>(&key).execute(conn).await?;
        if claimed != 1 {
            return Err(auth::error(503, "이모지 등록을 다시 시도해 주세요.").into());
        }
        lock_name(conn, name).await?;
        let write = media::storage().write_with(&key, bytes).content_type(mime);
        tokio::time::timeout(std::time::Duration::from_secs(60), write)
            .await.map_err(db::internal)?.map_err(db::internal)?;
        diesel::sql_query("INSERT INTO emoji_object_cleanup(storage_key)
            SELECT coalesce(storage_key,'emojis/' || name || '.webp') FROM custom_emojis WHERE name=$1")
            .bind::<Text,_>(name).execute(conn).await?;
        diesel::sql_query("INSERT INTO custom_emojis(name,mime_type,storage_key,archive_override,category)
            VALUES($1,$2,$3,true,coalesce($4,
                (SELECT nullif(btrim(e.category),'') FROM misskey_emoji_assets e
                 JOIN misskey_public_emojis p USING(name) WHERE e.host IS NULL AND e.name=$1)))
            ON CONFLICT(name) DO UPDATE SET mime_type=EXCLUDED.mime_type,storage_key=EXCLUDED.storage_key,
                archive_override=true,category=coalesce(EXCLUDED.category,custom_emojis.category)")
            .bind::<Text,_>(name).bind::<Text,_>(mime).bind::<Text,_>(&key)
            .bind::<Nullable<Text>,_>(category).execute(conn).await?;
        Ok(())
    }).await.map_err(|e| e.0)
}

pub(super) async fn cleanup_objects() -> Result<(), ServerFnError> {
    #[derive(QueryableByName)]
    struct Removed {
        #[diesel(sql_type=Text)]
        storage_key: String,
    }
    let mut conn = db::connection().await?;
    conn.transaction::<_,db::TransactionError,_>(async |conn| {
        let rows = diesel::sql_query("DELETE FROM emoji_object_cleanup WHERE storage_key IN (
            SELECT storage_key FROM emoji_object_cleanup WHERE remove_after<=now() ORDER BY remove_after LIMIT 8 FOR UPDATE SKIP LOCKED
        ) RETURNING storage_key").load::<Removed>(conn).await?;
        for row in rows {
            tokio::time::timeout(std::time::Duration::from_secs(5), media::storage().delete(&row.storage_key))
                .await.map_err(db::internal)?.map_err(db::internal)?;
        }
        Ok(())
    }).await.map_err(|e|e.0)
}

pub async fn lock_name(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<()> {
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1,6384451))")
        .bind::<diesel::sql_types::Text, _>(name)
        .execute(conn)
        .await?;
    Ok(())
}

pub fn tag(name: &str, origin: &str, mime: &str) -> Value {
    json!({"type":"Emoji", "id":format!("{origin}/emojis/{name}"),
        "name":format!(":{name}:"), "icon":{"type":"Image", "mediaType":mime,
        "url":format!("{origin}/emoji-icons/{name}")}})
}

fn local_tag(
    name: &str,
    base: &str,
    mime: &str,
    storage_key: Option<&str>,
) -> anyhow::Result<Value> {
    let mut emoji = tag(name, base, mime);
    if super::config().uses_public_media() {
        let fallback;
        let key = match storage_key {
            Some(key) => key,
            None => {
                fallback = format!("emojis/{name}.webp");
                &fallback
            }
        };
        emoji["icon"]["url"] = Value::String(media::public_object_url(key)?.into());
    }
    Ok(emoji)
}

#[derive(QueryableByName)]
struct Archive {
    #[diesel(sql_type = Text)]
    icon_url: String,
    #[diesel(sql_type = Text)]
    mime: String,
    #[diesel(sql_type = Nullable<Text>)]
    license: Option<String>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn archive(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<Option<Archive>> {
    diesel::sql_query(
        "SELECT icon_url,mime,license,updated_at FROM misskey_public_emojis WHERE name=$1",
    )
    .bind::<Text, _>(name)
    .get_result::<Archive>(conn)
    .await
    .optional()
    .map(|row| row.filter(|a| nyatilake_mfm::is_safe_url(&a.icon_url)))
}

fn archived_tag(name: &str, base: &str, archived: Archive) -> Value {
    let mut emoji = tag(name, base, &archived.mime);
    emoji["icon"]["url"] = json!(archived.icon_url);
    emoji["_misskey_license"] = json!({"freeText":archived.license});
    if let Some(updated) = archived.updated_at {
        emoji["updated"] = json!(updated.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    emoji
}

pub(super) async fn published_tag(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> anyhow::Result<Option<Value>> {
    let base = super::config().public_url.trim_end_matches('/');
    if let Some(archived) = archive(conn, name).await? {
        return Ok(Some(archived_tag(name, base, archived)));
    }
    native_asset(conn, name)
        .await?
        .map(|(mime, storage_key)| local_tag(name, base, &mime, storage_key.as_deref()))
        .transpose()
}

pub(super) async fn add_note_tags(
    conn: &mut AsyncPgConnection,
    document: &nyatilake_mfm::Document,
    object: &mut Value,
) -> anyhow::Result<()> {
    let names: Vec<_> = nyatilake_mfm::custom_emoji_names(document)
        .into_iter()
        .filter(|name| is_emoji_name(name))
        .collect();
    if names.is_empty() {
        return Ok(());
    }

    let local = custom_emojis::table
        .filter(available())
        .filter(custom_emojis::name.eq_any(&names))
        .order(custom_emojis::name.asc())
        .select((
            custom_emojis::name,
            custom_emojis::mime_type,
            custom_emojis::storage_key,
        ))
        .load::<(String, String, Option<String>)>(conn)
        .await?;
    if local.is_empty() {
        return Ok(());
    }

    #[derive(QueryableByName)]
    struct NamedArchive {
        #[diesel(sql_type = Text)]
        name: String,
        #[diesel(embed)]
        data: Archive,
    }

    let archives = diesel::sql_query(
        "SELECT name,icon_url,mime,license,updated_at FROM misskey_public_emojis WHERE name=ANY($1)",
    )
    .bind::<diesel::sql_types::Array<Text>, _>(&names)
    .load::<NamedArchive>(conn)
    .await?;

    let mut archives: std::collections::HashMap<_, _> = archives
        .into_iter()
        .filter(|archive| nyatilake_mfm::is_safe_url(&archive.data.icon_url))
        .map(|archive| (archive.name, archive.data))
        .collect();

    let base = super::config().public_url.trim_end_matches('/');
    let tags = local
        .into_iter()
        .map(|(name, mime, storage_key)| match archives.remove(&name) {
            Some(archive) => Ok(archived_tag(&name, base, archive)),
            None => local_tag(&name, base, &mime, storage_key.as_deref()),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;

    if let Some(current) = object["tag"].as_array_mut() {
        current.extend(tags);
    } else {
        object["tag"] = Value::Array(tags);
    }

    if let Some(current) = object["@context"].as_array_mut() {
        current.push(context());
    } else {
        object["@context"] = json!([context()]);
    }
    Ok(())
}

pub(super) fn context() -> Value {
    json!({"misskey":"https://misskey-hub.net/ns#", "toot":EMOJI_CONTEXT, "Emoji":"toot:Emoji",
        "schema":"http://schema.org#", "_misskey_license":"misskey:_misskey_license",
        "freeText":{"@id":"misskey:freeText","@type":"schema:text"}})
}

async fn native_asset(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> QueryResult<Option<(String, Option<String>)>> {
    custom_emojis::table
        .find(name)
        .filter(available())
        .select((custom_emojis::mime_type, custom_emojis::storage_key))
        .first(conn)
        .await
        .optional()
}

async fn local_asset(name: &str) -> Result<(String, String), StatusCode> {
    if !is_emoji_name(name) {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (mime, key) = custom_emojis::table
        .find(name)
        .filter(available())
        .select((custom_emojis::mime_type, custom_emojis::storage_key))
        .first::<(String, Option<String>)>(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok((mime, key.unwrap_or_else(|| format!("emojis/{name}.webp"))))
}

const FIXED_ICON_CACHE: &str = "public, max-age=300";
const VERSIONED_ICON_CACHE: &str = "public, no-cache";

fn icon_cache(etag: Option<&str>) -> &'static str {
    if etag.is_some() {
        VERSIONED_ICON_CACHE
    } else {
        FIXED_ICON_CACHE
    }
}

fn not_modified(headers: &HeaderMap, etag: Option<&str>) -> Option<Response> {
    let etag = etag?;
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|value| value == "*" || value.strip_prefix("W/").unwrap_or(value) == etag)
        .then(|| {
            (
                StatusCode::NOT_MODIFIED,
                [
                    (header::CACHE_CONTROL, VERSIONED_ICON_CACHE),
                    (header::ETAG, etag),
                ],
            )
                .into_response()
        })
}

fn with_icon_etag(mut response: Response, etag: Option<&str>) -> Result<Response, StatusCode> {
    if let Some(etag) = etag {
        response.headers_mut().insert(
            header::ETAG,
            HeaderValue::from_str(etag).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
        );
    }
    Ok(response)
}

pub async fn icon(Path(name): Path<String>, headers: HeaderMap) -> Result<Response, StatusCode> {
    let (mime, key) = local_asset(&name).await?;
    // The original is a plain object like any other public media: under a
    // public base the endpoint hands out its URL instead of proxying bytes.
    // Transformed renditions (`legacy_icon`'s `?badge`/`?static`) keep
    // generating here, since the object URL cannot answer for them.
    if let Some(url) = media::local_object_url(&key).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)? {
        return Ok((StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, url)]).into_response());
    }
    let etag = key
        .strip_prefix("emojis/originals/")
        .map(|revision| format!("\"{revision}\""));
    if let Some(response) = not_modified(&headers, etag.as_deref()) {
        return Ok(response);
    }
    let bytes = media::storage()
        .read(&key)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let response = emoji_response(bytes.to_bytes(), &mime, icon_cache(etag.as_deref()));
    with_icon_etag(response, etag.as_deref())
}

pub async fn object(Path(name): Path<String>) -> Result<Response, StatusCode> {
    if !is_emoji_name(&name) {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut emoji = published_tag(&mut conn, &name)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    emoji["@context"] = json!(["https://www.w3.org/ns/activitystreams", context()]);
    Ok((
        [(header::CONTENT_TYPE, "application/activity+json")],
        Json(emoji),
    )
        .into_response())
}

#[derive(serde::Deserialize)]
pub struct IconQuery {
    #[serde(default)]
    badge: Option<String>,
    #[serde(default)]
    r#static: Option<String>,
}

fn emoji_response(
    bytes: impl Into<dioxus::server::axum::body::Bytes>,
    mime: &str,
    cache: &str,
) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
            (header::CACHE_CONTROL, cache),
        ],
        bytes.into(),
    )
        .into_response()
}

fn legacy_name(path: &str) -> Option<&str> {
    let stem = path.strip_suffix(".webp")?;
    let name = stem
        .strip_suffix("@.")
        .or_else(|| stem.strip_suffix('@'))
        .unwrap_or(stem);
    is_emoji_name(name).then_some(name)
}

fn legacy_etag(key: &str, still: bool, badge: bool) -> Option<String> {
    let rendition = if badge {
        "badge"
    } else if still {
        "still"
    } else {
        "original"
    };
    key.strip_prefix("emojis/originals/")
        .map(|revision| format!("\"legacy-v1-{rendition}-{revision}\""))
}

pub async fn legacy_icon(
    Path(path): Path<String>,
    Query(query): Query<IconQuery>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let name = legacy_name(&path).ok_or(StatusCode::NOT_FOUND)?;
    let badge = query.badge.is_some();
    let still = query.r#static.is_some();

    if let Some(prefix) = super::config().misskey_emoji_proxy_path.as_deref() {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        if let Some(archive) = archive(&mut conn, name)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        {
            let mut args = url::form_urlencoded::Serializer::new(String::new());
            args.append_pair("url", &archive.icon_url);
            if badge {
                args.append_pair("badge", "1");
            } else {
                args.append_pair("emoji", "1");
                if still {
                    args.append_pair("static", "1");
                }
            }

            let suffix = if badge { "emoji.png" } else { "emoji.webp" };
            let location = format!("{prefix}/{suffix}?{}", args.finish());
            return Ok((
                StatusCode::MOVED_PERMANENTLY,
                [
                    (header::LOCATION, location),
                    (header::CACHE_CONTROL, FIXED_ICON_CACHE.to_owned()),
                ],
            )
                .into_response());
        }
    }

    let (mime, key) = local_asset(name).await?;
    let etag = legacy_etag(&key, still, badge);
    if let Some(response) = not_modified(&headers, etag.as_deref()) {
        return Ok(response);
    }

    static SLOTS: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)));
    let permit = SLOTS
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let storage = media::storage();
    let limit = super::config().upload_limit_bytes;
    let object = storage
        .stat(&key)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let size = object.content_length();

    if size == 0 || size > limit {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    let mut read = storage.read_with(&key).range(0..size);
    if let Some(etag) = object.etag() {
        read = read.if_match(etag);
    }
    let bytes = read
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .to_bytes();
    if bytes.len() as u64 != size {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }

    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (result, mime) = legacy_image(&bytes, &mime, still, badge)?;
        let response = emoji_response(result, mime, icon_cache(etag.as_deref()));
        with_icon_etag(response, etag.as_deref())
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

fn legacy_image(
    bytes: &[u8],
    mime: &str,
    still: bool,
    badge: bool,
) -> Result<(Vec<u8>, &'static str), StatusCode> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
    use std::io::Cursor;
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid)?;
    let format = reader.format().ok_or(invalid)?;

    if !matches!(
        format,
        ImageFormat::WebP | ImageFormat::Png | ImageFormat::Gif | ImageFormat::Jpeg
    ) {
        return Err(invalid);
    }

    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);

    let decoder = reader.into_decoder().map_err(|_| invalid)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 32_000_000 {
        return Err(invalid);
    }

    if !still && !badge {
        let raw = match format {
            ImageFormat::Gif => Some("image/gif"),
            ImageFormat::WebP => Some("image/webp"),
            ImageFormat::Png
                if mime == "image/apng"
                    || image::codecs::png::PngDecoder::new(Cursor::new(bytes))
                        .map_err(|_| invalid)?
                        .is_apng()
                        .map_err(|_| invalid)? =>
            {
                Some("image/apng")
            }
            _ => None,
        };
        if let Some(mime) = raw {
            return Ok((bytes.to_vec(), mime));
        }
    }

    let frame = DynamicImage::from_decoder(decoder).map_err(|_| invalid)?;
    let (result, format, mime) = if badge {
        let mut canvas = image::RgbaImage::new(96, 96);
        let small = frame
            .resize(96, 96, image::imageops::FilterType::Triangle)
            .to_rgba8();
        image::imageops::overlay(
            &mut canvas,
            &small,
            ((96 - small.width()) / 2).into(),
            ((96 - small.height()) / 2).into(),
        );

        let mut hist = [0u16; 256];
        let samples: Vec<_> = canvas
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0;
                let y = ((54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b))
                    * u32::from(a)
                    / (256 * 255)) as u8;
                hist[usize::from(y)] += 1;
                y
            })
            .collect();

        let entropy: f64 = hist
            .iter()
            .copied()
            .filter(|&n| n > 0)
            .map(|n| {
                let p = f64::from(n) / (96.0 * 96.0);
                -p * p.log2()
            })
            .sum();

        if entropy < 0.1 {
            return Err(StatusCode::NOT_FOUND);
        }

        let lo = hist.iter().position(|&n| n > 0).unwrap_or(0) as f32;
        let hi = hist.iter().rposition(|&n| n > 0).unwrap_or(255) as f32;
        for (p, y) in canvas.pixels_mut().zip(samples) {
            let normalized = (f32::from(y) - lo) * 255.0 / (hi - lo).max(1.0);
            let value = ((normalized - 128.0) * 1.75 + 128.0).clamp(0.0, 255.0) as u8;
            *p = image::Rgba([value, value, value, value]);
        }

        (
            DynamicImage::ImageRgba8(canvas),
            ImageFormat::Png,
            "image/png",
        )
    } else {
        let image = if h > 128 {
            frame.resize(
                ((u64::from(w) * 128 / u64::from(h)).max(1)) as u32,
                128,
                image::imageops::FilterType::Triangle,
            )
        } else {
            frame
        };
        (image, ImageFormat::WebP, "image/webp")
    };
    let mut out = Cursor::new(Vec::new());
    result.write_to(&mut out, format).map_err(|_| invalid)?;
    Ok((out.into_inner(), mime))
}

pub async fn remote_icon(
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    use super::schema::remote_reaction_emojis as remote;

    if !super::config().federation_enabled || uuid::Uuid::parse_str(&id).is_err() {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let url = remote::table
        .filter(remote::icon_id.eq(id.clone()))
        .select(remote::icon_url)
        .first::<String>(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let url = Url::parse(&url).map_err(|_| StatusCode::NOT_FOUND)?;
    // Instance federation rules gate the source before any fetch...
    if !super::federation::policy::allowed(&mut conn, &url, false)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    drop(conn);
    // Reaction icons back public posts: safe to publish anonymously.
    let cached = super::remote_cache::get_or_fill(
        &format!("reaction/{id}"),
        url.as_str(),
        super::remote_cache::Visibility::Public,
        fetch_remote_icon(url.clone()),
    )
    .await?;
    // ...and deliver only while the stored row still names this exact URL
    // on an allowed host; a change during the fill 404s.
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let current = remote::table
        .filter(remote::icon_id.eq(id))
        .select(remote::icon_url)
        .first::<String>(&mut conn)
        .await
        .ok();
    let deliverable = current.as_deref() == Some(url.as_str())
        && super::federation::policy::allowed(&mut conn, &url, false)
            .await
            .unwrap_or(false);
    drop(conn);
    if !deliverable {
        return Err(StatusCode::NOT_FOUND);
    }
    cached
        .respond(&headers, super::config().uses_public_media())
        .await
}

// Fill future shared by every remote emoji proxy route: capped peer fetch
// through the shared image sanitizer, so the mirror in object storage and
// the bytes handed to a browser are a re-encoded (or fully decoded and
// bounded, for animation) copy — never raw sniffed bytes or peer metadata.
pub(super) async fn fetch_remote_icon(url: Url) -> Result<media::Upload, StatusCode> {
    use std::sync::{Arc, LazyLock};
    use tokio::sync::Semaphore;

    static REQUESTS: Semaphore = Semaphore::const_new(32);
    static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));
    const LIMIT: usize = 2 * 1024 * 1024;

    let _request = REQUESTS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let permit = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        SLOTS.clone().acquire_owned(),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let client = super::federation::network::client(&super::config().federation_test_origins)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let mut response = client
        .get(url)
        .header(
            header::ACCEPT,
            "image/apng,image/gif,image/jpeg,image/png,image/webp",
        )
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size == 0 || size > LIMIT as u64)
    {
        return Err(StatusCode::BAD_GATEWAY);
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?
    {
        if bytes.len().saturating_add(chunk.len()) > LIMIT {
            return Err(StatusCode::BAD_GATEWAY);
        }
        bytes.extend_from_slice(&chunk);
    }

    let http = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let max_dimension = super::config().media_max_dimension;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        sanitize_emoji(bytes, &http, max_dimension, LIMIT)
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

// Shared fill step behind every remote emoji proxy route: the peer's bytes
// go through the attachment sanitizer, which accepts only decodable raster
// images, re-encodes stills to a fresh WebP and rebuilds animations with
// peer metadata stripped, so raw sniffed bytes are never stored or served.
// An `image/*` declaration lets any raster through and the sanitizer's own
// bounds reject everything else; the caller serves Upload.mime, never the
// declaration.
fn sanitize_emoji(
    bytes: Vec<u8>,
    http: &str,
    max_dimension: u32,
    limit: usize,
) -> Result<media::Upload, StatusCode> {
    super::federation::attachment_format::sanitize_image(
        bytes,
        "image/*",
        http,
        max_dimension,
        limit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_emoji_bytes_are_reencoded_not_passed_through() {
        let source = {
            let frame = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                8,
                8,
                image::Rgb([10, 120, 200]),
            ));
            let mut out = std::io::Cursor::new(Vec::new());
            frame
                .write_to(&mut out, image::ImageFormat::Png)
                .expect("png encode fixture");
            out.into_inner()
        };
        let upload =
            sanitize_emoji(source.clone(), "image/png", 2560, 1 << 20).expect("png sanitizes");
        assert_eq!(upload.mime, "image/webp");
        assert_ne!(
            upload.bytes, source,
            "a still must not be mirrored verbatim"
        );
        assert!(media::emoji_mime(&upload.bytes).is_ok());
        assert!(!upload.bytes.is_empty());

        // Markup never reaches an encoder, whatever its declared type says.
        assert!(sanitize_emoji(
            b"<html><script>alert(1)</script></html>".to_vec(),
            "text/html",
            2560,
            1 << 20
        )
        .is_err());
        assert!(sanitize_emoji(
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
            "image/svg+xml",
            2560,
            1 << 20
        )
        .is_err());
        assert!(sanitize_emoji(Vec::new(), "image/png", 2560, 1 << 20).is_err());
    }

    #[test]
    fn emoji_revalidation_distinguishes_replacements_and_renditions() {
        let key = "emojis/originals/cat/first";
        let original = legacy_etag(key, false, false).unwrap();
        let still = legacy_etag(key, true, false).unwrap();
        let badge = legacy_etag(key, true, true).unwrap();
        assert_eq!(
            legacy_etag(key, false, true).as_deref(),
            Some(badge.as_str())
        );
        assert_ne!(original, still);
        assert_ne!(original, badge);
        assert_ne!(still, badge);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::IF_NONE_MATCH,
            format!("\"unrelated\", W/{still}").parse().unwrap(),
        );
        let response = not_modified(&headers, Some(&still)).unwrap();
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(response.headers()[header::ETAG], still);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            VERSIONED_ICON_CACHE
        );
        assert!(not_modified(&headers, Some(&original)).is_none());
        let replacement = legacy_etag("emojis/originals/cat/second", true, false).unwrap();
        assert!(not_modified(&headers, Some(&replacement)).is_none());
        let fixed = legacy_etag("emojis/cat.webp", true, false);
        assert!(fixed.is_none());
        assert_eq!(icon_cache(fixed.as_deref()), FIXED_ICON_CACHE);
    }

    #[test]
    fn legacy_emoji_paths_keep_both_spellings_of_the_local_host() {
        for path in ["cat.webp", "cat@..webp", "cat@.webp"] {
            assert_eq!(legacy_name(path), Some("cat"));
        }
        assert_eq!(legacy_name("cat@peer.example.webp"), None);
    }
}
