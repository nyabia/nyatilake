use super::{
    auth, db, media,
    schema::{site_icon_objects as objects, site_settings as settings},
    site,
};
use crate::models::site::{SiteInfo, SITE_ICON_UPLOAD_LIMIT};
use crate::server::auth::request::AdminMutation;
use diesel::{dsl::now, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use dioxus::{fullstack::FileStream, prelude::ServerFnError};
use image::{codecs::png::PngEncoder, imageops, ImageEncoder};
use opendal::Operator;
use std::time::Duration;
use uuid::Uuid;

const EDGE: u32 = 128;
const MIME: &str = "image/png";

#[cfg(test)]
mod tests;

pub(super) fn upload_limit() -> usize {
    SITE_ICON_UPLOAD_LIMIT.min(super::config().upload_limit_bytes as usize)
}

pub(super) fn url(version: &str) -> String {
    format!("/site-icon/{version}")
}

fn storage_key(version: &str) -> String {
    format!("site-icon/{version}.png")
}

pub(crate) async fn upload(
    _admin: AdminMutation,
    file: FileStream,
) -> Result<SiteInfo, ServerFnError> {
    let (bytes, permit) = media::read_upload_bounded(file, upload_limit()).await?;
    let png = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        normalize(&bytes)
    })
    .await
    .map_err(db::internal)??;

    let mut conn = db::connection().await?;
    install(&mut conn, media::storage(), png).await
}

fn normalize(bytes: &[u8]) -> Result<Vec<u8>, ServerFnError> {
    let source = media::decode_still_image(bytes)?;
    let (width, height) = (source.width(), source.height());
    let side = width.min(height);
    let crop = imageops::crop_imm(&source, (width - side) / 2, (height - side) / 2, side, side);
    let icon = imageops::resize(&*crop, EDGE, EDGE, imageops::FilterType::Triangle);

    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(icon.as_raw(), EDGE, EDGE, image::ExtendedColorType::Rgba8)
        .map_err(db::internal)?;
    Ok(png)
}

async fn install(
    conn: &mut AsyncPgConnection,
    storage: &Operator,
    png: Vec<u8>,
) -> Result<SiteInfo, ServerFnError> {
    let version = Uuid::new_v4().simple().to_string();
    diesel::insert_into(objects::table)
        .values(objects::version.eq(&version))
        .execute(conn)
        .await
        .map_err(db::internal)?;

    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        // Reserve durably before writing. A rollback restores the expiry; a
        // writer and a cleanup worker cannot both claim the reservation.
        let claimed = diesel::update(objects::table.find(&version))
            .set(objects::remove_after.eq(None::<chrono::DateTime<chrono::Utc>>))
            .execute(conn)
            .await?;
        if claimed != 1 {
            return Err(auth::error(503, "서버 아이콘 업로드를 다시 시도해 주세요.").into());
        }

        let key = storage_key(&version);
        let write = storage.write_with(&key, png).content_type(MIME);
        tokio::time::timeout(Duration::from_secs(60), write)
            .await
            .map_err(db::internal)?
            .map_err(db::internal)?;
        publish(conn, Some(&version)).await
    })
    .await
    .map_err(|error| error.0)
}

pub(crate) async fn reset(_admin: AdminMutation) -> Result<SiteInfo, ServerFnError> {
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| publish(conn, None).await)
        .await
        .map_err(|error| error.0)
}

async fn publish(
    conn: &mut AsyncPgConnection,
    version: Option<&str>,
) -> Result<SiteInfo, db::TransactionError> {
    // Take the singleton lock only after storing the new bytes. Concurrent
    // resets and installs retire whatever was current at publication time.
    let previous: Option<String> = settings::table
        .find(true)
        .select(settings::icon_version)
        .for_update()
        .first(conn)
        .await?;
    if let Some(previous) = previous {
        diesel::update(objects::table.find(previous))
            .set(objects::remove_after.eq(now))
            .execute(conn)
            .await?;
    }

    diesel::update(settings::table.find(true))
        .set(settings::icon_version.eq(version))
        .execute(conn)
        .await?;
    Ok(site::info_on(conn).await?)
}

pub(super) async fn serve(Path(version): Path<String>) -> Result<Response, StatusCode> {
    if version.len() != 32
        || !version
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let registered = diesel::select(diesel::dsl::exists(objects::table.find(&version)))
        .get_result::<bool>(&mut conn)
        .await
        .map_err(|error| {
            db::internal(error);
            StatusCode::SERVICE_UNAVAILABLE
        })?;
    drop(conn);
    if !registered {
        return Ok((StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")]).into_response());
    }

    let key = storage_key(&version);
    if let Some(response) =
        media::direct_redirect(&key).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Ok(response);
    }
    let bytes = match media::storage().read(&key).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == opendal::ErrorKind::NotFound => {
            return Ok(
                (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")]).into_response(),
            );
        }
        Err(error) => {
            db::internal(error);
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, MIME),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes.to_bytes(),
    )
        .into_response())
}

pub(super) async fn cleanup() -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    cleanup_on(&mut conn, media::storage()).await
}

async fn cleanup_on(conn: &mut AsyncPgConnection, storage: &Operator) -> Result<(), ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let candidate = diesel::alias!(objects as due_icon);
        let remove_after = candidate.field(objects::remove_after);
        let due = candidate
            .filter(remove_after.le(now))
            .order(remove_after.asc())
            .select(candidate.field(objects::version))
            .limit(8)
            .for_update()
            .skip_locked();
        let retired: Vec<String> =
            diesel::delete(objects::table.filter(objects::version.eq_any(due)))
                .returning(objects::version)
                .load(conn)
                .await?;

        for version in retired {
            let key = storage_key(&version);
            tokio::time::timeout(Duration::from_secs(5), storage.delete(&key))
                .await
                .map_err(db::internal)?
                .map_err(db::internal)?;
        }
        Ok(())
    })
    .await
    .map_err(|error| error.0)
}
