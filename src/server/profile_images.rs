use super::{
    auth, db, media, posts,
    schema::{accounts, blocks, media as files, site_settings},
};
use crate::models::{Account, ProfileImage};
use diesel::{
    prelude::*,
    sql_types::{Bool, Nullable, Text},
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

pub(super) fn unclaimed() -> diesel::expression::SqlLiteral<Bool> {
    diesel::dsl::sql("NOT EXISTS(SELECT FROM accounts a WHERE a.avatar_media_id=media.id OR a.banner_media_id=media.id)")
}

pub(super) async fn visible(id: &str, viewer: Option<&str>) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    let allowed = if let Some(viewer) = viewer {
        diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(accounts::avatar_media_id.eq(id).or(accounts::banner_media_id.eq(id)))
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .filter(diesel::dsl::not(diesel::dsl::exists(
                    blocks::table.filter(
                        blocks::blocker_id.eq(accounts::id).and(blocks::blocked_id.eq(viewer))
                            .or(blocks::blocker_id.eq(viewer).and(blocks::blocked_id.eq(accounts::id))),
                    ),
                ))),
        ))
        .get_result::<bool>(&mut conn)
        .await
    } else {
        diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(accounts::avatar_media_id.eq(id).or(accounts::banner_media_id.eq(id)))
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .filter(diesel::dsl::not(diesel::dsl::exists(
                    site_settings::table.filter(site_settings::guest_content.eq("none")),
                ))),
        ))
        .get_result::<bool>(&mut conn)
        .await
    };
    allowed.map_err(db::internal)
}

pub(super) async fn assign(
    conn: &mut AsyncPgConnection,
    owner: &str,
    slot: ProfileImage,
    id: Option<&str>,
) -> QueryResult<usize> {
    let query = match slot {
        ProfileImage::Avatar => "UPDATE accounts SET avatar_media_id=$1 WHERE id=$2",
        ProfileImage::Banner => "UPDATE accounts SET banner_media_id=$1 WHERE id=$2",
    };
    diesel::sql_query(query)
        .bind::<Nullable<Text>, _>(id)
        .bind::<Text, _>(owner)
        .execute(conn)
        .await
}

pub(crate) async fn set(
    slot: ProfileImage,
    media_id: Option<String>,
) -> Result<Account, ServerFnError> {
    let actor = auth::mutation_user().await?;
    auth::ensure_local_actor(&actor)?;
    let mut conn = db::connection().await?;

    (*conn)
        .transaction::<Account, db::TransactionError, _>(async |conn| {
            let account = accounts::table
                .find(&actor.id)
                .for_update()
                .select(db::UserRow::as_select())
                .first(conn)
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

            diesel::sql_query(
                "UPDATE misskey_profile_assets SET replaced=true WHERE account_id=$1 AND kind=$2",
            )
            .bind::<Text, _>(&actor.id)
            .bind::<Text, _>(kind)
            .execute(conn)
            .await
            .map_err(db::internal)?;

            assign(conn, &actor.id, slot, media_id.as_deref())
                .await
                .map_err(db::internal)?;

            if current != &media_id {
                super::federation::outgoing::enqueue_actor_updated(conn, &actor.id).await?;
            }

            posts::ensure_outbox_budget(conn).await?;

            posts::emit_event(
                conn,
                "settings.updated",
                &actor.id,
                1,
                serde_json::json!({"account_id":actor.id}),
            )
            .await?;

            Ok(accounts::table
                .find(&actor.id)
                .select(db::UserRow::as_select())
                .first(conn)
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
    let path = identicon_path(&username.to_ascii_lowercase());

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

    let Ok(viewer) = auth::current_user_from_headers(&headers).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };

    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };

    #[derive(QueryableByName)]
    struct Avatar {
        #[diesel(sql_type=Nullable<Text>)]
        id: Option<String>,
        #[diesel(sql_type=Bool)]
        pending: bool,
    }

    let result=diesel::sql_query("SELECT a.avatar_media_id id,EXISTS(SELECT FROM misskey_profile_assets p
            WHERE p.account_id=a.id AND p.kind='avatar' AND NOT p.replaced) AS pending
        FROM accounts a WHERE a.host IS NULL AND NOT a.is_suspended AND a.username=$1
          AND ($2::text IS NOT NULL OR NOT EXISTS(SELECT FROM site_settings WHERE guest_content='none'))
          AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))")
        .bind::<Text,_>(username.to_ascii_lowercase()).bind::<Nullable<Text>,_>(viewer.as_ref().map(|u|u.id.as_str()))
        .get_result::<Avatar>(&mut conn).await.optional();
    drop(conn);

    match result {
        Ok(Some(_)) if identicon => default_picture(&path, username.contains('.')),
        Ok(Some(Avatar { id: Some(id), .. })) => media::serve(Path(id), headers).await,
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
