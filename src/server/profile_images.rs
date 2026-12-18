use super::{
    accounts::{AccountRow, UserRow},
    auth, db, media, outbox, remote_cache,
    schema::{accounts, media as files, misskey_profile_assets},
};
use crate::models::account::{Account, ProfileImage};
use diesel::{
    dsl::{exists, not},
    pg::Pg,
    prelude::*,
    sql_types::Bool,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        extract::Path,
        http::{HeaderMap, StatusCode},
        response::{IntoResponse, Response},
    },
};

diesel::allow_tables_to_appear_in_same_query!(accounts, misskey_profile_assets);

pub(super) fn unclaimed() -> Box<dyn BoxableExpression<files::table, Pg, SqlType = Bool>> {
    Box::new(diesel::dsl::not(diesel::dsl::exists(
        accounts::table.filter(
            accounts::avatar_media_id
                .eq(files::id.nullable())
                .or(accounts::banner_media_id.eq(files::id.nullable())),
        ),
    )))
}

pub(super) async fn assign(
    conn: &mut AsyncPgConnection,
    owner: &str,
    slot: ProfileImage,
    id: Option<&str>,
) -> QueryResult<usize> {
    let account = diesel::update(accounts::table.find(owner));
    match slot {
        ProfileImage::Avatar => {
            account
                .set(accounts::avatar_media_id.eq(id))
                .execute(conn)
                .await
        }
        ProfileImage::Banner => {
            account
                .set(accounts::banner_media_id.eq(id))
                .execute(conn)
                .await
        }
    }
}

pub(crate) async fn set(
    actor: &UserRow,
    slot: ProfileImage,
    media_id: Option<String>,
) -> Result<Account, ServerFnError> {
    let mut conn = db::connection().await?;

    (*conn)
        .transaction::<Account, db::TransactionError, _>(async |conn| {
            let account = accounts::table
                .find(&actor.id)
                .for_update()
                .select(AccountRow::as_select())
                .first::<AccountRow>(conn)
                .await
                .map_err(db::internal)?;

            let (kind, current) = match slot {
                ProfileImage::Avatar => ("avatar", &account.avatar_media_id),
                ProfileImage::Banner => ("banner", &account.banner_media_id),
            };

            if media_id.is_some() && current == &media_id {
                return Ok(account.account(false));
            }

            if let Some(id) = media_id.as_deref() {
                let image = files::table
                    .find(id)
                    .filter(files::owner_id.eq(&actor.id))
                    .filter(files::note_id.is_null())
                    .filter(unclaimed())
                    .filter(files::sensitive.eq(false))
                    .filter(files::mime_type.eq_any([
                        "image/webp",
                        "image/png",
                        "image/apng",
                        "image/jpeg",
                        "image/gif",
                    ]))
                    .for_update()
                    .select(files::id)
                    .first::<String>(conn)
                    .await
                    .optional()
                    .map_err(db::internal)?;
                if image.is_none() {
                    return Err(auth::error(
                        400,
                        "본인이 업로드한 미사용 프로필 이미지를 선택해 주세요.",
                    )
                    .into());
                }
            }

            diesel::update(misskey_profile_assets::table)
                .filter(misskey_profile_assets::account_id.eq(&actor.id))
                .filter(misskey_profile_assets::kind.eq(kind))
                .set(misskey_profile_assets::replaced.eq(true))
                .execute(conn)
                .await
                .map_err(db::internal)?;

            assign(conn, &actor.id, slot, media_id.as_deref())
                .await
                .map_err(db::internal)?;

            if current != &media_id {
                super::federation::outgoing::enqueue_actor_updated(conn, &actor.id).await?;
            }

            outbox::ensure_outbox_budget(conn).await?;

            outbox::emit_event(
                conn,
                "settings.updated",
                &actor.id,
                1,
                serde_json::json!({"account_id":actor.id}),
            )
            .await?;

            Ok(accounts::table
                .find(&actor.id)
                .select(AccountRow::as_select())
                .first::<AccountRow>(conn)
                .await
                .map_err(db::internal)?
                .account(false))
        })
        .await
        .map_err(|e| e.0)
}

pub(super) fn identicon_path(username: &str) -> String {
    let origin = super::config().public_url.trim_end_matches('/');
    let host = origin
        .split_once("://")
        .map(|(_, host)| host)
        .unwrap_or_default();
    format!("/identicon/{username}@{host}")
}

fn default_picture(handle: &str, site_icon: bool) -> Response {
    use dioxus::server::axum::http::header;
    use image::{codecs::png::PngEncoder, ImageEncoder};
    use sha2::{Digest, Sha256};

    let headers = [
        (header::CONTENT_TYPE, "image/png"),
        (header::CACHE_CONTROL, "private, no-store"),
    ];

    if site_icon {
        return (
            headers,
            include_bytes!("../../assets/pwa/icon-192.png").as_slice(),
        )
            .into_response();
    }

    let hash = Sha256::digest(handle.as_bytes());
    let color = [hash[0] / 2, hash[1] / 2, hash[2] / 2];
    let pixels = image::RgbImage::from_fn(56, 56, |x, y| {
        let (col, row) = (x / 8, y / 8);
        let filled = (1..=5).contains(&row)
            && (1..=5).contains(&col)
            && ((row == 3 && col == 3) || hash[(3 + row) as usize] & (1 << col.min(6 - col)) != 0);
        image::Rgb(if filled { color } else { [236, 243, 240] })
    });

    let mut png = Vec::new();
    match PngEncoder::new(&mut png).write_image(&pixels, 56, 56, image::ExtendedColorType::Rgb8) {
        Ok(()) => (headers, png).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

// Local avatar derivatives are expendable cache entries. The original media row
// and object stay under the ordinary attachment quota and cleanup contract.
pub(crate) async fn avatar_thumbnail(Path(id): Path<String>, headers: HeaderMap) -> Response {
    use media::note_attachment::{AVATAR_THUMBNAIL_BYTES, AVATAR_THUMBNAIL_EDGE};

    let result = async {
        if !media::valid_media_id(&id) {
            return Err(StatusCode::NOT_FOUND);
        }
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let row = files::table
            .find(&id)
            .filter(exists(
                accounts::table.filter(accounts::avatar_media_id.eq(files::id.nullable())),
            ))
            .select(media::row::MediaRow::as_select())
            .first::<media::row::MediaRow>(&mut conn)
            .await
            .optional()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        drop(conn);
        if !row.mime_type.starts_with("image/") {
            return Err(StatusCode::NOT_FOUND);
        }

        let fits = |width: Option<i32>, height: Option<i32>, size: i64| {
            width
                .zip(height)
                .is_some_and(|(w, h)| w > 0 && h > 0 && w.max(h) as u32 <= AVATAR_THUMBNAIL_EDGE)
                && size > 0
                && size <= AVATAR_THUMBNAIL_BYTES as i64
        };
        let ready = if fits(row.width, row.height, row.size_bytes) {
            Some((
                row.storage_key.as_str(),
                row.mime_type.as_str(),
                row.size_bytes,
            ))
        } else {
            row.preview_storage_key
                .as_deref()
                .zip(row.preview_size_bytes)
                .filter(|(_, size)| fits(row.preview_width, row.preview_height, *size))
                .map(|(key, size)| (key, "image/webp", size))
        };
        if let Some((key, mime, size)) = ready {
            if let Some(response) =
                media::direct_redirect(key).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            {
                return Ok(response);
            }
            return media::revalidate::stored(key, mime, size as u64, &headers)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE);
        }

        let source = format!("{}/{}", row.id, row.storage_key);
        let cached = remote_cache::get_or_fill("local-avatar-v1", &source, async {
            let original = derive_avatar(&row.storage_key, row.size_bytes).await;
            match (
                original,
                row.preview_storage_key
                    .as_deref()
                    .zip(row.preview_size_bytes),
            ) {
                (Ok(upload), _) => Ok(upload),
                (Err(_), Some((key, size))) => derive_avatar(key, size).await,
                (Err(status), None) => Err(status),
            }
        })
        .await?;
        cached.respond(&headers).await
    }
    .await;
    result.into_response()
}

async fn derive_avatar(key: &str, size: i64) -> Result<media::Upload, StatusCode> {
    let size = u64::try_from(size).map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let max = super::federation::network::media::ATTACHMENT_BYTES as u64;
    if size == 0 || size > max {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    let permit = media::remote_media_permit(std::time::Duration::from_secs(12)).await?;
    let data = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        media::storage().read_with(key).range(0..size),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if data.len() as u64 != size {
        return Err(StatusCode::BAD_GATEWAY);
    }
    media::process_with_permit(permit, move || {
        media::note_attachment::avatar_thumbnail(&data.to_vec())
            .map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)
    })
    .await
}

pub(crate) async fn avatar(Path(acct): Path<String>, headers: HeaderMap) -> Response {
    let Some(acct) = acct.strip_prefix('@') else {
        return StatusCode::NOT_FOUND.into_response();
    };
    avatar_for(acct, headers, false).await
}

pub(crate) async fn identicon(Path(acct): Path<String>, headers: HeaderMap) -> Response {
    avatar_for(&acct, headers, true).await
}

async fn avatar_for(acct: &str, headers: HeaderMap, identicon: bool) -> Response {
    use dioxus::server::axum::http::header;
    let (username, host) = acct
        .split_once('@')
        .map_or((acct, None), |(u, h)| (u, Some(h)));
    let username = username.to_ascii_lowercase();
    let path = identicon_path(&username);

    if username.is_empty()
        || username.len() > 128
        || !username
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        || host.is_some_and(|host| {
            !path
                .rsplit_once('@')
                .is_some_and(|(_, local)| local.eq_ignore_ascii_case(host))
        })
    {
        return StatusCode::NOT_FOUND.into_response();
    }

    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };

    #[derive(Queryable)]
    struct Avatar {
        id: Option<String>,
        pending: bool,
    }

    let pending = misskey_profile_assets::table
        .filter(misskey_profile_assets::account_id.eq(accounts::id))
        .filter(misskey_profile_assets::kind.eq("avatar"))
        .filter(not(misskey_profile_assets::replaced))
        .select(misskey_profile_assets::account_id);
    let result = accounts::table
        .filter(accounts::host.is_null())
        .filter(accounts::username.eq(&username))
        .select((accounts::avatar_media_id, exists(pending)))
        .get_result::<Avatar>(&mut conn)
        .await
        .optional();
    drop(conn);

    match result {
        Ok(Some(_)) if identicon => default_picture(&path, username.contains('.')),
        Ok(Some(Avatar { id: Some(id), .. })) => media::serve_media(id, headers).await,
        Ok(Some(Avatar { pending: false, .. })) => (
            StatusCode::FOUND,
            [
                (header::LOCATION, path),
                (header::CACHE_CONTROL, "private, no-store".to_owned()),
            ],
        )
            .into_response(),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(crate) async fn republish(username: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        super::config().federation_enabled,
        "Federation must be enabled to publish profile updates"
    );
    let mut conn = db::connection().await?;
    let count = (*conn)
        .transaction::<_, anyhow::Error, _>(async |conn| {
            let account = accounts::table
                .filter(accounts::username.eq(username.to_ascii_lowercase()))
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .for_update()
                .select(accounts::id)
                .first::<String>(conn)
                .await?;
            super::federation::outgoing::enqueue_actor_updated(conn, &account)
                .await
                .map_err(|e| anyhow::anyhow!(e.to_string()))
        })
        .await?;
    println!("Queued profile updates for {count} follower inboxes");
    Ok(())
}
