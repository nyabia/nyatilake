pub(super) mod note_attachment;
pub(super) mod revalidate;
pub(crate) mod row;

use super::{
    accounts::UserRow,
    auth, db, note_access, outbox as event_outbox,
    schema::{
        accounts, media, misskey_media_files, misskey_note_attachments, note_redrafts, notes,
        outbox, remote_attachments, sessions,
    },
    sql::coalesce_text,
};
use crate::models::note::Attachment;
use chrono::{Duration as ChronoDuration, Utc};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::{
    fullstack::FileStream,
    prelude::ServerFnError,
    server::axum::{
        body::Body,
        extract::Path,
        http::{header, HeaderMap, StatusCode},
        response::{IntoResponse, Response},
    },
};
use futures_util::StreamExt;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use note_attachment::{process_note_attachment, NoteAttachmentQuality};
use opendal::{services, Operator};
use row::MediaRow;
use std::{
    io::Cursor,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::Semaphore;
use uuid::Uuid;

diesel::allow_tables_to_appear_in_same_query!(misskey_note_attachments, notes);
diesel::allow_tables_to_appear_in_same_query!(misskey_note_attachments, remote_attachments);
diesel::allow_tables_to_appear_in_same_query!(misskey_media_files, notes);
diesel::allow_tables_to_appear_in_same_query!(misskey_media_files, media);
diesel::allow_tables_to_appear_in_same_query!(misskey_media_files, remote_attachments);

static STORAGE: OnceLock<Operator> = OnceLock::new();
static UPLOADS: OnceLock<Arc<Semaphore>> = OnceLock::new();

pub async fn initialize() -> anyhow::Result<()> {
    if STORAGE.get().is_some() {
        return Ok(());
    }
    STORAGE
        .set(attachment_store(super::config())?)
        .map_err(|_| anyhow::anyhow!("storage initialized twice"))
}

pub(super) fn attachment_store(cfg: &super::config::Config) -> anyhow::Result<Operator> {
    opendal::install_default();
    let mut builder = services::S3::default()
        .bucket(
            cfg.s3_bucket
                .as_deref()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| anyhow::anyhow!("S3_BUCKET is required"))?,
        )
        .region(&cfg.s3_region)
        .root(&cfg.s3_prefix);
    if let Some(endpoint) = &cfg.s3_endpoint {
        builder = builder.endpoint(endpoint);
    }
    if let Some(key) = &cfg.s3_access_key {
        builder = builder.access_key_id(key);
    }
    if let Some(secret) = &cfg.s3_secret_key {
        builder = builder.secret_access_key(secret);
    }
    Ok(Operator::new(builder)?)
}

pub(super) fn storage() -> &'static Operator {
    STORAGE.get().expect("storage initialized")
}

pub(super) fn public_object_url(key: &str) -> anyhow::Result<url::Url> {
    direct_object_url(key)?.ok_or_else(|| anyhow::anyhow!("S3_PUBLIC_BASE_URL is not configured"))
}

fn public_object_url_from(base: &url::Url, prefix: &str, key: &str) -> anyhow::Result<url::Url> {
    anyhow::ensure!(
        is_path_safe_key(key),
        "object key must be a relative path with non-empty plain segments"
    );
    let mut url = base.clone();
    let mut segments = url.path_segments_mut().expect("HTTP(S) URL");
    segments.pop_if_empty();
    if !prefix.is_empty() {
        segments.extend(prefix.split('/'));
    }
    segments.extend(key.split('/'));
    drop(segments);
    Ok(url)
}

fn is_path_safe_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub async fn append_imported(
    conn: &mut diesel_async::AsyncPgConnection,
    ids: Vec<&str>,
    attachments: &mut std::collections::HashMap<String, Vec<Attachment>>,
) -> Result<(), ServerFnError> {
    use diesel::{
        dsl::case_when,
        sql_types::{Nullable, SmallInt, Text},
    };

    use misskey_media_files as legacy;
    use misskey_note_attachments as attachment;
    use remote_attachments as proxy;

    diesel::define_sql_function! {
        #[sql_name = "coalesce"]
        fn attachment_id(installed: Nullable<Text>, proxied: Nullable<Text>, imported: Text) -> diesel::sql_types::Text;
    }
    diesel::define_sql_function! {
        #[sql_name = "int4"]
        fn widen_position(position: SmallInt) -> diesel::sql_types::Integer;
    }

    if ids.is_empty() {
        return Ok(());
    }

    #[derive(Queryable)]
    struct Unrestored {
        sensitive: bool,
        note_id: String,
        id: String,
        proxy_id: Option<String>,
        alt: String,
        mime: String,
    }

    let rows = attachment::table
        .left_join(legacy::table.on(legacy::old_id.eq(attachment::file_id)))
        .inner_join(notes::table.on(notes::id.eq(attachment::note_id)))
        .left_join(media::table.on(media::id.eq(attachment::media_id)))
        .left_join(
            proxy::table.on(proxy::note_id
                .eq(attachment::note_id)
                .and(widen_position(proxy::position).eq(attachment::position))
                .and(proxy::source_url.is_not_null())),
        )
        .filter(attachment::note_id.eq_any(ids))
        .order((attachment::note_id, attachment::position))
        .select((
            legacy::sensitive.nullable().is_not_distinct_from(true),
            attachment::note_id,
            attachment_id(
                media::id.nullable(),
                proxy::id.nullable(),
                attachment::media_id,
            ),
            proxy::id.nullable(),
            case_when(
                legacy::owner_id.nullable().eq(notes::author_id.nullable()),
                coalesce_text(legacy::alt.nullable(), ""),
            )
            .otherwise(""),
            coalesce_text(legacy::media_type.nullable(), ""),
        ))
        .load::<Unrestored>(conn)
        .await
        .map_err(db::internal)?;

    for row in rows {
        let items = attachments.entry(row.note_id).or_default();
        if let Some(index) = items.iter().position(|item| item.id == row.id) {
            let restored = items.remove(index);
            if let Some(proxy_id) = row.proxy_id {
                items.retain(|item| item.id != proxy_id);
            }
            items.push(restored);
            continue;
        }
        items.push(Attachment {
            id: row.id,
            url: String::new(),
            download_url: None,
            preview_url: None,
            mime_type: row.mime,
            alt: row.alt,
            width: None,
            height: None,
            size_bytes: None,
            unavailable: true,
            sensitive: row.sensitive,
            blurhash: None,
        });
    }
    Ok(())
}

pub(super) async fn read_upload(
    file: FileStream,
) -> Result<(Vec<u8>, tokio::sync::OwnedSemaphorePermit), ServerFnError> {
    read_upload_bounded(file, super::config().upload_limit_bytes as usize).await
}

pub(super) async fn read_upload_bounded(
    mut file: FileStream,
    limit: usize,
) -> Result<(Vec<u8>, tokio::sync::OwnedSemaphorePermit), ServerFnError> {
    if file.size().is_some_and(|size| size > limit as u64) {
        return Err(auth::error(413, "파일별 업로드 크기 제한을 초과했습니다."));
    }
    let permit = UPLOADS
        .get_or_init(|| Arc::new(Semaphore::new(2)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| auth::error(429, "첨부를 처리하고 있습니다. 잠시 후 다시 시도해 주세요."))?;
    let bytes = tokio::time::timeout(Duration::from_secs(90), async {
        let mut bytes = Vec::new();
        while let Some(chunk) = file.next().await {
            let chunk = chunk.map_err(db::internal)?;
            if bytes.len().saturating_add(chunk.len()) > limit {
                return Err(auth::error(413, "파일별 업로드 크기 제한을 초과했습니다."));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok::<_, ServerFnError>(bytes)
    })
    .await
    .map_err(|_| auth::error(408, "업로드 시간이 초과되었습니다."))??;
    Ok((bytes, permit))
}

// Tag only the file reader/decoder's errors here. The quota transaction
// independently uses 413; it cannot be classified from the final status.
fn file_rejection(mut error: ServerFnError) -> ServerFnError {
    use crate::media_api::UploadRejection;
    if let ServerFnError::ServerError { code, details, .. } = &mut error {
        let reason = match *code {
            413 => UploadRejection::FileTooLarge,
            400 | 415 => UploadRejection::UnsupportedMedia,
            _ => return error,
        };
        *details = Some(serde_json::json!(reason));
    }
    error
}

fn check_upload_quota(
    limit: i64,
    used: i64,
    size: i64,
    preview: Option<i64>,
) -> Result<(), ServerFnError> {
    if size + preview.unwrap_or_default() > limit.saturating_sub(used) {
        return Err(ServerFnError::ServerError {
            code: 413,
            message: "계정의 첨부 저장 공간이 부족합니다.".into(),
            details: Some(serde_json::json!(
                crate::media_api::UploadRejection::QuotaFull
            )),
        });
    }
    Ok(())
}

pub async fn upload(
    user: &UserRow,
    file: FileStream,
    high_quality: bool,
    expected_account_id: Option<&str>,
) -> Result<Attachment, ServerFnError> {
    auth::require_expected_account(&user.id, expected_account_id)?;
    let quality = if high_quality {
        NoteAttachmentQuality::High
    } else {
        NoteAttachmentQuality::Standard
    };
    let (bytes, permit) = read_upload(file).await.map_err(file_rejection)?;
    let (processed, _permit) =
        tokio::task::spawn_blocking(move || (process_note_attachment(bytes, quality), permit))
            .await
            .map_err(db::internal)?;
    let note_attachment::ProcessedNoteAttachment {
        viewer,
        preview,
        blurhash,
    } = processed.map_err(file_rejection)?;

    let id = Uuid::new_v4().to_string();
    let key = format!("attachments/{}", download_name(&id, viewer.mime));
    let preview_key = preview
        .as_ref()
        .map(|_| format!("attachments/{id}-preview.webp"));
    let size = viewer.bytes.len() as i64;
    let preview_size = preview.as_ref().map(|p| p.bytes.len() as i64);
    let row = MediaRow {
        id: id.clone(),
        owner_id: user.id.clone(),
        storage_key: key.clone(),
        mime_type: viewer.mime.into(),
        size_bytes: size,
        width: viewer.dimensions.map(|(w, _)| w as i32),
        height: viewer.dimensions.map(|(_, h)| h as i32),
        sensitive: false,
        alt: String::new(),
        note_id: None,
        preview_storage_key: preview_key.clone(),
        preview_size_bytes: preview_size,
        preview_width: preview
            .as_ref()
            .and_then(|p| p.dimensions)
            .map(|(w, _)| w as i32),
        preview_height: preview
            .as_ref()
            .and_then(|p| p.dimensions)
            .map(|(_, h)| h as i32),
        blurhash,
    };

    // Reserve the metadata before writing bytes so an interrupted upload remains discoverable for cleanup.
    {
        let mut conn = db::connection().await?;
        (*conn)
            .transaction::<(), db::TransactionError, _>(async |conn| {
                let current: UserRow = accounts::table
                    .find(&user.id)
                    .for_update()
                    .select(UserRow::as_select())
                    .first(conn)
                    .await
                    .map_err(db::internal)?;

                if let Some(limit) = super::settings::effective_quota(conn, &current).await? {
                    let used = super::settings::used_bytes(conn, &user.id).await?;
                    check_upload_quota(limit, used, size, preview_size)?;
                }

                diesel::insert_into(media::table)
                    .values((
                        media::id.eq(&row.id),
                        media::owner_id.eq(&row.owner_id),
                        media::storage_key.eq(&row.storage_key),
                        media::mime_type.eq(&row.mime_type),
                        media::size_bytes.eq(size),
                        media::width.eq(row.width),
                        media::height.eq(row.height),
                        media::alt.eq(&row.alt),
                        media::preview_storage_key.eq(&row.preview_storage_key),
                        media::preview_size_bytes.eq(row.preview_size_bytes),
                        media::preview_width.eq(row.preview_width),
                        media::preview_height.eq(row.preview_height),
                        media::blurhash.eq(row.blurhash.as_deref()),
                    ))
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;

                Ok(())
            })
            .await
            .map_err(|error| error.0)?;
    }

    let disposition = content_disposition("inline", &download_name(&id, &row.mime_type));
    let write = storage()
        .write_with(&key, viewer.bytes)
        .content_type(&row.mime_type)
        .content_disposition(&disposition);
    match tokio::time::timeout(Duration::from_secs(60), write).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => {
            let _ = schedule_removal(&id).await;
            return Err(db::internal(error));
        }
        Err(_) => {
            // The reserved row remains discoverable even if cancellation races a remote write.
            return Err(auth::error(
                503,
                "첨부 저장이 지연되고 있습니다. 잠시 후 다시 시도해 주세요.",
            ));
        }
    }
    if let (Some(preview), Some(preview_key)) = (preview, preview_key) {
        let write = storage()
            .write_with(&preview_key, preview.bytes)
            .content_type("image/webp");
        match tokio::time::timeout(Duration::from_secs(60), write).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                let _ = schedule_removal(&id).await;
                return Err(db::internal(error));
            }
            Err(_) => {
                return Err(auth::error(
                    503,
                    "첨부 미리보기 저장이 지연되고 있습니다. 잠시 후 다시 시도해 주세요.",
                ));
            }
        }
    }
    Ok(row.attachment())
}

fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(192 * 1024 * 1024);
    limits
}

fn image_decoder(
    bytes: &[u8],
    format: ImageFormat,
) -> Result<impl ImageDecoder + '_, ServerFnError> {
    let fail = |_| auth::error(400, "이미지 파일을 읽을 수 없습니다.");
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits());
    let decoder = reader.into_decoder().map_err(fail)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 32_000_000 {
        return Err(auth::error(400, "이미지는 3,200만 픽셀 이내여야 합니다."));
    }
    Ok(decoder)
}

pub(super) fn decode_still_image(bytes: &[u8]) -> Result<DynamicImage, ServerFnError> {
    let fail = |_| auth::error(400, "읽을 수 있는 PNG·JPEG·WebP 이미지를 선택해 주세요.");
    let format = image::guess_format(bytes).map_err(fail)?;

    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err(auth::error(
            400,
            "PNG·JPEG·WebP 이미지만 첨부할 수 있습니다.",
        ));
    }

    let animated = match format {
        ImageFormat::Png => {
            image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), image_limits())
                .map_err(fail)?
                .is_apng()
                .map_err(fail)?
        }
        ImageFormat::WebP => image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
            .map_err(fail)?
            .has_animation(),
        _ => false,
    };
    if animated {
        return Err(auth::error(
            400,
            "애니메이션 이미지는 아직 지원하지 않습니다.",
        ));
    }

    let mut decoder = image_decoder(bytes, format)?;
    let orientation = decoder.orientation().map_err(fail)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(fail)?;
    image.apply_orientation(orientation);
    Ok(image)
}

pub(super) fn process_image(
    bytes: &[u8],
    max_dimension: u32,
    limit: usize,
) -> Result<(Vec<u8>, u32, u32), ServerFnError> {
    let mut image = decode_still_image(bytes)?;

    if image.width() > max_dimension || image.height() > max_dimension {
        image = image.resize(
            max_dimension,
            max_dimension,
            image::imageops::FilterType::Triangle,
        );
    }

    let mut output = Cursor::new(Vec::new());
    image
        .write_to(&mut output, ImageFormat::WebP)
        .map_err(db::internal)?;

    if output.get_ref().len() > limit {
        return Err(auth::error(
            413,
            "처리된 이미지가 파일별 크기 제한을 초과했습니다.",
        ));
    }
    Ok((output.into_inner(), image.width(), image.height()))
}

pub(super) fn direct_object_url(key: &str) -> anyhow::Result<Option<url::Url>> {
    let cfg = super::config();
    cfg.s3_public_base_url
        .0
        .as_ref()
        .map(|base| public_object_url_from(base, &cfg.s3_prefix, key))
        .transpose()
}

pub(super) fn direct_redirect(key: &str) -> anyhow::Result<Option<Response>> {
    Ok(direct_object_url(key)?.map(redirect_to_object))
}

fn redirect_to_object(url: url::Url) -> Response {
    (
        StatusCode::TEMPORARY_REDIRECT,
        [
            (header::LOCATION, String::from(url)),
            (header::CACHE_CONTROL, "private, no-store".to_owned()),
        ],
    )
        .into_response()
}

async fn public_note_media(note: &str) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    diesel::select(diesel::dsl::exists(
        notes::table
            .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
            .filter(notes::id.eq(note))
            .filter(notes::deleted_at.is_null())
            .filter(accounts::host.is_null())
            .filter(accounts::is_suspended.eq(false))
            .filter(notes::visibility.eq_any(["public", "home"])),
    ))
    .get_result::<bool>(&mut conn)
    .await
    .map_err(db::internal)
}

pub(super) async fn serve(Path(id): Path<String>, headers: HeaderMap) -> Response {
    serve_media(id, headers).await
}

pub(super) async fn serve_media(id: String, headers: HeaderMap) -> Response {
    match response(id, headers).await {
        Ok(response) => response,
        Err(_) => (StatusCode::NOT_FOUND, "첨부를 찾을 수 없습니다.").into_response(),
    }
}

pub async fn serve_download(Path(id): Path<String>, headers: HeaderMap) -> Response {
    match load(id, &headers).await {
        Ok((row, _, _)) => {
            let name = download_name(&row.id, &row.mime_type);
            match stream(&row, &headers).await {
                Ok(mut response) => {
                    set_disposition(&mut response, "attachment", &name);
                    response
                }
                Err(_) => (StatusCode::NOT_FOUND, "첨부를 찾을 수 없습니다.").into_response(),
            }
        }
        Err(_) => (StatusCode::NOT_FOUND, "첨부를 찾을 수 없습니다.").into_response(),
    }
}

async fn load(id: String, headers: &HeaderMap) -> Result<(MediaRow, bool, bool), ServerFnError> {
    if !valid_media_id(&id) {
        return Err(auth::error(404, "첨부를 찾을 수 없습니다."));
    }
    let viewer = auth::current_user_from_headers(headers).await?;
    let anonymous = viewer.is_none();
    let row: MediaRow = {
        let mut conn = db::connection().await?;
        media::table
            .find(id)
            .select(MediaRow::as_select())
            .first(&mut conn)
            .await
            .map_err(db::internal)?
    };
    let mut profile = false;
    let viewer_id = viewer.as_ref().map(|user| user.id.as_str());
    let allowed = match &row.note_id {
        Some(note) => {
            if note_access::can_view_note(viewer_id, note).await? {
                true
            } else if viewer_id == Some(row.owner_id.as_str()) {
                let mut conn = db::connection().await?;
                let held = diesel::select(diesel::dsl::exists(
                    notes::table
                        .find(note)
                        .filter(notes::author_id.eq(&row.owner_id))
                        .filter(notes::deleted_at.is_not_null())
                        .filter(
                            notes::id.eq_any(active_redrafts().select(note_redrafts::source_id)),
                        ),
                ))
                .get_result::<bool>(&mut conn)
                .await
                .map_err(db::internal)?;
                held
            } else {
                false
            }
        }
        None => {
            profile = super::profile_images::visible(&row.id, viewer_id).await?;
            profile || viewer_id == Some(row.owner_id.as_str())
        }
    };
    if !allowed {
        return Err(auth::error(404, "첨부를 찾을 수 없습니다."));
    }
    Ok((row, profile, anonymous))
}

pub async fn serve_preview(Path(id): Path<String>, headers: HeaderMap) -> Response {
    match preview_response(id, headers).await {
        Ok(response) => response,
        Err(_) => (StatusCode::NOT_FOUND, "첨부 미리보기를 찾을 수 없습니다.").into_response(),
    }
}

async fn preview_response(id: String, headers: HeaderMap) -> Result<Response, ServerFnError> {
    let (row, profile, anonymous) = load(id, &headers).await?;
    let (Some(key), Some(size)) = (&row.preview_storage_key, row.preview_size_bytes) else {
        return Err(auth::error(404, "첨부 미리보기가 없습니다."));
    };
    if let Some(response) = public_redirect(&row, key, profile, anonymous).await? {
        return Ok(response);
    }
    revalidate::stored(key, "image/webp", size as u64, &headers).await
}

pub(super) fn valid_media_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

async fn public_redirect(
    row: &MediaRow,
    key: &str,
    profile: bool,
    anonymous: bool,
) -> Result<Option<Response>, ServerFnError> {
    if !super::config().uses_public_media() {
        return Ok(None);
    }
    let publishable = match &row.note_id {
        Some(note) => public_note_media(note).await?,
        None if anonymous => profile,
        None => profile && super::profile_images::visible(&row.id, None).await?,
    };
    if publishable {
        direct_redirect(key).map_err(db::internal)
    } else {
        Ok(None)
    }
}

async fn response(id: String, headers: HeaderMap) -> Result<Response, ServerFnError> {
    let (row, profile, anonymous) = load(id, &headers).await?;
    if let Some(response) = public_redirect(&row, &row.storage_key, profile, anonymous).await? {
        return Ok(response);
    }
    if profile {
        return revalidate::stored(
            &row.storage_key,
            &row.mime_type,
            row.size_bytes as u64,
            &headers,
        )
        .await;
    }
    let mut response = stream(&row, &headers).await?;
    let name = download_name(&row.id, &row.mime_type);
    set_disposition(
        &mut response,
        if row.mime_type == "application/octet-stream" {
            "attachment"
        } else {
            "inline"
        },
        &name,
    );
    Ok(response)
}

pub(crate) async fn stream(row: &MediaRow, headers: &HeaderMap) -> Result<Response, ServerFnError> {
    stream_body(
        &row.storage_key,
        &row.mime_type,
        row.size_bytes as u64,
        headers,
    )
    .await
}

pub(super) async fn stream_body(
    key: &str,
    mime: &str,
    size: u64,
    headers: &HeaderMap,
) -> Result<Response, ServerFnError> {
    let cache_control = "private, no-store";
    let range = headers
        .get(header::RANGE)
        .filter(|_| !headers.contains_key(header::IF_RANGE));

    let (start, end, status) = if let Some(value) = range {
        let parsed = value
            .to_str()
            .ok()
            .and_then(|s| http_range_header::parse_range_header(s).ok())
            .and_then(|ranges| ranges.validate(size).ok());
        match parsed.as_deref() {
            Some([r]) => (*r.start(), *r.end() + 1, StatusCode::PARTIAL_CONTENT),
            Some(_) => (0, size, StatusCode::OK),
            None => {
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [
                        (header::CONTENT_RANGE, format!("bytes */{size}")),
                        (header::CACHE_CONTROL, cache_control.to_owned()),
                    ],
                )
                    .into_response())
            }
        }
    } else {
        (0, size, StatusCode::OK)
    };

    let body = Body::from_stream(
        storage()
            .reader(key)
            .await
            .map_err(db::internal)?
            .into_bytes_stream(start..end)
            .await
            .map_err(db::internal)?,
    );

    let mut response = (status, body).into_response();
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, mime.parse().map_err(db::internal)?);
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; sandbox".parse().unwrap(),
    );
    h.insert(header::CACHE_CONTROL, cache_control.parse().unwrap());
    h.insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    h.insert(
        header::CONTENT_LENGTH,
        (end - start).to_string().parse().map_err(db::internal)?,
    );
    if mime == "application/octet-stream" {
        h.insert(header::CONTENT_DISPOSITION, "attachment".parse().unwrap());
    }
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", end - 1)
                .parse()
                .map_err(db::internal)?,
        );
    }
    Ok(response)
}

pub(super) fn download_name(id: &str, mime: &str) -> String {
    let ext = match mime {
        "image/webp" => "webp",
        "image/png" | "image/apng" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        _ => "bin",
    };
    let safe_id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(128)
        .collect();
    let safe_id = if safe_id.is_empty() {
        "attachment"
    } else {
        &safe_id
    };
    format!("{safe_id}.{ext}")
}

fn content_disposition(kind: &str, name: &str) -> String {
    format!("{kind}; filename=\"{name}\"")
}

pub(super) fn set_disposition(response: &mut Response, kind: &str, name: &str) {
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        content_disposition(kind, name)
            .parse()
            .expect("ASCII disposition"),
    );
}

async fn schedule_removal(id: &str) -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;

    (*conn)
        .transaction::<(), db::TransactionError, _>(async |conn| {
            let owner = media::table
                .find(id)
                .select(media::owner_id)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?;
            let Some(owner) = owner else {
                return Ok(());
            };

            accounts::table
                .find(owner)
                .for_update()
                .select(accounts::id)
                .first::<String>(conn)
                .await
                .map_err(db::internal)?;

            event_outbox::ensure_outbox_budget(conn).await?;

            let row = diesel::delete(
                media::table
                    .filter(media::id.eq(id))
                    .filter(media::note_id.is_null())
                    .filter(super::profile_images::unclaimed()),
            )
            .returning(MediaRow::as_returning())
            .get_result(conn)
            .await
            .optional()
            .map_err(db::internal)?;

            if let Some(row) = row {
                for key in
                    std::iter::once(row.storage_key.clone()).chain(row.preview_storage_key.clone())
                {
                    event_outbox::emit_event(
                        conn,
                        "media.delete",
                        &row.id,
                        1,
                        serde_json::json!({"storage_key": key}),
                    )
                    .await?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| error.0)
}

/// Attachment object keys carry the media id; the optional `-preview`
/// suffix marks the timeline rendition. Both belong to the same row.
fn attachment_id_from_key(key: &str) -> Option<&str> {
    let (stem, ext) = key.strip_prefix("attachments/")?.rsplit_once('.')?;
    if !matches!(
        ext,
        "webp" | "png" | "jpg" | "gif" | "mp4" | "mov" | "webm" | "mkv" | "ogg" | "mp3" | "bin"
    ) {
        return None;
    }
    let id = stem.strip_suffix("-preview").unwrap_or(stem);
    Uuid::parse_str(id).ok().map(|_| id)
}

pub async fn delete_object(key: &str) -> anyhow::Result<()> {
    let id =
        attachment_id_from_key(key).ok_or_else(|| anyhow::anyhow!("invalid attachment key"))?;
    Uuid::parse_str(id)?;
    storage().delete(key).await?;
    Ok(())
}

#[diesel::dsl::auto_type]
fn active_redrafts() -> _ {
    let now: chrono::DateTime<Utc> = Utc::now();
    note_redrafts::table
        .filter(note_redrafts::replacement_id.is_null())
        .filter(note_redrafts::keep_media_until.gt(now))
}

#[diesel::dsl::auto_type]
pub(super) fn collectible_note_media() -> _ {
    notes::table
        .filter(notes::deleted_at.is_not_null())
        .filter(
            notes::author_id
                .ne(media::owner_id)
                .or(notes::id.ne_all(active_redrafts().select(note_redrafts::source_id))),
        )
        .select(notes::id.nullable())
}

pub async fn cleanup() -> Result<(), ServerFnError> {
    super::emojis::cleanup_objects().await?;

    super::media_restore::cleanup()
        .await
        .map_err(db::internal)?;

    super::federation::attachments::cleanup()
        .await
        .map_err(db::internal)?;

    let stale: Vec<String> = {
        let mut conn = db::connection().await?;
        media::table
            .filter(media::note_id.is_null())
            .filter(super::profile_images::unclaimed())
            .filter(media::created_at.lt(Utc::now() - ChronoDuration::hours(24)))
            .order(media::created_at.asc())
            .limit(50)
            .select(media::id)
            .load(&mut conn)
            .await
            .map_err(db::internal)?
    };

    for id in stale {
        schedule_removal(&id).await?;
    }

    let mut conn = db::connection().await?;
    // A deleted note makes its attachments unavailable immediately; reclaim bytes through durable jobs.

    let removed: Vec<MediaRow> = media::table
        .filter(media::note_id.eq_any(collectible_note_media()))
        .limit(50)
        .select(MediaRow::as_select())
        .load(&mut conn)
        .await
        .map_err(db::internal)?;

    for row in removed {
        (*conn)
            .transaction::<(), db::TransactionError, _>(async |conn| {
                event_outbox::ensure_outbox_budget(conn).await?;
                if diesel::delete(
                    media::table
                        .find(&row.id)
                        .filter(media::note_id.eq(row.note_id.as_deref()))
                        .filter(media::note_id.eq_any(collectible_note_media())),
                )
                .execute(conn)
                .await
                .map_err(db::internal)?
                    > 0
                {
                    for key in std::iter::once(row.storage_key.clone())
                        .chain(row.preview_storage_key.clone())
                    {
                        event_outbox::emit_event(
                            conn,
                            "media.delete",
                            &row.id,
                            1,
                            serde_json::json!({"storage_key": key}),
                        )
                        .await?;
                    }
                }
                Ok(())
            })
            .await
            .map_err(|error| error.0)?;
    }

    let delivered: Vec<String> = outbox::table
        .filter(outbox::delivered_at.lt(Some(Utc::now() - ChronoDuration::days(7))))
        .order(outbox::delivered_at.asc())
        .limit(500)
        .select(outbox::id)
        .load(&mut conn)
        .await
        .map_err(db::internal)?;
    diesel::delete(outbox::table.filter(outbox::id.eq_any(delivered)))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;

    let expired: Vec<String> = sessions::table
        .filter(sessions::expires_at.lt(Utc::now()))
        .order(sessions::expires_at.asc())
        .limit(500)
        .select(sessions::token_hash)
        .load(&mut conn)
        .await
        .map_err(db::internal)?;
    diesel::delete(sessions::table.filter(sessions::token_hash.eq_any(expired)))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;
    Ok(())
}

#[derive(Debug)]
pub(super) struct Upload {
    pub(super) bytes: Vec<u8>,
    pub(super) mime: &'static str,
    pub(super) dimensions: Option<(u32, u32)>,
}

impl Upload {
    /// Wraps bytes that are already a sanitized still WebP, such as site
    /// icon cache seeds, where no fresh processing takes place.
    pub(super) fn webp(bytes: Vec<u8>, dimensions: Option<(u32, u32)>) -> Self {
        Self {
            bytes,
            mime: "image/webp",
            dimensions,
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(super) fn process_upload(
    bytes: Vec<u8>,
    max_dimension: u32,
    limit: usize,
) -> Result<Upload, ServerFnError> {
    let header = &bytes[..bytes.len().min(128)];
    if let Some(mime) = super::original_media::audiovisual_type(header) {
        return Ok(Upload {
            bytes,
            mime,
            dimensions: None,
        });
    }
    let format = image::guess_format(header)
        .map_err(|_| auth::error(400, "지원하는 이미지·동영상·오디오 파일을 선택해 주세요."))?;
    if let Some((mime, w, h)) = animated_image(&bytes, format)? {
        return Ok(Upload {
            bytes,
            mime,
            dimensions: Some((w, h)),
        });
    }
    let (bytes, w, h) = process_image(&bytes, max_dimension, limit)?;
    Ok(Upload {
        bytes,
        mime: "image/webp",
        dimensions: Some((w, h)),
    })
}

fn animated_image(
    bytes: &[u8],
    format: ImageFormat,
) -> Result<Option<(&'static str, u32, u32)>, ServerFnError> {
    use image::AnimationDecoder;
    let invalid = |_| auth::error(400, "파일 형식을 읽을 수 없습니다.");
    let cursor = Cursor::new(bytes);
    let animation = match format {
        ImageFormat::Gif => {
            let mut gif = image::codecs::gif::GifDecoder::new(cursor).map_err(invalid)?;
            gif.set_limits(image_limits()).map_err(invalid)?;
            Some((gif.dimensions(), gif.into_frames()))
        }
        ImageFormat::Png => {
            let png = image::codecs::png::PngDecoder::with_limits(cursor, image_limits())
                .map_err(invalid)?;
            if png.is_apng().map_err(invalid)? {
                Some((png.dimensions(), png.apng().map_err(invalid)?.into_frames()))
            } else {
                None
            }
        }
        ImageFormat::WebP => {
            let mut webp = image::codecs::webp::WebPDecoder::new(cursor).map_err(invalid)?;
            webp.set_limits(image_limits()).map_err(invalid)?;
            if webp.has_animation() {
                Some((webp.dimensions(), webp.into_frames()))
            } else {
                None
            }
        }
        _ => None,
    };

    if let Some(((w, h), frames)) = animation {
        let pixels = u64::from(w) * u64::from(h);
        if pixels == 0 || pixels > 32_000_000 || w > 16_384 || h > 16_384 {
            return Err(auth::error(400, "이미지는 3,200만 픽셀 이내여야 합니다."));
        }

        let mut count = 0;
        for frame in frames {
            count += 1;
            if count > 600 || count * pixels > 64_000_000 {
                return Err(auth::error(
                    400,
                    "애니메이션은 600프레임·누적 6,400만 픽셀 이내여야 합니다.",
                ));
            }
            frame.map_err(invalid)?;
        }

        if count == 0 {
            return Err(auth::error(400, "애니메이션 프레임을 읽을 수 없습니다."));
        }

        let mime = if format == ImageFormat::Png {
            "image/apng"
        } else {
            format.to_mime_type()
        };

        return Ok(Some((mime, w, h)));
    }
    Ok(None)
}

pub(super) fn emoji_mime(bytes: &[u8]) -> Result<&'static str, ServerFnError> {
    let invalid = |_| auth::error(400, "GIF·PNG·APNG·JPEG·WebP 이미지를 선택해 주세요.");
    let format = image::guess_format(bytes).map_err(invalid)?;
    if !matches!(
        format,
        ImageFormat::Gif | ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err(auth::error(
            400,
            "GIF·PNG·APNG·JPEG·WebP 이미지를 선택해 주세요.",
        ));
    }
    if let Some((mime, _, _)) = animated_image(bytes, format)? {
        return Ok(mime);
    }
    let decoder = image_decoder(bytes, format)?;
    DynamicImage::from_decoder(decoder).map_err(invalid)?;
    Ok(format.to_mime_type())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn upload_preview_over_quota_has_distinct_wire_reason_from_oversize() {
        use dioxus::fullstack::{MakeAxumError, ServerFnDecoder};
        assert!(check_upload_quota(100, 60, 40, None).is_ok());
        let quota = check_upload_quota(100, 60, 40, Some(1)).unwrap_err();
        let size = file_rejection(auth::error(413, "파일별 크기 제한"));
        let decoder = ServerFnDecoder::<Result<Attachment, ServerFnError>>::new();
        for (error, reason) in [(size, "file_too_large"), (quota, "quota_full")] {
            let response = (&&&decoder).make_axum_error(Err(error));
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            let bytes = dioxus::server::axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let envelope: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(envelope["data"]["ServerError"]["details"], reason);
        }
    }

    #[test]
    fn download_names_follow_served_bytes() {
        assert_eq!(download_name("id", "image/webp"), "id.webp");
        assert_eq!(download_name("id", "image/apng"), "id.png");
        assert_eq!(download_name("id", "video/mp4"), "id.mp4");
        assert_eq!(download_name("id", "text/html"), "id.bin");
        assert_eq!(download_name("악성\r\n\"", "image/jpeg"), "attachment.jpg");
    }

    #[test]
    fn download_headers_and_object_keys() {
        let mut response = StatusCode::OK.into_response();
        set_disposition(
            &mut response,
            "attachment",
            &download_name("id", "image/webp"),
        );
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"id.webp\""
        );
        let id = "9f8e7d6c-5b4a-3210-fe98-76543210abcd";
        assert_eq!(
            attachment_id_from_key(&format!("attachments/{id}.mp4")),
            Some(id)
        );
        assert_eq!(
            attachment_id_from_key(&format!("attachments/{id}-preview.webp")),
            Some(id)
        );
        assert_eq!(
            attachment_id_from_key(&format!("attachments/{id}.html")),
            None
        );
    }

    use super::*;
    #[tokio::test]
    #[ignore = "requires the local Compose Silo service and nyatilake bucket (just db-up)"]
    async fn s3_attachment_round_trip() {
        use clap::Parser;

        let cfg = super::super::config::Config::parse_from([
            "test",
            "--s3-bucket",
            "nyatilake",
            "--s3-endpoint",
            "http://127.0.0.1:9000",
            "--s3-region",
            "us-east-1",
            "--s3-access-key",
            "nyatilake",
            "--s3-secret-key",
            "nyatilake-dev-only",
        ]);
        let operator = attachment_store(&cfg).unwrap();
        let key = format!("integration-tests/{}", Uuid::new_v4());
        let bytes = b"NyatiLake S3 probe";
        operator.write(&key, bytes.as_slice()).await.unwrap();
        let content = operator.read(&key).await;
        operator.delete(&key).await.unwrap();
        assert_eq!(content.unwrap().to_vec(), bytes);
        assert!(!operator.exists(&key).await.unwrap());
    }

    fn base_at(root: &str) -> url::Url {
        url::Url::parse(root).unwrap()
    }

    #[test]
    fn public_object_url_joins_prefix_and_true_key() {
        // Config normalizes the root to a trailing slash; joining must not double it.
        let joined = public_object_url_from(
            &base_at("http://127.0.0.1:9000/nyatilake/"),
            "",
            "attachments/9f8e7d6c-5b4a-3210-fe98-76543210abcd.webp",
        )
        .unwrap();
        assert_eq!(
            joined.as_str(),
            "http://127.0.0.1:9000/nyatilake/attachments/9f8e7d6c-5b4a-3210-fe98-76543210abcd.webp"
        );
        assert!(joined.query().is_none());
        // The bucket object prefix composes ahead of the key.
        assert_eq!(
            public_object_url_from(
                &base_at("https://media.example.org/"),
                "tenant/a",
                "remote-cache/public/ab/v1",
            )
            .unwrap()
            .as_str(),
            "https://media.example.org/tenant/a/remote-cache/public/ab/v1"
        );
        // Anything outside the path-safe set is percent-encoded, not rejected.
        assert_eq!(
            public_object_url_from(
                &base_at("https://m.example.org/"),
                "",
                "attachments/한 img.webp"
            )
            .unwrap()
            .as_str(),
            "https://m.example.org/attachments/%ED%95%9C%20img.webp"
        );
    }

    #[test]
    fn public_object_url_rejects_escaping_keys() {
        let base = base_at("https://m.example.org/");
        for key in ["", "a//b", "../x", "./x", "x/", "attachments/../secret"] {
            assert!(
                public_object_url_from(&base, "", key).is_err(),
                "key unexpectedly accepted: {key:?}"
            );
        }
    }

    #[test]
    fn emoji_validation_accepts_original_images_and_bounds_frame_count() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(512, 32)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        assert_eq!(emoji_mime(png.get_ref()).unwrap(), "image/png");
        let frame = image::Frame::new(image::RgbaImage::new(8, 2));
        for count in [2, 601] {
            let mut gif = Vec::new();
            image::codecs::gif::GifEncoder::new(&mut gif)
                .encode_frames(std::iter::repeat_n(frame.clone(), count))
                .unwrap();
            if count == 2 {
                assert_eq!(emoji_mime(&gif).unwrap(), "image/gif");
            } else {
                assert!(emoji_mime(&gif).is_err());
            }
        }
        assert!(emoji_mime(b"<svg/>").is_err());
        assert!(emoji_mime(&png.get_ref()[..20]).is_err());
    }

    #[test]
    fn attachment_is_resized_and_reencoded() {
        let input = DynamicImage::new_rgba8(400, 200);
        let mut png = Cursor::new(Vec::new());
        input.write_to(&mut png, ImageFormat::Png).unwrap();
        let (bytes, width, height) = process_image(png.get_ref(), 100, 1_000_000).unwrap();
        assert_eq!((width, height), (100, 50));
        assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::WebP);
    }
}
