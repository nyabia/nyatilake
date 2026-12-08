use super::{
    accounts::UserRow,
    auth, db, media, outbox,
    schema::{accounts, blocks, media as files, misskey_profile_assets, site_settings},
};
use crate::models::account::{Account, ProfileImage};
use diesel::{
    dsl::{exists, not},
    pg::Pg,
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

pub(super) async fn visible(id: &str, viewer: Option<&str>) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    let allowed = if let Some(viewer) = viewer {
        diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(
                    accounts::avatar_media_id
                        .eq(id)
                        .or(accounts::banner_media_id.eq(id)),
                )
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .filter(diesel::dsl::not(diesel::dsl::exists(
                    blocks::table.filter(
                        blocks::blocker_id
                            .eq(accounts::id)
                            .and(blocks::blocked_id.eq(viewer))
                            .or(blocks::blocker_id
                                .eq(viewer)
                                .and(blocks::blocked_id.eq(accounts::id))),
                    ),
                ))),
        ))
        .get_result::<bool>(&mut conn)
        .await
    } else {
        diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(
                    accounts::avatar_media_id
                        .eq(id)
                        .or(accounts::banner_media_id.eq(id)),
                )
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
                .select(UserRow::as_select())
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
                .select(UserRow::as_select())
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
    let guest_denied = site_settings::table
        .filter(site_settings::guest_content.eq("none"))
        .select(site_settings::id);
    let viewer = viewer
        .as_ref()
        .map(|user| user.id.as_str())
        .into_sql::<Nullable<Text>>();
    let blocked = blocks::table
        .filter(
            blocks::blocker_id
                .eq(accounts::id)
                .and(blocks::blocked_id.nullable().eq(viewer))
                .or(blocks::blocker_id
                    .nullable()
                    .eq(viewer)
                    .and(blocks::blocked_id.eq(accounts::id))),
        )
        .select(blocks::blocker_id);
    let result = accounts::table
        .filter(accounts::host.is_null())
        .filter(not(accounts::is_suspended))
        .filter(accounts::username.eq(username.to_ascii_lowercase()))
        .filter(viewer.is_not_null().or(not(exists(guest_denied))))
        .filter(not(exists(blocked)))
        .select((accounts::avatar_media_id, exists(pending)))
        .get_result::<Avatar>(&mut conn)
        .await
        .optional();
    drop(conn);

    match result {
        Ok(Some(_)) if identicon => default_picture(&path, username.contains('.')),
        Ok(Some(Avatar { id: Some(id), .. })) => media::serve_media(id, headers, false).await,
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
